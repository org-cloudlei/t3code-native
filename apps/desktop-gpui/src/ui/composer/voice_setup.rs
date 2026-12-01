//! First-run voice setup (`VoiceInputSetup.tsx` with the setup half of
//! `useEnvironmentSpeechInput`): download a speech model on the transcription environment, then
//! pick a microphone and start dictating.

use super::voice::VoiceField;
use crate::environment::EnvId;
use crate::i18n::{t, t_with};
use crate::i18n::t_jsx;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, lucide, tip};
use crate::voice::microphones::{self, Device, Entry};
use crate::voice::speech::{self, SpeechModel, SpeechStatus, Tier};
use crate::voice::wire::{self, DownloadOutcome};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::time::Duration;

/// `INITIAL_SETUP` and what the dialog lists.
#[derive(Default)]
pub struct Setup {
    pub open: bool,
    pub step: usize,
    pub model: Option<SpeechModel>,
    pub language: Option<String>,
    pub downloading: bool,
    pub catalog_failed: bool,
    pub error: Option<String>,
    poll: Option<Task<()>>,
    devices: Vec<Device>,
    devices_loading: bool,
    devices_error: Option<String>,
    devices_task: Option<Task<()>>,
    /// The dialog holds focus while open, so Escape closes it.
    focused: bool,
}

/// The wizard's panel (`WizardPanel`).
fn panel(cx: &App) -> Div {
    let dark = cx.theme().is_dark();
    v_flex()
        .min_w_0()
        .px_6()
        .py_5()
        .border_y_1()
        .border_color(if dark { white().opacity(0.05) } else { black().opacity(0.05) })
        .bg(if dark { white().opacity(0.02) } else { cx.theme().background.opacity(0.8) })
}

impl VoiceField {
    /// `loadSetupCatalog`: the model to offer for the person's language.
    pub(super) fn load_setup_catalog(&mut self, env: EnvId, selected: String, tier: Tier, request: u64, cx: &mut Context<Self>) {
        self.setup = Setup {
            open: true,
            ..Setup::default()
        };
        let client = crate::state::Stores::get(cx).client.on(&env);
        let intent = crate::voice::client(&crate::state::Stores::get(cx), "speechLanguage", cx)
            .as_str()
            .unwrap_or("auto")
            .to_owned();
        cx.spawn(async move |this, cx| {
            let catalog = wire::models(&client, true).await.ok();
            let _ = this.update(cx, |this, cx| {
                if request != this.start_request {
                    return;
                }
                let choice = speech::choose_setup_model(
                    catalog.as_deref().unwrap_or_default(),
                    &selected,
                    &intent,
                    &speech::preferred_languages(),
                    Some(tier),
                );
                this.setup.catalog_failed = catalog.is_none();
                this.setup.error = match (&choice, &catalog) {
                    (Some(_), _) => None,
                    (None, Some(_)) => Some(t("No model matches your language. Choose a model or change the language in Voice settings.")),
                    (None, None) => Some(t("Could not load transcription models. Check the connection and try again.")),
                };
                if let Some(choice) = choice {
                    let mut model = choice.model;
                    model.recommended = choice.recommended;
                    this.setup.model = Some(model);
                    this.setup.language = choice.language;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn setup_env(&self, cx: &App) -> Option<EnvId> {
        let granted = self.session.read(cx).destination().granted()?.clone();
        (granted.ready && granted.cloud.is_none()).then_some(granted.env)
    }

    /// `downloadSetupModel`.
    fn download_setup_model(&mut self, cx: &mut Context<Self>) {
        let (Some(env), Some(model)) = (self.setup_env(cx), self.setup.model.clone()) else { return };
        let supported = matches!(self.current_status(cx), Some(SpeechStatus::Supported(_)));
        if !supported || self.setup.downloading {
            return;
        }
        self.start_request += 1;
        let request = self.start_request;
        self.setup.downloading = true;
        self.setup.error = None;
        let client = crate::state::Stores::get(cx).client.on(&env);
        let model_id = model.id.clone();
        self.poll_download(env.clone(), model_id.clone(), cx);
        cx.spawn(async move |this, cx| {
            let fail = |this: &WeakEntity<VoiceField>, message: &str, cx: &mut AsyncApp| {
                let _ = this.update(cx, |this, cx| {
                    if request != this.start_request {
                        return;
                    }
                    this.setup.downloading = false;
                    this.setup.poll = None;
                    this.setup.error = Some(message.to_owned());
                    cx.notify();
                });
            };
            let downloaded = match wire::download(&client, &model_id).await {
                Ok(downloaded) => downloaded,
                Err(_) => {
                    return fail(&this, &t("Could not download the model. Check this environment's connection and try again."), cx);
                }
            };
            let outcome = wire::download_outcome(&downloaded, &model_id);
            if outcome == DownloadOutcome::NeedsSelection
                && wire::model_action(&client, "select", &model_id).await.is_err()
            {
                return fail(&this, &t("The model downloaded, but this environment could not select it. Try again."), cx);
            }
            let Ok(probe) = this.update(cx, |this, cx| this.session.update(cx, |s, cx| s.probe_status(&env, true, cx))) else { return };
            let next = probe.await;
            let _ = this.update(cx, |this, cx| {
                if request != this.start_request {
                    return;
                }
                let ready = match &next {
                    Ok(SpeechStatus::Supported(s)) => {
                        outcome != DownloadOutcome::Incomplete && s.model_id == model_id && s.state != speech::StatusState::MissingModel
                    }
                    _ => false,
                };
                if let Ok(status) = next {
                    this.status = Some((env.clone(), Some(status)));
                }
                this.setup.downloading = false;
                this.setup.poll = None;
                if ready {
                    this.setup.step = 1;
                    this.setup.error = None;
                    this.refresh_devices(cx);
                } else {
                    this.setup.error = Some(t("The model is not ready. Try downloading it again."));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Progress while the dialog owns a download, once a second.
    fn poll_download(&mut self, env: EnvId, model_id: String, cx: &mut Context<Self>) {
        let client = crate::state::Stores::get(cx).client.on(&env);
        self.setup.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(models) = wire::models(&client, false).await else { continue };
                let alive = this.update(cx, |this, cx| {
                    if !this.setup.downloading {
                        return false;
                    }
                    if let Some(model) = models.iter().find(|m| m.id == model_id) {
                        let recommended = this.setup.model.as_ref().is_some_and(|m| m.recommended);
                        this.setup.model = Some(SpeechModel {
                            recommended,
                            ..model.clone()
                        });
                        cx.notify();
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        }));
    }

    /// `cancelSetupDownload`.
    fn cancel_setup_download(&mut self, cx: &mut Context<Self>) {
        let (Some(env), Some(model)) = (self.setup_env(cx), self.setup.model.clone()) else { return };
        self.start_request += 1;
        self.setup.open = false;
        self.setup.downloading = false;
        self.setup.poll = None;
        let client = crate::state::Stores::get(cx).client.on(&env);
        cx.spawn(async move |this, cx| {
            if let Err(error) = wire::model_action(&client, "cancel", &model.id).await {
                let _ = this.update(cx, |this, cx| {
                    this.setup.error = Some(error.message());
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn retry_catalog(&mut self, cx: &mut Context<Self>) {
        let (Some(env), Some(SpeechStatus::Supported(status))) = (self.setup_env(cx), self.current_status(cx)) else { return };
        self.start_request += 1;
        let request = self.start_request;
        self.load_setup_catalog(env, status.model_id, status.benchmark_tier, request, cx);
    }

    /// The microphones for the setup's second step, listed when it shows.
    fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let list = (self.session.read(cx).source.list)();
        self.setup.devices_loading = true;
        self.setup.devices_task = Some(cx.spawn(async move |this, cx| {
            let listed = list.recv().await.ok();
            let _ = this.update(cx, |this, cx| {
                this.setup.devices_loading = false;
                match listed {
                    Some(Ok(devices)) => {
                        this.setup.devices = devices;
                        this.setup.devices_error = None;
                    }
                    _ => {
                        this.setup.devices_error = Some(t("Couldn’t list microphones. The system default still works."));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn close_setup(&mut self, cx: &mut Context<Self>) {
        self.setup.open = false;
        cx.notify();
    }

    fn open_settings(&mut self, target: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_setup(cx);
        crate::ui::settings::voice::open_at(target, window, cx);
    }

    pub fn render_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.setup.open {
            return None;
        }
        let theme = cx.theme().clone();
        let stores = crate::state::Stores::get(cx);
        let env = self.session.read(cx).destination().granted().map(|g| g.env.clone());
        let env_label = env.as_ref().and_then(|env| crate::voice::session::VoiceSession::env_label(&stores, env, cx));
        let step = self.setup.step;
        let title = if step == 0 { t("Set up voice input") } else { t("Voice input is ready") };
        let description = if step == 0 {
            match &env_label {
                Some(label) => t_with(
                    "Download a speech model once. Your audio is transcribed on {destination}.",
                    &[("destination", label)],
                ),
                None => t("Download a speech model once. Your audio is transcribed on your transcription environment."),
            }
        } else {
            t("Pick a microphone, then start talking.")
        };
        let header = v_flex()
            .gap_2()
            .px_6()
            .pt_6()
            .pb_3()
            .child(div().tw(20., 27.5).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().tw_sm().text_color(theme.muted_foreground).child(description));
        let view = cx.entity().downgrade();
        let on = |f: fn(&mut VoiceField, &mut Window, &mut Context<VoiceField>)| {
            let view = view.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| f(this, window, cx));
            }
        };
        let body = if step == 0 {
            self.render_model_step(cx)
        } else {
            self.render_microphone_step(cx)
        };
        let footer = if step == 0 {
            let model = self.setup.model.is_some();
            let status_ok = matches!(self.current_status(cx), Some(SpeechStatus::Supported(_)));
            let downloading = self.setup.downloading;
            let can_manage = true;
            let label = if downloading {
                t("Downloading…")
            } else if self.setup.error.is_some() {
                t("Try again")
            } else if can_manage {
                t("Download model")
            } else {
                t("Needs an admin to download")
            };
            let mut actions = h_flex().gap_2();
            if self.setup.catalog_failed {
                actions = actions.child(dialog::button("voice-setup-retry", None, t_jsx("Retry loading models"), Variant::Primary, cx).on_click(on(|this, _, cx| this.retry_catalog(cx))));
            }
            if downloading {
                actions = actions.child(dialog::button("voice-setup-cancel", None, t_jsx("Cancel download"), Variant::Outline, cx).on_click(on(|this, _, cx| this.cancel_setup_download(cx))));
            }
            if model {
                let enabled = can_manage && !downloading && status_ok;
                actions = actions.child(
                    dialog::button_with("voice-setup-download", None, label, Variant::Primary, enabled, cx)
                        .when(enabled, |b| b.on_click(on(|this, _, cx| this.download_setup_model(cx)))),
                );
            }
            h_flex()
                .justify_between()
                .gap_2()
                .px_6()
                .py_4()
                .child(
                    dialog::button("voice-setup-models", None, if model { t("Other models") } else { t("Choose a model") }, Variant::Ghost, cx)
                        .on_click(on(|this, window, cx| this.open_settings(Some("speech-models"), window, cx))),
                )
                .child(actions)
        } else {
            h_flex()
                .justify_between()
                .gap_2()
                .px_6()
                .py_4()
                .child(dialog::button("voice-setup-settings", None, t_jsx("Voice settings"), Variant::Ghost, cx).on_click(on(|this, window, cx| this.open_settings(None, window, cx))))
                .child(
                    dialog::button("voice-setup-start", Some(Lucide::Mic), t_jsx("Start dictating"), Variant::Primary, cx).on_click(on(|this, window, cx| {
                        this.setup.open = false;
                        this.start(window, cx);
                    })),
                )
        };
        let close = on(|this, _, cx| this.close_setup(cx));
        let backdrop_close = on(|this, _, cx| this.close_setup(cx));
        if !std::mem::replace(&mut self.setup.focused, true) {
            self.setup_focus.focus(window, cx);
        }
        let viewport = window.viewport_size();
        let popup = dialog::popup("voice-setup", 576., cx)
            .child(header)
            .child(panel(cx).child(body))
            .child(footer)
            .child(dialog::close_button("voice-setup-close", cx).on_click(close));
        Some(
            deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    dialog::overlay("voice-setup-overlay", cx)
                        .w(viewport.width)
                        .h(viewport.height)
                        .track_focus(&self.setup_focus)
                        .on_click(backdrop_close)
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                cx.stop_propagation();
                                this.close_setup(cx);
                            }
                        }))
                        .child(popup),
                ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn render_model_step(&self, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let mut section = v_flex().gap_3().tw_sm();
        if let Some(model) = &self.setup.model {
            let percent = model.downloaded.map(|d| speech::download_percent(d, model.size));
            let language = self.setup.language.as_deref().map(speech::language_label);
            let note = match (&language, model.recommended) {
                (Some(language), true) => {
                    crate::i18n::t_text("Recommended for {1}. Includes a 1.2 MB silence detector.", &[language], None)
                }
                _ => t_jsx("Includes a 1.2 MB silence detector."),
            };
            let progress = self.setup.downloading.then(|| {
                let text = if model.state == speech::ModelState::Verifying {
                    t("Verifying…")
                } else {
                    match percent {
                        None => t("Starting download…"),
                        Some(percent) => t_with("{progress}% downloaded", &[("progress", &crate::i18n::number(percent))]),
                    }
                };
                v_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded_full()
                            .overflow_hidden()
                            .bg(theme.muted)
                            .child(div().h_full().w(relative(percent.unwrap_or(0) as f32 / 100.)).bg(theme.primary)),
                    )
                    .child(div().tw_xs().text_color(theme.muted_foreground).child(text))
            });
            section = section.child(
                v_flex()
                    .gap_3()
                    .p_3()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border.opacity(0.7))
                    .bg(extra.card.opacity(0.6))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_baseline()
                            .gap_3()
                            .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(model.name.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(t_with(
                                        "{size} MB",
                                        &[("size", &crate::i18n::number((model.size / 1024. / 1024.).round() as i64))],
                                    )),
                            ),
                    )
                    .child(div().tw_xs().text_color(theme.muted_foreground).child(note))
                    .children(progress),
            );
        } else if self.setup.error.is_none() {
            section = section.child(div().text_color(theme.muted_foreground).child(t_jsx("Loading transcription models…")));
        }
        if let Some(error) = &self.setup.error {
            section = section.child(
                h_flex()
                    .items_start()
                    .gap(px(6.))
                    .text_color(theme.danger)
                    .child(lucide(Lucide::CircleAlert).size(px(14.)).mt_0p5().flex_none())
                    .child(div().min_w_0().child(error.clone())),
            );
        }
        section.into_any_element()
    }

    fn render_microphone_step(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let stores = crate::state::Stores::get(cx);
        let order = microphones::order(
            &crate::voice::client(&stores, "voiceMicrophones", cx),
            crate::voice::client(&stores, "voiceMicrophone", cx).as_str().unwrap_or_default(),
        );
        let devices = &self.setup.devices;
        let selected = microphones::preferred_id(&order, devices);
        let unavailable = !selected.is_empty() && !devices.iter().any(|d| d.device_id == selected);
        let label = if selected.is_empty() {
            t("System default")
        } else {
            devices
                .iter()
                .find(|d| d.device_id == selected)
                .map(|d| d.label.clone())
                .unwrap_or_else(|| t("Selected microphone (Unavailable)"))
        };
        let mut choices = vec![crate::ui::settings::kit::choice("system-default", t_jsx("System default"))];
        if unavailable {
            choices.push(crate::ui::settings::kit::choice(
                format!("device:{selected}"),
                t_jsx("Selected microphone (Unavailable)"),
            ));
        }
        for device in devices {
            choices.push(crate::ui::settings::kit::choice(format!("device:{}", device.device_id), device.label.clone()));
        }
        let current = if selected.is_empty() { "system-default".to_owned() } else { format!("device:{selected}") };
        let known = devices.clone();
        let select = crate::ui::settings::kit::select("voice-setup-microphone", choices, current, move |value, _, cx| {
            let stores = crate::state::Stores::get(cx);
            let device_id = value.strip_prefix("device:").unwrap_or_default().to_owned();
            let label = known.iter().find(|d| d.device_id == device_id).map(|d| d.label.clone()).unwrap_or_default();
            let entry = if value == "system-default" || microphones::is_system_default(&device_id) {
                Entry::Default
            } else {
                Entry::Device { device_id, label }
            };
            let order = microphones::order(
                &crate::voice::client(&stores, "voiceMicrophones", cx),
                crate::voice::client(&stores, "voiceMicrophone", cx).as_str().unwrap_or_default(),
            );
            crate::voice::set_client(&stores, "voiceMicrophones", microphones::to_value(&microphones::prefer(&order, entry)), cx);
        })
        .label(label)
        .leading(lucide(Lucide::Mic).size(px(14.)).text_color(theme.muted_foreground))
        .auto_width()
        .enabled(!self.setup.devices_loading);
        let loading = self.setup.devices_loading;
        let refresh = crate::ui::widgets::icon_button("voice-setup-refresh", Lucide::RefreshCw, 28., 14., cx)
            .tooltip(tip(t("Refresh microphones")))
            .when(loading, |b| b.opacity(0.64))
            .when(!loading, |b| b.on_click(cx.listener(|this, _, _, cx| this.refresh_devices(cx))));
        v_flex()
            .gap_2()
            .tw_sm()
            .child(h_flex().gap_2().child(div().flex_1().min_w_0().child(select)).child(refresh))
            .when(unavailable, |d| {
                d.child(div().tw_xs().text_color(theme.danger).child(t_jsx("That microphone is unplugged. Pick another one.")))
            })
            .children(self.setup.devices_error.clone().map(|error| div().tw_xs().text_color(theme.muted_foreground).child(error)))
            .into_any_element()
    }
}
