//! `ProposedPlanCard.tsx`: the plan with its title, the copy, download and save menu, folding
//! past 20 lines, and the "Save plan to workspace" dialog.

use super::{Ctx, Size, button, icon_xs};
use crate::model::plan;
use crate::model::thread::TurnItem;
use crate::i18n::{t, t_ctx};
use crate::state::Toast;
use crate::i18n::t_jsx;
use crate::ui::dialog::{self, Variant};
use crate::ui::markdown::FindMarks;
use crate::ui::popup;
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::time::Duration;

/// `max-h-104`: a folded plan shows its first 26rem.
const FOLDED_HEIGHT: f32 = 416.;

pub fn render(
    ctx: &Ctx,
    item: &TurnItem,
    find: Option<FindMarks>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let extra = crate::theme::extra(cx);
    let markdown = item.str("markdown").unwrap_or("").to_owned();
    let title = plan::title(&markdown).unwrap_or_else(|| t("Proposed plan"));
    let cards = ctx.cards.read(cx);
    let expanded = cards.plans_expanded.contains(&item.id);
    let copied = cards.plan_copied.as_deref() == Some(item.id.as_str());
    let can_collapse = plan::can_collapse(&markdown);
    let collapsed = can_collapse && !expanded;
    // Find counts every match, so a folded plan keeps its whole text while find is open.
    let preview = collapsed && find.is_none();
    let body = if preview {
        plan::collapsed_preview(&markdown, 10)
    } else {
        plan::displayed(&markdown).0
    };
    let body = plan::offset_headings(&body, 3);
    let card_bg = theme.background.blend(extra.card.opacity(0.7));
    let wide = crate::ui::chrome::media_width(window) >= px(640.);
    let menu = plan_menu(ctx, item, &markdown, copied, cx);
    let content = div()
        .relative()
        .when(collapsed, |d| d.max_h(px(FOLDED_HEIGHT)).overflow_hidden())
        .child(
            div()
                .tw_sm()
                .line_height(relative(1.625))
                .text_color(theme.foreground.opacity(crate::theme::markdown_alpha(cx)))
                .child(
                    crate::ui::markdown::markdown(format!("plan-{}-{}", item.id, preview), &body)
                        .find(find),
                ),
        )
        .when(collapsed, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(96.))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(card_bg.opacity(0.), 0.),
                        linear_color_stop(card_bg.opacity(0.95), 1.),
                    )),
            )
        });
    let toggle = can_collapse.then(|| {
        let cards = ctx.cards.clone();
        let id = item.id.clone();
        h_flex().mt_4().justify_center().child(
            button(
                SharedString::from(format!("plan-fold-{}", item.id)),
                None,
                if expanded { t("Collapse plan") } else { t("Expand plan") },
                Variant::Outline,
                Size::Sm,
                true,
                cx,
            )
            .on_click(move |_, _, cx| {
                cards.update(cx, |cards, cx| {
                    if !cards.plans_expanded.remove(&id) {
                        cards.plans_expanded.insert(id.clone());
                    }
                    cx.notify();
                })
            }),
        )
    });
    div()
        .min_w_0()
        .px_1()
        .py_0p5()
        .child(
            v_flex()
                .p(px(if wide { 20. } else { 16. }))
                .rounded(px(16.))
                .border_1()
                .border_color(theme.border.opacity(0.8))
                .bg(card_bg)
                .child(
                    h_flex()
                        .flex_wrap()
                        .justify_between()
                        .gap_3()
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_none()
                                        .h(px(18.))
                                        .px(px(3.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(4.))
                                        .bg(theme.secondary)
                                        .tw_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.secondary_foreground)
                                        .child(t_ctx("Plan", "badge, noun")),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .tw_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .child(title),
                                ),
                        )
                        .child(menu),
                )
                .child(div().mt_4().child(content).children(toggle)),
        )
        .into_any_element()
}

/// "Plan actions": copy, download as markdown, save to the workspace.
fn plan_menu(ctx: &Ctx, item: &TurnItem, markdown: &str, copied: bool, cx: &App) -> AnyElement {
    let trigger = icon_xs(
        SharedString::from(format!("plan-actions-{}", item.id)),
        Lucide::Ellipsis,
        Variant::Outline,
        true,
        cx,
    );
    let contents = plan::export(markdown);
    let filename = plan::filename(markdown);
    let ctx = ctx.clone();
    let id = item.id.clone();
    Popover::new(SharedString::from(format!("plan-menu-{}", item.id)))
        .appearance(false)
        .anchor(Anchor::TopRight)
        .trigger(popup::trigger(trigger))
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let dismiss = {
                let popover = popover.clone();
                move |window: &mut Window, cx: &mut App| {
                    popover.update(cx, |p, cx| p.dismiss(window, cx))
                }
            };
            let can_save = ctx.workspace_root.is_some();
            let copy = {
                let (ctx, id, contents, dismiss) = (ctx.clone(), id.clone(), contents.clone(), dismiss.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    cx.write_to_clipboard(ClipboardItem::new_string(contents.clone()));
                    mark_copied(&ctx, &id, cx);
                    dismiss(window, cx);
                }
            };
            let download = {
                let (ctx, contents, filename, dismiss) =
                    (ctx.clone(), contents.clone(), filename.clone(), dismiss.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    dismiss(window, cx);
                    download_plan(&ctx, &filename, &contents, cx);
                }
            };
            let save = {
                let (ctx, contents, filename, dismiss) =
                    (ctx.clone(), contents.clone(), filename.clone(), dismiss.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    dismiss(window, cx);
                    open_save_dialog(&ctx, &filename, &contents, window, cx);
                }
            };
            let muted = cx.theme().muted_foreground;
            popup::menu(cx)
                .child(
                    popup::item("plan-copy", cx)
                        .child(if copied { t("Copied!") } else { t("Copy to clipboard") })
                        .on_click(copy),
                )
                .child(
                    popup::item("plan-download", cx)
                        .child(t_jsx("Download as markdown"))
                        .on_click(download),
                )
                .child(if can_save {
                    popup::item("plan-save", cx)
                        .child(t_jsx("Save to workspace"))
                        .on_click(save)
                        .into_any_element()
                } else {
                    // `disabled`: no workspace path to save into.
                    div()
                        .min_h(px(28.))
                        .px_2()
                        .py_1()
                        .flex()
                        .items_center()
                        .tw_sm()
                        .text_color(muted.opacity(0.64))
                        .child(t_jsx("Save to workspace"))
                        .into_any_element()
                })
        })
        .into_any_element()
}

/// `useCopyToClipboard`'s "Copied!" for two seconds.
fn mark_copied(ctx: &Ctx, id: &str, cx: &mut App) {
    let cards = ctx.cards.clone();
    let id = id.to_owned();
    cards.update(cx, |cards, cx| {
        cards.plan_copied = Some(id.clone());
        cx.notify();
    });
    let weak = cards.downgrade();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(2)).await;
        cx.update(|cx| {
            let _ = weak.update(cx, |cards, cx| {
                if cards.plan_copied.as_deref() == Some(id.as_str()) {
                    cards.plan_copied = None;
                    cx.notify();
                }
            });
        });
    })
    .detach();
}

/// `downloadPlanAsTextFile`: the desktop's save dialog, named for the plan.
fn download_plan(ctx: &Ctx, filename: &str, contents: &str, cx: &mut App) {
    let directory = dirs::download_dir().unwrap_or_else(std::env::temp_dir);
    let picked = cx.prompt_for_new_path(&directory, Some(filename));
    let contents = contents.to_owned();
    let stores = ctx.stores.clone();
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(path))) = picked.await else {
            return;
        };
        if let Err(error) = std::fs::write(&path, contents) {
            cx.update(|cx| {
                stores.show_toast(
                    Toast::error(t("Could not save plan")).description(error.to_string()).stacked(),
                    cx,
                )
            });
        }
    })
    .detach();
}

fn open_save_dialog(ctx: &Ctx, filename: &str, contents: &str, window: &mut Window, cx: &mut App) {
    let Some(root) = ctx.workspace_root.clone() else {
        ctx.stores.show_toast(
            Toast::error(t("Workspace path is unavailable"))
                .description(t("This thread does not have a workspace path to save into."))
                .stacked(),
            cx,
        );
        return;
    };
    let (stores, filename, contents) = (ctx.stores.clone(), filename.to_owned(), contents.to_owned());
    let dialog = cx.new(|cx| SavePlanDialog::new(stores, root, filename, contents, window, cx));
    let focus = dialog.read(cx).path.read(cx).focus_handle(cx);
    crate::ui::details::overlay::open(dialog.into(), &focus, window, cx);
}

/// `SavePlanToWorkspaceForm`.
struct SavePlanDialog {
    stores: crate::state::Stores,
    root: String,
    contents: String,
    path: Entity<InputState>,
    saving: bool,
    _subscription: Subscription,
}

impl SavePlanDialog {
    fn new(
        stores: crate::state::Stores,
        root: String,
        filename: String,
        contents: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let path = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(filename.clone())
                .default_value(filename)
        });
        let subscription = cx.subscribe_in(&path, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save(window, cx);
            }
        });
        Self {
            stores,
            root,
            contents,
            path,
            saving: false,
            _subscription: subscription,
        }
    }

    /// `handleSaveToWorkspace`: `projects.writeFile` under the workspace root.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let relative = self.path.read(cx).value().trim().to_owned();
        if relative.is_empty() {
            self.stores.show_toast(Toast::warning(t("Enter a workspace path")), cx);
            return;
        }
        self.saving = true;
        cx.notify();
        let reply = self.stores.client.call_with_reply(
            "projects.writeFile",
            json!({"cwd": self.root, "relativePath": relative, "contents": self.contents}),
        );
        let stores = self.stores.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(value)) => {
                        let saved = value
                            .get("relativePath")
                            .and_then(Value::as_str)
                            .unwrap_or(&relative)
                            .to_owned();
                        crate::ui::details::overlay::close(window, cx);
                        stores.show_toast(
                            Toast::success(t("Plan saved to workspace")).description(saved),
                            cx,
                        );
                    }
                    Ok(Err(error)) => {
                        stores.show_toast(
                            Toast::error(t("Could not save plan"))
                                .error_description(crate::model::vcs::error_message(&error))
                                .stacked(),
                            cx,
                        );
                    }
                    Err(_) => {
                        stores.show_toast(
                            Toast::error(t("Could not save plan"))
                                .description(t("An error occurred while saving."))
                                .stacked(),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SavePlanDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let saving = self.saving;
        let close = move |window: &mut Window, cx: &mut App| {
            if !saving {
                crate::ui::details::overlay::close(window, cx)
            }
        };
        let code = || {
            div()
                .px_1()
                .rounded(px(4.))
                .bg(crate::theme::extra(cx).inline_code_bg)
                .font_family(theme.mono_font_family.clone())
                .text_size(px(13.))
                .text_color(crate::theme::extra(cx).inline_code_fg)
                .child(self.root.clone())
        };
        // Flex items drop their edge spaces, so those become no-break spaces.
        let description = crate::i18n::t_parts("Enter a path relative to <code>{2}</code>.")
            .into_iter()
            .fold(h_flex().flex_wrap().tw_sm().text_color(theme.muted_foreground), |row, part| match part {
                crate::i18n::Rich::Text(text) => {
                    let (start, end) = (text.len() - text.trim_start().len(), text.trim_end().len());
                    let edge = |n: usize| "\u{a0}".repeat(n);
                    let text = match text.trim() {
                        "" => edge(text.len()),
                        inner => format!("{}{inner}{}", edge(start), edge(text.len() - end)),
                    };
                    row.child(text)
                }
                _ => row.child(code()),
            });
        dialog::overlay("save-plan", cx)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    close(window, cx);
                }
            })
            .on_click(move |_, window, cx| close(window, cx))
            .child(
                dialog::popup("save-plan-popup", 576., cx)
                    .child(
                        v_flex()
                            .gap_2()
                            .p_6()
                            .child(
                                div()
                                    .tw(20., 27.5)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t_jsx("Save plan to workspace")),
                            )
                            .child(description),
                    )
                    .child(
                        v_flex()
                            .gap(px(6.))
                            .px_6()
                            .pt_1()
                            .pb_6()
                            .child(
                                div()
                                    .tw_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(t_jsx("Workspace path")),
                            )
                            .child(input_frame(&self.path, cx)),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(
                                button("save-plan-cancel", None, t_jsx("Cancel"), Variant::Outline, Size::Sm, !saving, cx)
                                    .when(!saving, |b| {
                                        b.on_click(|_, window, cx| crate::ui::details::overlay::close(window, cx))
                                    }),
                            )
                            .child(
                                button(
                                    "save-plan-save",
                                    None,
                                    if saving { t("Saving...") } else { t("Save") },
                                    Variant::Primary,
                                    Size::Sm,
                                    !saving,
                                    cx,
                                )
                                .when(!saving, |b| {
                                    b.on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                                }),
                            ),
                    ),
            )
    }
}

/// The `ui/input` frame at full width.
pub fn input_frame(state: &Entity<InputState>, cx: &App) -> Div {
    let theme = cx.theme();
    let frame = div()
        .w_full()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow());
    crate::ui::widgets::input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx).child(
        Input::new(state)
            .appearance(false)
            .h(px(30.))
            .px(px(11.))
            .py_0()
            .text_size(px(14.)),
    )
}
