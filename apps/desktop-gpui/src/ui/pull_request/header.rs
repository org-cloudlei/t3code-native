//! The header's working parts: the title editor (`PullRequestTitleEditor.tsx`), the base branch
//! with its behind warning (`PullRequestBaseBranch.tsx`), "Load new commits", the checkout menu
//! (`PullRequestCheckoutMenu`), and the stack menu with its merge and rebase confirmations
//! (`PullRequestStackMenu.tsx`, `PullRequestStackLayers`, `PullRequestStackLayerContent`).

use super::editing::{TitleEditor, TitleEvent};
use super::{PullRequestDetailView, parts};
use crate::model::change_request::{self as model, Detail};
use crate::model::pr_review as logic;
use crate::i18n::{t, t_text, t_with};
use crate::state::Toast;
use crate::i18n::t_jsx;
use crate::ui::dialog::{self, Variant};
use crate::ui::pages::menu_panel;
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;
use std::time::Duration;

/// The freshness popover closes this long after the pointer leaves (`closeDelay={120}`).
const HOVER_CLOSE: Duration = Duration::from_millis(120);

/// One layer of a native stack (`PullRequestStack.layers`).
#[derive(Clone, Debug)]
pub struct Layer {
    pub number: u64,
    pub title: String,
    pub is_draft: bool,
    pub head_sha: Option<String>,
    pub head_branch: String,
    pub state: String,
}

pub struct Stack {
    pub number: u64,
    pub base: String,
    pub layers: Vec<Layer>,
}

impl Stack {
    pub fn parse(value: &Value) -> Option<Self> {
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        Some(Self {
            number: value.get("number")?.as_u64()?,
            base: text(value, "base"),
            layers: value
                .get("layers")?
                .as_array()?
                .iter()
                .filter_map(|l| {
                    Some(Layer {
                        number: l.get("number")?.as_u64()?,
                        title: text(l, "title"),
                        is_draft: l.get("isDraft").and_then(Value::as_bool) == Some(true),
                        head_sha: l.get("headSha").and_then(Value::as_str).map(str::to_owned),
                        head_branch: text(l, "headBranch"),
                        state: text(l, "state"),
                    })
                })
                .collect(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackAction {
    Merge,
    AutoMerge,
    Rebase,
}

impl StackAction {
    fn action(self) -> &'static str {
        match self {
            StackAction::Merge => "merge",
            StackAction::AutoMerge => "enable-auto-merge",
            StackAction::Rebase => "update-branch",
        }
    }
}

impl PullRequestDetailView {
    pub(super) fn open_title_editor(&mut self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| TitleEditor::new(&detail.title, window, cx));
        let subscription = cx.subscribe_in(&editor, window, |this, _, event: &TitleEvent, _, cx| match event {
            TitleEvent::Cancel => {
                this.title_editor = None;
                cx.notify();
            }
            TitleEvent::Save(text) => this.save_title(text.clone(), cx),
        });
        self.title_editor = Some((editor, subscription));
        cx.notify();
    }

    /// `saveTitle`: the new title shows while the host takes it, so the editor closes at once;
    /// a refusal opens it again with what was typed.
    fn save_title(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let title = text.trim().to_owned();
        if self.title_saving.is_some() {
            return;
        }
        if title.is_empty() || title == detail.title {
            self.title_editor = None;
            cx.notify();
            return;
        }
        self.title_saving = Some(title.clone());
        self.title_editor = None;
        let view = cx.entity().downgrade();
        super::store::call(
            "pullRequests.update",
            self.reference.with(json!({"title": title})),
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.title_saving = None;
                    match result {
                        Ok(_) => this.refresh(cx),
                        Err(error) => {
                            this.title_failed = Some(title);
                            this.stores.show_toast(
                                Toast::error(t("The title could not be saved"))
                                    .description(super::store::readable_failure(&error, &t("The host refused the new title."))),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    /// The title row: the title (or the one being saved) and the pencil, or the editor.
    pub(super) fn render_title(&mut self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(failed) = self.title_failed.take() {
            self.open_title_editor(detail, window, cx);
            if let Some((editor, _)) = &self.title_editor {
                editor.update(cx, |editor, cx| {
                    editor.input.update(cx, |state, cx| state.set_value(failed, window, cx));
                });
            }
        }
        if let Some((editor, _)) = &self.title_editor {
            return div().w_full().child(editor.clone()).into_any_element();
        }
        let theme = cx.theme().clone();
        let title = self.title_saving.clone().unwrap_or_else(|| detail.title.clone());
        let editable = logic::can_edit_change_request(detail);
        let detail = Rc::new(detail.clone());
        h_flex()
            .id("pr-title-row")
            .group("pr-title-row")
            .min_h(px(24.))
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .id("pr-title")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .tw(16., 22.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .tooltip(tip(title.clone()))
                    .child(title),
            )
            .when(editable, |row| {
                row.child(
                    super::editing::edit_button("pr-title-edit", "pr-title-row", t("Edit title"), cx)
                        .on_click(cx.listener(move |this, _, window, cx| this.open_title_editor(&detail, window, cx))),
                )
            })
            .into_any_element()
    }

    /// `PullRequestBaseBranch`: the base, the stack glyph when it is another change's head, and
    /// the warning when the change has fallen behind it.
    pub(super) fn render_base_branch(&self, detail: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let stacked = self.stacked_base(detail, cx);
        let label = h_flex()
            .min_w_0()
            .gap_1()
            .when(stacked, |d| d.child(lucide(Lucide::Layers).size(px(12.)).flex_none()))
            .child(div().min_w_0().truncate().child(detail.base_branch.clone()));
        match logic::base_freshness(detail) {
            Some((behind, _)) => {
                let _ = behind;
                let warning = crate::theme::extra(cx).warning_foreground;
                h_flex()
                    .id("pr-base-freshness")
                    .flex_none()
                    .max_w(relative(0.4))
                    .min_w_0()
                    .gap_1()
                    .rounded(px(2.))
                    .cursor(CursorStyle::Arrow)
                    .text_color(warning)
                    .child(label)
                    .child(lucide(Lucide::TriangleAlert).size(px(14.)).flex_none())
                    .child(self.menus.anchors.recorder("pr-freshness"))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.hover_freshness(*hovered, cx)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menus.toggle("pr-freshness");
                        cx.notify();
                    }))
                    .into_any_element()
            }
            None => div()
                .id("pr-base")
                .flex_none()
                .max_w(px(160.))
                .min_w_0()
                .tooltip(tip(if stacked {
                    t_with("Stacked on {baseBranch}", &[("baseBranch", &detail.base_branch)])
                } else {
                    detail.base_branch.clone()
                }))
                .child(label.text_color(theme.muted_foreground.opacity(0.7)))
                .into_any_element(),
        }
    }

    /// `openOnHover` with a short close delay, so the pointer can reach the popover.
    pub(super) fn hover_freshness(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self._freshness_close = None;
            if !self.menus.is_open("pr-freshness") {
                self.menus.open = Some("pr-freshness".into());
                self.menus.sub = None;
                cx.notify();
            }
            return;
        }
        self._freshness_close = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_CLOSE).await;
            let _ = this.update(cx, |this, cx| {
                if this.menus.is_open("pr-freshness") {
                    this.menus.close();
                    cx.notify();
                }
            });
        }));
    }

    /// The behind popover: what it means, and the ways to update.
    pub(super) fn render_freshness_popover(&self, detail: &Detail, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let (behind, methods) = logic::base_freshness(detail).unwrap_or((None, Vec::new()));
        let busy = self.slot(cx).is_some_and(|s| s.action.is_some());
        popup::surface(cx)
            .id("pr-freshness-popover")
            .max_w(px(320.))
            .py_2()
            .px_3()
            .gap_0()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.hover_freshness(*hovered, cx)))
            .child(div().tw_xs().text_color(theme.foreground).child(logic::freshness_summary(&detail.base_branch, behind)))
            .child(div().mt(px(2.)).tw_xs().text_color(theme.muted_foreground).child(t_jsx("Changes can be cleanly merged.")))
            .when(!methods.is_empty(), |d| {
                d.child(h_flex().mt_2().flex_wrap().gap(px(6.)).children(methods.into_iter().map(|method| {
                    let label = if method == "rebase" { t("Update with rebase") } else { t("Update branch") };
                    parts::xs_button(SharedString::from(format!("pr-update-{method}")), Some(Lucide::GitMerge), label, Variant::Outline, !busy, cx)
                        .when(!busy, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.menus.close();
                                let reference = this.reference.clone();
                                let method = method.clone();
                                this.store.update(cx, |store, cx| {
                                    store.run_action(&reference, "update-branch", None, Some(method), cx)
                                });
                            }))
                        })
                })))
            })
    }

    /// `isStackedPullRequestBase`, from the workspace's default branch.
    fn stacked_base(&self, detail: &Detail, _: &App) -> bool {
        let default = self.default_branch.as_ref().filter(|(root, _)| *root == detail.workspace_root);
        logic::is_stacked_base(&detail.base_branch, default.and_then(|(_, d)| d.as_deref()))
    }

    /// `vcs.listRefs` for the default branch, once per workspace.
    pub(super) fn ensure_default_branch(&mut self, detail: &Detail, cx: &mut Context<Self>) {
        if detail.workspace_root.is_empty() || self.default_branch.as_ref().is_some_and(|(root, _)| *root == detail.workspace_root) {
            return;
        }
        let root = detail.workspace_root.clone();
        self.default_branch = Some((root.clone(), None));
        let asked = root.clone();
        let view = cx.entity().downgrade();
        super::store::call(
            "vcs.listRefs",
            json!({"cwd": root, "includeMatchingRemoteRefs": true, "limit": 2}),
            move |result, cx| {
                let default = result.ok().and_then(|value| {
                    let refs = value.get("refs")?.as_array()?.clone();
                    let entry = refs.iter().find(|r| r.get("isDefault").and_then(Value::as_bool) == Some(true))?;
                    let name = entry.get("name")?.as_str()?.to_owned();
                    if entry.get("isRemote").and_then(Value::as_bool) != Some(true) {
                        return Some(name);
                    }
                    let remote = entry
                        .get("remoteName")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or_else(|| name.split('/').next().unwrap_or("").to_owned());
                    Some(name.strip_prefix(&format!("{remote}/")).unwrap_or(&name).to_owned())
                });
                let _ = view.update(cx, |this, cx| {
                    if let Some((root, value)) = &mut this.default_branch
                        && *root == asked
                    {
                        *value = default;
                    }
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// The head the reader was shown (`seenPullRequestHead`); a background read does not move it.
    pub(super) fn shown_head(&self, detail: &Detail) -> Option<String> {
        self.seen_head
            .as_ref()
            .filter(|(key, _)| *key == self.reference.key())
            .and_then(|(_, sha)| sha.clone())
            .or_else(|| detail.head_sha.clone())
    }

    pub(super) fn sync_seen_head(&mut self, detail: &Detail, cx: &mut Context<Self>) {
        let pending = self.slot(cx).is_some_and(|s| s.detail_pending);
        let settled = if pending { None } else { detail.head_sha.as_deref() };
        let next = logic::seen_head(self.seen_head.as_ref(), &self.reference.key(), settled);
        if self.seen_head.as_ref() != Some(&next) {
            self.seen_head = Some(next);
        }
        let shown = self.shown_head(detail);
        let reference = self.reference.clone();
        self.store.update(cx, |store, _| store.set_shown_head(&reference, shown));
    }

    /// "New commits were pushed" with its Load new commits button.
    pub(super) fn render_new_commits(&self, detail: &Detail, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.shown_head(detail)?;
        let head = detail.head_sha.clone()?;
        if detail.state != "open" || head == shown {
            return None;
        }
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let refreshing = self.slot(cx).is_some_and(|s| s.refreshing);
        let short: String = shown.chars().take(7).collect();
        Some(
            div()
                .px_4()
                .pb_2()
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(extra.warning.opacity(0.32))
                        .bg(extra.warning.opacity(0.08))
                        .px_3()
                        .py_2()
                        .tw_xs()
                        .child(lucide(Lucide::TriangleAlert).size(px(16.)).flex_none().text_color(extra.warning_foreground))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme.foreground)
                                .child(t_with(
                                    "New commits were pushed. A merge or review still applies to {sha}.",
                                    &[("sha", &short)],
                                )),
                        )
                        .child(
                            parts::xs_button("pr-load-commits", None, t("Load new commits"), Variant::Outline, !refreshing, cx)
                                .when(!refreshing, |b| {
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        // The pin moves once the host read that reloads the diff is asked for.
                                        this.seen_head = Some((this.reference.key(), Some(head.clone())));
                                        this.refresh(cx);
                                    }))
                                }),
                        ),
                )
                .into_any_element(),
        )
    }

    /// `PullRequestCheckoutMenu`'s trigger, on a page's panel.
    pub(super) fn render_checkout_trigger(&self, detail: &Detail, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.in_thread(cx) || self.checkout_root(detail, cx).is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let checking = self.handoff.as_deref().is_some_and(|h| h.starts_with("checkout"));
        let busy = self.handoff.is_some();
        let open = self.menus.is_open("pr-checkout");
        let term = model::term(&detail.provider);
        Some(
            parts::xs_button(
                "pr-checkout-trigger",
                Some(Lucide::GitBranch),
                if self.header_narrower(35.) {
                    String::new()
                } else if checking {
                    t("Checking out...")
                } else {
                    t("Check out")
                },
                Variant::Outline,
                !busy,
                cx,
            )
            .relative()
            .when(open, |b| b.bg(theme.accent))
            .child(lucide(Lucide::ChevronDown).size(px(14.)).text_color(theme.muted_foreground))
            .tooltip(tip(t_text("Check out this <Branch>pull request</Branch>", &[], Some(term.kind()))))
            .child(self.menus.anchors.recorder("pr-checkout"))
            .when(!busy, |b| {
                b.on_click(cx.listener(|this, _, _, cx| {
                    this.menus.toggle("pr-checkout");
                    cx.notify();
                }))
            })
            .into_any_element(),
        )
    }

    pub(super) fn render_checkout_menu(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let row = |id: &'static str, icon: Lucide, title: String, hint: String, cx: &App| {
            crate::ui::pages::item(id, false, true, cx)
                .items_start()
                .child(lucide(icon).size(px(14.)).mt_1().flex_none())
                .child(
                    v_flex()
                        .min_w_0()
                        .child(title)
                        .child(div().tw_xs().text_color(theme.muted_foreground).child(hint)),
                )
        };
        menu_panel(224., cx)
            .child(
                row(
                    "pr-checkout-worktree",
                    Lucide::GitBranch,
                    t_jsx("In a separate worktree"),
                    t_jsx("Its own folder and thread. Nothing you have open moves."),
                    cx,
                )
                    .on_click(cx.listener(|this, _, window, cx| this.checkout("worktree", window, cx))),
            )
            .child(
                row(
                    "pr-checkout-local",
                    Lucide::FolderGit2,
                    t_jsx("In this repository"),
                    t_jsx("Switches the branch you are working in."),
                    cx,
                )
                    .on_click(cx.listener(|this, _, window, cx| this.checkout("local", window, cx))),
            )
            .children(self.render_acting_picker(detail, cx))
    }

    /// `supportsStackActions`: the host merges and rebases native stacks.
    pub(super) fn supports_stack_actions(detail: &Detail) -> bool {
        detail.capabilities.stacks == Some(true) && detail.capabilities.stack_actions == Some(true)
    }

    /// `stackOwnsMerge`: a layer of a stack the host can merge is merged as the stack.
    pub(super) fn stack_owns_merge(&self, detail: &Detail, cx: &App) -> bool {
        Self::supports_stack_actions(detail) && self.stack(cx).is_some()
    }

    /// `mergeBlockedReason` (`allowsSinglePullRequestMerge`): merging one layer waits until the
    /// host says the change is in no stack.
    pub(super) fn merge_blocked_reason(&self, detail: &Detail, cx: &App) -> Option<&'static str> {
        if !Self::supports_stack_actions(detail) {
            return None;
        }
        let slot = self.slot(cx)?;
        if slot.stack.is_none() && slot.stack_fresh && slot.stack_error.is_none() {
            return None;
        }
        Some(if slot.stack_error.is_some() { "Couldn't check stack membership" } else { "Checking stack membership…" })
    }

    /// The native stack this pull request belongs to, once read.
    pub(super) fn stack(&self, cx: &App) -> Option<Stack> {
        self.slot(cx).and_then(|s| s.stack.as_ref()).and_then(Stack::parse)
    }

    fn stack_merge_layers<'a>(&self, stack: &'a Stack) -> (usize, Vec<&'a Layer>) {
        let position = stack.layers.iter().position(|l| l.number == self.reference.number).map_or(0, |i| i + 1);
        let layers = stack.layers[..position].iter().filter(|l| l.state != "merged").collect();
        (position, layers)
    }

    fn stack_merge_disabled(&self, stack: &Stack, cx: &App) -> bool {
        let (position, layers) = self.stack_merge_layers(stack);
        let selected = position.checked_sub(1).and_then(|i| stack.layers.get(i));
        let stale = !self.slot(cx).is_some_and(|s| s.stack_fresh);
        self.stack_pending
            || stale
            || selected.is_none_or(|l| l.state != "open")
            || layers.iter().any(|l| l.head_sha.is_none() || l.state != "open" || l.is_draft)
            || layers.is_empty()
    }

    /// The stack's trigger (`3/5`) and, where it leads, its Merge stack button.
    pub(super) fn render_stack_controls(&self, detail: &Detail, checks: Option<&str>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(stack) = self.stack(cx) else {
            let error = self.slot(cx).is_some_and(|s| s.stack_error.is_some() && s.stack.is_none());
            if error && detail.capabilities.stacks == Some(true) && detail.capabilities.stack_actions == Some(true) {
                return vec![parts::xs_button("pr-stack-retry", None, t_jsx("Retry stack lookup"), Variant::Ghost, true, cx)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let reference = this.reference.clone();
                        this.store.update(cx, |store, cx| store.load_stack(&reference, cx));
                    }))
                    .into_any_element()];
            }
            return Vec::new();
        };
        let theme = cx.theme().clone();
        let (position, layers) = self.stack_merge_layers(&stack);
        let open = self.menus.is_open("pr-stack");
        let error = self.slot(cx).is_some_and(|s| s.stack_error.is_some());
        let mut out = vec![
            parts::xs_button("pr-stack-trigger", Some(Lucide::Layers), format!("{position}/{}", stack.layers.len()), Variant::Ghost, true, cx)
                .relative()
                .when(open, |b| b.bg(theme.accent))
                .when(error, |b| b.child(lucide(Lucide::TriangleAlert).size(px(12.)).text_color(crate::theme::extra(cx).warning)))
                .tooltip(tip(t_text(
                    "View stack #{1}, layer {2} of {3}",
                    &[&stack.number.to_string(), &position.to_string(), &stack.layers.len().to_string()],
                    None,
                )))
                .child(self.menus.anchors.recorder("pr-stack"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menus.toggle("pr-stack");
                    cx.notify();
                }))
                .into_any_element(),
        ];
        let (can_merge, _, can_auto, armed, _) = self.stack_permissions(detail, cx);
        let lead_auto = can_auto && checks.is_some_and(|c| c != "passing");
        let selected_open = position.checked_sub(1).and_then(|i| stack.layers.get(i)).is_some_and(|l| l.state == "open");
        if (lead_auto || can_merge) && !armed && selected_open {
            let disabled = self.stack_merge_disabled(&stack, cx);
            let stale = !self.slot(cx).is_some_and(|s| s.stack_fresh);
            let label = if stale {
                t("Checking the stack with the host…")
            } else {
                t_with(
                    "{count, plural, one {Merge stack through '#'{number} into {base} ({count} {term, select, mr {merge request} cr {change request} other {pull request}})} other {Merge stack through '#'{number} into {base} ({count} {term, select, mr {merge requests} cr {change requests} other {pull requests}})}}",
                    &[
                        ("count", &crate::i18n::number(layers.len())),
                        ("number", &crate::i18n::number(self.reference.number)),
                        ("base", &stack.base),
                        ("term", model::term(&detail.provider).kind()),
                    ],
                )
            };
            let action = if lead_auto { StackAction::AutoMerge } else { StackAction::Merge };
            out.push(
                parts::xs_button(
                    "pr-stack-merge",
                    Some(if lead_auto { Lucide::Clock } else { Lucide::GitMerge }),
                    if lead_auto { t_jsx("Auto-merge stack") } else { t_jsx("Merge stack") },
                    Variant::Primary,
                    !disabled || stale,
                    cx,
                )
                .tooltip(tip(label))
                .when(!disabled, |b| b.on_click(cx.listener(move |this, _, window, cx| this.confirm_stack(action, window, cx))))
                .into_any_element(),
            );
        }
        out
    }

    /// `canMerge`, `canRebase`, `canAutoMerge`, `autoMergeArmed`, `canCancelAutoMerge`.
    fn stack_permissions(&self, detail: &Detail, cx: &App) -> (bool, bool, bool, bool, bool) {
        let supports = detail.capabilities.stacks == Some(true) && detail.capabilities.stack_actions == Some(true);
        let auto = supports && detail.capabilities.stack_auto_merge == Some(true);
        let methods = !detail.allowed_merge_methods().is_empty();
        let armed = auto && detail.state == "open" && detail.auto_merge_enabled == Some(true);
        let _ = cx;
        (
            supports && detail.can("merge") && methods,
            supports && detail.viewer_permissions.stack_rebase == Some(true),
            auto && detail.can("enable-auto-merge") && methods,
            armed,
            auto && detail.can("disable-auto-merge"),
        )
    }

    pub(super) fn render_stack_menu(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let Some(stack) = self.stack(cx) else { return menu_panel(240., cx) };
        let stale = !self.slot(cx).is_some_and(|s| s.stack_fresh);
        let error = self.slot(cx).is_some_and(|s| s.stack_error.is_some());
        let mut panel = menu_panel(240., cx).child(
            h_flex()
                .justify_between()
                .gap_2()
                .px_2()
                .py_1p5()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(t_text("Stack #{1}", &[&stack.number.to_string()], None))
                .when(stale || error, |d| {
                    d.child(div().font_weight(FontWeight::NORMAL).child(if error { t("May be stale") } else { t("Refreshing…") }))
                }),
        );
        if error {
            panel = panel.child(
                parts::menu_row("pr-stack-refresh", None, t_jsx("Retry stack refresh"), false, true, cx).on_click(cx.listener(|this, _, _, cx| {
                    this.menus.close();
                    let reference = this.reference.clone();
                    this.store.update(cx, |store, cx| store.load_stack(&reference, cx));
                })),
            );
        }
        let selectable = !self.placement.panel_key.is_empty();
        let mut layers = v_flex().id("pr-stack-layers").max_h(px(320.)).overflow_y_scroll();
        for layer in stack.layers.iter().rev() {
            let current = layer.number == self.reference.number;
            let number = layer.number;
            layers = layers.child(
                crate::ui::pages::item(SharedString::from(format!("pr-stack-layer-{number}")), false, selectable && !self.stack_pending, cx)
                    .children(layer_content(layer, false, cx))
                    .when(current, |d| d.child(lucide(Lucide::Check).size(px(14.)).flex_none()))
                    .when(selectable && !self.stack_pending, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.menus.close();
                            let reference = model::Reference { number, ..this.reference.clone() };
                            let (stores, key) = (this.stores.clone(), this.placement.panel_key.clone());
                            crate::ui::right_panel::update(&stores, &key, cx, |panel| panel.open_pull_request(&reference, None));
                        }))
                    }),
            );
        }
        panel = panel
            .child(layers)
            .child(div().px_2().py_1p5().tw_xs().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(format!("↳ {}", stack.base)));
        let (can_merge, can_rebase, can_auto, armed, can_cancel) = self.stack_permissions(detail, cx);
        if can_merge || can_rebase || can_auto || can_cancel {
            let (_, merge_layers) = self.stack_merge_layers(&stack);
            let merge_disabled = self.stack_merge_disabled(&stack, cx);
            let unmerged: Vec<&Layer> = stack.layers.iter().filter(|l| l.state != "merged").collect();
            let rebase_disabled = self.stack_pending
                || stale
                || unmerged.iter().any(|l| l.head_sha.is_none() || l.state != "open")
                || unmerged.is_empty();
            panel = panel.child(popup::separator(cx));
            let icon = |icon: Lucide| lucide(icon).size(px(14.)).into_any_element();
            if can_merge && !armed {
                panel = panel.child(
                    parts::menu_row(
                        "pr-stack-merge-item",
                        Some(icon(Lucide::GitMerge)),
                        t_text("Merge stack ({1})", &[&merge_layers.len().to_string()], None),
                        false,
                        !merge_disabled,
                        cx,
                    )
                        .when(!merge_disabled, |r| r.on_click(cx.listener(|this, _, window, cx| this.confirm_stack(StackAction::Merge, window, cx)))),
                );
            }
            if can_auto && !armed {
                panel = panel.child(
                    parts::menu_row(
                        "pr-stack-auto-item",
                        Some(icon(Lucide::Clock)),
                        t_text("Auto-merge stack ({1})", &[&merge_layers.len().to_string()], None),
                        false,
                        !merge_disabled,
                        cx,
                    )
                        .when(!merge_disabled, |r| r.on_click(cx.listener(|this, _, window, cx| this.confirm_stack(StackAction::AutoMerge, window, cx)))),
                );
            }
            if armed && can_cancel {
                panel = panel.child(
                    parts::menu_row("pr-stack-cancel-auto", Some(icon(Lucide::X)), t_jsx("Cancel stack auto-merge"), false, !self.stack_pending, cx)
                        .when(!self.stack_pending, |r| r.on_click(cx.listener(|this, _, _, cx| this.cancel_stack_auto_merge(cx)))),
                );
            }
            if can_rebase {
                panel = panel.child(
                    parts::menu_row("pr-stack-rebase-item", Some(icon(Lucide::RefreshCw)), t_jsx("Rebase stack"), false, !rebase_disabled, cx)
                        .when(!rebase_disabled, |r| r.on_click(cx.listener(|this, _, window, cx| this.confirm_stack(StackAction::Rebase, window, cx)))),
                );
            }
            if merge_layers.iter().any(|l| l.state != "open" || l.is_draft) {
                panel = panel.child(
                    div().px_2().py_1().tw_xs().text_color(theme.muted_foreground).child(t_jsx("Every layer being merged must be open and ready for review.")),
                );
            }
        }
        panel
    }

    /// The confirmation dialog listing the layers the action covers.
    fn confirm_stack(&mut self, action: StackAction, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(detail), Some(stack)) = (self.detail(cx), self.stack(cx)) else { return };
        self.menus.close();
        let term = model::term(&detail.provider);
        let (_, merge_layers) = self.stack_merge_layers(&stack);
        let layers: Vec<Layer> = match action {
            StackAction::Rebase => stack.layers.iter().filter(|l| l.state != "merged").cloned().collect(),
            _ => merge_layers.into_iter().cloned().collect(),
        };
        let count = crate::i18n::number(layers.len());
        let method = self.merge_method(&detail, cx);
        let host = crate::model::pull_requests::provider_name(&detail.provider).to_owned();
        let number = crate::i18n::number(self.reference.number);
        let counted = [("count", count.as_str()), ("term", term.kind())];
        let described = [("number", number.as_str()), ("base", &stack.base), ("method", &method), ("host", &host)];
        let (title, description, confirm) = match action {
            StackAction::Merge => (
                t_with(
                    "{count, plural, one {Merge {count} {term, select, mr {merge request} cr {change request} other {pull request}}?} other {Merge {count} {term, select, mr {merge requests} cr {change requests} other {pull requests}}?}}",
                    &counted,
                ),
                t_with(
                    "Merge #{number} and its unmerged layers below into {base} using {method}. {host} checks their rules before merging or queueing them and rebases the remaining stack after merging.",
                    &described,
                ),
                t("Merge stack"),
            ),
            StackAction::AutoMerge => (
                t_with(
                    "{count, plural, one {Auto-merge {count} {term, select, mr {merge request} cr {change request} other {pull request}}?} other {Auto-merge {count} {term, select, mr {merge requests} cr {change requests} other {pull requests}}?}}",
                    &counted,
                ),
                t_with(
                    "Merge #{number} and its unmerged layers below into {base} using {method} once every one of them meets the requirements on {host}. This may happen immediately.",
                    &described,
                ),
                t("Enable auto-merge"),
            ),
            StackAction::Rebase => (
                t_with(
                    "{count, plural, one {Rebase {count} {term, select, mr {merge request} cr {change request} other {pull request}}?} other {Rebase {count} {term, select, mr {merge requests} cr {change requests} other {pull requests}}?}}",
                    &counted,
                ),
                t_with(
                    "Rebase the remote branches from bottom to top onto {base}. This rewrites branch history and may restart checks. If a layer fails, earlier updates remain.",
                    &[("base", &stack.base)],
                ),
                t("Rebase stack"),
            ),
        };
        let view = cx.entity().downgrade();
        let dialog = cx.new(|cx| StackConfirm {
            title: title.into(),
            description: description.into(),
            confirm,
            layers,
            on_confirm: Rc::new(move |_, cx| {
                let _ = view.update(cx, |this, cx| this.run_stack(action, cx));
            }),
            focus: cx.focus_handle(),
        });
        let focus = dialog.read(cx).focus.clone();
        crate::ui::details::overlay::open(dialog.into(), &focus, window, cx);
        cx.notify();
    }

    fn run_stack(&mut self, action: StackAction, cx: &mut Context<Self>) {
        let (Some(detail), Some(stack)) = (self.detail(cx), self.stack(cx)) else { return };
        if self.stack_pending {
            return;
        }
        let merging = action != StackAction::Rebase;
        let (position, merge_layers) = self.stack_merge_layers(&stack);
        let unmerged: Vec<&Layer> = stack.layers.iter().filter(|l| l.state != "merged").collect();
        let target = if merging { position.checked_sub(1).and_then(|i| stack.layers.get(i)) } else { stack.layers.last() };
        let Some(target) = target.filter(|t| t.head_sha.is_some()) else { return };
        let heads: Vec<Value> = (if merging { merge_layers } else { unmerged })
            .iter()
            .filter_map(|l| l.head_sha.as_ref().map(|sha| json!({"number": l.number, "headSha": sha})))
            .collect();
        let mut input = self.reference.with(json!({
            "number": target.number,
            "stackNumber": stack.number,
            "expectedStackHeads": heads,
            "action": action.action(),
        }));
        if merging {
            input["mergeMethod"] = json!(self.merge_method(&detail, cx));
        } else {
            input["updateMethod"] = json!("rebase");
        }
        if action != StackAction::Rebase
            && let Some(head) = self.shown_head(&detail)
        {
            input["expectedHeadSha"] = json!(head);
        }
        self.stack_pending = true;
        let loading = self.stores.show_toast(
            Toast::loading(match action {
                StackAction::Merge => t("Merging stack..."),
                StackAction::AutoMerge => t("Enabling stack auto-merge..."),
                StackAction::Rebase => t("Rebasing stack..."),
            })
            .sticky(),
            cx,
        );
        let host = crate::model::pull_requests::provider_name(&detail.provider).to_owned();
        let number = self.reference.number;
        let view = cx.entity().downgrade();
        super::store::call(
            "pullRequests.runAction",
            input,
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.stack_pending = false;
                    this.stores.close_toast(loading, cx);
                    let toast = match result {
                        Err(error) => Toast::error(match action {
                            StackAction::Merge => t("Could not merge the stack"),
                            StackAction::AutoMerge => t("Could not enable stack auto-merge"),
                            StackAction::Rebase => t("Could not rebase the stack"),
                        })
                        .description(super::store::readable_failure(
                            &error,
                            &if merging {
                                t("The host refused the merge. Check that you have write access, that the checks it requires have passed, and that the branch is not conflicting.")
                            } else {
                                t("The host refused the rebase. A rebase stops at the first commit that does not apply cleanly.")
                            },
                        )),
                        Ok(_) => match action {
                            StackAction::Merge => Toast::success(t("Stack merge request completed"))
                                .description(t_with("{host} merged the stack or added it to its merge queue.", &[("host", &host)])),
                            StackAction::AutoMerge => Toast::success(t("Stack auto-merge enabled")).description(t_with(
                                "{host} merges the stack through #{number} once its requirements are met.",
                                &[("host", &host), ("number", &crate::i18n::number(number))],
                            )),
                            StackAction::Rebase => Toast::success(t("Stack rebased")),
                        },
                    };
                    this.stores.show_toast(toast, cx);
                    this.refresh(cx);
                    let reference = this.reference.clone();
                    this.store.update(cx, |store, cx| store.load_stack(&reference, cx));
                });
            },
            cx,
        );
        cx.notify();
    }

    fn cancel_stack_auto_merge(&mut self, cx: &mut Context<Self>) {
        let Some(stack) = self.stack(cx) else { return };
        self.menus.close();
        self.stack_pending = true;
        let view = cx.entity().downgrade();
        super::store::call(
            "pullRequests.runAction",
            self.reference.with(json!({"stackNumber": stack.number, "action": "disable-auto-merge"})),
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.stack_pending = false;
                    if let Err(error) = result {
                        this.stores.show_toast(
                            Toast::error(t("Could not cancel stack auto-merge")).description(super::store::readable_failure(
                                &error,
                                &t("The host refused to cancel auto-merge. Refresh and try again."),
                            )),
                            cx,
                        );
                    }
                    this.refresh(cx);
                });
            },
            cx,
        );
        cx.notify();
    }
}

/// `PullRequestStackLayerContent`: the layer's state glyph, title, number and state.
fn layer_content(layer: &Layer, compact: bool, cx: &App) -> Vec<AnyElement> {
    let theme = cx.theme();
    let key = model::state_key(&layer.state, layer.is_draft);
    let (icon, tone) = parts::state_glyph(key, cx);
    let title = if layer.title.is_empty() { layer.head_branch.clone() } else { layer.title.clone() };
    let sub = if compact {
        format!("#{} · {}", layer.number, model::state_label(key))
    } else {
        format!("#{} · {} · {}", layer.number, layer.head_branch, model::state_label(key))
    };
    vec![
        icon.size(px(16.)).flex_none().text_color(tone).into_any_element(),
        v_flex()
            .flex_1()
            .min_w_0()
            .child(div().truncate().child(title))
            .child(div().truncate().tw_xs().font_weight(FontWeight::NORMAL).text_color(theme.muted_foreground).child(sub))
            .into_any_element(),
    ]
}

/// The stack confirmation: what the action does and the layers it covers.
struct StackConfirm {
    title: SharedString,
    description: SharedString,
    confirm: String,
    layers: Vec<Layer>,
    on_confirm: dialog::Handler,
    focus: FocusHandle,
}

impl Render for StackConfirm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let close = |window: &mut Window, cx: &mut App| crate::ui::details::overlay::close(window, cx);
        let on_confirm = self.on_confirm.clone();
        dialog::overlay("stack-confirm", cx)
            .track_focus(&self.focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    close(window, cx);
                }
            })
            .on_click(move |_, window, cx| close(window, cx))
            .child(
                dialog::popup("stack-confirm-popup", 448., cx)
                    .child(dialog::header(self.title.clone(), Some(self.description.clone()), cx))
                    .child(
                        v_flex()
                            .id("stack-confirm-layers")
                            .px_6()
                            .pb_4()
                            .max_h(px(192.))
                            .overflow_y_scroll()
                            .gap_1()
                            .tw_sm()
                            .children(self.layers.iter().map(|layer| {
                                h_flex()
                                    .gap_2()
                                    .rounded(px(6.))
                                    .bg(theme.muted.opacity(0.5))
                                    .px_3()
                                    .py_2()
                                    .children(layer_content(layer, true, cx))
                            })),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(dialog::button("stack-confirm-cancel", None, t_jsx("Cancel"), Variant::Outline, cx).on_click(move |_, window, cx| close(window, cx)))
                            .child(
                                dialog::button("stack-confirm-accept", None, self.confirm.clone(), Variant::Primary, cx).on_click(move |_, window, cx| {
                                    close(window, cx);
                                    on_confirm(window, cx);
                                }),
                            ),
                    ),
            )
    }
}
