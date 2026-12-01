//! The transcription environment's models (`SpeechModelBrowser`, `ModelCard`,
//! `TranscriptionTest`, `useVoiceModels`, `ModelBenchmarks` and `AdvancedSpeechSettings` in
//! `VoiceSettingsPanel.tsx`).

use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::ui::settings::kit::jsx;
use super::VoicePane;
use crate::environment::EnvId;
use crate::state::Stores;
use crate::ui::composer::voice as field;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, lucide, tip};
use crate::voice::speech::{
    self, Filter, ModelState, Role, Sort, SpeechModel, SpeechStatus, Supported, Tier,
};
use crate::voice::state::Phase;
use crate::voice::wire::{self, HttpError};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

/// `useVoiceModels`: the catalog and status of one environment.
#[derive(Default)]
pub struct Catalog {
    pub env: Option<EnvId>,
    pub models: Vec<SpeechModel>,
    pub status: Option<SpeechStatus>,
    pub load_failed: bool,
    pub busy: bool,
    pub requested_download: Option<String>,
    epoch: u64,
    revision: u64,
    poll: Option<Task<()>>,
}

impl Catalog {
    pub fn loading(&self) -> bool {
        self.env.is_some() && self.status.is_none() && !self.load_failed
    }

    fn downloading(&self) -> bool {
        self.requested_download.is_some() || self.models.iter().any(SpeechModel::downloading)
    }

    pub fn controls_disabled(&self) -> bool {
        self.busy || self.downloading()
    }
}

fn mb(bytes: f64) -> String {
    format!("{} MB", (bytes / 1024. / 1024.).round() as i64)
}

impl VoicePane {
    /// Follows the destination: a new environment's catalog loads, a cloud one has none.
    pub(super) fn follow_catalog(&mut self, env: Option<EnvId>, cx: &mut Context<Self>) {
        if self.catalog.env == env {
            return;
        }
        self.catalog = Catalog {
            env: env.clone(),
            epoch: self.catalog.epoch + 1,
            ..Catalog::default()
        };
        if env.is_some() {
            self.refresh_catalog(true, cx);
        }
        cx.notify();
    }

    pub(super) fn refresh_catalog(&mut self, foreground: bool, cx: &mut Context<Self>) {
        let Some(env) = self.catalog.env.clone() else { return };
        let client = Stores::get(cx).client.on(&env);
        let epoch = self.catalog.epoch;
        self.catalog.revision += 1;
        let revision = self.catalog.revision;
        cx.spawn(async move |this, cx| {
            let status = wire::status(&client).await;
            let models = wire::models(&client, foreground).await;
            let _ = this.update(cx, |this, cx| {
                if epoch != this.catalog.epoch || revision != this.catalog.revision {
                    return;
                }
                match (status, models) {
                    (Ok(status), Ok(models)) => {
                        this.catalog.status = Some(status);
                        if foreground {
                            this.catalog.models = models;
                        } else {
                            let previous = std::mem::take(&mut this.catalog.models);
                            this.catalog.models = models
                                .into_iter()
                                .map(|mut model| {
                                    if let Some(old) = previous.iter().find(|m| m.id == model.id)
                                        && old.benchmark.is_some()
                                    {
                                        model.benchmark = old.benchmark.clone();
                                    }
                                    model
                                })
                                .collect();
                        }
                    }
                    (Err(error), _) | (_, Err(error)) => {
                        if foreground {
                            this.catalog.load_failed = true;
                            Stores::get(cx).show_toast(
                                crate::state::Toast::error(t("Could not load transcription models")).description(error.message()),
                                cx,
                            );
                        }
                    }
                }
                this.follow_downloads(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Progress once a second while a download runs here or on the environment.
    fn follow_downloads(&mut self, cx: &mut Context<Self>) {
        if !self.catalog.downloading() {
            self.catalog.poll = None;
            return;
        }
        if self.catalog.poll.is_some() {
            return;
        }
        self.catalog.poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |this, cx| {
                this.catalog.poll = None;
                this.refresh_catalog(false, cx);
            });
        }));
    }

    /// `run`: one management request, then a fresh catalog.
    fn run(
        &mut self,
        label: &'static str,
        download: Option<String>,
        work: impl AsyncFnOnce(crate::client::ClientHandle) -> Result<(), HttpError> + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(env) = self.catalog.env.clone() else { return };
        let client = Stores::get(cx).client.on(&env);
        let epoch = self.catalog.epoch;
        match &download {
            Some(id) => self.catalog.requested_download = Some(id.clone()),
            None => self.catalog.busy = true,
        }
        self.follow_downloads(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work(client).await;
            let _ = this.update(cx, |this, cx| {
                if epoch != this.catalog.epoch {
                    return;
                }
                if let Err(error) = result {
                    Stores::get(cx).show_toast(crate::state::Toast::error(t(label)).description(error.message()), cx);
                }
                if download.is_some() {
                    this.catalog.requested_download = None;
                } else {
                    this.catalog.busy = false;
                }
                this.refresh_catalog(true, cx);
            });
        })
        .detach();
    }

    pub(super) fn set_acceleration(&mut self, acceleration: String, cx: &mut Context<Self>) {
        self.run("Could not change transcription hardware", None, async move |client| {
            wire::set_acceleration(&client, &acceleration).await.map(drop)
        }, cx);
    }

    pub(super) fn set_unload_timeout(&mut self, timeout: String, cx: &mut Context<Self>) {
        self.run("Could not change when the model unloads", None, async move |client| {
            wire::set_unload_timeout(&client, &timeout).await.map(drop)
        }, cx);
    }

    fn download(&mut self, id: String, cx: &mut Context<Self>) {
        let model = id.clone();
        self.run("Could not download the model", Some(id), async move |client| wire::download(&client, &model).await.map(drop), cx);
    }

    fn model_action(&mut self, label: &'static str, action: &'static str, id: String, cx: &mut Context<Self>) {
        self.run(label, None, async move |client| wire::model_action(&client, action, &id).await.map(drop), cx);
    }

    fn link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.browser.existing_path.read(cx).value().trim().to_owned();
        if path.is_empty() {
            return;
        }
        self.browser.existing_path.update(cx, |state, cx| state.set_value("", window, cx));
        self.run("Could not use a model from that path", None, async move |client| wire::link_models(&client, &path).await.map(drop), cx);
    }

    fn selected_languages(&self) -> Vec<String> {
        if let Some(selection) = &self.browser.selection {
            return selection.clone();
        }
        let supported: Vec<&String> = self.catalog.models.iter().flat_map(|m| &m.languages).collect();
        self.browser
            .preferred
            .iter()
            .find(|code| supported.contains(code))
            .map(|code| vec![code.clone()])
            .unwrap_or_default()
    }

    /// `SpeechModelBrowser`: nothing until the status arrives.
    pub(super) fn render_models(&self, this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let status = self.catalog.status.as_ref()?;
        let supported = match status {
            SpeechStatus::Unsupported { reason } => {
                return Some(
                    kit::row("speech-models", t("Models"))
                        .desc(t_with("This environment can’t transcribe audio: {reason}.", &[("reason", reason)]))
                        .into_any_element(),
                );
            }
            SpeechStatus::Supported(supported) => supported,
        };
        let tier = supported.benchmark_tier;
        let selected = self.selected_languages();
        let accuracy_language = selected.first().cloned().unwrap_or_else(|| "en".into());
        let search = self.browser.search.read(cx).value().to_string();
        let recommendations = speech::recommend(&self.catalog.models, &selected, Some(tier));
        let sorted = speech::filter_models(
            &self.catalog.models,
            &Filter {
                search: &search,
                languages: &selected,
                downloaded_only: self.browser.downloaded_only,
                sort: self.browser.sort,
                accuracy_language: &accuracy_language,
                tier: Some(tier),
            },
            &recommendations,
        );
        let active = self.catalog.models.iter().find(|m| m.active).cloned();
        let mut rendered = sorted.clone();
        if let Some(active) = &active
            && !sorted.iter().any(|m| m.id == active.id)
        {
            rendered.insert(0, active.clone());
        }
        let weak = this.downgrade();
        let languages_label = if selected.is_empty() {
            t("All languages")
        } else {
            selected.iter().map(|c| speech::language_label(c)).collect::<Vec<_>>().join(", ")
        };
        let filters = h_flex()
            .mt_3()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .pl(px(9.))
                    .gap_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.input)
                    .bg(crate::ui::dialog::control_fill(cx))
                    .shadow(crate::ui::dialog::control_shadow())
                    .child(lucide(Lucide::Search).size(px(16.)).flex_none().text_color(theme.muted_foreground))
                    .child(
                        div().flex_1().min_w_0().child(
                            gpui_kit::component::input::Input::new(&self.browser.search)
                                .appearance(false)
                                .h(px(30.))
                                .px_0()
                                .text_size(px(14.)),
                        ),
                    ),
            )
            .child(self.language_menu(&weak, &languages_label, &selected, cx))
            .child(self.sort_menu(&weak, &accuracy_language, cx));
        let controls_disabled = self.catalog.controls_disabled();
        let can_cancel = !self.catalog.busy;
        let cards = v_flex()
            .id("speech-models-list")
            .mt_2()
            .mb_2()
            .max_h(px(384.))
            .overflow_y_scroll()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.6))
            .when(sorted.is_empty(), |d| {
                d.child(div().px_3().py_3().tw_sm().text_color(theme.muted_foreground).child(t("No models match.")))
            })
            .children(rendered.into_iter().enumerate().map(|(index, model)| {
                let mut shown = model.clone();
                if self.catalog.requested_download.as_deref() == Some(model.id.as_str()) && model.state == ModelState::Downloadable {
                    shown.state = ModelState::Downloading;
                }
                let card = Card {
                    model: shown,
                    languages: selected.clone(),
                    role: speech::role_of(&recommendations, &model.id),
                    tier,
                    busy: controls_disabled,
                    can_cancel,
                };
                let hidden = model.active && !sorted.iter().any(|m| m.id == model.id);
                div()
                    .when(index > 0, |d| d.border_t_1().border_color(theme.border.opacity(0.6)))
                    .when(hidden, |d| d.invisible().h_0())
                    .child(if model.active {
                        self.render_test_card(card, &weak, window, cx)
                    } else {
                        render_card(card, &weak, None, None, cx)
                    })
            }));
        let link = (supported.supports_model_linking).then(|| {
            let path_empty = self.browser.existing_path.read(cx).value().trim().is_empty();
            let enabled = !controls_disabled && !path_empty;
            let weak = weak.clone();
            h_flex()
                .mb_2()
                .gap_2()
                .child(div().flex_1().min_w_0().child(kit::input_field(&self.browser.existing_path, 400., true, cx).w_full()))
                .child(
                    kit::outline_button("speech-models-link", None, jsx("Use existing"), enabled, cx).when(enabled, |b| {
                        b.on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |this, cx| this.link(window, cx));
                        })
                    }),
                )
        });
        Some(
            kit::row("speech-models", t("Models"))
                .desc(t_with(
                    "Grades and seconds per 30 s use Handy’s reference {tier}, not your hardware. Select languages for balanced recommendations.",
                    &[("tier", tier.label())],
                ))
                .child(filters)
                .child(cards)
                .children(link)
                .into_any_element(),
        )
    }

    fn language_menu(&self, weak: &WeakEntity<Self>, label: &str, selected: &[String], cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let supported: Vec<String> = {
            let mut codes: Vec<String> = Vec::new();
            for code in self.catalog.models.iter().flat_map(|m| &m.languages) {
                if !codes.contains(code) {
                    codes.push(code.clone());
                }
            }
            speech::order_languages(&codes, &self.browser.preferred)
        };
        let trigger = kit::outline_button("speech-models-languages", Some(Lucide::Languages), label.to_owned(), true, cx)
            .h(px(32.))
            .max_w(px(224.))
            .tooltip(tip(t_with("Filter by language: {languagesLabel}", &[("languagesLabel", label)])));
        let (weak, selected, search) = (weak.clone(), selected.to_vec(), self.browser.language_search.clone());
        Popover::new("speech-models-languages-menu")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(crate::ui::popup::trigger(trigger))
            .content(move |_, _, cx| {
                let needle = search.read(cx).value().trim().to_lowercase();
                let visible: Vec<String> = supported
                    .iter()
                    .filter(|code| needle.is_empty() || code.contains(&needle) || speech::language_label(code).to_lowercase().contains(&needle))
                    .cloned()
                    .collect();
                let check = |checked: bool| {
                    div().size(px(16.)).flex_none().when(checked, |d| d.child(lucide(Lucide::Check).size(px(16.))))
                };
                let mut menu = crate::ui::popup::menu(cx)
                    .min_w(px(224.))
                    .child(div().px_1().pb_1().child(kit::input_field(&search, 200., true, cx).w_full()));
                let mut list = v_flex().id("speech-languages").max_h(px(288.)).overflow_y_scroll();
                if needle.is_empty() {
                    let weak = weak.clone();
                    list = list.child(
                        crate::ui::popup::item("speech-language-all", cx)
                            .child(check(selected.is_empty()))
                            .child(t("All languages"))
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.browser.selection = Some(Vec::new());
                                    cx.notify();
                                });
                            }),
                    );
                }
                for (index, code) in visible.iter().enumerate() {
                    let checked = selected.contains(code);
                    let (weak, code, selected) = (weak.clone(), code.clone(), selected.clone());
                    list = list.child(
                        crate::ui::popup::item(SharedString::from(format!("speech-language-{index}")), cx)
                            .child(check(checked))
                            .child(speech::language_label(&code))
                            .on_click(move |_, _, cx| {
                                let next: Vec<String> = if checked {
                                    selected.iter().filter(|l| **l != code).cloned().collect()
                                } else {
                                    selected.iter().cloned().chain([code.clone()]).collect()
                                };
                                let _ = weak.update(cx, |this, cx| {
                                    this.browser.selection = Some(next);
                                    cx.notify();
                                });
                            }),
                    );
                }
                if visible.is_empty() {
                    list = list.child(div().px_2().py(px(6.)).tw_sm().text_color(theme.muted_foreground).child(jsx("No languages match.")));
                }
                menu = menu.child(list);
                menu
            })
            .into_any_element()
    }

    fn sort_menu(&self, weak: &WeakEntity<Self>, accuracy_language: &str, cx: &App) -> AnyElement {
        let sort = self.browser.sort;
        let downloaded = self.browser.downloaded_only;
        let label = if downloaded {
            t_with("Sort and filter models: {sort}, downloaded only", &[("sort", &t(sort.label()))])
        } else {
            t_with("Sort and filter models: {sort}", &[("sort", &t(sort.label()))])
        };
        let trigger = kit::outline_button("speech-models-sort", Some(Lucide::ArrowDownUp), t(sort.label()), true, cx)
            .h(px(32.))
            .tooltip(tip(label));
        let (weak, accuracy) = (weak.clone(), speech::language_label(accuracy_language));
        Popover::new("speech-models-sort-menu")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(crate::ui::popup::trigger(trigger))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let check = |checked: bool| {
                    div().size(px(16.)).flex_none().when(checked, |d| d.child(lucide(Lucide::Check).size(px(16.))))
                };
                let mut menu = crate::ui::popup::menu(cx).min_w(px(200.)).child(crate::ui::popup::label(jsx("Sort by"), cx));
                for (index, value) in Sort::ALL.into_iter().enumerate() {
                    let text = if value == Sort::Accuracy {
                        t_with("Most accurate in {language}", &[("language", &accuracy)])
                    } else {
                        t(value.label())
                    };
                    let (weak, popover) = (weak.clone(), popover.clone());
                    menu = menu.child(
                        crate::ui::popup::item(SharedString::from(format!("speech-sort-{index}")), cx)
                            .child(div().flex_1().child(text))
                            .child(check(value == sort))
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                let _ = weak.update(cx, |this, cx| {
                                    this.browser.sort = value;
                                    cx.notify();
                                });
                            }),
                    );
                }
                let weak = weak.clone();
                menu.child(crate::ui::popup::separator(cx)).child(
                    crate::ui::popup::item("speech-downloaded-only", cx)
                        .child(check(downloaded))
                        .child(jsx("Downloaded only"))
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                this.browser.downloaded_only = !this.browser.downloaded_only;
                                cx.notify();
                            });
                        }),
                )
            })
            .into_any_element()
    }

    /// `TranscriptionTest`: the active model's card with a live test of what it hears.
    fn render_test_card(&self, card: Card, weak: &WeakEntity<Self>, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = cx.theme().clone();
        let test = &self.test;
        let props = test.field.update(cx, |field, cx| field.pill_props(cx));
        let state = props.state.clone();
        let available = test.field.read(cx).available(cx);
        let preview = test.field.read(cx).preview(cx);
        let mut controls = h_flex().min_w_0().max_w_full().gap_1();
        controls = controls.children(field::recording_pill(&props, cx));
        if available {
            if state.phase == Phase::Idle {
                let (weak, field) = (weak.clone(), test.field.clone());
                controls = controls.child(
                    kit::outline_button("speech-model-test", Some(Lucide::Mic), t("Test model"), true, cx).on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.test.show = true;
                            cx.notify();
                        });
                        field.update(cx, |field, cx| field.start(window, cx));
                    }),
                );
            }
        } else {
            let status = test.field.read(cx).status_reason(cx);
            controls = controls.child(
                div()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(status.unwrap_or_else(|| t("Waiting for the environment to connect"))),
            );
        }
        let transcript = test.show.then(|| {
            let text: AnyElement = match (&preview, &test.transcript) {
                (Some(preview), _) => div()
                    .tw_sm()
                    .line_height(relative(1.625))
                    .child(StyledText::new(format!("{}{}", preview.committed, preview.tentative)).with_highlights([(
                        preview.committed.len()..preview.committed.len() + preview.tentative.len(),
                        HighlightStyle {
                            color: Some(theme.muted_foreground),
                            ..Default::default()
                        },
                    )]))
                    .into_any_element(),
                (None, Some(transcript)) => div()
                    .tw_sm()
                    .line_height(relative(1.625))
                    .child(if transcript.is_empty() { t("No speech recognized. Try again.") } else { transcript.clone() })
                    .into_any_element(),
                (None, None) => div()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(jsx("Say a sentence. Cleanup is skipped, so you see exactly what the model heard."))
                    .into_any_element(),
            };
            let (weak, field) = (weak.clone(), test.field.clone());
            h_flex()
                .mt_3()
                .items_start()
                .gap_3()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .bg(theme.muted.opacity(0.3))
                .py_1()
                .pl_3()
                .pr_1()
                .child(div().flex_1().min_w_0().py(px(6.)).child(text))
                .child(
                    kit::ghost_icon_button("speech-model-test-close", Lucide::X, 28., 16., cx)
                        .tooltip(tip(t("Close model test")))
                        .on_click(move |_, _, cx| {
                            field.update(cx, |field, cx| field.cancel(cx));
                            let _ = weak.update(cx, |this, cx| {
                                this.test.show = false;
                                cx.notify();
                            });
                        }),
                )
                .into_any_element()
        });
        let setup = test.field.update(cx, |field, cx| field.render_setup(window, cx));
        v_flex()
            .child(render_card(card, weak, Some(controls.into_any_element()), transcript, cx))
            .children(setup)
            .into_any_element()
    }

    /// `AdvancedSpeechSettings` rows, for the Advanced fold.
    pub(super) fn advanced_rows(&self, this: &Entity<Self>, cx: &App) -> Vec<AnyElement> {
        let Some(SpeechStatus::Supported(supported)) = &self.catalog.status else {
            return Vec::new();
        };
        let stores = Stores::get(cx);
        let streaming = crate::voice::client(&stores, "speechStreaming", cx).as_bool().unwrap_or(true);
        let disabled = self.catalog.controls_disabled();
        let toggle = stores.clone();
        let streaming_row = kit::row("speech-streaming", t("Streaming transcription"))
            .desc(t(if supported.supports_streaming {
                "Transcribe while recording. Turn off to transcribe after stopping, which may help when live transcription falls behind."
            } else {
                "This model doesn’t support native streaming."
            }))
            .control(kit::switch(
                "speech-streaming",
                streaming,
                supported.supports_streaming,
                move |checked, _, cx| crate::voice::set_client(&toggle, "speechStreaming", serde_json::json!(checked), cx),
                cx,
            ));
        let hardware = hardware_select(supported, disabled, this.downgrade());
        let unload = unload_select(supported, disabled, this.downgrade());
        vec![
            streaming_row.into_any_element(),
            kit::row("speech-hardware", t("Hardware"))
                .desc(t("Auto uses the environment’s GPU when it has one."))
                .select(hardware)
                .into_any_element(),
            kit::row("speech-unload", t("Unload model"))
                .desc(t("Release the model’s memory on the environment after it sits idle."))
                .select(unload)
                .into_any_element(),
        ]
    }
}

fn hardware_select(supported: &Supported, disabled: bool, pane: WeakEntity<VoicePane>) -> kit::Select {
    let mut choices = vec![kit::choice("auto", t("Auto")), kit::choice("cpu", t("CPU"))];
    for (id, name) in &supported.gpu_devices {
        choices.push(kit::choice(format!("gpu:{id}"), name.clone()));
    }
    let label = match supported.acceleration.as_str() {
        "auto" => t("Auto"),
        "cpu" => t("CPU"),
        other => supported
            .gpu_devices
            .iter()
            .find(|(id, _)| format!("gpu:{id}") == other)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| t("Selected GPU")),
    };
    kit::select("speech-hardware", choices, supported.acceleration.clone(), move |value, _, cx| {
        let _ = pane.update(cx, |this, cx| this.set_acceleration(value.to_string(), cx));
    })
    .label(label)
    .enabled(!disabled)
}

/// `UNLOAD_LABELS`.
const UNLOAD: [(&str, &str); 7] = [
    ("never", "Never"),
    ("immediately", "Immediately"),
    ("min_2", "After 2 minutes"),
    ("min_5", "After 5 minutes"),
    ("min_10", "After 10 minutes"),
    ("min_15", "After 15 minutes"),
    ("hour_1", "After 1 hour"),
];

fn unload_select(supported: &Supported, disabled: bool, pane: WeakEntity<VoicePane>) -> kit::Select {
    let choices = UNLOAD
        .iter()
        .map(|(value, label)| {
            let label = if *value == "never" { t_ctx(label, "unload the speech model") } else { t(label) };
            kit::choice(*value, label)
        })
        .collect();
    kit::select("speech-unload", choices, supported.model_unload_timeout.clone(), move |value, _, cx| {
        let _ = pane.update(cx, |this, cx| this.set_unload_timeout(value.to_string(), cx));
    })
    .enabled(!disabled)
}

type PaneAction = Rc<dyn Fn(&mut VoicePane, &mut Context<VoicePane>)>;

pub(super) struct Card {
    model: SpeechModel,
    languages: Vec<String>,
    role: Option<Role>,
    tier: Tier,
    busy: bool,
    can_cancel: bool,
}

/// `ModelBadge`: an outline badge with its explanation on hover.
fn badge(id: String, icon: Lucide, label: &'static str, tooltip: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .id(SharedString::from(id))
        .h(px(18.))
        .px(px(3.))
        .gap_1()
        .rounded(px(4.))
        .border_1()
        .border_color(theme.input)
        .bg(if theme.is_dark() { theme.input.opacity(0.32) } else { theme.background })
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .tooltip(tip(tooltip))
        .child(lucide(icon).size(px(12.)).opacity(0.8))
        .child(label)
        .into_any_element()
}

/// `ModelBenchmarks`: scores for the chosen languages, the reference speed, then plain facts.
fn benchmarks(model: &SpeechModel, languages: &[String], tier: Tier, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let strong = |text: String| div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(text);
    let mut line = h_flex().mt_1().flex_wrap().gap_x_3().gap_y_1().tw_xs().text_color(theme.muted_foreground);
    if let Some(data) = &model.benchmark {
        let visible: Vec<String> = if !languages.is_empty() {
            languages.to_vec()
        } else {
            model
                .languages
                .iter()
                .find(|c| data.accuracy.contains_key(*c))
                .or(model.languages.first())
                .cloned()
                .into_iter()
                .collect()
        };
        for code in visible {
            let label = speech::language_label(&code);
            line = line.child(match data.accuracy.get(&code) {
                Some(score) => h_flex()
                    .children(kit::rich_children("{1}: <strong>{3}</strong> ({4}% error)", |index| match index {
                        1 => label.clone().into_any_element(),
                        3 => strong(score.grade.clone()).into_any_element(),
                        _ => score.error_percent.to_string().into_any_element(),
                    }))
                    .into_any_element(),
                None => div().child(t_text("{1}: not benchmarked", &[&label], None)).into_any_element(),
            });
        }
        line = line.child(match data.seconds(tier) {
            None => div().child(jsx("Speed: update server for this benchmark")).into_any_element(),
            Some(None) => div().child(jsx("Speed: not benchmarked")).into_any_element(),
            Some(Some(seconds)) => h_flex()
                .children(kit::rich_children("Speed: <strong>{2} s</strong> / 30 s", |_| {
                    strong(((seconds * 100.).round() / 100.).to_string()).into_any_element()
                }))
                .into_any_element(),
        });
    }
    if model.languages.len() > 1 {
        line = line.child(t_with(
            "{count, plural, one {{count} language} other {{count} languages}}",
            &[("count", &crate::i18n::number(model.languages.len()))],
        ));
    } else if model.benchmark.is_none() {
        line = line.child(speech::language_label(model.languages.first().map_or("", String::as_str)));
    }
    line.child(mb(model.size)).into_any_element()
}

/// `ModelCard`.
fn render_card(card: Card, pane: &WeakEntity<VoicePane>, test: Option<AnyElement>, below: Option<AnyElement>, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let model = &card.model;
    let downloading = model.downloading();
    let percent = speech::download_percent(model.downloaded.unwrap_or(0.), model.size);
    let id = model.id.clone();
    let mut badges = h_flex().flex_wrap().gap(px(6.)).child(
        div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(model.name.clone()),
    );
    if let Some(role) = card.role {
        let (label, tooltip) = match role {
            Role::Recommended => ("Recommended", "Balanced accuracy and speed for your selected languages on Handy’s reference benchmarks."),
            Role::Faster => ("Faster", "Quicker than Recommended on this reference tier, with useful accuracy."),
            Role::Accurate => ("More accurate", "Higher accuracy with a longer reference processing budget for your selected languages."),
        };
        badges = badges.child(badge(format!("{id}-role"), Lucide::Star, label, tooltip, cx));
    }
    if model.supports_streaming {
        badges = badges.child(badge(format!("{id}-stream"), Lucide::AudioLines, "Live preview", "Shows words in your draft as you speak, before the recording finishes.", cx));
    }
    if model.supports_translation {
        badges = badges.child(badge(
            format!("{id}-translate"),
            Lucide::Languages,
            "Translate",
            "Can write English text from speech in another language. Turn on Translate to English to use it.",
            cx,
        ));
    }
    let info = v_flex()
        .flex_1()
        .min_w_0()
        .child(badges)
        .when(!model.description.is_empty(), |d| {
            d.child(div().mt_0p5().tw_xs().line_height(px(18.)).text_color(theme.muted_foreground).child(model.description.clone()))
        })
        .children(model.linked_from.clone().map(|path| {
            div().mt_0p5().tw_2xs().text_color(theme.muted_foreground).child(t_text("Using your file at {1}", &[&path], None))
        }))
        .child(benchmarks(model, &card.languages, card.tier, cx))
        .when(downloading, |d| {
            d.child(
                v_flex()
                    .mt_2()
                    .child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded_full()
                            .overflow_hidden()
                            .bg(theme.muted)
                            .child(div().h_full().w(relative(percent as f32 / 100.)).bg(theme.primary)),
                    )
                    .child(div().mt_1().tw_2xs().text_color(theme.muted_foreground).child(if model.state == ModelState::Verifying {
                        t("Verifying download…")
                    } else {
                        t_with("{percent}% downloaded", &[("percent", &percent.to_string())])
                    })),
            )
        });
    let act = |f: PaneAction| {
        let pane = pane.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = pane.update(cx, |this, cx| f(this, cx));
        }
    };
    let main: AnyElement = if downloading {
        let id = id.clone();
        let button = kit::outline_icon_button(format!("{id}-cancel"), Lucide::X, 14., None, cx)
            .tooltip(tip(t_with("Cancel {name} download", &[("name", &model.name)])));
        if card.can_cancel {
            button
                .on_click(act(Rc::new(move |this, cx| this.model_action("Could not cancel the download", "cancel", id.clone(), cx))))
                .into_any_element()
        } else {
            button.opacity(0.64).into_any_element()
        }
    } else if model.state == ModelState::Downloadable {
        let id = id.clone();
        kit::outline_button(format!("{id}-download"), Some(Lucide::Download), t("Download"), !card.busy, cx)
            .when(!card.busy, |b| b.on_click(act(Rc::new(move |this, cx| this.download(id.clone(), cx)))))
            .into_any_element()
    } else if model.active {
        h_flex()
            .h(px(28.))
            .px(px(9.))
            .gap(px(6.))
            .rounded(px(8.))
            .bg(theme.secondary)
            .opacity(0.64)
            .tw_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.secondary_foreground)
            .child(lucide(Lucide::Check).size(px(16.)).mx(px(-2.)))
            .child(jsx("Selected"))
            .into_any_element()
    } else {
        let id = id.clone();
        kit::outline_button(format!("{id}-select"), None, jsx("Use model"), !card.busy, cx)
            .when(!card.busy, |b| {
                b.on_click(act(Rc::new(move |this, cx| this.model_action("Could not select the model", "select", id.clone(), cx))))
            })
            .into_any_element()
    };
    let delete = (model.state == ModelState::Installed).then(|| {
        let id = id.clone();
        let (path, label) = match &model.linked_from {
            Some(_) => (
                Lucide::Unlink.path(),
                t_with("Stop using your {name} file; the file stays on disk", &[("name", &model.name)]),
            ),
            None => ("icons/trash-2.svg".into(), t_with("Delete {name}", &[("name", &model.name)])),
        };
        let button = kit::outline_button(format!("{id}-delete"), None, "", true, cx)
            .w(px(28.))
            .px_0()
            .justify_center()
            .child(gpui_kit::component::Icon::empty().path(path).size(px(16.)).text_color(theme.muted_foreground))
            .tooltip(tip(label));
        if card.busy {
            button.opacity(0.64).into_any_element()
        } else {
            button
                .on_click(act(Rc::new(move |this, cx| this.model_action("Could not delete the model", "remove", id.clone(), cx))))
                .into_any_element()
        }
    });
    let stacked = below.is_some();
    let controls = h_flex().max_w_full().flex_none().flex_wrap().gap(px(6.)).children(test).child(main).children(delete);
    v_flex()
        .px_3()
        .py_3()
        .child(if stacked {
            v_flex().gap(px(10.)).child(info).child(controls).into_any_element()
        } else {
            h_flex().items_start().gap_4().child(info).child(controls).into_any_element()
        })
        .children(below)
        .into_any_element()
}
