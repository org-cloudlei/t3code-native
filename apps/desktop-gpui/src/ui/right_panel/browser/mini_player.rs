//! `ThreadPreviewMiniPlayer`'s browser player: the tab's page floating over the chat, dragged by
//! its handle, resized from its edges, with the pill that opens it in the panel, pops it into a
//! separate window, or closes it. A page in a child window (Linux, Windows) can't have GPUI drawn
//! over it, so there the page starts under a strip that holds the handle.

use crate::i18n::t_jsx;
use super::super::icon_xs;
use super::super::webview::DRAWS_OVER_PAGE;
use super::{BrowserStore, TabKey};
use crate::model::browser::mini_player::{self as model, Frame, Gesture, Interaction, Point as FramePoint, Step};
use crate::model::browser::viewport::{Direction, Size, size};
use crate::state::Stores;
use crate::ui::popup;
use crate::ui::widgets::{Typography, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// The strip over a page GPUI can't draw on: the handle's inset and the pill's height.
const STRIP: f32 = 40.;

const RAILS: [(Direction, &str); 8] = [
    (Direction::North, "mini-rail-n"),
    (Direction::South, "mini-rail-s"),
    (Direction::West, "mini-rail-w"),
    (Direction::East, "mini-rail-e"),
    (Direction::NorthWest, "mini-rail-nw"),
    (Direction::NorthEast, "mini-rail-ne"),
    (Direction::SouthWest, "mini-rail-sw"),
    (Direction::SouthEast, "mini-rail-se"),
];

pub struct MiniPlayer {
    stores: Stores,
    store: Entity<BrowserStore>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    gesture: Option<(TabKey, Gesture)>,
    /// The pointer is over the handle or its pill (`group-hover`), which shows the pill.
    pill: bool,
    composer_height: f32,
    _subscriptions: Vec<Subscription>,
}

struct Global_(Entity<MiniPlayer>);
impl Global for Global_ {}

/// The view that draws the player, told when a tab starts or stops floating.
struct Host(EntityId);
impl Global for Host {}

pub fn notify_host(cx: &mut App) {
    if let Some(host) = cx.try_global::<Host>().map(|h| h.0) {
        cx.notify(host);
    }
}

/// The player over the chat canvas `host` draws, while the route's thread floats a tab its
/// panel isn't showing.
pub fn render_mini_player(stores: &Stores, composer_height: Pixels, host: EntityId, cx: &mut App) -> Option<AnyElement> {
    cx.set_global(Host(host));
    let thread = super::route_thread(stores, cx)?;
    // No browser store yet: nothing can float.
    cx.try_global::<super::Global_>()?;
    let store = super::store(cx);
    let key = store.read(cx).floating_tab(&thread)?;
    if shown_in_panel(stores, &key, cx) {
        return None;
    }
    let player = match cx.try_global::<Global_>() {
        Some(global) => global.0.clone(),
        None => {
            let player = cx.new(|cx| MiniPlayer {
                stores: stores.clone(),
                store: store.clone(),
                bounds: Rc::new(Cell::new(Bounds::default())),
                gesture: None,
                pill: false,
                composer_height: 0.,
                _subscriptions: vec![cx.observe(&store, |_, _, cx| cx.notify())],
            });
            cx.set_global(Global_(player.clone()));
            player
        }
    };
    player.update(cx, |player, _| player.composer_height = f32::from(composer_height));
    Some(div().absolute().inset_0().child(player).into_any_element())
}

fn shown_in_panel(stores: &Stores, key: &TabKey, cx: &App) -> bool {
    let Some(panel) = stores.layout.read(cx).panel(&key.0).cloned() else {
        return false;
    };
    panel.is_open
        && panel.active()
            == Some(&crate::model::right_panel::Surface::Browser {
                tab_id: Some(key.1.clone()),
            })
}

impl MiniPlayer {
    fn container(&self) -> Size {
        let bounds = self.bounds.get();
        size(f64::from(f32::from(bounds.size.width)), f64::from(f32::from(bounds.size.height)))
    }

    fn source(&self, key: &TabKey, cx: &App) -> Size {
        let store = self.store.read(cx);
        let zoom = store.page(key).map_or(1., |p| p.zoom);
        let floating = store.floating.get(&key.0);
        model::browser_source(store.viewport(key).size(), floating.and_then(|f| f.source), zoom)
    }

    fn frame(&self, key: &TabKey, cx: &App) -> Option<Frame> {
        let placement = self.store.read(cx).floating.get(&key.0)?.placement;
        model::canvas_frame(
            self.container(),
            &placement,
            self.source(key, cx),
            f64::from(self.composer_height),
        )
    }

    fn begin(&mut self, key: TabKey, direction: Option<Direction>, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(frame) = self.frame(&key, cx) else { return };
        let source = self.source(&key, cx);
        self.gesture = Some((
            key,
            Gesture {
                pointer: FramePoint {
                    x: f64::from(f32::from(position.x)),
                    y: f64::from(f32::from(position.y)),
                },
                frame,
                direction,
                source,
                moved: false,
            },
        ));
        cx.notify();
    }

    fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let container = self.container();
        let Some((key, gesture)) = &mut self.gesture else { return };
        let pointer = FramePoint {
            x: f64::from(f32::from(event.position.x)),
            y: f64::from(f32::from(event.position.y)),
        };
        let step = model::step(gesture, pointer, event.pressed_button == Some(MouseButton::Left), container);
        let key = key.clone();
        match step {
            Step::Ignore => {}
            Step::End => self.end(cx),
            Step::Move(position) => {
                gesture.moved = true;
                self.store.update(cx, |store, cx| {
                    if let Some(floating) = store.floating.get_mut(&key.0) {
                        floating.placement.position = Some(position);
                        floating.placement.last = Interaction::Drag;
                        cx.notify();
                    }
                });
            }
            Step::Resize(frame) => {
                gesture.moved = true;
                self.store.update(cx, |store, cx| {
                    if let Some(floating) = store.floating.get_mut(&key.0) {
                        floating.placement.width = Some(frame.width);
                        floating.placement.position = Some(FramePoint { x: frame.x, y: frame.y });
                        floating.placement.last = Interaction::Resize;
                        cx.notify();
                    }
                });
            }
        }
    }

    /// `finishGesture`: a resize whose source changed shape under it settles to the new one.
    fn end(&mut self, cx: &mut Context<Self>) {
        let Some((key, gesture)) = self.gesture.take() else { return };
        if let (Some(direction), Some(frame)) = (gesture.direction, self.frame(&key, cx)) {
            let source = self.source(&key, cx);
            if let Some(settled) = model::settle(frame, direction, gesture.source, source, self.container()) {
                self.store.update(cx, |store, cx| {
                    if let Some(floating) = store.floating.get_mut(&key.0) {
                        floating.placement.width = Some(settled.width);
                        floating.placement.position = Some(FramePoint { x: settled.x, y: settled.y });
                        cx.notify();
                    }
                });
            }
        }
        cx.notify();
    }

    fn open_in_panel(&mut self, key: &TabKey, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.unfloat(&key.0, cx));
        let tab = key.1.clone();
        super::super::update(&self.stores, &key.0, cx, |panel| panel.open_browser(&tab));
    }
}

impl Render for MiniPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = self.bounds.clone();
        let measure = canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
            .absolute()
            .inset_0();
        let root = div().id("preview-mini-canvas").absolute().inset_0().child(measure);
        let Some(thread) = super::route_thread(&self.stores, cx) else {
            return root.into_any_element();
        };
        let Some(key) = self.store.read(cx).floating_tab(&thread) else {
            return root.into_any_element();
        };
        // The canvas isn't measured until its first frame.
        if self.bounds.get().size.width <= px(0.) {
            window.request_animation_frame();
            return root.into_any_element();
        }
        let Some(frame) = self.frame(&key, cx) else {
            return root.into_any_element();
        };
        let theme = cx.theme().clone();
        let store = self.store.read(cx);
        let page = store.page(&key).and_then(|p| p.page.clone());
        let zoom = store.page(&key).map_or(1., |p| p.zoom);
        let failed = matches!(
            store.page(&key).map(|p| p.nav_status(store.snapshot(&key))),
            Some(crate::model::browser::NavStatus::LoadFailed { .. })
        );
        let separate = store.separate_open(&key);
        let source = self.source(&key, cx);
        let strip = if DRAWS_OVER_PAGE { 0. } else { STRIP };
        // The page lays out at its source size, scaled into the player (`fitSourceContent`).
        let fit = (frame.width / source.width).min(1.);
        let key_for_zoom = key.clone();
        self.store.update(cx, |store, _| {
            store.apply_zoom(&key_for_zoom, zoom * fit);
            store.show_only(Some(key_for_zoom.clone()));
        });
        let radius = model::CORNER_RADIUS as f32;
        let (x, y, width, height) = (frame.x as f32, frame.y as f32, frame.width as f32, frame.height as f32);
        let body = match page {
            Some(page) if !failed => div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .top(px(strip))
                .child(page.element())
                .into_any_element(),
            _ => div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(radius))
                .bg(theme.muted)
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(t_jsx("Reconnecting preview…"))
                .into_any_element(),
        };
        let pill_key = key.clone();
        let close_key = key.clone();
        let separate_key = key.clone();
        let pill_open = self.pill || self.gesture.as_ref().is_some_and(|(_, g)| g.direction.is_none());
        let inset = (radius * 0.55).round().max(8.);
        let handle_key = key.clone();
        let buttons = pill_open.then(|| {
            h_flex()
                .gap(px(2.))
                .p(px(2.))
                .h(px(32.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border.opacity(0.8))
                .bg(popup::glass(cx))
                .shadow_lg()
                .child(
                    icon_xs("mini-open-panel", Lucide::PanelRight, false, false, cx)
                        .tooltip(tip(t_jsx("Open in right panel")))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| this.open_in_panel(&pill_key, cx))),
                )
                .child(
                    icon_xs("mini-separate", Lucide::PictureInPicture2, false, separate, cx)
                        .tooltip(tip(crate::i18n::t(if separate { "Close separate window" } else { "Pop into separate window" })))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let key = separate_key.clone();
                            this.store.update(cx, |store, cx| super::separate::toggle(store, &key, cx));
                        })),
                )
                .child(
                    icon_xs("mini-close", Lucide::X, false, false, cx)
                        .tooltip(tip(t_jsx("Close floating preview")))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let thread = close_key.0.clone();
                            this.store.update(cx, |store, cx| store.unfloat(&thread, cx));
                        })),
                )
        });
        let handle = div()
            .id("mini-handle")
            .absolute()
            .right(px(inset))
            .top(px(inset))
            .min_w(px(12.))
            .min_h(px(12.))
            .cursor(CursorStyle::OpenHand)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.pill != *hovered {
                    this.pill = *hovered;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.begin(handle_key.clone(), None, event.position, cx)
                }),
            )
            .map(|d| match buttons {
                Some(buttons) => d.child(buttons),
                None => d.child(
                    div()
                        .absolute()
                        .right_0()
                        .top_0()
                        .size(px(8.))
                        .rounded_full()
                        .bg(theme.foreground.opacity(0.25))
                        .border_1()
                        .border_color(theme.background.opacity(0.7)),
                ),
            });
        let rails = RAILS.map(|(direction, id)| {
            let key = key.clone();
            let rail = div().id(id).absolute().occlude();
            let rail = match direction {
                Direction::North => rail.left_0().right_0().top(px(-4.)).h(px(8.)).cursor(CursorStyle::ResizeUpDown),
                Direction::South => rail.left_0().right_0().bottom(px(-4.)).h(px(8.)).cursor(CursorStyle::ResizeUpDown),
                Direction::West => rail.top_0().bottom_0().left(px(-4.)).w(px(8.)).cursor(CursorStyle::ResizeLeftRight),
                Direction::East => rail.top_0().bottom_0().right(px(-4.)).w(px(8.)).cursor(CursorStyle::ResizeLeftRight),
                Direction::NorthWest => rail.left(px(-8.)).top(px(-8.)).size(px(16.)).cursor(CursorStyle::ResizeUpLeftDownRight),
                Direction::NorthEast => rail.right(px(-8.)).top(px(-8.)).size(px(16.)).cursor(CursorStyle::ResizeUpRightDownLeft),
                Direction::SouthWest => rail.left(px(-8.)).bottom(px(-8.)).size(px(16.)).cursor(CursorStyle::ResizeUpRightDownLeft),
                Direction::SouthEast => rail.right(px(-8.)).bottom(px(-8.)).size(px(16.)).cursor(CursorStyle::ResizeUpLeftDownRight),
            };
            rail.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.begin(key.clone(), Some(direction), event.position, cx)
                }),
            )
            .into_any_element()
        });
        let press_layer = self.gesture.is_some().then(|| {
            div()
                .id("mini-press-layer")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| this.moved(event, cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end(cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end(cx)))
        });
        let section = div()
            .id("preview-mini-player")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .h(px(height))
            .rounded(px(radius))
            .bg(theme.muted)
            .shadow_2xl()
            .child(body)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(radius))
                    .border_1()
                    .border_color(theme.border.opacity(0.8)),
            )
            .child(handle)
            .children(rails);
        root.child(section).children(press_layer).into_any_element()
    }
}
