//! Settings → Voice (`VoiceSettingsPanel.tsx`, `SpeechLanguageSelect.tsx`): the microphone,
//! where speech is transcribed, the model, dictionaries and transcript cleanup.

mod cloud;
mod dictionary;
mod microphone;
mod models;

use super::{SettingsView, kit, patch};
use crate::environment::EnvId;
use crate::state::{Route, Stores};
use crate::ui::composer::voice::{Binding, Shortcut, Size, Sync, VoiceField};
use crate::ui::widgets::{Typography, lucide, provider_logo, tip};
use crate::voice::consent::Destination;
use crate::voice::microphones::{self, Device};
use crate::voice::session::{CommitDraft, ReadDraft, Resolved};
use crate::voice::speech::{self, CLOUD_LANGUAGES, CloudProvider, Sort, SpeechStatus, Word};
use crate::voice::VoiceSession;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

pub struct Browser {
    search: Entity<InputState>,
    sort: Sort,
    downloaded_only: bool,
    selection: Option<Vec<String>>,
    language_search: Entity<InputState>,
    existing_path: Entity<InputState>,
    preferred: Vec<String>,
}

pub struct Test {
    field: Entity<VoiceField>,
    transcript: Option<String>,
    show: bool,
}

/// What the Voice page keeps between renders.
pub struct VoicePane {
    stores: Stores,
    session: Entity<VoiceSession>,
    devices: Vec<Device>,
    devices_task: Option<Task<()>>,
    catalog: models::Catalog,
    browser: Browser,
    test: Test,
    cloud: Option<Entity<cloud::CloudDialog>>,
    personal: Entity<dictionary::Dictionary>,
    shared: Entity<dictionary::Dictionary>,
    cue: Entity<InputState>,
    instructions: Entity<TextareaState>,
    mic_test: Entity<microphone::MicrophoneTest>,
    /// The page was shown since Settings opened, so the microphones were listed.
    fresh: bool,
    _subscriptions: Vec<Subscription>,
}

struct Slot(Entity<VoicePane>);

impl Global for Slot {}

fn words_setting(stores: &Stores, cx: &App) -> Vec<Word> {
    speech::words_from(&crate::voice::client(stores, "speechCustomWords", cx))
}

pub(super) fn init(window: &mut Window, cx: &mut Context<SettingsView>) {
    if !cx.has_global::<Slot>() {
        let pane = cx.new(|cx| VoicePane::new(window, cx));
        cx.set_global(Slot(pane));
    }
    let pane = cx.global::<Slot>().0.clone();
    cx.observe(&pane, |_, _, cx| cx.notify()).detach();
    let test = pane.read(cx).test.field.clone();
    cx.observe(&test, |_, _, cx| cx.notify()).detach();
}

impl VoicePane {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let session = VoiceSession::global(cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models"));
        let language_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search languages"));
        let existing_path = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Already downloaded elsewhere? Paste the model file or folder path")
        });
        let cue_value = crate::voice::client(&stores, "speechCorrectionWord", cx).as_str().unwrap_or_default().to_owned();
        let cue = cx.new(|cx| InputState::new(window, cx).placeholder("sorry").default_value(cue_value));
        let prompt = crate::voice::client(&stores, "speechPostProcessingPrompt", cx);
        let custom = prompt.get("customInstructions").and_then(Value::as_str).unwrap_or_default().to_owned();
        let instructions = cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 12).default_value(custom));
        let personal = {
            let (read, write) = (stores.clone(), stores.clone());
            cx.new(|cx| {
                dictionary::Dictionary::new(
                    "speech-dictionary",
                    Rc::new(move |cx| words_setting(&read, cx)),
                    Rc::new(move |words, cx| crate::voice::set_client(&write, "speechCustomWords", json!(words), cx)),
                    window,
                    cx,
                )
            })
        };
        let shared = {
            let (read, write) = (stores.clone(), stores.clone());
            cx.new(|cx| {
                dictionary::Dictionary::new(
                    "speech-project-dictionary",
                    Rc::new(move |cx| speech::words_from(read.config.read(cx).config.settings.get("speechProjectCustomWords").unwrap_or(&Value::Null))),
                    Rc::new(move |words, _| patch(&write, json!({"speechProjectCustomWords": words}))),
                    window,
                    cx,
                )
            })
        };
        let test = Self::test_field(cx);
        let mic_test = cx.new(|_| microphone::MicrophoneTest::new());
        let weak = cx.entity().downgrade();
        mic_test.update(cx, |test, _| {
            test.on_access = Some(Rc::new(move |cx| {
                let _ = weak.update(cx, |this, cx| this.refresh_devices(cx));
            }));
        });
        let subscriptions = vec![
            cx.observe(&session, |this, _, cx| this.follow_destination(cx)),
            cx.observe(&stores.prefs, |_, _, cx| cx.notify()),
            cx.observe(&stores.nav, |this, nav, cx| {
                if nav.read(cx).route != Route::Settings {
                    this.fresh = false;
                    this.cloud = None;
                }
            }),
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&language_search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&existing_path, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&cue, |this, state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    let next = state.read(cx).value().trim().to_owned();
                    if crate::voice::client(&this.stores, "speechCorrectionWord", cx).as_str() != Some(next.as_str()) {
                        crate::voice::set_client(&this.stores, "speechCorrectionWord", json!(next), cx);
                    }
                }
            }),
            cx.subscribe(&instructions, |this, state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = state.read(cx).value().to_string();
                    crate::voice::set_client(&this.stores, "speechPostProcessingPrompt", json!({"mode": "custom", "customInstructions": text}), cx);
                }
            }),
        ];
        let mut this = Self {
            stores,
            session,
            devices: Vec::new(),
            devices_task: None,
            catalog: models::Catalog::default(),
            browser: Browser {
                search,
                sort: Sort::Recommended,
                downloaded_only: false,
                selection: None,
                language_search,
                existing_path,
                preferred: speech::preferred_languages(),
            },
            test: Test {
                field: test,
                transcript: None,
                show: false,
            },
            cloud: None,
            personal,
            shared,
            cue,
            instructions,
            mic_test,
            fresh: false,
            _subscriptions: subscriptions,
        };
        this.follow_destination(cx);
        this
    }

    /// `TranscriptionTest`'s dictation: into a scratch transcript, without cleanup.
    fn test_field(cx: &mut Context<Self>) -> Entity<VoiceField> {
        let pane = cx.entity().downgrade();
        let read: ReadDraft = {
            let pane = pane.clone();
            Rc::new(move |cx| {
                let text = pane.upgrade()?.read(cx).test.transcript.clone().unwrap_or_default();
                let end = text.len();
                Some((text, (end, end)))
            })
        };
        let commit: CommitDraft = Rc::new(move |text, _, _, cx| {
            let _ = pane.update(cx, |this, cx| {
                this.test.transcript = Some(text);
                cx.notify();
            });
        });
        let sync = Sync {
            owner: "[\"voice-settings\",null]".into(),
            label: None,
            environment: EnvId::primary(),
            project: None,
            disabled: false,
            presented: true,
        };
        cx.new(|cx| VoiceField::new(Binding { read, commit, persistent: None }, Size::Default, true, false, Shortcut::None, sync, cx))
    }

    fn follow_destination(&mut self, cx: &mut Context<Self>) {
        let destination = self.session.read(cx).destination().clone();
        let env = destination.granted().filter(|g| g.ready && g.cloud.is_none()).map(|g| g.env.clone());
        if let Some(env) = &env {
            let sync = Sync {
                owner: format!("[\"{}\",null]", env.as_str()),
                label: None,
                environment: env.clone(),
                project: None,
                disabled: false,
                presented: true,
            };
            self.test.field.update(cx, |field, cx| field.sync(sync, cx));
        }
        self.follow_catalog(env, cx);
        cx.notify();
    }

    fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let list = (self.session.read(cx).source.list)();
        self.devices_task = Some(cx.spawn(async move |this, cx| {
            let listed = list.recv().await.ok();
            let _ = this.update(cx, |this, cx| {
                match listed {
                    Some(Ok(devices)) => {
                        microphone::update_order(&this.stores, |order| microphones::remember(order, &devices), cx);
                        this.devices = devices;
                    }
                    _ => this.devices.clear(),
                }
                cx.notify();
            });
        }));
    }

    fn open_cloud(&mut self, provider: CloudProvider, env: EnvId, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        let pane = cx.entity().downgrade();
        let on_close: Rc<dyn Fn(&mut App)> = Rc::new(move |cx| {
            let _ = pane.update(cx, |this, cx| {
                this.cloud = None;
                cx.notify();
            });
        });
        self.cloud = Some(cx.new(|cx| cloud::CloudDialog::new(provider, env, active, on_close, window, cx)));
        cx.notify();
    }
}

/// The page's value for each destination choice.
fn choice_value(destination: &Resolved) -> String {
    match destination {
        Resolved::Unset | Resolved::Off => "off".into(),
        Resolved::Granted(granted) => match &granted.cloud {
            Some((provider, _)) => format!("cloud:{}:{}", granted.env.as_str(), provider.id()),
            None => format!("environment:{}", granted.env.as_str()),
        },
    }
}

/// `CloudSpeechLogo`.
fn cloud_logo(provider: CloudProvider, cx: &App) -> AnyElement {
    match provider {
        CloudProvider::OpenRouter => provider_logo("openrouter", 16., cx),
        CloudProvider::OpenAi => provider_logo("codex", 16., cx),
        CloudProvider::Xai => provider_logo("grok", 16., cx),
    }
}

impl SettingsView {
    fn voice_pane(&self, cx: &App) -> Option<Entity<VoicePane>> {
        cx.try_global::<Slot>().map(|slot| slot.0.clone())
    }

    pub(super) fn render_voice(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(pane) = self.voice_pane(cx) else { return Vec::new() };
        if !pane.read(cx).fresh {
            pane.update(cx, |pane, cx| {
                pane.fresh = true;
                pane.refresh_devices(cx);
                if pane.catalog.env.is_some() {
                    pane.refresh_catalog(true, cx);
                }
            });
        }
        let theme = cx.theme().clone();
        let stores = self.stores.clone();
        let session = pane.read(cx).session.clone();
        let destination = session.read(cx).destination().clone();
        let granted = destination.granted().cloned();
        let cloud = granted.as_ref().and_then(|g| g.cloud.clone());
        let devices = pane.read(cx).devices.clone();

        // Input.
        let refresh = {
            let pane = pane.downgrade();
            kit::outline_icon_button("refresh-microphones", Lucide::RefreshCw, 16., None, cx)
                .tooltip(tip("Refresh microphones"))
                .on_click(move |_, _, cx| {
                    let _ = pane.update(cx, |pane, cx| pane.refresh_devices(cx));
                })
        };
        let microphone_row = kit::row("voice-microphone", "Microphone")
            .desc("Voice input uses the first connected microphone in this list.")
            .control(refresh)
            .child(div().mt_3().pb_2().child(microphone::order_list(&devices, cx)));
        let order = microphones::order(
            &crate::voice::client(&stores, "voiceMicrophones", cx),
            crate::voice::client(&stores, "voiceMicrophone", cx).as_str().unwrap_or_default(),
        );
        let selected_mic = microphones::preferred_id(&order, &devices);
        let mic_test = pane.read(cx).mic_test.clone();
        let test_row = microphone::MicrophoneTest::row(&mic_test, selected_mic, cx);
        let mode = self.client("voiceShortcutMode", cx);
        let hint = match mode.as_str() {
            Some("hold") => "Record while held",
            Some("toggle") => "Tap to start, tap to stop",
            _ => "Tap to toggle, hold to talk",
        };
        let shortcut = self.client_choice(
            "dictation-shortcut-mode",
            "Dictation shortcut",
            format!("{hint}."),
            "voiceShortcutMode",
            vec![
                kit::choice("auto", "Auto").hint("Tap to toggle, hold to talk"),
                kit::choice("hold", "Hold").hint("Record while held"),
                kit::choice("toggle", "Toggle").hint("Tap to start, tap to stop"),
            ],
            cx,
        );

        // Transcription.
        let destination_row = self.voice_destination_row(&pane, &destination, cx);
        let catalog_loading = pane.read(cx).catalog.loading();
        let model = pane.read(cx).catalog.status.clone().and_then(|status| match status {
            SpeechStatus::Supported(supported) => Some(supported),
            SpeechStatus::Unsupported { .. } => None,
        });
        let model = model.filter(|_| granted.as_ref().is_some_and(|g| g.ready && g.cloud.is_none()));
        let mut transcription = kit::section("Transcription").child(destination_row);
        if cloud.is_none() && catalog_loading {
            transcription = transcription.child(
                kit::row("speech-language-loading", "Language")
                    .desc("Checking which languages the model supports…")
                    .control(div().h(px(28.)).w(px(160.)).rounded(px(8.)).bg(theme.muted_foreground.opacity(0.15))),
            );
        }
        if model.is_some() || cloud.is_some() {
            let (languages, detects) = match (&cloud, &model) {
                (Some(_), _) => (CLOUD_LANGUAGES.iter().map(|l| (*l).to_owned()).collect::<Vec<_>>(), true),
                (None, Some(model)) => (model.languages.clone().unwrap_or_default(), model.supports_language_detection.unwrap_or(false)),
                (None, None) => (Vec::new(), false),
            };
            let description = match (&cloud, &model) {
                (Some(_), _) => "The provider detects your language automatically.".to_owned(),
                (None, Some(model)) if model.supports_language_detection == Some(true) => {
                    format!("{} detects the language automatically.", model.model)
                }
                (None, Some(model)) => format!("{} uses one fixed language.", model.model),
                (None, None) => "This model uses one fixed language.".into(),
            };
            transcription = transcription.child(
                kit::row("speech-language", "Language")
                    .desc(description)
                    .control(language_select(&languages, detects, &stores, cx)),
            );
        }
        if model.as_ref().is_some_and(|m| m.supports_translation) {
            transcription = transcription.child(self.client_toggle(
                "speech-translate",
                "Translate to English",
                "Speak any language and get English text.",
                "speechTranslateToEnglish",
                cx,
            ));
        }
        let openai = cloud.as_ref().is_some_and(|(p, _)| *p == CloudProvider::OpenAi);
        let silence = self.client("speechSilenceFiltering", cx) == json!(true);
        let silence_store = stores.clone();
        transcription = transcription
            .child(
                kit::row("speech-silence-filtering", "Silence filtering")
                    .desc(if openai {
                        "OpenAI handles silence itself."
                    } else {
                        "Skip silence and background noise before transcribing."
                    })
                    .control(kit::switch(
                        "speech-silence-filtering",
                        silence,
                        !openai,
                        move |checked, _, cx| crate::voice::set_client(&silence_store, "speechSilenceFiltering", json!(checked), cx),
                        cx,
                    )),
            )
            .child(self.client_toggle(
                "remove-filler-words",
                "Remove filler words",
                "Drop “um” and “uh” from transcripts.",
                "speechRemoveFillerWords",
                cx,
            ));
        if granted.as_ref().is_some_and(|g| g.ready && g.cloud.is_none()) {
            let models = pane.update(cx, |pane_state, cx| {
                let entity = cx.entity();
                pane_state.render_models(&entity, window, cx)
            });
            transcription = transcription.children(models);
            let rows = pane.read(cx).advanced_rows(&pane, cx);
            if !rows.is_empty() {
                transcription = transcription.child(self.fold("voice-advanced", rows, cx));
            }
        }

        // Dictionary.
        let connected = stores.environments.read(cx).phase(&stores.main_env(cx)) == crate::environment::Phase::Connected;
        let shared = pane.read(cx).shared.clone();
        shared.update(cx, |dictionary, _| dictionary.disabled = !connected);
        let dictionary = kit::section("Dictionary")
            .child(
                kit::row("speech-dictionary", "Your dictionary")
                    .desc("Names and terms to spell your way, saved on this device.")
                    .child(pane.read(cx).personal.clone()),
            )
            .child(
                kit::row("speech-project-dictionary", "Shared dictionary")
                    .desc("Used by everyone who dictates on this environment.")
                    .child(shared),
            );

        // Cleanup.
        let cleanup_on = session.read(cx).grants().cleanup.is_some();
        let toggle_session = session.clone();
        let mut cleanup = kit::section("Cleanup").child(
            kit::row("speech-post-processing", "Clean up transcripts")
                .desc("Off by default. Sends the transcript and nearby draft text, never audio, to the cleanup model.")
                .control(kit::switch(
                    "speech-post-processing",
                    cleanup_on,
                    true,
                    move |checked, _, cx| toggle_session.update(cx, |s, cx| s.choose_cleanup(checked, cx)),
                    cx,
                )),
        );
        if cleanup_on {
            let prompt = self.client("speechPostProcessingPrompt", cx);
            let custom = prompt.get("mode").and_then(Value::as_str) == Some("custom");
            let (pick_stores, pick_pane) = (stores.clone(), pane.downgrade());
            let instructions = kit::row("speech-post-processing-prompt", "Instructions")
                .desc(if custom {
                    "Your own instructions for cleanup."
                } else {
                    "Fix punctuation, numbers, lists, and spoken corrections."
                })
                .select(kit::select(
                    "speech-post-processing-prompt",
                    vec![kit::choice("default", "Built-in"), kit::choice("custom", "Custom")],
                    if custom { "custom" } else { "default" },
                    move |value, window, cx| {
                        let prompt = crate::voice::client(&pick_stores, "speechPostProcessingPrompt", cx);
                        let existing = prompt.get("customInstructions").and_then(Value::as_str).unwrap_or_default().to_owned();
                        let instructions = if value == "custom" && existing.trim().is_empty() {
                            speech::DEFAULT_POST_PROCESSING_PROMPT.to_owned()
                        } else {
                            existing
                        };
                        if value == "custom"
                            && let Some(pane) = pick_pane.upgrade()
                        {
                            let text = instructions.clone();
                            pane.update(cx, |pane, cx| pane.instructions.update(cx, |state, cx| state.set_value(text, window, cx)));
                        }
                        crate::voice::set_client(
                            &pick_stores,
                            "speechPostProcessingPrompt",
                            json!({"mode": value.as_ref(), "customInstructions": instructions}),
                            cx,
                        );
                    },
                ))
                .when(custom, |row| {
                    let editor = pane.read(cx).instructions.clone();
                    let frame = div()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.input)
                        .bg(crate::ui::dialog::control_fill(cx))
                        .shadow(crate::ui::dialog::control_shadow())
                        .px(px(7.))
                        .py(px(3.));
                    row.child(
                        div().mt_3().pb_2().child(
                            crate::ui::widgets::input_focus_ring(frame, &editor.read(cx).focus_handle(cx), cx)
                                .tw_sm()
                                .child(Textarea::new(&editor).appearance(false).xsmall().w_full()),
                        ),
                    )
                });
            cleanup = cleanup.child(instructions).child(self.cleanup_model_row(cx)).child(
                kit::row("speech-correction-word", "Correction cue")
                    .desc("The phrase you say to fix a mistake, like “scratch that”.")
                    .control(kit::input_field(&pane.read(cx).cue, 160., true, cx)),
            );
        }

        let dialog = pane.read(cx).cloud.clone().map(|dialog| dialog.into_any_element());
        vec![
            kit::section("Input")
                .child(microphone_row)
                .child(test_row)
                .child(shortcut)
                .into_any_element(),
            transcription.into_any_element(),
            dictionary.into_any_element(),
            cleanup.into_any_element(),
        ]
        .into_iter()
        .chain(dialog)
        .collect()
    }

    /// `CleanupModelRow`: a separate model for cleanup, or the text generation model.
    fn cleanup_model_row(&self, cx: &App) -> AnyElement {
        let key = "speechPostProcessingModelSelection";
        let value = self.server(key, cx);
        let on = !value.is_null();
        let seed = self.server("textGenerationModelSelection", cx);
        let stores = self.stores.clone();
        kit::row("speech-post-processing-model", "Cleanup model")
            .desc("Model for transcript cleanup, such as a cheaper or faster one. When disabled, use the text generation model configured for this environment.")
            .control(
                h_flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .when(on, |d| d.child(self.model_pills("speech-post-processing-model", key, cx)))
                    .child(
                        div()
                            .id("speech-post-processing-model-toggle")
                            .tooltip(tip("Use a separate cleanup model"))
                            .child(kit::switch(
                                "speech-post-processing-model-switch",
                                on,
                                true,
                                move |checked, _, _| patch(&stores, json!({ key: if checked { seed.clone() } else { Value::Null } })),
                                cx,
                            )),
                    ),
            )
            .into_any_element()
    }

    /// "Transcribe with": Off, each environment, and each cloud provider an environment forwards to.
    fn voice_destination_row(&self, pane: &Entity<VoicePane>, destination: &Resolved, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let stores = self.stores.clone();
        let views = stores.environment_views(cx);
        let granted = destination.granted().cloned();
        let chosen = granted.as_ref().and_then(|g| views.iter().find(|v| v.id == g.env).cloned());
        let cloud = granted.as_ref().and_then(|g| g.cloud.clone());
        let chosen_unsupported = cloud.is_none()
            && chosen.as_ref().is_some_and(|view| {
                view.connected() && !VoiceSession::env_capable(&stores, &view.id, false, cx)
            });
        let description = match (&chosen, chosen_unsupported) {
            (Some(view), true) => format!("{} can’t transcribe audio locally. Choose another destination.", view.label),
            _ => "Where your speech is turned into text.".to_owned(),
        };
        let current = choice_value(destination);
        let (icon, label, via): (AnyElement, String, Option<String>) = match (&granted, &cloud) {
            (None, _) => (lucide(Lucide::MicOff).size(px(16.)).text_color(theme.muted_foreground).into_any_element(), "Off".into(), None),
            (Some(_), Some((provider, _))) => (
                cloud_logo(*provider, cx),
                provider.label().to_owned(),
                Some(chosen.as_ref().map_or("unavailable environment".to_owned(), |v| v.label.clone())),
            ),
            (Some(_), None) => (
                lucide(Lucide::Monitor).size(px(16.)).text_color(theme.muted_foreground).into_any_element(),
                chosen.as_ref().map_or("Chosen environment (unavailable)".to_owned(), |v| v.label.clone()),
                None,
            ),
        };
        let trigger = h_flex()
            .id("transcribe-with-trigger")
            .h(px(28.))
            .min_w(px(160.))
            .max_w(px(288.))
            .pl(px(9.))
            .pr(px(5.))
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(crate::ui::dialog::control_fill(cx))
            .shadow(crate::ui::dialog::control_shadow())
            .tw_sm()
            .text_color(theme.foreground)
            .cursor_pointer()
            .child(h_flex().flex_1().min_w_0().gap_2().child(icon).child({
                let text = match &via {
                    Some(via) => format!("{label} via {via}"),
                    None => label.clone(),
                };
                let muted = (label.len()..text.len(), HighlightStyle {
                    color: Some(theme.muted_foreground),
                    ..Default::default()
                });
                div().min_w_0().truncate().child(StyledText::new(text).with_highlights([muted]))
            }))
            .child(lucide(Lucide::ChevronDown).size(px(14.)).flex_none().text_color(theme.muted_foreground.opacity(0.7)));
        let cloud_envs: Vec<_> = views
            .iter()
            .filter(|v| VoiceSession::env_capable(&stores, &v.id, true, cx))
            .cloned()
            .collect();
        let menu_views = views.clone();
        let unavailable_listed = granted.is_some()
            && (chosen.is_none() || (cloud.is_some() && !cloud_envs.iter().any(|v| Some(&v.id) == granted.as_ref().map(|g| &g.env))));
        let pane_weak = pane.downgrade();
        let session = pane.read(cx).session.clone();
        let select = Popover::new("transcribe-with-menu")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(crate::ui::popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                let item = |id: String, value: String, icon: AnyElement, label: String, cx: &App| {
                    let checked = value == current;
                    let (popover, session, pane) = (popover.clone(), session.clone(), pane_weak.clone());
                    crate::ui::popup::item(SharedString::from(id), cx)
                        .when(checked, |d| d.bg(theme.foreground.opacity(0.08)))
                        .child(icon)
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            pick_destination(&value, &session, &pane, window, cx);
                        })
                };
                let muted = theme.muted_foreground;
                let mut menu = crate::ui::popup::menu(cx).min_w(px(240.)).child(item(
                    "transcribe-off".into(),
                    "off".into(),
                    lucide(Lucide::MicOff).size(px(16.)).text_color(muted).into_any_element(),
                    "Off".into(),
                    cx,
                ));
                if !menu_views.is_empty() {
                    menu = menu.child(crate::ui::popup::label("On an environment", cx));
                    for (index, view) in menu_views.iter().enumerate() {
                        menu = menu.child(item(
                            format!("transcribe-env-{index}"),
                            format!("environment:{}", view.id.as_str()),
                            lucide(Lucide::Monitor).size(px(16.)).text_color(muted).into_any_element(),
                            view.label.clone(),
                            cx,
                        ));
                    }
                }
                for (index, view) in cloud_envs.iter().enumerate() {
                    menu = menu.child(crate::ui::popup::label(format!("Cloud via {}", view.label), cx));
                    for provider in CloudProvider::ALL {
                        menu = menu.child(item(
                            format!("transcribe-cloud-{index}-{}", provider.id()),
                            format!("cloud:{}:{}", view.id.as_str(), provider.id()),
                            cloud_logo(provider, cx),
                            provider.label().to_owned(),
                            cx,
                        ));
                    }
                }
                if unavailable_listed {
                    menu = menu.child(item(
                        "transcribe-unavailable".into(),
                        current.clone(),
                        div().size(px(16.)).into_any_element(),
                        "Chosen environment (unavailable)".into(),
                        cx,
                    ));
                }
                menu
            });
        let manage = match (&cloud, &chosen) {
            (Some((provider, _)), Some(view)) => {
                let label = if *provider == CloudProvider::OpenRouter { "Manage OpenRouter" } else { "Manage key" };
                let (pane, provider, env) = (pane.downgrade(), *provider, view.id.clone());
                Some(
                    crate::ui::widgets::icon_button("transcribe-manage", Lucide::KeyRound, 28., 16., cx)
                        .tooltip(tip(label))
                        .on_click(move |_, window, cx| {
                            let _ = pane.update(cx, |pane, cx| pane.open_cloud(provider, env.clone(), true, window, cx));
                        }),
                )
            }
            _ => None,
        };
        kit::row("voice-transcription-destination", "Transcribe with")
            .desc(description)
            .control(h_flex().gap(px(6.)).child(select).children(manage))
            .into_any_element()
    }
}

/// A destination picked in "Transcribe with": cloud providers ask first.
fn pick_destination(value: &str, session: &Entity<VoiceSession>, pane: &WeakEntity<VoicePane>, window: &mut Window, cx: &mut App) {
    let parts: Vec<&str> = value.splitn(3, ':').collect();
    match parts.as_slice() {
        ["off"] => session.update(cx, |s, cx| s.choose_destination(None, cx)),
        ["environment", env] => {
            let destination = Destination::Environment {
                environment_id: (*env).to_owned(),
            };
            session.update(cx, |s, cx| s.choose_destination(Some(destination), cx));
        }
        ["cloud", env, provider] => {
            let Some(provider) = CloudProvider::parse(provider) else { return };
            let env = EnvId::new(env);
            let active = session
                .read(cx)
                .destination()
                .granted()
                .is_some_and(|g| g.env == env && g.cloud.as_ref().is_some_and(|(p, _)| *p == provider));
            let _ = pane.update(cx, |pane, cx| pane.open_cloud(provider, env, active, window, cx));
        }
        _ => {}
    }
}

/// `SpeechLanguageSelect`.
fn language_select(languages: &[String], detects: bool, stores: &Stores, cx: &App) -> AnyElement {
    let preference = crate::voice::client(stores, "speechLanguage", cx).as_str().unwrap_or("auto").to_owned();
    let resolved = speech::effective_language(languages, detects, &preference);
    let effective = if resolved == "auto" { "Auto-detect".to_owned() } else { speech::language_label(&resolved) };
    let unavailable = (preference != "auto" && preference != resolved)
        .then(|| format!("{} unavailable", speech::language_label(&preference)));
    let label = match &unavailable {
        Some(unavailable) => format!("{effective} ({unavailable})"),
        None if preference == "auto" && resolved != "auto" => format!("Auto ({effective})"),
        None => effective,
    };
    let mut sorted = languages.to_vec();
    sorted.sort_by(|a, b| speech::compare_labels(a, b));
    let mut choices = vec![kit::choice("auto", "Auto")];
    if let Some(unavailable) = &unavailable {
        choices.push(kit::choice(preference.clone(), unavailable.clone()));
    }
    choices.extend(sorted.iter().map(|code| kit::choice(code.clone(), speech::language_label(code))));
    let stores = stores.clone();
    let blocked = unavailable.map(|_| preference.clone());
    kit::select("speech-language", choices, preference, move |value, _, cx| {
        if blocked.as_deref() == Some(value.as_ref()) {
            return;
        }
        crate::voice::set_client(&stores, "speechLanguage", json!(value.as_ref()), cx);
    })
    .label(label)
    .auto_width()
    .menu_width(240.)
    .enabled(!languages.is_empty() || detects)
    .into_any_element()
}
