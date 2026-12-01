//! The one dictation every editor shares (`speech/voiceInputSession.ts` around
//! `VoiceInputController`, with `browserVoiceInput.ts` and `browserPcmCapture.ts` as its
//! platform). The recording belongs to the draft that started it, not to whichever editor shows
//! now; audio goes only to the destination chosen in Voice settings, bound to that consent.

use crate::i18n::t;
use super::capture::{Capture, CaptureEvent, OpenError};
use super::consent::{Choice, Destination, Grants};
use super::microphones::{self, Device};
use super::speech::{
    self, CLOUD_LANGUAGES, CloudProvider, SpeechStatus, StatusState, TranscriptionOptions, Word,
};
use super::state::{
    Commit, Draft, ErrorAction, ErrorCode, MICROPHONE_PERMISSION_ERROR, Phase, VoiceState,
    resolve_commit,
};
use super::stream::{self, Input, LiveStream, Output, Preview};
use super::wire;
use crate::client::ClientHandle;
use crate::environment::{EnvId, Phase as EnvPhase};
use crate::state::Stores;
use futures_util::StreamExt;
use futures_util::stream::{LocalBoxStream, SelectAll};
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The level and live words, which change many times a second; only the owning editor reads them.
#[derive(Clone, Default, PartialEq)]
pub struct Activity {
    pub level: f32,
    pub preview: Option<Preview>,
}

/// What a recording needs from its editor, read when it starts.
#[derive(Clone)]
pub struct RecordingContext {
    /// The draft's environment: its project vocabulary, and where cleanup runs.
    pub environment: EnvId,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    /// False keeps the transcript from the cleanup model (the model test).
    pub cleanup: bool,
}

pub type ReadDraft = Rc<dyn Fn(&App) -> Option<(String, (usize, usize))>>;
pub type CommitDraft = Rc<dyn Fn(String, usize, &mut Window, &mut App)>;
pub type StatusListener = Rc<dyn Fn(SpeechStatus, &mut App)>;
pub type Submit = Rc<dyn Fn(String, &mut Window, &mut App)>;
pub type Open = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct Target {
    pub owner_key: String,
    /// Names the draft in the indicator shown while its editor is off screen.
    pub label: Option<String>,
    /// A target that outlives its editor (a thread draft) keeps recording when the owner changes.
    pub persistent: bool,
    pub open: Option<Open>,
    pub read: ReadDraft,
    pub commit: CommitDraft,
    pub context: Rc<dyn Fn(&App) -> RecordingContext>,
    pub window: Option<AnyWindowHandle>,
}

/// Opens microphones and lists them; tests inject their own.
#[derive(Clone)]
pub struct CaptureSource {
    pub open: Rc<dyn Fn(String) -> async_channel::Receiver<Result<Capture, OpenError>>>,
    pub list: Rc<dyn Fn() -> async_channel::Receiver<Result<Vec<Device>, String>>>,
}

impl Default for CaptureSource {
    fn default() -> Self {
        Self {
            open: Rc::new(|device| super::capture::open(device, false, false)),
            list: Rc::new(microphones::list),
        }
    }
}

/// `useVoiceTranscriptionDestination`.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolved {
    /// Never chosen: voice input is offered and opens Voice settings.
    Unset,
    Off,
    Granted(Granted),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Granted {
    pub env: EnvId,
    /// Apple Speech on this Mac, with no environment.
    pub device: bool,
    pub cloud: Option<(CloudProvider, Option<String>)>,
    pub grant_id: String,
    /// Connected and able to transcribe (`prepared !== null`).
    pub ready: bool,
    pub label: Option<String>,
}

impl Resolved {
    pub fn granted(&self) -> Option<&Granted> {
        match self {
            Resolved::Granted(granted) => Some(granted),
            _ => None,
        }
    }
}

enum Control {
    Stop,
    Skip,
}

struct BatchPlan {
    client: ClientHandle,
    cloud: Option<(CloudProvider, Option<String>)>,
    device: bool,
    options: TranscriptionOptions,
}

struct Retry {
    owner_key: String,
    pcm: Rc<Vec<f32>>,
    plan: Rc<BatchPlan>,
    locale: String,
    cleanup: Option<Rc<CleanupPlan>>,
}

struct Pending {
    owner_key: String,
    submit: Submit,
    window: Option<AnyWindowHandle>,
    text: Option<String>,
}

#[derive(Clone)]
struct CleanupPlan {
    grant: String,
    client: Option<ClientHandle>,
    options: Value,
}

/// What a destination's preparation came back with (`PreparedVoiceTranscription`).
struct Prepared {
    locale: String,
    stream: Option<LiveStream>,
}

pub struct VoiceSession {
    stores: Stores,
    grants: Grants,
    consent: Arc<AtomicBool>,
    state: VoiceState,
    target: Option<Target>,
    recording_started_at: Option<Instant>,
    pub activity: Entity<Activity>,
    op: u64,
    task: Option<Task<()>>,
    controls: Option<async_channel::Sender<Control>>,
    /// A hold released while the microphone opened stops as soon as it records.
    stop_when_recording: bool,
    retry: Option<Retry>,
    pending: Option<Pending>,
    presenters: HashMap<EntityId, String>,
    /// `activeTranscriptionOperation`: an abandoned upload still running blocks the next.
    transcribing: Rc<Cell<bool>>,
    statuses: HashMap<EnvId, SpeechStatus>,
    pub source: CaptureSource,
    destination: Resolved,
    _subscriptions: Vec<Subscription>,
}

/// `APPLE_SPEECH_LABEL`: the product's name, untranslated.
pub const APPLE_SPEECH_LABEL: &str = "Apple Speech";

struct Slot(Entity<VoiceSession>);

impl Global for Slot {}

/// Clears the busy flag once the request settles, even when nobody waits for it any more.
struct Busy(Rc<Cell<bool>>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl VoiceSession {
    pub fn global(cx: &mut App) -> Entity<VoiceSession> {
        if let Some(slot) = cx.try_global::<Slot>() {
            return slot.0.clone();
        }
        let session = cx.new(Self::new);
        cx.set_global(Slot(session.clone()));
        session
    }


    fn new(cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let subscriptions = vec![
            cx.observe(&stores.environments, |this, _, cx| this.follow_destination(cx)),
            cx.observe(&stores.config, |this, _, cx| this.follow_destination(cx)),
        ];
        let mut this = Self {
            activity: cx.new(|_| Activity::default()),
            stores,
            grants: Grants::load(),
            consent: Arc::new(AtomicBool::new(true)),
            state: VoiceState::IDLE,
            target: None,
            recording_started_at: None,
            op: 0,
            task: None,
            controls: None,
            stop_when_recording: false,
            retry: None,
            pending: None,
            presenters: HashMap::new(),
            transcribing: Rc::new(Cell::new(false)),
            statuses: HashMap::new(),
            source: CaptureSource::default(),
            destination: Resolved::Unset,
            _subscriptions: subscriptions,
        };
        this.destination = this.resolve(cx);
        cx.spawn(async move |this, cx| {
            super::apple_speech::probe().recv().await.ok();
            let _ = this.update(cx, |this, cx| this.follow_destination(cx));
        })
        .detach();
        this
    }

    pub fn state(&self) -> &VoiceState {
        &self.state
    }

    pub fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    pub fn owner_key(&self) -> Option<&str> {
        self.target.as_ref().map(|t| t.owner_key.as_str())
    }

    pub fn recording_started_at(&self) -> Option<Instant> {
        self.recording_started_at
    }

    pub fn grants(&self) -> &Grants {
        &self.grants
    }

    pub fn destination(&self) -> &Resolved {
        &self.destination
    }


    /// The environment's server config says it can transcribe (`capabilities`).
    pub fn env_capable(stores: &Stores, env: &EnvId, cloud: bool, cx: &App) -> bool {
        let config = stores.config_for(env, cx);
        let config = &config.read(cx).config;
        config.capability(if cloud { "cloudVoiceTranscription" } else { "voiceTranscription" })
    }

    pub fn env_label(stores: &Stores, env: &EnvId, cx: &App) -> Option<String> {
        stores.environment_view(env, cx).map(|view| view.label)
    }

    fn resolve(&self, cx: &App) -> Resolved {
        let grant = match &self.grants.audio {
            Choice::Unset => return Resolved::Unset,
            Choice::Off => return Resolved::Off,
            Choice::Granted(grant) => grant,
        };
        let Some(environment_id) = grant.destination.environment_id() else {
            // `useAppleSpeechLocales`: ready once this Mac reports a language it transcribes.
            let ready = !super::apple_speech::known_locales().is_empty();
            return Resolved::Granted(Granted {
                env: EnvId::new(""),
                device: true,
                cloud: None,
                grant_id: grant.id.clone(),
                ready,
                label: Some(if ready { APPLE_SPEECH_LABEL.to_owned() } else { t("Apple Speech (unavailable)") }),
            });
        };
        let env = EnvId::new(environment_id);
        let cloud = grant
            .destination
            .cloud()
            .map(|(provider, model)| (provider, model.map(str::to_owned)));
        let view = self.stores.environment_view(&env, cx);
        let connected = view.as_ref().is_some_and(|v| v.phase == EnvPhase::Connected);
        let ready = connected && Self::env_capable(&self.stores, &env, cloud.is_some(), cx);
        let label = match (&cloud, &view) {
            (Some((provider, _)), Some(view)) => Some(format!("{} via {}", provider.label(), view.label)),
            (_, view) => view.as_ref().map(|v| v.label.clone()),
        };
        Resolved::Granted(Granted {
            env,
            device: false,
            cloud,
            grant_id: grant.id.clone(),
            ready,
            label,
        })
    }

    /// A recording is abandoned the moment its destination changes or its connection drops.
    fn follow_destination(&mut self, cx: &mut Context<Self>) {
        let next = self.resolve(cx);
        if next == self.destination {
            return;
        }
        let key = |r: &Resolved| r.granted().filter(|g| g.ready).map(|g| (g.grant_id.clone(), g.env.clone()));
        let changed = key(&next) != key(&self.destination);
        self.destination = next;
        if changed {
            self.dispose(cx);
        }
        cx.notify();
    }

    /// `chooseAudioDestination`.
    pub fn choose_destination(&mut self, destination: Option<Destination>, cx: &mut Context<Self>) {
        self.grants.choose(destination);
        self.grants.save();
        self.renew_consent();
        self.destination = self.resolve(cx);
        self.dispose(cx);
        cx.notify();
    }

    /// `chooseTranscriptCleanup`.
    pub fn choose_cleanup(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.grants.choose_cleanup(enabled);
        self.grants.save();
        cx.notify();
    }

    fn renew_consent(&mut self) {
        self.consent.store(false, Ordering::Release);
        self.consent = Arc::new(AtomicBool::new(true));
    }

    /// Editors report the owner they show, so the indicator appears only while it is hidden.
    pub fn present(&mut self, editor: EntityId, owner: Option<String>, cx: &mut Context<Self>) {
        let changed = match owner {
            Some(owner) => self.presenters.insert(editor, owner.clone()).as_ref() != Some(&owner),
            None => self.presenters.remove(&editor).is_some(),
        };
        if changed {
            cx.notify();
        }
    }

    pub fn presented(&self, owner: &str) -> bool {
        self.presenters.values().any(|o| o == owner)
    }

    fn publish_activity(&self, activity: Activity, cx: &mut Context<Self>) {
        self.activity.update(cx, |current, cx| {
            if *current != activity {
                *current = activity;
                cx.notify();
            }
        });
    }

    fn set_state(&mut self, state: VoiceState, cx: &mut Context<Self>) {
        self.recording_started_at = match state.phase {
            Phase::Recording => Some(self.recording_started_at.unwrap_or_else(Instant::now)),
            _ => None,
        };
        if !matches!(state.phase, Phase::Recording | Phase::Transcribing) {
            self.publish_activity(Activity::default(), cx);
        }
        let phase = state.phase;
        self.state = state;
        if std::mem::take(&mut self.stop_when_recording) && phase == Phase::Recording {
            self.stop();
        }
        match phase {
            Phase::Error => self.pending = None,
            Phase::Idle => {
                if let Some(pending) = self.pending.take()
                    && let Some(text) = pending.text
                {
                    let submit = pending.submit.clone();
                    let window = pending.window;
                    cx.defer(move |cx| {
                        if let Some(window) = window {
                            let _ = window.update(cx, |_, window, cx| submit(text, window, cx));
                        }
                    });
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn fail(&mut self, message: impl Into<String>, action: Option<ErrorAction>, code: Option<ErrorCode>, cx: &mut Context<Self>) {
        self.set_state(VoiceState::error(message, action, code), cx);
    }

    fn invalidate(&mut self) {
        self.op += 1;
        self.task = None;
        self.controls = None;
    }

    /// `start`: records into `target`, or does nothing while another draft holds the microphone.
    pub fn start(&mut self, target: Target, on_status: Option<StatusListener>, cx: &mut Context<Self>) {
        let busy_elsewhere = self.state.blocks_submission()
            && self.owner_key() != Some(target.owner_key.as_str());
        if busy_elsewhere || !self.state.can_start() {
            return;
        }
        self.pending = None;
        self.target = Some(target.clone());
        self.publish_activity(Activity::default(), cx);
        cx.notify();
        let Some(initiating) = self.read_draft(cx) else {
            return self.fail(t("This draft is no longer available."), Some(ErrorAction::Retry), Some(ErrorCode::DraftUnavailable), cx);
        };
        self.invalidate();
        let op = self.op;
        self.set_state(VoiceState::phase(Phase::Preparing), cx);
        if let Some(retry) = self.retry.take()
            && retry.owner_key == initiating.owner_key
        {
            let (controls, receiver) = async_channel::unbounded();
            self.controls = Some(controls);
            self.task = Some(cx.spawn(async move |this, cx| {
                let pcm = Rc::try_unwrap(retry.pcm).unwrap_or_else(|pcm| (*pcm).clone());
                let finishing = Finishing {
                    captured: initiating,
                    pcm,
                    live: None,
                    plan: retry.plan,
                    locale: retry.locale,
                    cleanup: retry.cleanup,
                };
                finish(this, op, finishing, receiver, cx).await;
            }));
            return;
        }
        let Some(plan) = self.plan(&target, cx) else {
            return self.fail(t("Voice transcription is not available."), None, Some(ErrorCode::Unavailable), cx);
        };
        let (controls, receiver) = async_channel::unbounded();
        self.controls = Some(controls);
        self.task = Some(cx.spawn(async move |this, cx| {
            record(this, op, initiating, plan, on_status, receiver, cx).await;
        }));
    }

    /// `stop`: finishes a recording and transcribes it.
    pub fn stop(&mut self) {
        if self.state.phase == Phase::Recording
            && let Some(controls) = &self.controls
        {
            let _ = controls.try_send(Control::Stop);
        }
    }

    pub fn stop_once_recording(&mut self) {
        match self.state.phase {
            Phase::Preparing => self.stop_when_recording = true,
            Phase::Recording => self.stop(),
            _ => {}
        }
    }

    pub fn skip_post_processing(&mut self) {
        if self.state.phase == Phase::PostProcessing
            && let Some(controls) = &self.controls
        {
            let _ = controls.try_send(Control::Skip);
        }
    }

    /// `cancel`: drops what is running, or clears an error.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        match self.state.phase {
            Phase::Idle => {}
            Phase::Error => {
                self.retry = None;
                self.set_state(VoiceState::IDLE, cx);
            }
            _ => {
                self.invalidate();
                self.set_state(VoiceState::IDLE, cx);
            }
        }
    }

    /// The editor for `owner` shows another draft; only a persistent target keeps going.
    pub fn owner_changed(&mut self, owner: &str, cx: &mut Context<Self>) {
        let Some(target) = &self.target else { return };
        if target.owner_key != owner || target.persistent {
            return;
        }
        self.pending = None;
        if self.state.phase != Phase::Idle {
            self.cancel(cx);
        }
    }


    /// `queueSubmission`: sends once the running dictation commits its transcript.
    pub fn queue_submission(&mut self, owner: &str, submit: Submit, window: Option<AnyWindowHandle>) -> bool {
        if self.owner_key() != Some(owner) || !self.state.blocks_submission() || self.pending.is_some() {
            return false;
        }
        self.pending = Some(Pending {
            owner_key: owner.to_owned(),
            submit,
            window,
            text: None,
        });
        self.stop();
        true
    }

    fn dispose(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        self.retry = None;
        if self.state.phase != Phase::Idle {
            self.invalidate();
            self.set_state(VoiceState::IDLE, cx);
        }
        self.target = None;
        cx.notify();
    }

    fn read_draft(&self, cx: &App) -> Option<Draft> {
        let target = self.target.as_ref()?;
        let (text, selection) = (target.read)(cx)?;
        Some(Draft {
            owner_key: target.owner_key.clone(),
            text,
            selection,
        })
    }

    fn commit_draft(&mut self, text: String, cursor: usize, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else { return };
        if let Some(pending) = self.pending.as_mut()
            && pending.owner_key == target.owner_key
        {
            pending.text = Some(text.clone());
        }
        let commit = target.commit.clone();
        if let Some(window) = target.window {
            let _ = window.update(cx, |_, window, cx| commit(text, cursor, window, cx));
        }
    }

    fn client_setting(&self, key: &str, cx: &App) -> Value {
        crate::ui::settings::client_value(&self.stores.prefs.read(cx).prefs, key)
    }

    /// `getTranscriptionOptions` and the cleanup preferences bound with it.
    fn plan(&self, target: &Target, cx: &App) -> Option<Plan> {
        let granted = self.destination.granted().filter(|g| g.ready)?;
        let client = self.stores.client.on(&granted.env);
        let context = (target.context)(cx);
        let text = |key: &str| self.client_setting(key, cx).as_str().unwrap_or_default().to_owned();
        let flag = |key: &str| self.client_setting(key, cx).as_bool().unwrap_or(false);
        let cleanup_grant = if context.cleanup { self.grants.cleanup.clone() } else { None };
        let draft_config = self.stores.config_for(&context.environment, cx);
        let draft_config = &draft_config.read(cx).config;
        let draft_connected = self.stores.environments.read(cx).phase(&context.environment) == EnvPhase::Connected;
        let cleanup_client = (draft_connected
            && (draft_config.capability("voiceTranscription") || draft_config.capability("cloudVoiceTranscription")))
        .then(|| self.stores.client.on(&context.environment));
        let cue = if cleanup_grant.is_some() && cleanup_client.is_some() {
            text("speechCorrectionWord")
        } else {
            String::new()
        };
        let project_words = project_words(&draft_config.settings, context.project_id.as_deref());
        let personal = speech::words_from(&self.client_setting("speechCustomWords", cx));
        let (words, hints) = speech::resolve_vocabulary(
            &personal,
            &project_words,
            &[cue.as_str(), context.project_name.as_deref().unwrap_or_default()],
        );
        let correction = (!cue.trim().is_empty()).then(|| cue.clone());
        let cleanup = cleanup_grant.map(|grant| CleanupPlan {
            grant,
            client: cleanup_client,
            options: {
                let mut options = json!({
                    "speechCustomWords": words,
                    "speechPostProcessingPrompt": self.client_setting("speechPostProcessingPrompt", cx),
                });
                if let Some(cue) = &correction {
                    options["speechCorrectionWord"] = json!(cue);
                }
                options
            },
        });
        let options = TranscriptionOptions {
            speech_language: text("speechLanguage"),
            speech_translate_to_english: flag("speechTranslateToEnglish"),
            speech_custom_words: words,
            speech_hints: hints,
            speech_remove_filler_words: flag("speechRemoveFillerWords"),
            speech_correction_word: correction,
            speech_silence_filtering: flag("speechSilenceFiltering"),
        };
        Some(Plan {
            client,
            device: granted.device,
            cloud: granted.cloud.clone(),
            options,
            streaming: flag("speechStreaming"),
            consent: self.consent.clone(),
            cleanup,
            order: microphones::order(
                &self.client_setting("voiceMicrophones", cx),
                &text("voiceMicrophone"),
            ),
            env: granted.env.clone(),
        })
    }

    /// `probeSpeechStatus`: one probe per destination, refreshed when asked.
    pub fn probe_status(&mut self, env: &EnvId, refresh: bool, cx: &mut Context<Self>) -> Task<Result<SpeechStatus, String>> {
        if !refresh && let Some(status) = self.statuses.get(env) {
            let status = status.clone();
            return Task::ready(Ok(status));
        }
        let client = self.stores.client.on(env);
        let env = env.clone();
        cx.spawn(async move |this, cx| {
            let status = wire::status(&client).await.map_err(|e| e.message())?;
            let _ = this.update(cx, |this, cx| {
                this.statuses.insert(env, status.clone());
                cx.notify();
            });
            Ok(status)
        })
    }

    pub fn remember_status(&mut self, env: &EnvId, status: SpeechStatus, cx: &mut Context<Self>) {
        self.statuses.insert(env.clone(), status);
        cx.notify();
    }

    fn current(&self, op: u64) -> bool {
        self.op == op
    }
}

struct Plan {
    client: ClientHandle,
    device: bool,
    cloud: Option<(CloudProvider, Option<String>)>,
    options: TranscriptionOptions,
    streaming: bool,
    consent: Arc<AtomicBool>,
    cleanup: Option<CleanupPlan>,
    order: Vec<microphones::Entry>,
    env: EnvId,
}

/// `resolveProjectSettings(settings, projectId).settings.speechProjectCustomWords`.
pub fn project_words(settings: &Value, project_id: Option<&str>) -> Vec<Word> {
    let overridden = project_id.and_then(|id| {
        settings
            .pointer(&format!("/projectSettingsOverrides/{id}/speechProjectCustomWords"))
    });
    speech::words_from(overridden.or_else(|| settings.get("speechProjectCustomWords")).unwrap_or(&Value::Null))
}

enum Event {
    Capture(CaptureEvent),
    Prepared(Result<Prepared, String>),
    Stream(Output),
    Control(Control),
    Status(SpeechStatus),
    Timeout,
}

fn prepare_failure(message: Option<String>) -> String {
    message.unwrap_or_else(|| t("Could not prepare voice transcription."))
}

/// The destination's side of `createBrowserVoiceInputPlatform`'s `prepare`. `Err` carries the
/// message the person sees.
async fn prepare(
    client: ClientHandle,
    cloud: Option<(CloudProvider, Option<String>)>,
    options: TranscriptionOptions,
    streaming_enabled: bool,
    consent: Arc<AtomicBool>,
    accepting: Rc<Cell<bool>>,
    status_out: async_channel::Sender<SpeechStatus>,
) -> Result<Prepared, String> {
    if let Some((provider, model)) = cloud {
        if provider == CloudProvider::OpenRouter && model.is_none() {
            return Err(t("Choose an OpenRouter model in Settings → Voice."));
        }
        let keys = wire::cloud_keys(&client).await.map_err(|_| prepare_failure(None))?;
        if keys.get(provider.id()).and_then(Value::as_bool) != Some(true) {
            return Err(provider.error_message("missing-key"));
        }
        let languages: Vec<String> = CLOUD_LANGUAGES.iter().map(|l| (*l).to_owned()).collect();
        return Ok(Prepared {
            locale: speech::effective_language(&languages, true, &options.speech_language),
            stream: None,
        });
    }
    let status = wire::status(&client).await.map_err(|_| prepare_failure(None))?;
    let _ = status_out.try_send(status.clone());
    let supported = match &status {
        SpeechStatus::Unsupported { reason } => return Err(prepare_failure(Some(reason.clone()))),
        SpeechStatus::Supported(supported) if supported.state == StatusState::MissingModel => {
            return Err(t("Could not start voice input"));
        }
        SpeechStatus::Supported(supported) => supported.clone(),
    };
    let language = match &supported.languages {
        Some(languages) => speech::effective_language(
            languages,
            supported.supports_language_detection.unwrap_or(false),
            &options.speech_language,
        ),
        None => "auto".into(),
    };
    let native = supported.supports_streaming && streaming_enabled;
    let batch_locale = if supported.supports_translation && options.speech_translate_to_english {
        "en".to_owned()
    } else {
        language.clone()
    };
    let can_stream = || accepting.get();
    let wants_stream = if supported.supports_streaming {
        native
    } else {
        supported.supports_buffered_streaming
    };
    if !can_stream() || !wants_stream {
        return Ok(Prepared {
            locale: batch_locale,
            stream: None,
        });
    }
    let url = wire::stream_url(&client).await.map_err(|_| prepare_failure(None))?;
    if !can_stream() {
        return Ok(Prepared {
            locale: batch_locale,
            stream: None,
        });
    }
    Ok(Prepared {
        locale: if native { language } else { batch_locale },
        stream: Some(stream::open(&client, url, options, consent)),
    })
}

/// `createAppleSpeechVoiceInputPlatform`'s `prepare`: "auto" asks the system's languages.
async fn prepare_on_device(preference: &str) -> Result<Prepared, String> {
    use super::apple_speech::{self, Failure};
    let system = crate::i18n::system_locales();
    let locale = apple_speech::resolve_locale(&apple_speech::known_locales(), preference, &system)
        .unwrap_or_else(|| "en-US".into());
    let prepared = apple_speech::run(move || apple_speech::prepare(&locale)).recv().await;
    match prepared {
        Ok(Ok(locale)) => Ok(Prepared { locale, stream: None }),
        Ok(Err(Failure::UnsupportedLocale)) => Err(t("Apple Speech does not support this language.")),
        Ok(Err(Failure::Unavailable)) => Err(t("Apple Speech is not available on this Mac.")),
        _ => Err(prepare_failure(None)),
    }
}

fn level_or_preview(this: &WeakEntity<VoiceSession>, cx: &mut AsyncApp, change: impl FnOnce(&mut Activity)) {
    let _ = this.update(cx, |session, cx| {
        let mut activity = session.activity.read(cx).clone();
        change(&mut activity);
        session.publish_activity(activity, cx);
    });
}

fn report_status(this: &WeakEntity<VoiceSession>, env: &EnvId, status: SpeechStatus, on_status: &Option<StatusListener>, cx: &mut AsyncApp) {
    let _ = this.update(cx, |session, cx| session.remember_status(env, status.clone(), cx));
    if let Some(listener) = on_status.clone() {
        cx.update(|cx| cx.defer(move |cx| listener(status, cx)));
    }
}

/// `VoiceInputController.start` through recording, then [`finish`].
async fn record(
    this: WeakEntity<VoiceSession>,
    op: u64,
    initiating: Draft,
    plan: Plan,
    on_status: Option<StatusListener>,
    controls: async_channel::Receiver<Control>,
    cx: &mut AsyncApp,
) {
    let accepting = Rc::new(Cell::new(true));
    let (status_tx, status_rx) = async_channel::unbounded();
    let (prepared_tx, prepared_rx) = async_channel::bounded(1);
    let prepare_task = {
        let (client, cloud, options, consent, accepting) = (
            plan.client.clone(),
            plan.cloud.clone(),
            plan.options.clone(),
            plan.consent.clone(),
            accepting.clone(),
        );
        let (streaming, device) = (plan.streaming, plan.device);
        cx.spawn(async move |_| {
            let prepared = if device {
                prepare_on_device(&options.speech_language).await
            } else {
                prepare(client, cloud, options, streaming, consent, accepting, status_tx).await
            };
            let _ = prepared_tx.send(prepared).await;
        })
    };
    let mut events: SelectAll<LocalBoxStream<'static, Event>> = SelectAll::new();
    events.push(prepared_rx.map(Event::Prepared).boxed_local());
    events.push(status_rx.map(Event::Status).boxed_local());
    events.push(controls.clone().map(Event::Control).boxed_local());
    let Ok(source) = this.read_with(cx, |s, _| s.source.clone()) else { return };
    // `chooseRecordingMicrophone`: newly seen microphones join the order first.
    let devices = (source.list)().recv().await.ok().and_then(Result::ok).unwrap_or_default();
    let order = match microphones::remember(&plan.order, &devices) {
        Some(next) => {
            cx.update(|cx| {
                let stores = Stores::get(cx);
                super::set_client(&stores, "voiceMicrophones", microphones::to_value(&next), cx);
            });
            next
        }
        None => plan.order.clone(),
    };
    let device = microphones::preferred_id(&order, &devices);
    let opening = (source.open)(device);
    let mut prepared: Option<Result<Prepared, String>> = None;
    let opened = loop {
        let next = futures_util::future::select(Box::pin(opening.recv()), Box::pin(events.next())).await;
        match next {
            futures_util::future::Either::Left((opened, _)) => {
                break opened.unwrap_or(Err(OpenError::Other("closed".into())));
            }
            futures_util::future::Either::Right((Some(Event::Prepared(Err(message))), _)) => {
                // `interruptRecording` while preparing.
                let _ = this.update(cx, |s, cx| {
                    if s.current(op) {
                        s.invalidate();
                        s.fail(message, Some(ErrorAction::Retry), None, cx);
                    }
                });
                return;
            }
            futures_util::future::Either::Right((Some(Event::Prepared(Ok(ready))), _)) => {
                prepared = Some(Ok(ready));
            }
            futures_util::future::Either::Right((Some(Event::Status(status)), _)) => {
                report_status(&this, &plan.env, status, &on_status, cx);
            }
            futures_util::future::Either::Right((Some(_), _)) => {}
            futures_util::future::Either::Right((None, _)) => {}
        }
    };
    let capture = match opened {
        Ok(capture) => capture,
        Err(error) => {
            let _ = this.update(cx, |s, cx| {
                if !s.current(op) {
                    return;
                }
                match error {
                    OpenError::PermissionDenied => s.fail(t(MICROPHONE_PERMISSION_ERROR), Some(ErrorAction::Retry), Some(ErrorCode::MicrophoneBlocked), cx),
                    _ => s.fail(t("Could not start voice recording."), Some(ErrorAction::Retry), Some(ErrorCode::StartFailed), cx),
                }
            });
            return;
        }
    };
    let still_owned = this
        .read_with(cx, |s, cx| s.current(op) && s.read_draft(cx).is_some_and(|d| d.owner_key == initiating.owner_key))
        .unwrap_or(false);
    let captured = match this.read_with(cx, |s, cx| s.read_draft(cx)).ok().flatten() {
        Some(draft) if still_owned => draft,
        _ => {
            let _ = this.update(cx, |s, cx| {
                if s.current(op) {
                    s.fail(t("This draft is no longer available."), Some(ErrorAction::Retry), Some(ErrorCode::DraftUnavailable), cx);
                }
            });
            return;
        }
    };
    let mut live: Option<LiveStream> = None;
    let mut chunks: Vec<f32> = Vec::new();
    let mut locale = None;
    if let Some(Ok(ready)) = prepared.take() {
        locale = Some(ready.locale);
        if let Some(stream) = ready.stream {
            events.push(stream.output.clone().map(Event::Stream).boxed_local());
            live = Some(stream);
        }
    }
    events.push(capture.events.clone().map(Event::Capture).boxed_local());
    capture.start();
    let _ = this.update(cx, |s, cx| s.set_state(VoiceState::phase(Phase::Recording), cx));
    let interrupt = |this: &WeakEntity<VoiceSession>, message: String, code: Option<ErrorCode>, cx: &mut AsyncApp| {
        let _ = this.update(cx, |s, cx| {
            if s.current(op) {
                s.invalidate();
                s.fail(message, Some(ErrorAction::Retry), code, cx);
            }
        });
    };
    // Recording: until Stop, the five-minute limit, or a failure.
    loop {
        let Some(event) = events.next().await else { return };
        match event {
            Event::Capture(CaptureEvent::Level(level)) => level_or_preview(&this, cx, |a| a.level = level),
            Event::Capture(CaptureEvent::Pcm(pcm)) => match &live {
                Some(stream) => {
                    let _ = stream.input.try_send(Input::Feed(pcm));
                }
                None => chunks.extend(pcm),
            },
            Event::Capture(CaptureEvent::Limit) | Event::Control(Control::Stop) => break,
            Event::Capture(CaptureEvent::Disconnected) => {
                return interrupt(&this, t("The microphone disconnected."), Some(ErrorCode::MicrophoneDisconnected), cx);
            }
            Event::Capture(CaptureEvent::ProcessingFailed) => {
                return interrupt(&this, t("Microphone processing failed."), Some(ErrorCode::MicrophoneFailed), cx);
            }
            Event::Capture(_) => {}
            Event::Prepared(Ok(ready)) => {
                locale = Some(ready.locale);
                if let Some(stream) = ready.stream {
                    if !chunks.is_empty() {
                        let _ = stream.input.try_send(Input::Feed(std::mem::take(&mut chunks)));
                    }
                    events.push(stream.output.clone().map(Event::Stream).boxed_local());
                    live = Some(stream);
                }
            }
            Event::Prepared(Err(message)) => return interrupt(&this, message, None, cx),
            Event::Stream(Output::Preview(preview)) => level_or_preview(&this, cx, |a| a.preview = Some(preview)),
            Event::Stream(Output::Error(message)) => return interrupt(&this, message, None, cx),
            Event::Stream(Output::Final(_)) => {}
            Event::Status(status) => report_status(&this, &plan.env, status, &on_status, cx),
            Event::Control(Control::Skip) | Event::Timeout => {}
        }
    }
    let _ = this.update(cx, |s, cx| s.set_state(VoiceState::phase(Phase::Transcribing), cx));
    // `recorder.stop()`: the worklet flushes, then says it stopped, within five seconds.
    capture.stop();
    let deadline = cx.background_executor().timer(Duration::from_secs(5));
    events.push(futures_util::stream::once(deadline).map(|_| Event::Timeout).boxed_local());
    let mut early_final = None;
    let stopped = loop {
        let Some(event) = events.next().await else { break false };
        match event {
            Event::Stream(Output::Final(result)) => early_final = Some(result),
            Event::Capture(CaptureEvent::Pcm(pcm)) => match &live {
                Some(stream) => {
                    let _ = stream.input.try_send(Input::Feed(pcm));
                }
                None => chunks.extend(pcm),
            },
            Event::Capture(CaptureEvent::Stopped) => break true,
            Event::Timeout => break false,
            Event::Prepared(Ok(ready)) => {
                // Capture has stopped accepting audio, so a late stream goes unused.
                locale = Some(ready.locale);
                prepared = None;
            }
            Event::Prepared(Err(message)) => prepared = Some(Err(message)),
            Event::Stream(Output::Preview(preview)) => level_or_preview(&this, cx, |a| a.preview = Some(preview)),
            Event::Status(status) => report_status(&this, &plan.env, status, &on_status, cx),
            _ => {}
        }
    };
    accepting.set(false);
    drop(capture);
    level_or_preview(&this, cx, |a| a.level = 0.);
    if !stopped {
        let _ = this.update(cx, |s, cx| {
            if s.current(op) {
                s.fail(t("Could not finish voice recording."), Some(ErrorAction::Retry), Some(ErrorCode::FinishFailed), cx);
            }
        });
        return;
    }
    let locale = match (locale, prepared) {
        (Some(locale), _) => locale,
        (None, Some(Err(message))) => {
            let _ = this.update(cx, |s, cx| {
                if s.current(op) {
                    s.fail(message, Some(ErrorAction::Retry), None, cx);
                }
            });
            return;
        }
        (None, _) => {
            // The destination is still preparing: wait for it, as `transcribe` awaits `pending`.
            loop {
                match events.next().await {
                    Some(Event::Prepared(Ok(ready))) => break ready.locale,
                    Some(Event::Prepared(Err(message))) => {
                        let _ = this.update(cx, |s, cx| {
                            if s.current(op) {
                                s.fail(message, Some(ErrorAction::Retry), None, cx);
                            }
                        });
                        return;
                    }
                    Some(Event::Status(status)) => report_status(&this, &plan.env, status, &on_status, cx),
                    Some(_) => {}
                    None => return,
                }
            }
        }
    };
    drop(prepare_task);
    let finishing = Finishing {
        captured,
        pcm: chunks,
        live: live.map(|stream| (stream, early_final)),
        plan: Rc::new(BatchPlan {
            client: plan.client,
            cloud: plan.cloud,
            device: plan.device,
            options: plan.options,
        }),
        locale,
        cleanup: plan.cleanup.map(Rc::new),
    };
    finish(this, op, finishing, controls, cx).await;
}

/// What a stopped recording carries into transcription.
struct Finishing {
    captured: Draft,
    pcm: Vec<f32>,
    /// The live stream, and its result if it already ended.
    live: Option<(LiveStream, Option<Result<String, String>>)>,
    plan: Rc<BatchPlan>,
    locale: String,
    cleanup: Option<Rc<CleanupPlan>>,
}

/// `finishRecording` from the transcription on.
async fn finish(
    this: WeakEntity<VoiceSession>,
    op: u64,
    finishing: Finishing,
    controls: async_channel::Receiver<Control>,
    cx: &mut AsyncApp,
) {
    let Finishing { captured, pcm, live, plan, locale, cleanup } = finishing;
    let _ = this.update(cx, |s, cx| s.set_state(VoiceState::phase(Phase::Transcribing), cx));
    let fail = |this: &WeakEntity<VoiceSession>, message: String, code: Option<ErrorCode>, cx: &mut AsyncApp| {
        let _ = this.update(cx, |s, cx| {
            if s.current(op) {
                s.fail(message, Some(ErrorAction::Retry), code, cx);
            }
        });
    };
    if live.is_none() && pcm.is_empty() {
        return fail(&this, t("Could not finish voice recording."), Some(ErrorCode::FinishFailed), cx);
    }
    let Ok(busy) = this.read_with(cx, |s, _| s.transcribing.clone()) else { return };
    if busy.get() {
        return fail(&this, t("Voice transcription is still finishing. Try again shortly."), Some(ErrorCode::StillTranscribing), cx);
    }
    let Ok(consent) = this.read_with(cx, |s, _| s.consent.clone()) else { return };
    let transcript = match live {
        Some((stream, early)) => {
            busy.set(true);
            let _busy = Busy(busy.clone());
            let _ = stream.input.try_send(Input::Finish);
            let mut result = early;
            while result.is_none()
                && let Ok(output) = stream.output.recv().await
            {
                match output {
                    Output::Final(final_text) => {
                        result = Some(final_text);
                        break;
                    }
                    Output::Preview(preview) => level_or_preview(&this, cx, |a| a.preview = Some(preview)),
                    Output::Error(_) => {}
                }
            }
            match result {
                Some(Ok(text)) => text,
                _ => return fail(&this, t("Could not transcribe this recording."), Some(ErrorCode::TranscriptionFailed), cx),
            }
        }
        None => {
            if !consent.load(Ordering::Acquire) {
                return fail(&this, t("Voice transcription was cancelled."), None, cx);
            }
            busy.set(true);
            let guard = Busy(busy.clone());
            let pcm = Rc::new(pcm);
            let (reply, replied) = async_channel::bounded(1);
            {
                let (plan, pcm, locale) = (plan.clone(), pcm.clone(), locale.clone());
                cx.spawn(async move |_| {
                    let _guard = guard;
                    let result = match &plan.cloud {
                        _ if plan.device => {
                            let (locale, samples) = (locale.clone(), pcm.to_vec());
                            let text = super::apple_speech::run(move || super::apple_speech::transcribe(&locale, &samples));
                            text.recv().await.ok().and_then(Result::ok).ok_or(wire::HttpError {
                                status: 0,
                                body: Value::Null,
                            })
                        }
                        Some((provider, model)) => wire::transcribe_cloud(&plan.client, *provider, model.as_deref(), &pcm, &plan.options).await,
                        None => wire::transcribe(&plan.client, &pcm, &plan.options).await,
                    };
                    let _ = reply.send(result).await;
                })
                .detach();
            }
            match replied.recv().await {
                Ok(Ok(text)) => text,
                Ok(Err(error)) => {
                    let message = error.cloud_message().unwrap_or_else(|| {
                        t("Voice transcription failed. Check the destination in Settings → Voice.")
                    });
                    let _ = this.update(cx, |s, cx| {
                        if s.current(op) {
                            s.retry = Some(Retry {
                                owner_key: captured.owner_key.clone(),
                                pcm,
                                plan,
                                locale: locale.clone(),
                                cleanup: cleanup.clone(),
                            });
                            s.fail(message, Some(ErrorAction::Retry), None, cx);
                        }
                    });
                    return;
                }
                Err(_) => return,
            }
        }
    };
    let cleanup = this
        .update(cx, |s, _| s.cleanup_request(&captured, &transcript, cleanup.as_deref()))
        .ok()
        .flatten();
    let mut transcript = transcript;
    if let Some(request) = cleanup {
        let _ = this.update(cx, |s, cx| s.set_state(VoiceState::phase(Phase::PostProcessing), cx));
        let raw = transcript.clone();
        let skip = Box::pin(async {
            while let Ok(control) = controls.recv().await {
                if matches!(control, Control::Skip) {
                    return;
                }
            }
            futures_util::future::pending::<()>().await
        });
        match futures_util::future::select(request, skip).await {
            futures_util::future::Either::Left((Ok(cleaned), _)) => transcript = cleaned,
            futures_util::future::Either::Left((Err(error), _)) => {
                let _ = this.update(cx, |s, cx| {
                    if s.current(op) {
                        cleanup_failed(&s.stores, error, cx);
                    }
                });
                transcript = raw;
            }
            futures_util::future::Either::Right(_) => transcript = raw,
        }
    }
    let _ = this.update(cx, |s, cx| {
        if !s.current(op) {
            return;
        }
        match resolve_commit(&captured, s.read_draft(cx).as_ref(), &transcript, &locale) {
            Commit::Stale => s.fail(
                t("The draft changed while voice input was running. The transcript was not added."),
                Some(ErrorAction::Retry),
                Some(ErrorCode::DraftChanged),
                cx,
            ),
            Commit::Empty => s.fail(t("No speech was detected."), Some(ErrorAction::Retry), Some(ErrorCode::NoSpeech), cx),
            Commit::Insert { text, cursor } => {
                s.commit_draft(text, cursor, cx);
                s.set_state(VoiceState::IDLE, cx);
            }
        }
    });
}

/// `onPostProcessingError`.
fn cleanup_failed(stores: &Stores, error: Option<String>, cx: &mut App) {
    let added = t("The original transcript was added.");
    let description = match error {
        Some(detail) => format!("{detail} {added}"),
        None => added.to_owned(),
    };
    stores.show_toast(
        crate::state::Toast::warning(t("Transcript cleanup failed")).description(description),
        cx,
    );
}

type CleanupRequest = std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, Option<String>>>>>;

impl VoiceSession {
    /// `postProcess`: only while the audio and cleanup consents that started the recording still
    /// hold for this draft.
    fn cleanup_request(&self, captured: &Draft, transcript: &str, plan: Option<&CleanupPlan>) -> Option<CleanupRequest> {
        let plan = plan?;
        if transcript.trim().is_empty()
            || !self.consent.load(Ordering::Acquire)
            || self.grants.cleanup.as_deref() != Some(plan.grant.as_str())
            || self.owner_key() != Some(captured.owner_key.as_str())
        {
            return None;
        }
        let Some(client) = plan.client.clone() else {
            return Some(Box::pin(async {
                Err(Some(t("The draft's environment is unavailable for transcript cleanup.").to_owned()))
            }));
        };
        let draft = wire::cleanup_context(&captured.text, captured.selection);
        let (transcript, options) = (transcript.to_owned(), plan.options.clone());
        Some(Box::pin(async move {
            wire::post_process(&client, &transcript, draft, options)
                .await
                .map_err(|error| error.internal_detail())
        }))
    }
}
