//! Appearance's "Thread details" and "Sidebar thread rows" rows (`ThreadDetailsItemsRow.tsx`,
//! `SidebarRowLayoutRow.tsx`): the card items menu, and the dialog that arranges what sidebar
//! cards show on each line.

use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::kit;
use super::{SettingsView, set_client};
use crate::model::row_layout::{self, Form, Item, Layout, Line, Token};
use crate::state::Stores;
use crate::ui::details::{blocks, items};
use crate::ui::details::overlay;
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, project_badge, provider_logo, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

fn current_layout(stores: &Stores, cx: &App) -> Layout {
    row_layout::resolve(
        stores
            .prefs
            .read(cx)
            .prefs
            .client
            .get("sidebarRowLayout")
            .unwrap_or(&Value::Null),
    )
}

fn save(stores: &Stores, layout: &Layout, cx: &mut App) {
    set_client(stores, "sidebarRowLayout", row_layout::stored(layout), cx);
}

impl SettingsView {
    /// `ThreadDetailsItemsRow`: the card's right-click list, opened from Settings.
    pub(super) fn thread_details_items_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let settings = items::Settings::read(&self.stores.prefs.read(cx).prefs);
        let visibility = settings.visibility();
        let enabled = items::Item::ALL
            .iter()
            .filter(|item| visibility.shows(**item))
            .count();
        let total = items::Item::ALL.len();
        let resettable = !(visibility.is_default() && settings.order().is_default());
        let reset = self.stores.clone();
        let trigger = kit::outline_button("thread-details-items", None, "", true, cx)
            .w(px(160.))
            .justify_between()
            .child(crate::i18n::t_text(
                "{1} of {2} on",
                &[&enabled.to_string(), &total.to_string()],
                None,
            ))
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(16.))
                    .text_color(theme.muted_foreground),
            );
        let stores = self.stores.clone();
        let menu = Popover::new("thread-details-items-menu")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(popup::trigger(trigger).tooltip(t_with(
                "Thread details: {enabled} of {total} on",
                &[("enabled", &crate::i18n::number(enabled)), ("total", &crate::i18n::number(total))],
            )))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let focus = cx.focus_handle();
                blocks::menu(
                    &stores,
                    &focus,
                    move |window, cx| popover.update(cx, |state, cx| state.dismiss(window, cx)),
                    cx,
                )
            });
        kit::row("thread-details-items", t("Thread details"))
            .desc(t("Choose what the thread details card shows. On the card, right-click for this list or drag an item to move it."))
            .reset(resettable, move |_, cx| {
                reset.prefs.update(cx, |prefs, cx| prefs.update(items::reset, cx))
            })
            .control(menu)
            .into_any_element()
    }

    /// `SidebarRowLayoutRow`.
    pub(super) fn sidebar_row_layout_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let layout = current_layout(&self.stores, cx);
        let default = row_layout::is_default(&layout);
        let reset = self.stores.clone();
        kit::row("sidebar-row-layout", t("Sidebar thread rows"))
            .desc(t("Choose what sidebar thread cards show, and where."))
            .reset(!default, move |_, cx| {
                save(&reset, &row_layout::resolve(&Value::Null), cx)
            })
            .control(
                kit::outline_button("sidebar-row-layout-customize", None, "", true, cx)
                    .w(px(160.))
                    .justify_center()
                    .child(jsx("Customize"))
                    .on_click(|_, window, cx| open(window, cx)),
            )
            .into_any_element()
    }
}

fn open(window: &mut Window, cx: &mut App) {
    let dialog = cx.new(|cx| LayoutDialog {
        stores: Stores::get(cx),
        focus: cx.focus_handle(),
        drag: None,
        target: None,
        bounds: Rc::default(),
        several: None,
        seed: 0,
        selected: None,
        width: None,
    });
    let focus = dialog.read(cx).focus.clone();
    overlay::open(dialog.into(), &focus, window, cx);
}

/// A chip being dragged (`DragOverlay`).
#[derive(Clone)]
struct ChipDrag {
    key: String,
    label: SharedString,
}

struct ChipGhost(SharedString);

impl Render for ChipGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .h(px(28.))
            .px_2()
            .gap(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_md()
            .tw_xs()
            .text_color(theme.foreground)
            .child(lucide(Lucide::GripVertical).size(px(12.)).text_color(theme.muted_foreground.opacity(0.5)))
            .child(self.0.clone())
    }
}

/// Where each lane and chip was laid out, for finding the drop spot.
#[derive(Default)]
struct Geometry {
    lanes: HashMap<Line, Bounds<Pixels>>,
    chips: Vec<(String, Line, Bounds<Pixels>)>,
}

pub struct LayoutDialog {
    stores: Stores,
    focus: FocusHandle,
    drag: Option<String>,
    target: Option<(Line, usize)>,
    bounds: Rc<RefCell<Geometry>>,
    /// The preview's "One environment" / "Multiple environments" choice.
    several: Option<bool>,
    seed: u32,
    selected: Option<usize>,
    width: Option<f32>,
}

impl LayoutDialog {
    /// `dropTargetAt`: the lane under the pointer, and how many of its other chips come before.
    fn target_at(&self, key: &str, item: Item, position: Point<Pixels>) -> Option<(Line, usize)> {
        let geometry = self.bounds.borrow();
        let (line, _) = geometry.lanes.iter().find(|(_, rect)| {
            position.y >= rect.top() - px(4.) && position.y <= rect.bottom() + px(4.)
        })?;
        if *line == Line::Hidden && item == Item::Title {
            return None;
        }
        let index = geometry
            .chips
            .iter()
            .filter(|(chip_key, chip_line, rect)| {
                chip_line == line
                    && chip_key != key
                    && (rect.bottom() < position.y
                        || (rect.top() <= position.y && rect.left() + rect.size.width / 2. < position.x))
            })
            .count();
        Some((*line, index))
    }

    fn render_chip(&self, token: &Token, line: Line, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let dragging = self.drag.as_deref() == Some(token.key.as_str());
        let recorder = {
            let bounds = self.bounds.clone();
            let key = token.key.clone();
            canvas(
                move |b, _, _| bounds.borrow_mut().chips.push((key, line, b)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        };
        let label: SharedString = item_label(token.item).into();
        let drag = ChipDrag {
            key: token.key.clone(),
            label: label.clone(),
        };
        let item = token.item;
        let key = token.key.clone();
        let chip = h_flex()
            .id(SharedString::from(format!("layout-chip-{}", token.key)))
            .relative()
            .h(px(28.))
            .gap(px(6.))
            .rounded(px(6.))
            .cursor_grab()
            .tw_xs()
            .text_color(theme.foreground)
            .child(recorder)
            .on_drag(drag, |drag, _, _, cx| cx.new(|_| ChipGhost(drag.label.clone())))
            .on_drag_move::<ChipDrag>(cx.listener(move |this, event: &DragMoveEvent<ChipDrag>, _, cx| {
                if event.drag(cx).key != key {
                    return;
                }
                let target = this.target_at(&key, item, event.event.position);
                if this.drag.as_deref() != Some(key.as_str()) || this.target != target {
                    this.drag = Some(key.clone());
                    this.target = target;
                    cx.notify();
                }
            }));
        if token.item == Item::Spacer {
            return chip
                .flex_1()
                .min_w(px(64.))
                .justify_center()
                .border_1()
                .border_dashed()
                .border_color(theme.muted_foreground.opacity(0.35))
                .text_color(theme.muted_foreground.opacity(0.6))
                .when(dragging, |d| d.opacity(0.4))
                .child("space")
                .into_any_element();
        }
        let face = h_flex()
            .min_w_0()
            .gap(px(6.))
            .child(
                lucide(Lucide::GripVertical)
                    .size(px(12.))
                    .flex_none()
                    .text_color(theme.muted_foreground.opacity(0.5)),
            )
            .child(item_icon(token.item).size(px(14.)).flex_none().text_color(theme.muted_foreground))
            .child(div().min_w_0().truncate().child(label.clone()))
            .children(token.form.map(|form| {
                div()
                    .flex_none()
                    .text_color(theme.muted_foreground.opacity(0.7))
                    .child(form_label(form))
            }));
        let chip = chip.tooltip(tip(label.clone()));
        if token.form.is_none() {
            return chip
                .max_w(px(224.))
                .pl_1()
                .pr_2()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .when(dragging, |d| d.opacity(0.4))
                .child(face)
                .into_any_element();
        }
        let stores = self.stores.clone();
        let menu_key = token.key.clone();
        let forms = token.item.forms();
        let current = token.form;
        let menu_label = t_with("Show {item} as", &[("item", &item_label(token.item))]);
        let menu = Popover::new(SharedString::from(format!("layout-form-{}", token.key)))
            .anchor(Anchor::TopLeft)
            .appearance(false)
            .trigger(popup::trigger(kit::ghost_icon_button(
                SharedString::from(format!("layout-form-trigger-{}", token.key)),
                Lucide::ChevronDown,
                24.,
                14.,
                cx,
            )))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                popup::menu(cx)
                    .child(popup::label(menu_label.clone(), cx))
                    .children(forms.iter().map(|form| {
                        let (stores, popover, key, form) =
                            (stores.clone(), popover.clone(), menu_key.clone(), *form);
                        popup::item(SharedString::from(format!("form-{}", form.id())), cx)
                            .child(div().flex_1().child(form_label(form)))
                            .child(div().size(px(14.)).flex_none().when(current == Some(form), |d| {
                                d.child(lucide(Lucide::Check).size(px(14.)))
                            }))
                            .on_click(move |_, window, cx| {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                let layout = current_layout(&stores, cx);
                                save(&stores, &row_layout::set_form(&layout, &key, form), cx);
                            })
                    }))
            });
        h_flex()
            .h(px(28.))
            .pr(px(2.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .when(dragging, |d| d.opacity(0.4))
            .child(chip.h(px(24.)).pl_1().pr(px(2.)).child(face))
            .child(menu)
            .into_any_element()
    }

    fn render_lane(&self, layout: &Layout, line: Line, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let hidden = line == Line::Hidden;
        let insert_at = self.target.filter(|(l, _)| *l == line).map(|(_, i)| i);
        let refuses = hidden
            && self
                .drag
                .as_deref()
                .and_then(|key| row_layout::find(layout, key))
                .is_some_and(|(_, _, t)| t.item == Item::Title);
        let marker = || {
            div()
                .mx(px(-4.))
                .h(px(20.))
                .w(px(2.))
                .flex_none()
                .rounded_full()
                .bg(theme.primary)
                .into_any_element()
        };
        let mut nodes = Vec::new();
        let mut position = 0;
        for token in layout.line(line) {
            let dragged = self.drag.as_deref() == Some(token.key.as_str());
            if insert_at == Some(position) && !dragged {
                nodes.push(marker());
            }
            if !dragged {
                position += 1;
            }
            nodes.push(self.render_chip(token, line, cx));
        }
        if insert_at.is_some_and(|i| i >= position) {
            nodes.push(marker());
        }
        if hidden && layout.line(line).is_empty() && insert_at.is_none() {
            nodes.push(
                div()
                    .tw_xs()
                    .text_color(theme.muted_foreground.opacity(0.7))
                    .child(jsx("Drop an item here to hide it."))
                    .into_any_element(),
            );
        }
        let recorder = {
            let bounds = self.bounds.clone();
            canvas(
                move |b, _, _| {
                    bounds.borrow_mut().lanes.insert(line, b);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        };
        let ring = theme.ring;
        h_flex()
            .relative()
            .min_h(px(44.))
            .gap_3()
            .rounded(px(8.))
            .px_3()
            .py(px(6.))
            .map(|d| {
                if hidden {
                    d.border_1().border_dashed().border_color(theme.border)
                } else {
                    d.bg(theme.muted.opacity(0.5))
                }
            })
            .when(insert_at.is_some(), |d| {
                d.bg(theme.accent.opacity(0.5)).shadow(vec![BoxShadow {
                    color: ring.opacity(0.5),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                    inset: true,
                }])
            })
            .when(refuses, |d| d.opacity(0.5))
            .child(recorder)
            .child(
                div()
                    .w(px(56.))
                    .flex_none()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(line_label(line)),
            )
            .child(h_flex().flex_1().min_w_0().flex_wrap().gap(px(6.)).children(nodes))
            .into_any_element()
    }

    fn drop(&mut self, cx: &mut Context<Self>) {
        if let (Some(key), Some((line, index))) = (self.drag.take(), self.target.take()) {
            let layout = current_layout(&self.stores, cx);
            save(&self.stores, &row_layout::move_token(&layout, &key, line, index), cx);
        }
        self.drag = None;
        self.target = None;
        cx.notify();
    }

    fn render_preview(&self, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let several = self.several.unwrap_or(false);
        let environment = self.stores.config.read(cx).config.environment_label();
        let samples = samples(self.seed);
        let toggle = |value: bool, label: String, cx: &mut Context<Self>| {
            let pressed = several == value;
            kit::ghost_button(
                SharedString::from(format!("preview-environments-{value}")),
                None,
                12.,
                label,
                cx,
            )
            .when(pressed, |b| b.bg(theme.secondary).text_color(theme.secondary_foreground))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.several = Some(value);
                cx.notify();
            }))
        };
        let header = h_flex()
            .flex_wrap()
            .justify_between()
            .gap_2()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(jsx("Preview"))
            .child(
                h_flex()
                    .gap_1()
                    .child(toggle(false, t("One environment"), cx))
                    .child(toggle(true, t("Multiple environments"), cx))
                    .child(
                        kit::ghost_button(
                            "preview-randomize",
                            Some(Lucide::Shuffle),
                            12.,
                            kit::jsx_ctx("Randomize", "make a new random set of sample threads"),
                            cx,
                        )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.seed = this.seed.wrapping_add(0x9e37_79b9).max(1);
                                cx.notify();
                            })),
                    ),
            );
        let width = self
            .width
            .or_else(|| self.stores.prefs.read(cx).prefs.sidebar_width)
            .unwrap_or(256.);
        let cards: Vec<AnyElement> = samples
            .iter()
            .enumerate()
            .map(|(index, sample)| {
                let env_label = if several && sample.remote {
                    t_ctx("Studio Mac", "sample computer name")
                } else {
                    environment.clone()
                };
                let selected = self.selected == Some(index);
                div()
                    .id(SharedString::from(format!("preview-card-{index}")))
                    .py(px(2.))
                    .child(sample_card(layout, sample, &env_label, selected, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = if this.selected == Some(index) {
                            None
                        } else {
                            Some(index)
                        };
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap_2()
            .child(header)
            .child(
                h_flex()
                    .id("row-layout-preview")
                    .max_h(px(384.))
                    .overflow_y_scroll()
                    .items_start()
                    .justify_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border.opacity(0.6))
                    .bg(theme.muted.opacity(0.6))
                    .px_4()
                    .py_3()
                    .child(
                        v_flex()
                            .w(px(width))
                            .flex_none()
                            .rounded(px(6.))
                            .bg(theme.sidebar)
                            .text_color(theme.sidebar_foreground)
                            .p_1()
                            .children(cards),
                    ),
            )
            .into_any_element()
    }
}

/// `ITEM_ICONS`.
fn item_icon(item: Item) -> gpui_kit::component::Icon {
    let icon = match item {
        Item::Title => Lucide::Type,
        Item::ProjectIcon => Lucide::SquareDashed,
        Item::ProjectName => Lucide::Folder,
        Item::Environment => Lucide::Laptop,
        Item::Branch => Lucide::GitBranch,
        Item::Terminals => Lucide::Terminal,
        Item::Subagents => Lucide::Bot,
        Item::PullRequest => Lucide::GitPullRequest,
        Item::Issues => Lucide::CircleDot,
        Item::Agents => Lucide::Cpu,
        Item::Time | Item::Spacer => Lucide::Clock,
    };
    lucide(icon)
}

/// `PreviewSpec`: a sample thread for the preview.
struct Sample {
    title: (&'static str, Option<&'static str>),
    status: Option<crate::model::shell::RowStatus>,
    project: usize,
    branch: Option<&'static str>,
    pull_request: Option<(u32, &'static str)>,
    issues: usize,
    minutes_ago: u32,
    remote: bool,
    subagents: usize,
    pinned: bool,
}

/// `SAMPLE_TITLES`, with the `$context` each has there.
const TITLES: [(&str, Option<&str>); 8] = [
    ("Add dynamic workflows to mobile", None),
    ("Quick question about the sidebar", None),
    ("Fix the flaky deploy check", Some("sample thread title")),
    ("Rename the settings sections", Some("sample thread title")),
    ("Speed up the build cache", Some("sample thread title")),
    ("Review the onboarding copy", Some("sample thread title")),
    ("Upgrade the editor to the new API", Some("sample thread title")),
    (
        "Find out why the sidebar jumps when the window is resized in split view",
        Some("sample thread title, deliberately long"),
    ),
];

const BRANCHES: [&str; 5] = [
    "t3/mobile-workflows",
    "fix/deploy-check",
    "feature/settings-rename",
    "perf/build-cache",
    "fix/sidebar-jumps-when-the-window-is-resized-in-split-view",
];

const PROJECTS: [&str; 2] = ["t3code", "website"];

/// `EXAMPLES`, or with a seed, a shuffled mix (`randomSpecs`, Mulberry32).
fn samples(seed: u32) -> Vec<Sample> {
    use crate::model::shell::RowStatus as S;
    if seed == 0 {
        return vec![
            Sample { title: TITLES[0], status: Some(S::Working), project: 0, branch: Some(BRANCHES[0]), pull_request: Some((18642, "open")), issues: 2, minutes_ago: 4, remote: false, subagents: 0, pinned: true },
            Sample { title: TITLES[3], status: Some(S::Input), project: 1, branch: Some(BRANCHES[2]), pull_request: None, issues: 0, minutes_ago: 12, remote: true, subagents: 0, pinned: false },
            Sample { title: TITLES[2], status: Some(S::Done), project: 0, branch: Some(BRANCHES[1]), pull_request: Some((18630, "merged")), issues: 1, minutes_ago: 35, remote: false, subagents: 0, pinned: false },
            Sample { title: TITLES[6], status: Some(S::Approval), project: 1, branch: Some(BRANCHES[3]), pull_request: Some((18660, "draft")), issues: 0, minutes_ago: 50, remote: true, subagents: 0, pinned: false },
            Sample { title: TITLES[5], status: Some(S::Woke), project: 1, branch: None, pull_request: None, issues: 0, minutes_ago: 180, remote: false, subagents: 0, pinned: false },
            Sample { title: TITLES[4], status: Some(S::Waiting), project: 0, branch: Some(BRANCHES[3]), pull_request: None, issues: 3, minutes_ago: 9, remote: true, subagents: 2, pinned: false },
            Sample { title: TITLES[7], status: Some(S::Failed), project: 0, branch: Some(BRANCHES[4]), pull_request: Some((18501, "closed")), issues: 0, minutes_ago: 300, remote: false, subagents: 0, pinned: false },
            Sample { title: TITLES[1], status: None, project: 0, branch: None, pull_request: None, issues: 0, minutes_ago: 2880, remote: false, subagents: 0, pinned: false },
        ];
    }
    let mut state = seed;
    let mut random = move || {
        state = state.wrapping_add(0x6d2b_79f5);
        let mut t = (state ^ (state >> 15)).wrapping_mul(state | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        ((t ^ (t >> 14)) as f64) / 4_294_967_296.
    };
    let statuses = [Some(S::Working), Some(S::Waiting), Some(S::Input), Some(S::Approval), Some(S::Failed), Some(S::Done), Some(S::Woke), None, None];
    let mut order: Vec<usize> = (0..TITLES.len()).collect();
    for i in (1..order.len()).rev() {
        let j = (random() * (i + 1) as f64) as usize;
        order.swap(i, j.min(i));
    }
    order
        .into_iter()
        .map(|title| {
            let status = statuses[(random() * statuses.len() as f64) as usize % statuses.len()];
            Sample {
                title: TITLES[title],
                status,
                project: usize::from(random() >= 0.6),
                branch: (random() < 0.7).then(|| BRANCHES[(random() * 5.) as usize % 5]),
                pull_request: (random() < 0.5).then(|| {
                    let states = ["open", "open", "merged", "closed"];
                    (18000 + (random() * 900.) as u32, states[(random() * 4.) as usize % 4])
                }),
                issues: if random() < 0.3 { 1 + (random() * 3.) as usize } else { 0 },
                minutes_ago: 1 + (random() * 3000.) as u32,
                remote: random() < 0.4,
                subagents: if status == Some(S::Waiting) { 1 + (random() * 2.) as usize } else { 0 },
                pinned: false,
            }
        })
        .collect()
}

/// `SIDEBAR_ROW_ITEMS`' labels (`packages/client-runtime/src/threadRowLayout.ts`).
fn item_label(item: Item) -> String {
    match item {
        Item::Agents => t_ctx("Provider", "the AI provider running a thread, shown as its logo"),
        Item::Time => t_ctx(
            "Time and status",
            "how long ago a thread was active, or its status such as Working",
        ),
        Item::Spacer => t_ctx("Spacer", "flexible empty space in a layout"),
        item => t(item.label()),
    }
}

/// `useItemFormLabel`.
fn form_label(form: Form) -> String {
    match form {
        Form::Truncate => t_ctx("One line", "thread title stays on one line"),
        Form::Wrap => t_ctx("Wrap to two lines", "thread title may wrap"),
        form => t(form.label()),
    }
}

fn line_label(line: Line) -> String {
    match line {
        Line::Hidden => t_ctx("Hidden", "sidebar row items that are not shown"),
        line => t_ctx(line.label(), "sidebar row line"),
    }
}

fn ago(minutes: u32) -> String {
    let count = |n: u32| crate::i18n::number(n);
    match minutes {
        0 => t("just now"),
        1..=59 => t_with("{count}m ago", &[("count", &count(minutes))]),
        60..=1439 => t_with("{count}h ago", &[("count", &count(minutes / 60))]),
        _ => t_with("{count}d ago", &[("count", &count(minutes / 1440))]),
    }
}

/// A sample card drawn through the sidebar's own line arrangement.
fn sample_card(layout: &Layout, sample: &Sample, environment: &str, selected: bool, cx: &App) -> AnyElement {
    use crate::ui::sidebar::card_lines::{self, Parts};
    let theme = cx.theme().clone();
    let extra = crate::theme::extra(cx);
    let secondary = extra.sidebar_secondary_label;
    let stretches = card_lines::title_stretches(layout);
    let wraps = card_lines::title_wraps(layout);
    let status = |status: crate::model::shell::RowStatus, size: f32| {
        crate::ui::sidebar::SidebarView::render_status(status, size, cx)
    };
    let mut nodes: HashMap<String, AnyElement> = HashMap::new();
    for token in layout.lines[..3].iter().flatten() {
        let node: Option<Div> = match token.item {
            Item::ProjectIcon => Some(div().child(project_badge(PROJECTS[sample.project], 16., cx))),
            Item::ProjectName => Some(
                div().truncate().tw_xs().text_color(secondary).child(PROJECTS[sample.project]),
            ),
            Item::Environment => Some(match token.form {
                Some(Form::Compact) => div().child(lucide(Lucide::Laptop).size(px(14.)).text_color(extra.icon_muted)),
                _ => h_flex()
                    .gap_1p5()
                    .tw_xs()
                    .text_color(secondary)
                    .child(lucide(Lucide::Laptop).size(px(14.)).flex_none().text_color(extra.icon_muted))
                    .child(div().min_w_0().truncate().child(environment.to_owned())),
            }),
            Item::Branch => sample.branch.map(|branch| match token.form {
                Some(Form::Compact) => div().child(lucide(Lucide::GitBranch).size(px(12.)).text_color(extra.icon_muted)),
                _ => h_flex()
                    .gap_1p5()
                    .tw_xs()
                    .text_color(secondary)
                    .child(lucide(Lucide::GitBranch).size(px(12.)).flex_none().text_color(extra.icon_muted))
                    .child(div().min_w_0().truncate().child(branch)),
            }),
            Item::Subagents => (sample.subagents > 0).then(|| {
                h_flex()
                    .gap_1()
                    .tw_xs()
                    .text_color(secondary)
                    .child(lucide(Lucide::Bot).size(px(14.)).text_color(extra.icon_muted))
                    .child(sample.subagents.to_string())
            }),
            Item::PullRequest => sample.pull_request.map(|(number, state)| {
                let color = match state {
                    "merged" => Hsla::from(rgb(0x8250df)),
                    "closed" => extra.error_foreground,
                    "draft" => theme.muted_foreground,
                    _ => extra.success_foreground,
                };
                h_flex()
                    .gap_1()
                    .tw_xs()
                    .text_color(color)
                    .child(lucide(Lucide::GitPullRequest).size(px(12.)))
                    .child(format!("#{number}"))
            }),
            Item::Issues => (sample.issues > 0).then(|| {
                h_flex()
                    .gap_1()
                    .tw_xs()
                    .text_color(secondary)
                    .child(lucide(Lucide::CircleDot).size(px(12.)))
                    .child(sample.issues.to_string())
            }),
            Item::Agents => Some(div().opacity(0.7).child(provider_logo("codex", 14., cx))),
            Item::Spacer => Some(div()),
            Item::Time => Some(
                div().min_w_0().truncate().tw_xs().text_color(secondary).child(match sample.status {
                    Some(s) => status(s, 14.).into_any_element(),
                    None => ago(sample.minutes_ago).into_any_element(),
                }),
            ),
            Item::Title => Some(
                div()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .map(|d| if wraps { d.line_clamp(2) } else { d.truncate() })
                    .child(match sample.title {
                        (source, Some(context)) => t_ctx(source, context),
                        (source, None) => t(source),
                    }),
            ),
            Item::Terminals => None,
        };
        if let Some(node) = node {
            nodes.insert(token.key.clone(), card_lines::flexed(token, stretches, node).into_any_element());
        }
    }
    let slot = card_lines::status_in_slot(layout).then(|| {
        let content: Option<AnyElement> = match sample.status {
            Some(s) => Some(status(s, 16.).into_any_element()),
            None => card_lines::time_in_slot(layout)
                .then(|| div().tw_xs().text_color(secondary).child(ago(sample.minutes_ago)).into_any_element()),
        };
        h_flex()
            .ml_auto()
            .h(px(20.))
            .min_w(px(32.))
            .flex_none()
            .justify_end()
            .children(content)
            .into_any_element()
    });
    let after_leading = sample
        .pinned
        .then(|| {
            div()
                .flex_none()
                .text_color(theme.muted_foreground.opacity(0.65))
                .child(lucide(Lucide::Pin).size(px(12.)))
                .into_any_element()
        })
        .into_iter()
        .collect();
    let lines = card_lines::lines(
        layout,
        Parts {
            nodes,
            after_leading,
            slot,
            secondary_label: secondary,
        },
    );
    div()
        .rounded(px(8.))
        .border_1()
        .border_color(if selected { theme.border } else { transparent_black() })
        .when(selected, |d| d.bg(extra.row_active))
        .px(px(9.))
        .py(px(7.))
        .children(lines)
        .into_any_element()
}

/// `HeightSketch`: three sketched cards, empty lines dropped or kept.
fn height_sketch(same: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let rows: [[bool; 3]; 3] = [[true, true, true], [false, true, false], [true, true, false]];
    let widths = [0.6, 1., 0.8];
    v_flex()
        .w(px(96.))
        .flex_none()
        .gap_1()
        .rounded(px(6.))
        .bg(theme.muted)
        .p(px(6.))
        .children(rows.iter().map(|lines| {
            v_flex()
                .gap_1()
                .rounded(px(2.))
                .bg(theme.background)
                .border_1()
                .border_color(theme.border.opacity(0.7))
                .px_2()
                .py(px(6.))
                .children(lines.iter().enumerate().filter(|(_, on)| **on || same).map(|(line, on)| {
                    div()
                        .h(px(4.))
                        .w(relative(widths[line]))
                        .rounded_full()
                        .when(*on, |d| {
                            d.bg(if line == 1 {
                                theme.foreground.opacity(0.7)
                            } else {
                                theme.muted_foreground.opacity(0.5)
                            })
                        })
                }))
        }))
}

impl Render for LayoutDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = current_layout(&self.stores, cx);
        let default = row_layout::is_default(&layout);
        *self.bounds.borrow_mut() = Geometry::default();
        let preview = self.render_preview(&layout, cx);
        let lanes: Vec<AnyElement> = Line::ALL
            .iter()
            .map(|line| self.render_lane(&layout, *line, cx))
            .collect();
        let stores = self.stores.clone();
        let same = !layout.keep.is_empty();
        let height_choice = |choice_same: bool, cx: &mut Context<Self>| {
            let picked = choice_same == same;
            let stores = stores.clone();
            h_flex()
                .id(if choice_same { "row-height-same" } else { "row-height-fit" })
                .flex_1()
                .gap_3()
                .rounded(px(8.))
                .border_1()
                .border_color(if picked { theme.ring.opacity(0.6) } else { theme.border })
                .when(picked, |d| d.bg(theme.accent.opacity(0.4)))
                .p(px(10.))
                .cursor_pointer()
                .tw_sm()
                .child(height_sketch(choice_same, cx))
                .child(
                    div()
                        .size(px(16.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .border_color(if picked { theme.primary } else { theme.input })
                        .when(picked, |d| d.bg(theme.primary))
                        .when(picked, |d| {
                            d.child(div().size(px(6.)).rounded_full().bg(theme.primary_foreground))
                        }),
                )
                .child(t(if choice_same { "Same height" } else { "Fit each thread" }))
                .on_click(move |_, _, cx| {
                    let layout = current_layout(&stores, cx);
                    save(&stores, &row_layout::set_same_height(&layout, choice_same), cx);
                })
        };
        let fit = height_choice(false, cx);
        let same_choice = height_choice(true, cx);
        let spacer_stores = self.stores.clone();
        let reset_stores = self.stores.clone();
        let body = v_flex()
            .gap_5()
            .child(preview)
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(jsx("Layout · drag items to move them")),
                            )
                            .child(
                                kit::ghost_button("layout-add-spacer", Some(Lucide::Plus), 14., t_ctx("Spacer", "flexible empty space in a layout"), cx)
                                    .on_click(move |_, _, cx| {
                                        let layout = current_layout(&spacer_stores, cx);
                                        save(
                                            &spacer_stores,
                                            &row_layout::insert_spacer(&layout, Line::Bottom, usize::MAX),
                                            cx,
                                        );
                                    }),
                            ),
                    )
                    .child(v_flex().gap(px(6.)).children(lanes)),
            )
            .child(
                div()
                    .mt(px(-12.))
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(jsx("A thread's status, such as Working or Done, shows in place of its time. With the time hidden, the status stays at the end of the top line.")),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(div().tw_xs().text_color(theme.muted_foreground).child(jsx("Row height")))
                    .child(h_flex().gap_2().child(fit).child(same_choice)),
            );
        dialog::overlay("row-layout-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if this.drag.is_some() {
                        this.drag = None;
                        this.target = None;
                        cx.notify();
                    } else {
                        overlay::close(window, cx);
                    }
                }
            }))
            .on_click(|_, window, cx| overlay::close(window, cx))
            .on_drop(cx.listener(|this, _: &ChipDrag, _, cx| this.drop(cx)))
            .child(
                dialog::popup("row-layout-popup", 768., cx)
                    .on_drop(cx.listener(|this, _: &ChipDrag, _, cx| this.drop(cx)))
                    .child(dialog::header(
                        t("Sidebar thread rows"),
                        Some(jsx("Choose what each thread row shows, and where.").into()),
                        cx,
                    ))
                    .child(dialog::close_button("row-layout-close", cx).on_click(|_, window, cx| overlay::close(window, cx)))
                    .child(
                        div()
                            .id("row-layout-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_6()
                            .pb_6()
                            .child(body),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .px_6()
                            .pb_6()
                            .child(
                                dialog::button_with("row-layout-reset", None, jsx("Reset"), Variant::Ghost, !default, cx)
                                    .when(!default, |b| {
                                        b.on_click(move |_, _, cx| {
                                            save(&reset_stores, &row_layout::resolve(&Value::Null), cx)
                                        })
                                    }),
                            )
                            .child(
                                dialog::button("row-layout-done", None, t("Done"), Variant::Primary, cx)
                                    .on_click(|_, window, cx| overlay::close(window, cx)),
                            ),
                    ),
            )
    }
}
