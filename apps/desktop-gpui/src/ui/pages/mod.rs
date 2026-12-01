//! The workspace pages the sidebar footer opens: Pull requests and Issues
//! (`components/pullRequest/PullRequestsPage.tsx`, `components/issue/IssuesPage.tsx`) and the
//! Usage modal (`components/usage/UsagePage.tsx`), with the page parts they share:
//! `WorkspacePageHeader`, `PullRequestSearchInput`, the compact filter menus (`ui/menu.tsx`),
//! `ui/empty.tsx`, `PullRequestListGhost` and the list row (`PullRequestListRow.tsx`).

pub mod issues;
pub mod pull_requests;
pub mod usage;
mod views;
pub mod welcome;
pub mod workflows;

use super::dialog::{self, Variant};
use super::popup;
use super::widgets::{Typography, lucide, tip};
use crate::i18n::{t, t_with};
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// `WorkspacePageContainer width="expanded"` inside the scroll area's 6px gutters.
pub const PAGE_MAX: f32 = 1152.;
pub const PAGE_GUTTER: f32 = 30.;
/// Tailwind's `@lg` container width (32rem) for a list column, measured at its toolbar.
pub const LIST_LG: f32 = 512. - 2. * PAGE_GUTTER;

/// Where each menu trigger and open panel was last painted, so a menu opens beside its trigger
/// (`anchored().attach`) the way Base UI positions a popup against its anchor.
#[derive(Clone, Default)]
pub struct Anchors(Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>);

impl Anchors {
    pub fn get(&self, id: &str) -> Option<Bounds<Pixels>> {
        self.0.borrow().get(id).copied()
    }

    /// `@container` queries: whether `id` was last laid out narrower than `width`.
    pub fn narrower(&self, id: &str, width: f32) -> bool {
        self.get(id).is_some_and(|b| f32::from(b.size.width) < width)
    }

    /// [`Anchors::recorder`] that draws once more when the width crosses `width`, so a layout
    /// chosen from the last frame's size settles after a resize.
    pub fn width_recorder(&self, id: impl Into<SharedString>, width: f32) -> impl IntoElement {
        let anchors = self.clone();
        let id = id.into();
        canvas(
            move |bounds, window, _| {
                let was = anchors.get(&id).map(|b| f32::from(b.size.width) < width);
                anchors.0.borrow_mut().insert(id, bounds);
                if was != Some(f32::from(bounds.size.width) < width) {
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// An overlay child that records its parent's bounds under `id` as it is laid out.
    pub fn recorder(&self, id: impl Into<SharedString>) -> impl IntoElement {
        let anchors = self.clone();
        let id = id.into();
        canvas(
            move |bounds, _, _| {
                anchors.0.borrow_mut().insert(id, bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

/// A rich (`<T>`) message as one string, `values[i - 1]` for `{i}`, with where each top-level
/// element's text landed, for styling a link or a highlighted value inside it.
pub fn rich_ranges(key: &str, values: &[&str]) -> (String, Vec<std::ops::Range<usize>>) {
    use crate::i18n::Rich;
    fn flatten(parts: &[Rich], values: &[&str], out: &mut String) {
        for part in parts {
            match part {
                Rich::Text(text) => out.push_str(text),
                Rich::Value(index) => {
                    let value = (*index as usize).checked_sub(1).and_then(|i| values.get(i));
                    out.push_str(value.copied().unwrap_or_default());
                }
                Rich::Element { children, .. } => flatten(children, values, out),
            }
        }
    }
    let mut text = String::new();
    let mut ranges = Vec::new();
    for part in crate::i18n::t_parts(key) {
        let start = text.len();
        flatten(std::slice::from_ref(&part), values, &mut text);
        if matches!(part, Rich::Element { .. }) {
            ranges.push(start..text.len());
        }
    }
    (text, ranges)
}

/// A tooltip whose label is looked up only when it shows, for rows a list paints every frame.
pub fn lazy_tip(label: impl Fn() -> String + 'static) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(label()).build(window, cx)
}

/// Keeps an input's placeholder in the active language; an input keeps the text it was given.
pub fn sync_placeholder(state: &Entity<InputState>, text: String, window: &mut Window, cx: &mut App) {
    if state.read(cx).presentation().placeholder().as_ref() != text {
        state.update(cx, |state, cx| state.set_placeholder(text, window, cx));
    }
}

/// The page's one open menu (`Menu` roots are modal: a press outside closes them) and its open
/// submenu.
#[derive(Default)]
pub struct Menus {
    pub open: Option<SharedString>,
    pub sub: Option<SharedString>,
    pub anchors: Anchors,
}

impl Menus {
    pub fn is_open(&self, id: &str) -> bool {
        self.open.as_deref() == Some(id)
    }

    pub fn toggle(&mut self, id: &str) {
        if self.is_open(id) {
            self.close();
        } else {
            self.open = Some(SharedString::from(id.to_owned()));
            self.sub = None;
        }
    }

    pub fn close(&mut self) {
        self.open = None;
        self.sub = None;
    }
}

/// `MenuPopup` against its trigger: `side="bottom"` with a 4px gap, `align` start or end, and
/// flipped above when the window has no room below. A transparent layer under it closes the
/// menu on a press outside, as Base UI's modal menus do.
pub fn menu_layer(
    target: Bounds<Pixels>,
    align_end: bool,
    panel: impl IntoElement,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    window: &Window,
) -> impl IntoElement {
    let (anchor, corner) = if align_end {
        (Anchor::TopRight, Anchor::BottomRight)
    } else {
        (Anchor::TopLeft, Anchor::BottomLeft)
    };
    let size = window.viewport_size();
    div()
        .child(
            deferred(
                anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id("menu-backdrop")
                        .w(size.width)
                        .h(size.height)
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cx.stop_propagation();
                            on_close(window, cx)
                        })
                        .on_scroll(|_, _, cx| cx.stop_propagation()),
                ),
            )
            .with_priority(3),
        )
        .child(
            deferred(
                anchored()
                    .anchor(anchor)
                    .attach(target, corner)
                    .offset(point(px(0.), px(4.)))
                    .child(div().occlude().child(panel)),
            )
            .with_priority(4),
        )
}

/// `MenuSubPopup`: `side="inline-end"`, top-aligned 5px above its row so the first item lines
/// up with it; it moves to the left of the row when the window has no room on the right.
pub fn submenu_layer(row: Bounds<Pixels>, panel: impl IntoElement) -> impl IntoElement {
    deferred(
        anchored()
            .anchor(Anchor::TopLeft)
            .attach(row, Anchor::TopRight)
            .offset(point(px(0.), px(-5.)))
            .child(div().occlude().child(panel)),
    )
    .with_priority(5)
}

/// `MenuPopup`'s surface.
pub fn menu_panel(min_width: f32, cx: &App) -> Div {
    popup::surface(cx).min_w(px(min_width)).p_1()
}

/// `MenuRadioItem` / `MenuCheckboxItem` / `MenuItem`: a 28px row, highlighted on hover; a
/// checked radio item keeps a faint fill (`data-checked:bg-foreground/[0.08]`).
pub fn item(id: impl Into<ElementId>, checked: bool, enabled: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let accent_foreground = theme.accent_foreground;
    div()
        .id(id.into())
        .flex()
        .items_center()
        .min_h(px(28.))
        .px_2()
        .py_1()
        .gap_2()
        .rounded(px(4.))
        .tw_sm()
        .text_color(theme.foreground)
        .when(checked, |d| d.bg(theme.foreground.opacity(0.08)))
        .map(|d| {
            if enabled {
                d.cursor_pointer()
                    .hover(move |s| s.bg(accent).text_color(accent_foreground))
            } else {
                d.opacity(0.64).cursor_not_allowed()
            }
        })
}

/// The 14px option icon (`PullRequestFilterOptionIcon`).
pub fn option_icon(icon: Lucide) -> Icon {
    lucide(icon).size(px(14.)).flex_none()
}

/// `MenuCheckboxItem`'s leading 16px check column.
pub fn check_slot(checked: bool, cx: &App) -> Div {
    div()
        .w(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |d| {
            d.child(
                lucide(Lucide::Check)
                    .size(px(16.))
                    .text_color(cx.theme().foreground),
            )
        })
}

/// `MenuSubTrigger`: icon, label, the current value muted on the right, and a chevron.
pub fn sub_trigger(
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    open: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    item(id, false, true, cx)
        .when(open, |d| d.bg(theme.accent).text_color(theme.accent_foreground))
        .child(
            option_icon(icon)
                .text_color(theme.muted_foreground.opacity(0.8)),
        )
        .child(div().flex_1().child(label.into()))
        .child(
            div()
                .min_w_0()
                .max_w(px(128.))
                .truncate()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(value.into()),
        )
        .child(
            lucide(Lucide::ChevronRight)
                .size(px(16.))
                .mr(px(-2.))
                .flex_none()
                .text_color(theme.muted_foreground.opacity(0.8)),
        )
}

/// A fixed menu option: value, label in the active language, icon.
pub type StaticOption = (&'static str, fn() -> String, Lucide);

/// A menu option: value, label, icon, and why it is unavailable.
pub type Choice = (String, String, Option<AnyElement>, Option<String>);

/// What picking a menu option does to the page.
pub type Pick<V> = Rc<dyn Fn(&mut V, String, &mut Context<V>)>;

/// The ink the web's state colors use: emerald for open, zinc for drafts, red for closed, violet
/// for merged, amber for warnings.
#[derive(Clone, Copy)]
pub enum Tone {
    Open,
    Draft,
    Closed,
    Merged,
    Amber,
    Destructive,
}

pub fn tone(tone: Tone, cx: &App) -> Hsla {
    let dark = cx.theme().is_dark();
    let color = |light: u32, dark_hex: u32, alpha: f32| -> Hsla {
        if dark {
            Hsla::from(rgb(dark_hex)).opacity(alpha)
        } else {
            rgb(light).into()
        }
    };
    match tone {
        Tone::Open => color(0x009966, 0x5ee9b5, 0.9),
        Tone::Draft => color(0x71717b, 0x9f9fa9, 0.8),
        Tone::Closed => color(0xe7000b, 0xffa2a2, 0.9),
        Tone::Merged => color(0x7f22fe, 0xc4b4ff, 0.9),
        Tone::Amber => color(0xe17100, 0xffb900, 0.9),
        Tone::Destructive => theme::extra(cx).error_foreground,
    }
}

/// `WorkspacePageHeader` with one breadcrumb item, the title bar's drag area, and the right
/// panel toggle, which stays unavailable until a row opens a detail panel. The pull request page
/// floats its toggle 1px further in (`mr-px`).
pub fn header(
    id: &'static str,
    title: String,
    toggle_label: String,
    stores: &crate::state::Stores,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    // `rightPanelAvailable`: a row has opened a detail; while the panel is open its own title
    // bar controls take this place.
    let key = stores.nav.read(cx).view().panel_key();
    let panel = stores.layout.read(cx).panel(&key).cloned().unwrap_or_default();
    let available = panel.active().is_some();
    let accent = theme.accent;
    let toggle_stores = stores.clone();
    let toggle = div()
        .id(SharedString::from(format!("{id}-right-panel")))
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .when(panel.is_open, |d| d.invisible())
        .when(available, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(accent))
                .on_click(move |_, _, cx| super::right_panel::toggle(&toggle_stores, cx))
        })
        .tooltip(tip(if available { t("Toggle right panel") } else { toggle_label }))
        .child(
            lucide(Lucide::PanelRight)
                .size(px(16.))
                .text_color(if available {
                    theme.foreground.opacity(0.8)
                } else {
                    theme.muted_foreground
                }),
        );
    super::chrome::drag_area(h_flex().id(id))
        .h(px(super::chrome::top_bar()))
        .flex_none()
        .pl_5()
        .pr(px(super::chrome::CONTROLS_RIGHT
            + if id == "pull-requests-header" { 1. } else { 0. }))
        .gap_3()
        .bg(theme.background)
        .child(
            div()
                .min_w_0()
                .truncate()
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(title),
        )
        .child(div().flex_1().min_w_0())
        .child(toggle.block_mouse_except_scroll())
        .into_any_element()
}

/// `PullRequestSearchInput`: a 34px input group with the search glyph (a spinner while the
/// hosts are asked), wide enough to take the row's free space.
pub fn search_field(state: &Entity<InputState>, busy: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let frame = h_flex()
        .h(px(34.))
        .w_full()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow());
    super::widgets::input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx)
        .child(
            div()
                .pl(px(9.))
                .pr(px(6.))
                .flex_none()
                .child(
                    lucide(if busy {
                        Lucide::LoaderCircle
                    } else {
                        Lucide::Search
                    })
                    .size(px(16.))
                    .text_color(theme.foreground.opacity(0.8)),
                ),
        )
        .child(
            div().flex_1().min_w_0().child(
                Input::new(state)
                    .appearance(false)
                    .h(px(32.))
                    .px_0()
                    .pr(px(11.))
                    .text_size(px(14.)),
            ),
        )
}

/// `Button variant="outline"` (32px) with a leading icon and a label, for the list toolbar.
pub fn toolbar_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    dialog::button(id, Some(icon), label, Variant::Outline, cx)
}

/// `Button size="icon" variant="outline"`: the toolbar's refresh. A refresh in flight disables it;
/// the web spins its icon, which this client leaves still (no running animations).
pub fn refresh_button(id: impl Into<ElementId>, refreshing: bool, label: String, cx: &App) -> Stateful<Div> {
    dialog::button(id, Some(Lucide::RefreshCw), "", Variant::Outline, cx)
        .w(px(32.))
        .px_0()
        .tooltip(tip(label))
        .when(refreshing, |d| d.opacity(0.64).cursor_default())
}

/// The muted count pill beside "Filters".
pub fn count_pill(count: usize, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .px_1p5()
        .rounded_full()
        .bg(theme.muted)
        .tw_xs()
        .font_weight(FontWeight::NORMAL)
        .text_color(theme.muted_foreground)
        .child(count.to_string())
}

/// `ui/empty.tsx` at its default size: centered, `gap-6 p-12`, `text-balance`.
pub fn empty() -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .justify_center()
        .gap_6()
        .p(px(48.))
        .text_center()
}

/// `text-balance`: the narrowest width up to `max` that wraps `text` into no more lines than
/// `max` does, so the lines come out about even, as Chromium balances them.
pub fn balanced_width(text: &str, size: f32, weight: FontWeight, max: f32, window: &Window, cx: &App) -> f32 {
    let mut face = font(cx.theme().font_family.clone());
    face.weight = weight;
    let run = TextRun {
        len: text.len(),
        font: face,
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let system = window.text_system();
    let lines = |width: f32| {
        system
            .shape_text(SharedString::from(text.to_owned()), px(size), std::slice::from_ref(&run), Some(px(width)), None)
            .map(|shaped| shaped.iter().map(|l| l.wrap_boundaries().len() + 1).sum::<usize>())
            .unwrap_or(1)
    };
    let target = lines(max);
    if target <= 1 {
        return max;
    }
    let full = f32::from(
        system
            .shape_line(SharedString::from(text.to_owned()), px(size), std::slice::from_ref(&run), None)
            .width,
    );
    let mut width = (full / target as f32).floor();
    while width < max && lines(width) > target {
        width += 2.;
    }
    width.min(max) + 1.
}

/// `EmptyHeader` with its title (`text-xl font-semibold`) and description, both balanced.
pub fn empty_header(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    window: &Window,
    cx: &App,
) -> Div {
    let title: SharedString = title.into();
    let title_width = balanced_width(&title, 20., FontWeight::SEMIBOLD, 384., window, cx);
    v_flex()
        .max_w(px(384.))
        .items_center()
        .child(
            div()
                .max_w(px(title_width))
                .tw_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .children(description.map(|text| {
            let width = balanced_width(&text, 14., FontWeight::NORMAL, 384., window, cx);
            div()
                .mt_1()
                .max_w(px(width))
                .tw_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        }))
}

/// `Button size="sm" variant="outline"` for the empty states.
pub fn small_button(
    id: impl Into<ElementId>,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    dialog::button(id, None, "", Variant::Outline, cx)
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
        .children(icon.map(|icon| {
            lucide(icon)
                .size(px(14.))
                .mx(px(-2.))
                .text_color(theme.muted_foreground)
        }))
        .child(label.into())
        .map(|d| {
            if enabled {
                d
            } else {
                d.opacity(0.64).cursor_default()
            }
        })
}

/// `BranchMark` (`PullRequestListEmptyState.tsx`): a 128x80 baseline with two end points and a
/// branch leaving it, its far half dashed, for lists with nothing to show.
pub fn branch_mark(cx: &App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let ink = muted.opacity(0.6);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let scale = f32::from(bounds.size.width) / 120.;
            let at = |x: f32, y: f32| {
                point(
                    bounds.origin.x + px(x * scale),
                    bounds.origin.y + px((y - 0.) * scale) + (bounds.size.height - px(72. * scale)) / 2.,
                )
            };
            let stroke = |dashed: bool| {
                let builder = PathBuilder::stroke(px(2.));
                if dashed {
                    builder.dash_array(&[px(2. * scale), px(7. * scale)])
                } else {
                    builder
                }
            };
            let mut base = stroke(false);
            base.move_to(at(10., 58.));
            base.line_to(at(110., 58.));
            if let Ok(path) = base.build() {
                window.paint_path(path, muted.opacity(0.3));
            }
            let circle = |cx_: f32, cy: f32, r: f32| {
                let mut fill = PathBuilder::fill();
                fill.move_to(at(cx_ - r, cy));
                fill.arc_to(point(px(r * scale), px(r * scale)), px(0.), false, true, at(cx_ + r, cy));
                fill.arc_to(point(px(r * scale), px(r * scale)), px(0.), false, true, at(cx_ - r, cy));
                fill.close();
                let mut ring = PathBuilder::stroke(px(2.));
                ring.move_to(at(cx_ - r, cy));
                ring.arc_to(point(px(r * scale), px(r * scale)), px(0.), false, true, at(cx_ + r, cy));
                ring.arc_to(point(px(r * scale), px(r * scale)), px(0.), false, true, at(cx_ - r, cy));
                ring.close();
                (fill.build().ok(), ring.build().ok())
            };
            for x in [10., 110.] {
                let (fill, ring) = circle(x, 58., 5.);
                if let Some(fill) = fill {
                    window.paint_path(fill, ink.opacity(0.25));
                }
                if let Some(ring) = ring {
                    window.paint_path(ring, ink);
                }
            }
            let mut left = stroke(false);
            left.move_to(at(30., 58.));
            left.cubic_bezier_to(at(54., 32.), at(30., 40.), at(38., 32.));
            left.line_to(at(58., 32.));
            if let Ok(path) = left.build() {
                window.paint_path(path, ink);
            }
            let mut right = stroke(true);
            right.move_to(at(90., 58.));
            right.cubic_bezier_to(at(66., 32.), at(90., 40.), at(82., 32.));
            right.line_to(at(62., 32.));
            if let Ok(path) = right.build() {
                window.paint_path(path, muted.opacity(0.5));
            }
            let (_, ring) = circle(60., 32., 4.);
            if let Some(ring) = ring {
                window.paint_path(ring, muted.opacity(0.45));
            }
        },
    )
    .w(px(128.))
    .h(px(80.))
}

/// A rounded rectangle's outline as a polygon, turned `degrees` and scaled about `pivot`.
fn card_points(
    origin: Point<Pixels>,
    size: f32,
    radius: f32,
    degrees: f32,
    scale: f32,
    pivot: (f32, f32),
) -> Vec<Point<Pixels>> {
    let mut points = Vec::new();
    let corners = [
        (size - radius, radius, -90.0f32),
        (size - radius, size - radius, 0.),
        (radius, size - radius, 90.),
        (radius, radius, 180.),
    ];
    for (cx_, cy, start) in corners {
        for step in 0..=6 {
            let angle = (start + step as f32 * 15.).to_radians();
            points.push((cx_ + radius * angle.cos(), cy + radius * angle.sin()));
        }
    }
    let (sin, cos) = degrees.to_radians().sin_cos();
    points
        .into_iter()
        .map(|(x, y)| {
            let (dx, dy) = ((x - pivot.0) * scale, (y - pivot.1) * scale);
            let (rx, ry) = (dx * cos - dy * sin, dx * sin + dy * cos);
            point(
                origin.x + px(pivot.0 + rx),
                origin.y + px(pivot.1 + ry),
            )
        })
        .collect()
}

/// `EmptyMedia variant="icon"`: a 36px card holding the icon, with two cards tilted 10° behind it.
pub fn empty_media_icon(icon: Lucide, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let card = theme::extra(cx).card;
    let border = theme.border;
    let back = theme.background.blend(card);
    div()
        .relative()
        .mb_6()
        .size(px(36.))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let origin = bounds.origin + point(px(0.), px(-1.));
                    for (degrees, pivot, shift) in [(-10., (0., 36.), -2.), (10., (36., 36.), 2.)] {
                        let points =
                            card_points(origin + point(px(shift), px(0.)), 36., 6., degrees, 0.84, pivot);
                        let mut fill = PathBuilder::fill();
                        fill.add_polygon(&points, true);
                        if let Ok(path) = fill.build() {
                            window.paint_path(path, back);
                        }
                        let mut outline = PathBuilder::stroke(px(1.));
                        outline.add_polygon(&points, true);
                        if let Ok(path) = outline.build() {
                            window.paint_path(path, border);
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(6.))
                .border_1()
                .border_color(border)
                .bg(back)
                .shadow(vec![BoxShadow {
                    color: hsla(0., 0., 0., 0.05),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(2.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .flex()
                .items_center()
                .justify_center()
                .child(lucide(icon).size(px(18.)).text_color(theme.foreground)),
        )
}

/// `PullRequestListGhost`: placeholder rows while a list loads, its caption outside the pulse.
/// The web breathes the bars (`animate-skeleton`); here they hold still.
pub fn ghost_list(rows: usize, caption: Option<SharedString>, cx: &App) -> AnyElement {
    const TITLE: [f32; 7] = [0.6, 0.4, 0.5, 0.666, 0.4, 0.6, 0.5];
    const META: [f32; 7] = [0.4, 0.333, 0.4, 0.25, 0.333, 0.4, 0.333];
    let theme = cx.theme();
    let bar = theme.muted_foreground.opacity(0.15);
    let ghost = move |w: Length, h: f32, round: f32| div().w(w).h(px(h)).rounded(px(round)).bg(bar);
    v_flex()
        .gap(px(2.))
        .children(caption.map(|caption| {
            div()
                .px_3()
                .pb_1()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(caption)
        }))
        .children((0..rows).map(|index| {
            h_flex()
                .px_3()
                .py(px(10.))
                .gap_2()
                .child(ghost(px(16.).into(), 16., 8.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(6.))
                        .child(ghost(relative(TITLE[index % 7]).into(), 16., 4.))
                        .child(ghost(relative(META[index % 7]).into(), 14., 4.)),
                )
                .child(
                    v_flex()
                        .items_end()
                        .gap(px(6.))
                        .child(ghost(px(48.).into(), 12., 4.))
                        .child(ghost(px(64.).into(), 12., 4.)),
                )
        }))
        .into_any_element()
}

/// `PullRequestsUnavailableState`.
pub fn unavailable(
    title: impl Into<SharedString>,
    error: impl Into<SharedString>,
    retry: Option<(bool, dialog::Handler)>,
    icon: Lucide,
    window: &Window,
    cx: &App,
) -> AnyElement {
    empty()
        .child(empty_media_icon(icon, cx))
        .child(empty_header(title, Some(error.into()), window, cx))
        .children(retry.map(|(refreshing, retry)| {
            small_button("unavailable-retry", Some(Lucide::RefreshCw), crate::i18n::t_jsx("Retry"), !refreshing, cx)
                .on_click(move |_, window, cx| {
                    if !refreshing {
                        retry(window, cx)
                    }
                })
        }))
        .into_any_element()
}

/// The warning strip over rows that are kept while a refresh failed.
pub fn kept_rows_warning(text: String, retry: dialog::Handler, cx: &App) -> AnyElement {
    let extra = theme::extra(cx);
    let theme = cx.theme();
    h_flex()
        .justify_between()
        .gap_3()
        .px_3()
        .py_2()
        .rounded(px(10.))
        .border_1()
        .border_color(extra.warning.opacity(0.3))
        .bg(theme.background.blend(extra.warning.opacity(0.08)))
        .tw_xs()
        .child(div().child(text))
        .child(
            super::settings::kit::outline_button_xs("kept-retry", None, crate::i18n::t_jsx("Retry"), true, cx)
                .on_click(move |_, window, cx| retry(window, cx)),
        )
        .into_any_element()
}

/// `PullRequestLabelChip` (`Badge size="sm" variant="label"`): the label's color at 8% under
/// text mixed 30% into the foreground, or a secondary badge for a label without one.
pub fn label_chip(name: &str, color: Option<u32>, extra: Option<String>, cx: &App) -> Div {
    let theme = cx.theme();
    let dark = theme.is_dark();
    let (fg, bg) = match color {
        Some(hex) => {
            let base: Hsla = rgb(hex).into();
            (
                theme.foreground.blend(base.opacity(if dark { 0.45 } else { 0.3 })),
                base.opacity(if dark { 0.12 } else { 0.08 }),
            )
        }
        None => (theme.secondary_foreground, theme.secondary),
    };
    h_flex()
        .min_w_0()
        .max_w(px(160.))
        .flex_shrink(1.)
        .h(px(16.))
        .px(px(3.))
        .gap_1()
        .rounded(px(4.))
        .bg(bg)
        .text_size(px(10.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(div().min_w_0().truncate().child(name.to_owned()))
        .children(extra.map(|more| div().flex_none().child(more)))
}

/// `PullRequestActorAvatar`'s fallback: the login's initial on a muted disc
/// (`ui::avatar` draws the picture over it once loaded).
pub fn avatar(login: &str, size: f32, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.muted)
        .text_size(px(size * 0.6))
        .line_height(px(size))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted_foreground)
        .child(
            login
                .chars()
                .next()
                .unwrap_or('g')
                .to_uppercase()
                .to_string(),
        )
}

/// `RelativeTime`: `just now`, `5m ago`, `3h ago`, `2d ago`.
pub fn ago(iso: &str) -> String {
    let Some(at) = crate::model::timestamp_ms(Some(iso)) else {
        return String::new();
    };
    let seconds = (chrono::Utc::now().timestamp_millis() - at).max(0) / 1000;
    let minutes = seconds / 60;
    if seconds < 60 {
        t("just now")
    } else if minutes < 60 {
        t_with("{count}m ago", &[("count", &crate::i18n::number(minutes))])
    } else if minutes < 1440 {
        t_with("{count}h ago", &[("count", &crate::i18n::number(minutes / 60))])
    } else {
        t_with("{count}d ago", &[("count", &crate::i18n::number(minutes / 1440))])
    }
}

/// `PullRequestRowLines`: the number, title and signals over the muted meta line and the time.
pub fn row_lines(
    number: impl IntoElement,
    title: &str,
    signals: Vec<AnyElement>,
    status: Vec<AnyElement>,
    meta: Vec<AnyElement>,
    updated_at: &str,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let when = ago(updated_at);
    v_flex()
        .flex_1()
        .min_w_0()
        .child(
            h_flex()
                .min_w_0()
                .gap(px(6.))
                .child(number)
                .child(div().min_w_0().truncate().tw_sm().child(title.to_owned()))
                .when(!signals.is_empty(), |d| {
                    d.child(h_flex().flex_none().gap_1().children(signals))
                })
                .when(!status.is_empty(), |d| {
                    d.child(
                        h_flex()
                            .ml_auto()
                            .flex_none()
                            .gap(px(6.))
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .children(status),
                    )
                }),
        )
        .child(
            h_flex()
                .min_w_0()
                .gap(px(6.))
                .overflow_hidden()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(theme.muted_foreground)
                .children(meta)
                .when(!when.is_empty(), |d| {
                    d.child(div().ml_auto().flex_none().whitespace_nowrap().child(when))
                }),
        )
}

/// `PULL_REQUEST_ROW_NUMBER_CLASS`.
pub fn row_number(text: String, cx: &App) -> Div {
    div()
        .flex_none()
        .font_family(cx.theme().mono_font_family.clone())
        .tw_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// `row_frame` for the row whose detail the panel shows: `bg-accent`, no hover change.
pub fn selected_row_frame(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    if !selected {
        return row_frame(id, cx);
    }
    h_flex()
        .id(id.into())
        .w_full()
        .items_center()
        .gap_2()
        .px_3()
        .py(px(10.))
        .rounded(px(6.))
        .cursor_pointer()
        .bg(cx.theme().accent)
}

/// The page row's frame: `rounded-md px-3 py-2.5`, `hover:bg-accent/60`.
pub fn row_frame(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let accent = cx.theme().accent.opacity(0.6);
    h_flex()
        .id(id.into())
        .w_full()
        .items_center()
        .gap_2()
        .px_3()
        .py(px(10.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |s| s.bg(accent))
}
