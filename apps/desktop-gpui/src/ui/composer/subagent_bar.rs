//! `ProviderSubagentBar.tsx` on `ReadOnlyComposerBar.tsx`: a provider-native subagent takes no
//! messages (its approvals and questions go to the top-level parent), so its thread shows what
//! runs it and how it stands where the composer would be. `NativeChildWorkDialog.tsx` reads what
//! an Antigravity subagent's own children did.

use super::ComposerView;
use crate::model::subagent_workflow as workflow;
use crate::model::timeline::now_ms;
use crate::state::{Route, Stores};
use crate::i18n::t_jsx;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, provider_logo};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::time::Duration;

impl ComposerView {
    /// The thread this composer shows, when it is a provider-native subagent's
    /// (`sideThreadComposer(...) === "read-only"`).
    pub(super) fn read_only_subagent(&self, cx: &App) -> Option<String> {
        let id = match (&self.fixed, self.route(cx)) {
            (Some(id), _) => id.clone(),
            (None, Route::Thread(id)) => id,
            _ => return None,
        };
        let store = self.thread.read(cx);
        let thread = &store.detail.thread;
        (store.thread_id.as_deref() == Some(id.as_str())
            && thread.pointer("/lineage/sideChat").and_then(Value::as_bool) != Some(true)
            && workflow::is_provider_native_subagent(thread))
        .then_some(id)
    }

    /// `ProviderSubagentBar` in the composer's surface.
    pub(super) fn render_subagent_bar(
        &mut self,
        thread_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let detail = self.thread.read(cx).detail.clone();
        let config = &self.stores.config.read(cx).config;
        let selection = detail.thread.get("modelSelection").cloned().unwrap_or(Value::Null);
        let instance = selection.get("instanceId").and_then(Value::as_str).unwrap_or("");
        let driver = config.provider(instance).map(|p| p.driver.clone());
        let model = config.model_label(&selection);
        let effort = config.effort_label(&selection);
        let status = workflow::provider_subagent_status(&detail);
        let live = workflow::status_live(status.as_ref());
        // `tickTextContent`: a live status counts up once a second.
        if live && self.subagent_tick.is_none() {
            self.subagent_tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        } else if !live {
            self.subagent_tick = None;
        }
        let status_text = workflow::format_status(status.as_ref(), now_ms());
        // `@container/composer-surface`: the last frame's width decides what fits.
        let width = self.surface_width.get();
        let narrow = |limit: f32| width > px(0.) && width <= px(limit);
        let stacked = narrow(560.);
        let parent = detail
            .thread
            .pointer("/lineage/parentThreadId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let lead = h_flex()
            .min_w_0()
            .max_w_full()
            .gap_2()
            .children(driver.as_deref().map(|driver| provider_logo(driver, 16., cx)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(model),
            )
            .children(effort.map(|effort| {
                div().flex_none().text_color(theme.muted_foreground).child(effort)
            }));
        let status_line = div()
            .min_w_0()
            .max_w_full()
            .truncate()
            .text_color(theme.muted_foreground)
            .when(stacked, |d| d.tw_xs())
            .child(status_text);
        let summary = if stacked {
            v_flex().items_start().gap_0p5()
        } else {
            h_flex().gap_3()
        }
        .flex_1()
        .min_w_0()
        .child(lead)
        .child(status_line);
        let antigravity = driver.as_deref() == Some("antigravity");
        let work = antigravity.then(|| {
            let thread = thread_id.to_owned();
            sm_button("subagent-work", Lucide::ListTree, (!narrow(420.)).then(|| t_jsx("Subagent work")), cx)
                .on_click(move |_, window, cx| open_child_work(&thread, window, cx))
        });
        let open_parent = parent.map(|parent| {
            let stores = self.stores.clone();
            sm_button("subagent-open-parent", Lucide::ArrowUpLeft, (!narrow(320.)).then(|| t_jsx("Open parent")), cx)
                .on_click(move |_, _, cx| stores.navigate(Route::Thread(parent.clone()), cx))
        });
        let surface_width = self.surface_width.clone();
        let bar = h_flex()
            .relative()
            .min_h(px(48.))
            .gap_3()
            .rounded(px(16.))
            .py_2()
            .pl_5()
            .pr_2()
            .tw_sm()
            .child(summary)
            .when(!narrow(640.), |b| {
                b.child(
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Runs on its own")),
                )
            })
            .children(work)
            .children(open_parent)
            .child(
                canvas(
                    move |bounds, window, _| {
                        if surface_width.get() != bounds.size.width {
                            surface_width.set(bounds.size.width);
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        let shell = v_flex()
            .relative()
            .w_full()
            .rounded(px(16.))
            .map(|s| crate::ui::popup::composer_glass(s, cx))
            .border_1()
            .border_color(extra.composer_outline)
            .when(!theme.is_dark(), |s| s.shadow_xs())
            .child(bar);
        div()
            .relative()
            .w_full()
            .flex_none()
            .flex()
            .justify_center()
            .px(crate::ui::chat::lane_gutter(window))
            .pt_2()
            .pb(px(20.))
            .child(v_flex().w_full().max_w(px(crate::ui::chat::LANE)).child(shell))
            .child(self.measure())
            .into_any_element()
    }
}

/// `Button size="sm" variant="ghost"`: 28px tall, 9px across, a 16px icon.
fn sm_button(id: &'static str, icon: Lucide, label: Option<String>, cx: &App) -> Stateful<Div> {
    dialog::button(id, Some(icon), label.unwrap_or_default(), Variant::Ghost, cx)
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
}

/// `NativeChildWorkDialog`: loads only while open.
fn open_child_work(thread_id: &str, window: &mut Window, cx: &mut App) {
    let thread = thread_id.to_owned();
    let dialog = cx.new(|cx| {
        let mut dialog = ChildWork {
            thread_id: thread,
            state: Load::Loading,
            focus: cx.focus_handle(),
            _load: None,
        };
        dialog.load(cx);
        dialog
    });
    let focus = dialog.read(cx).focus.clone();
    crate::ui::details::overlay::open(dialog.into(), &focus, window, cx);
}

enum Load {
    Loading,
    Failed(String),
    Loaded(Vec<Value>),
}

struct ChildWork {
    thread_id: String,
    state: Load,
    focus: FocusHandle,
    _load: Option<Task<()>>,
}

impl ChildWork {
    /// `orchestration.getNativeChildWork`, again on Refresh.
    fn load(&mut self, cx: &mut Context<Self>) {
        let reply = Stores::get(cx)
            .client
            .call_with_reply("orchestration.getNativeChildWork", json!({"threadId": self.thread_id}));
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(Ok(value)) => Load::Loaded(
                        value.get("children").and_then(Value::as_array).cloned().unwrap_or_default(),
                    ),
                    Ok(Err(error)) => Load::Failed(error),
                    Err(_) => Load::Failed("Failed to read the subagent's work.".into()),
                };
                this._load = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// `stepLabel`: `TOOL_CALL` reads as "Tool call".
fn step_label(kind: &str) -> String {
    let words = kind.to_lowercase().replace('_', " ");
    let mut chars = words.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn child_section(child: &Value, cx: &App) -> AnyElement {
    let theme = cx.theme().clone();
    let text = |key: &str| child.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
    let role = Some(text("role")).filter(|r| !r.is_empty()).unwrap_or_else(|| crate::i18n::t("Subagent"));
    let steps = child.get("steps").and_then(Value::as_array);
    let mono = theme.mono_font_family.clone();
    v_flex()
        .min_w_0()
        .gap_2()
        .child(
            div()
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(role),
        )
        .child(div().tw_sm().text_color(theme.muted_foreground).child(text("prompt")))
        .when(child.get("truncated").and_then(Value::as_bool) == Some(true), |s| {
            s.child(div().tw_xs().text_color(theme.muted_foreground).child(t_jsx("Earlier steps are not shown.")))
        })
        .child(match steps {
            None => div()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(t_jsx("No transcript yet."))
                .into_any_element(),
            Some(steps) => v_flex()
                .gap_2()
                .border_l_1()
                .border_color(theme.border)
                .pl_3()
                .children(steps.iter().map(|step| {
                    let field = |key: &str| step.get(key).and_then(Value::as_str);
                    let status = field("status").filter(|s| *s != "DONE");
                    let label = match status {
                        Some(status) => format!("{} · {}", step_label(field("type").unwrap_or("")), step_label(status)),
                        None => step_label(field("type").unwrap_or("")),
                    };
                    let calls: Vec<String> = step
                        .get("toolCalls")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .map(|call| {
                            let part = |key: &str| call.get(key).and_then(Value::as_str).unwrap_or("");
                            format!("{} {}", part("name"), part("input"))
                        })
                        .collect();
                    v_flex()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .tw_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.muted_foreground)
                                .child(label),
                        )
                        .when(!calls.is_empty(), |s| {
                            s.child(
                                div()
                                    .tw_xs()
                                    .font_family(mono.clone())
                                    .text_color(theme.foreground)
                                    .child(calls.join("\n")),
                            )
                        })
                        .children(field("text").map(|text| {
                            div()
                                .id(SharedString::from(format!(
                                    "child-step-{}",
                                    step.get("index").and_then(Value::as_u64).unwrap_or(0)
                                )))
                                .max_h(px(192.))
                                .overflow_y_scroll()
                                .tw_xs()
                                .font_family(mono.clone())
                                .text_color(theme.foreground)
                                .child(text.to_owned())
                        }))
                }))
                .into_any_element(),
        })
        .into_any_element()
}

impl Render for ChildWork {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let close = |window: &mut Window, cx: &mut App| crate::ui::details::overlay::close(window, cx);
        let body = match &self.state {
            Load::Failed(error) => div().tw_sm().text_color(theme.danger).child(error.clone()).into_any_element(),
            Load::Loading => div().tw_sm().text_color(theme.muted_foreground).child(t_jsx("Loading…")).into_any_element(),
            Load::Loaded(children) if children.is_empty() => div()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(t_jsx("The provider has no record of which subagents this call started."))
                .into_any_element(),
            Load::Loaded(children) => v_flex()
                .gap_4()
                .children(children.iter().map(|child| child_section(child, cx)))
                .into_any_element(),
        };
        let pending = self._load.is_some();
        let view = cx.entity().downgrade();
        dialog::overlay("native-child-work", cx)
            .track_focus(&self.focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    close(window, cx);
                }
            })
            .on_click(move |_, window, cx| close(window, cx))
            .child(
                // `max-w-2xl`.
                dialog::popup("native-child-work-popup", 672., cx)
                    .child(dialog::header(
                        t_jsx("Subagent work"),
                        Some(t_jsx("Read only. These subagents cannot take messages.").into()),
                        cx,
                    ))
                    .child(
                        div()
                            .id("native-child-work-panel")
                            .max_h(px(480.))
                            .overflow_y_scroll()
                            .px_6()
                            .pt_1()
                            .pb_1()
                            .child(body),
                    )
                    .child(
                        h_flex().justify_end().gap_2().px_6().py_4().child(
                            dialog::button_with("native-child-work-refresh", None, t_jsx("Refresh"), Variant::Outline, !pending, cx)
                                .h(px(28.))
                                .px(px(9.))
                                .when(!pending, |b| {
                                    b.on_click(move |_, _, cx| {
                                        let _ = view.update(cx, |this, cx| this.load(cx));
                                    })
                                }),
                        ),
                    )
                    .child(dialog::close_button("native-child-work-close", cx).on_click(move |_, window, cx| close(window, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::step_label;

    #[test]
    fn steps_read_as_words() {
        assert_eq!(step_label("TOOL_CALL"), "Tool call");
        assert_eq!(step_label(""), "");
    }
}
