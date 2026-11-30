//! The right panel's Diff surface (`DiffPanel.tsx` in `DiffPanelShell` embedded mode): the
//! toolbar (scope, comparison target, totals, refresh, expand all, stacked/split, wrap,
//! whitespace, file tree) over the folder's files, each a 32px header that expands into its
//! hunks. Virtualized so a large diff lays out only the visible lines.

use super::right_panel::{MenuState, dropdown};
use super::widgets::{Typography, lucide, tip};
use crate::model::diff::{Change, DiffLine, FileStat, pair_lines};
use crate::state::Stores;
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::json;
use std::rc::Rc;

/// `diffHeaderHeight`, and a code line at the default `--diffs-font-size`.
const HEADER_HEIGHT: f32 = 32.;
const LINE_HEIGHT: f32 = 20.;
const CODE_SIZE: f32 = 12.;
/// `@max-[20rem]/diff-refs`: below this the refs show as "vs" and the target alone.
const REFS_NARROW: f32 = 320.;
/// The toolbar's end group: totals, refresh, expand, the layout pair and three toggles.
const END_GROUP: f32 = 34. + 28. + 28. + 70. + 28. * 3. + 4. * 6.;
const TREE_WIDTH: f32 = 220.;

/// Expands or collapses a file by its path.
pub(crate) type Toggle = Rc<dyn Fn(&str, &mut App)>;

pub struct DiffView {
    stores: Stores,
    lines: Rc<Vec<DiffLine>>,
    list: ListState,
    /// `wordWrapOverride ?? settings.wordWrap`.
    wrap: Option<bool>,
    tree_open: bool,
    scope_menu: MenuState,
    base_menu: MenuState,
    _subscriptions: Vec<Subscription>,
}

impl DiffView {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let subscriptions = vec![
            cx.observe(&stores.diff, |this, _, cx| this.rebuild(cx)),
            cx.observe(&stores.prefs, |this, _, cx| this.rebuild(cx)),
        ];
        // `diffIgnoreWhitespace` seeds the toggle; the toggle itself lasts for the session.
        let ignore =
            super::settings::client_value(&stores.prefs.read(cx).prefs, "diffIgnoreWhitespace")
                .as_bool()
                .unwrap_or(true);
        stores.diff.update(cx, |diff, cx| {
            let uncommitted = diff.uncommitted;
            diff.set_options(uncommitted, !ignore, cx)
        });
        let mut this = Self {
            stores,
            lines: Rc::default(),
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            wrap: None,
            tree_open: false,
            scope_menu: MenuState::default(),
            base_menu: MenuState::default(),
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }

    fn split(&self, cx: &App) -> bool {
        super::settings::client_value(&self.stores.prefs.read(cx).prefs, "diffLayout")
            == json!("split")
    }

    fn wrap(&self, cx: &App) -> bool {
        self.wrap.unwrap_or_else(|| {
            super::settings::client_value(&self.stores.prefs.read(cx).prefs, "wordWrap")
                .as_bool()
                .unwrap_or(true)
        })
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let diff = self.stores.diff.read(cx);
        let unified = diff
            .preview
            .as_ref()
            .map(|p| p.lines(&diff.expanded))
            .unwrap_or_default();
        let lines = if self.split(cx) {
            pair_lines(&unified)
        } else {
            unified
        };
        if *self.lines != lines {
            self.lines = Rc::new(lines);
            self.list.reset(self.lines.len());
        }
        cx.notify();
    }

    fn set_layout(&mut self, split: bool, cx: &mut Context<Self>) {
        let value = if split { "split" } else { "stacked" };
        self.stores.prefs.update(cx, |prefs, cx| {
            prefs.update(
                |p| {
                    p.client.insert("diffLayout".into(), json!(value));
                },
                cx,
            )
        });
    }

    fn set_options(
        &mut self,
        uncommitted: Option<bool>,
        show_whitespace: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.stores.diff.update(cx, |diff, cx| {
            let uncommitted = uncommitted.unwrap_or(diff.uncommitted);
            let show = show_whitespace.unwrap_or(diff.show_whitespace);
            diff.set_options(uncommitted, show, cx)
        });
    }

    /// `DiffPanel`'s file header: expand chevron, change mark, path, copy, and the counts.
    /// One file's header; `toggle` expands or collapses it by path. The pull request panel's
    /// Code tab draws its files with this too.
    pub(crate) fn render_file(
        file: &FileStat,
        index: usize,
        expanded: bool,
        toggle: Toggle,
        cx: &mut App,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let path = file.path.clone();
        let toggle_path = path.clone();
        let copy_path = path.clone();
        let (mark, mark_color) = match file.change {
            Change::Added => (Lucide::SquarePlus, extra.success_foreground),
            Change::Deleted => (Lucide::SquareMinus, extra.error_foreground),
            Change::Renamed => (Lucide::SquareArrowRight, extra.info_foreground),
            Change::Modified => (Lucide::SquareDot, extra.info_foreground),
        };
        let hover = theme.foreground.opacity(0.24);
        let accent = theme.accent;
        let counts = |value: u64, sign: &str, color: Hsla| {
            div()
                .min_w(px(30.))
                .text_right()
                .font_family(theme.mono_font_family.clone())
                .tw(11., 12.)
                .text_color(color)
                .child(format!("{sign}{value}"))
        };
        h_flex()
            .id(("diff-file", index))
            .debug_selector(|| format!("diff-file-{index}"))
            .group(SharedString::from(format!("diff-file-{index}")))
            .w_full()
            .h(px(HEADER_HEIGHT))
            .border_l(px(3.))
            .border_color(transparent_black())
            .pl(px(5.))
            .pr_3()
            .gap_1()
            .bg(theme.background)
            .tw(12., 16.)
            .cursor_pointer()
            .hover(move |d| d.border_color(hover))
            .child(
                div()
                    .id(("diff-file-toggle", index))
                    .size(px(20.))
                    .ml(px(-2.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .hover(move |d| d.bg(accent))
                    .tooltip(tip(format!(
                        "{} {}",
                        if expanded { "Collapse" } else { "Expand" },
                        file.path.rsplit('/').next().unwrap_or(&file.path)
                    )))
                    .child(
                        lucide(if expanded {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .size(px(16.))
                        .text_color(theme.muted_foreground.opacity(0.8)),
                    ),
            )
            .child(
                lucide(mark)
                    .size(px(16.))
                    .ml_1()
                    .flex_none()
                    .text_color(mark_color),
            )
            .child(
                div()
                    .ml_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.foreground)
                    .child(file.path.clone()),
            )
            .child(
                div()
                    .id(("diff-copy-path", index))
                    .size(px(20.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .hover(move |d| d.bg(accent))
                    .tooltip(tip("Copy file path"))
                    .child(
                        lucide(Lucide::Copy)
                            .size(px(12.))
                            .text_color(theme.muted_foreground),
                    )
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                    }),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(9.))
                    .child(counts(file.additions, "+", extra.success_foreground))
                    .child(counts(file.deletions, "-", extra.error_foreground)),
            )
            .on_click(move |_, _, cx| toggle(&toggle_path, cx))
            .into_any_element()
    }

    /// One display line; a file line's header reads its stats from `file`.
    pub(crate) fn render_line(
        line: &DiffLine,
        index: usize,
        wrap: bool,
        file: &dyn Fn(usize, &App) -> Option<FileStat>,
        toggle: Toggle,
        cx: &mut App,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let mono = theme.mono_font_family.clone();
        let added = extra.success_foreground.opacity(0.12);
        let removed = extra.error_foreground.opacity(0.12);
        let half = |text: Option<String>, bg: Option<Hsla>, fg: Hsla, marker: &'static str| {
            h_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .px_3()
                .gap_2()
                .when_some(bg, |d, bg| d.bg(bg))
                .text_color(fg)
                .child(
                    div()
                        .w(px(10.))
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(marker),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .map(|d| {
                            if wrap {
                                d
                            } else {
                                d.whitespace_nowrap().overflow_hidden()
                            }
                        })
                        .child(text.unwrap_or_default()),
                )
        };
        let row = |child: AnyElement| {
            h_flex()
                .w_full()
                .items_stretch()
                .font_family(mono.clone())
                .tw(CODE_SIZE, LINE_HEIGHT)
                .child(child)
                .into_any_element()
        };
        match line {
            DiffLine::File {
                index: file_index,
                expanded,
            } => {
                match file(*file_index, cx) {
                    Some(file) => Self::render_file(&file, index, *expanded, toggle, cx),
                    None => div().into_any_element(),
                }
            }
            DiffLine::Hunk(text) => h_flex()
                .w_full()
                .h(px(24.))
                .px_3()
                .bg(theme.background.blend(theme.foreground.opacity(0.03)))
                .tw(11., 16.)
                .text_color(theme.foreground.opacity(0.5))
                .child(div().truncate().child(text.clone()))
                .into_any_element(),
            DiffLine::Added(text) => {
                row(half(Some(text.clone()), Some(added), theme.foreground, "+").into_any_element())
            }
            DiffLine::Removed(text) => {
                row(
                    half(Some(text.clone()), Some(removed), theme.foreground, "-")
                        .into_any_element(),
                )
            }
            DiffLine::Context(text) => {
                row(
                    half(Some(text.clone()), None, theme.foreground.opacity(0.85), "")
                        .into_any_element(),
                )
            }
            DiffLine::Note(text) => div()
                .w_full()
                .px_3()
                .py(px(6.))
                .tw_2xs()
                .text_color(theme.muted_foreground)
                .child(text.clone())
                .into_any_element(),
            DiffLine::Pair { old, new, context } => {
                let (old_bg, new_bg, fg) = if *context {
                    (None, None, theme.foreground.opacity(0.85))
                } else {
                    (
                        old.as_ref().map(|_| removed),
                        new.as_ref().map(|_| added),
                        theme.foreground,
                    )
                };
                let old_marker = if *context || old.is_none() { "" } else { "-" };
                let new_marker = if *context || new.is_none() { "" } else { "+" };
                row(h_flex()
                    .w_full()
                    .items_stretch()
                    .child(half(old.clone(), old_bg, fg, old_marker))
                    .child(div().w(px(1.)).flex_none().bg(theme.border))
                    .child(half(new.clone(), new_bg, fg, new_marker))
                    .into_any_element())
            }
        }
    }

    /// `Button` xs: the scope menu's secondary trigger and the target's ghost-muted one.
    fn menu_trigger(
        id: &'static str,
        label: String,
        secondary: bool,
        open: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (accent, fg) = (theme.accent, theme.foreground);
        let base = if secondary {
            div()
                .bg(theme.secondary)
                .text_color(theme.secondary_foreground)
        } else {
            div().text_color(theme.muted_foreground)
        };
        base.id(id)
            .debug_selector(|| id.into())
            .h(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .pl_2()
            .pr(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .when(open && !secondary, |d| d.bg(accent).text_color(fg))
            .map(|d| {
                if secondary {
                    let hover = theme.secondary.opacity(0.9);
                    d.hover(move |s| s.bg(hover))
                } else {
                    d.hover(move |s| s.bg(accent).text_color(fg))
                }
            })
            .child(div().min_w_0().truncate().child(label))
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(14.))
                    .flex_none()
                    .opacity(0.7),
            )
    }

    fn render_toolbar(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let diff = self.stores.diff.read(cx);
        let preview = diff.preview.as_ref();
        let (adds, dels) = preview.map(|p| p.totals()).unwrap_or((0, 0));
        let has_files = preview.is_some_and(|p| !p.files.is_empty());
        let all_collapsed = diff.all_collapsed();
        let uncommitted = diff.uncommitted;
        let show_whitespace = diff.show_whitespace;
        let head = preview
            .and_then(|p| p.head_ref.clone())
            .or_else(|| {
                self.stores
                    .streams
                    .read(cx)
                    .items
                    .get("vcs-status")
                    .and_then(|s| s.pointer("/local/refName"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "HEAD".into());
        let split = self.split(cx);
        let wrap = self.wrap(cx);
        let scope_label = if uncommitted {
            "Uncommitted"
        } else {
            "Changes"
        };

        let scope = {
            let open = self.scope_menu.open;
            let trigger = Self::menu_trigger("diff-scope", scope_label.into(), true, open, cx)
                .tooltip(tip(format!("Diff scope: {scope_label}")))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.scope_menu.toggle();
                    cx.notify();
                }));
            let menu =
                open.then(|| {
                    let item =
                        |id: &'static str,
                         label: &'static str,
                         checked: bool,
                         enabled: bool,
                         choose: Option<bool>,
                         cx: &mut Context<Self>| {
                            super::popup::item(id, cx)
                                .when(!enabled, |d| d.opacity(0.64).cursor_default())
                                .child(div().w(px(16.)).flex_none().when(checked, |d| {
                                    d.child(lucide(Lucide::Check).size(px(16.)))
                                }))
                                .child(label)
                                .when_some(choose, |d, uncommitted| {
                                    d.on_click(cx.listener(move |this, _, _, cx| {
                                        this.scope_menu.dismiss();
                                        this.set_options(Some(uncommitted), None, cx);
                                        cx.notify();
                                    }))
                                })
                        };
                    let menu = super::popup::menu(cx)
                        .child(item(
                            "scope-changes",
                            "Changes",
                            !uncommitted,
                            true,
                            Some(false),
                            cx,
                        ))
                        .child(item(
                            "scope-uncommitted",
                            "Uncommitted",
                            uncommitted,
                            true,
                            Some(true),
                            cx,
                        ))
                        .child(item("scope-latest", "Latest turn", false, false, None, cx))
                        .child(
                            super::popup::item("scope-turn", cx)
                                .opacity(0.64)
                                .cursor_default()
                                .child(div().w(px(16.)).flex_none())
                                .child("Turn")
                                .child(
                                    lucide(Lucide::ChevronRight)
                                        .size(px(16.))
                                        .ml_auto()
                                        .text_color(theme.muted_foreground),
                                ),
                        );
                    let view = cx.entity().downgrade();
                    dropdown("diff-scope-menu", 28., false, menu, move |_, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.scope_menu.dismiss();
                            cx.notify();
                        });
                    })
                });
            div().relative().flex_none().child(trigger).children(menu)
        };

        let target = {
            let open = self.base_menu.open;
            let trigger = Self::menu_trigger("diff-base", "Automatic".into(), false, open, cx)
                .tooltip(tip("Change comparison target. Currently Automatic"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.base_menu.toggle();
                    cx.notify();
                }));
            let menu = open.then(|| {
                let menu = super::popup::menu(cx).w(px(288.)).child(
                    super::popup::item("base-automatic", cx)
                        .child(
                            div()
                                .w(px(16.))
                                .flex_none()
                                .child(lucide(Lucide::Check).size(px(16.))),
                        )
                        .child("Automatic")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.base_menu.dismiss();
                            cx.notify();
                        })),
                );
                let view = cx.entity().downgrade();
                dropdown("diff-base-menu", 28., false, menu, move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.base_menu.dismiss();
                        cx.notify();
                    });
                })
            });
            div().relative().flex_none().child(trigger).children(menu)
        };

        // The left group's room: the panel less its padding, the end group and the gap.
        let refs_room = width - 16. - 8. - END_GROUP - 83. - 12.;
        let refs = h_flex()
            .id("diff-refs")
            .min_w_0()
            .gap_2()
            .overflow_hidden()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .tooltip(tip(format!("{head} → Automatic")))
            .map(|d| {
                if refs_room < REFS_NARROW {
                    d.child(
                        div()
                            .id("vs")
                            .debug_selector(|| "vs".into())
                            .flex_none()
                            .child("vs"),
                    )
                } else {
                    d.child(
                        div()
                            .min_w_0()
                            .max_w(px(192.))
                            .truncate()
                            .child(head.clone()),
                    )
                    .child(
                        lucide(Lucide::ArrowRight)
                            .size(px(14.))
                            .flex_none()
                            .opacity(0.7),
                    )
                }
            })
            .child(target);

        let accent = theme.accent;
        let ghost = |id: &'static str, icon: Lucide, cx: &App| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(move |d| d.bg(accent))
                .child(
                    lucide(icon)
                        .size(px(14.))
                        .text_color(theme::extra(cx).icon_muted),
                )
        };
        let toggle = |id: &'static str, icon: Lucide, pressed: bool, fg: Hsla| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .when(pressed, |d| d.bg(accent))
                .hover(move |d| d.bg(accent))
                .child(lucide(icon).size(px(14.)).text_color(fg.opacity(0.8)))
        };
        let segment = |id: &'static str, icon: Lucide, active: bool, label: &'static str| {
            let background = theme.background;
            let hover = theme.background.opacity(0.55);
            let fg = theme.foreground;
            div()
                .id(id)
                .debug_selector(|| id.into())
                .h(px(24.))
                .w(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(if active { fg } else { theme.muted_foreground })
                .map(|d| {
                    if active {
                        d.bg(background).shadow_xs()
                    } else {
                        d.hover(move |s| s.bg(hover).text_color(fg))
                    }
                })
                .tooltip(tip(label))
                .child(lucide(icon).size(px(14.)).opacity(0.8))
        };
        let end = h_flex()
            .flex_none()
            .gap_1()
            .when(has_files, |d| {
                d.child(
                    h_flex()
                        .mr_1()
                        .gap_1()
                        .font_family(theme.mono_font_family.clone())
                        .tw(11., 16.)
                        .child(
                            div()
                                .text_color(extra.success_foreground)
                                .child(format!("+{adds}")),
                        )
                        .child(
                            div()
                                .text_color(extra.error_foreground)
                                .child(format!("-{dels}")),
                        ),
                )
            })
            .child(
                ghost("diff-refresh", Lucide::RefreshCw, cx)
                    .tooltip(tip("Refresh diff"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stores.diff.update(cx, |diff, cx| diff.refresh(cx))
                    })),
            )
            .when(has_files, |d| {
                d.child(
                    ghost(
                        "diff-expand-all",
                        if all_collapsed {
                            Lucide::ChevronsUpDown
                        } else {
                            Lucide::ChevronsDownUp
                        },
                        cx,
                    )
                    .tooltip(tip(if all_collapsed {
                        "Expand all files"
                    } else {
                        "Collapse all files"
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stores.diff.update(cx, |diff, cx| diff.toggle_all(cx))
                    })),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .h(px(28.))
                    .p(px(2.))
                    .gap(px(2.))
                    .rounded(px(8.))
                    .bg(theme.input.opacity(0.4))
                    .child(
                        segment("diff-stacked", Lucide::Rows3, !split, "Stacked diff view")
                            .on_click(cx.listener(|this, _, _, cx| this.set_layout(false, cx))),
                    )
                    .child(
                        segment("diff-split", Lucide::Columns2, split, "Split diff view")
                            .on_click(cx.listener(|this, _, _, cx| this.set_layout(true, cx))),
                    ),
            )
            .child(
                toggle("diff-wrap", Lucide::TextWrap, wrap, theme.foreground)
                    .tooltip(tip(if wrap {
                        "Disable line wrapping"
                    } else {
                        "Enable line wrapping"
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.wrap = Some(!wrap);
                        this.list.reset(this.lines.len());
                        cx.notify();
                    })),
            )
            .child(
                toggle(
                    "diff-whitespace",
                    Lucide::Pilcrow,
                    !show_whitespace,
                    theme.foreground,
                )
                .tooltip(tip(if show_whitespace {
                    "Hide whitespace changes"
                } else {
                    "Show whitespace changes"
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_options(None, Some(!show_whitespace), cx)
                })),
            )
            .when(has_files, |d| {
                d.child(
                    toggle(
                        "diff-file-tree",
                        Lucide::FolderTree,
                        self.tree_open,
                        theme.foreground,
                    )
                    .tooltip(tip(if self.tree_open {
                        "Hide file tree"
                    } else {
                        "Show file tree"
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tree_open = !this.tree_open;
                        cx.notify();
                    })),
                )
            });
        h_flex()
            .h(px(28.))
            .mb_3()
            .flex_none()
            .px_2()
            .gap_2()
            .justify_between()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .overflow_hidden()
                    .child(scope)
                    .child(refs),
            )
            .child(end)
            .into_any_element()
    }

    /// `DiffFileTree`: the changed files; a click opens and scrolls to one.
    fn render_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let files: Vec<FileStat> = self
            .stores
            .diff
            .read(cx)
            .preview
            .as_ref()
            .map(|p| p.files.clone())
            .unwrap_or_default();
        let hover = theme.foreground.opacity(0.07);
        let rows: Vec<AnyElement> = files
            .into_iter()
            .enumerate()
            .map(|(index, file)| {
                let path = file.path.clone();
                h_flex()
                    .id(("diff-tree-file", index))
                    .h(px(24.))
                    .mx_2()
                    .px(px(6.))
                    .gap(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .tw(12., 18.)
                    .hover(move |d| d.bg(hover))
                    .child(super::file_icon::file_icon(&file.path, false, cx))
                    .child(
                        div().flex_1().min_w_0().truncate().child(
                            file.path
                                .rsplit('/')
                                .next()
                                .unwrap_or(&file.path)
                                .to_owned(),
                        ),
                    )
                    .tooltip(tip(file.path.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.reveal(&path, cx)))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("diff-tree")
            .w(px(TREE_WIDTH))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(theme.border.opacity(0.6))
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    }

    fn reveal(&mut self, path: &str, cx: &mut Context<Self>) {
        self.stores.diff.update(cx, |diff, cx| {
            if !diff.expanded.contains(path) {
                diff.toggle(path, cx);
            }
        });
        self.rebuild(cx);
        let index = self.lines.iter().position(|line| match line {
            DiffLine::File { index, .. } => self
                .stores
                .diff
                .read(cx)
                .preview
                .as_ref()
                .and_then(|p| p.files.get(*index))
                .is_some_and(|f| f.path == path),
            _ => false,
        });
        if let Some(index) = index {
            self.list.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
        }
        cx.notify();
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::debug::render("diff");
        let theme = cx.theme().clone();
        let diff = self.stores.diff.read(cx);
        let files = diff.preview.as_ref().map(|p| p.files.len()).unwrap_or(0);
        let loading = diff.loading && diff.preview.is_none();
        let no_folder = diff.cwd.is_none();
        let width = super::right_panel::inline_width(&self.stores, window, cx).max(360.);
        let message = |text: &'static str| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px_5()
                .text_center()
                .tw_xs()
                .text_color(theme.muted_foreground.opacity(0.7))
                .child(text)
                .into_any_element()
        };
        let body: AnyElement = if no_folder {
            message("Select a thread to inspect turn diffs.")
        } else if loading {
            message("Loading changes…")
        } else if files == 0 {
            message("No changes")
        } else {
            let lines = self.lines.clone();
            let stores = self.stores.clone();
            let wrap = self.wrap(cx);
            let toggle: Toggle = {
                let stores = stores.clone();
                Rc::new(move |path: &str, cx: &mut App| {
                    stores.diff.update(cx, |diff, cx| diff.toggle(path, cx))
                })
            };
            let file = move |index: usize, cx: &App| {
                stores
                    .diff
                    .read(cx)
                    .preview
                    .as_ref()
                    .and_then(|p| p.files.get(index))
                    .cloned()
            };
            let list = list(self.list.clone(), move |index, _, cx| {
                Self::render_line(&lines[index], index, wrap, &file, toggle.clone(), cx)
            })
            .flex_1()
            .min_h_0()
            .size_full();
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(list)
                        .child(super::widgets::scrollbar("diff-scrollbar", &self.list, cx)),
                )
                .when(self.tree_open, |d| d.child(self.render_tree(cx)))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .min_h_0()
            .bg(theme.background)
            .child(self.render_toolbar(width, cx))
            .child(body)
    }
}
