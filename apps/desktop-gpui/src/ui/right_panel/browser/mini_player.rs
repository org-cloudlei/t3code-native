//! `ThreadPreviewMiniPlayer`: a browser tab's page or a device floating over the chat, dragged
//! by its handle, resized from its edges, with the pill that opens it in the panel, pops a page
//! into a separate window, or closes it. A page in a child window (Linux, Windows) can't have
//! GPUI drawn over it, so there the page starts under a strip that holds the handle. The chat
//! lane narrows beside the player (`resolveChatCanvasLayout`).

use crate::i18n::t_jsx;
use super::super::icon_xs;
use super::super::webview::DRAWS_OVER_PAGE;
use super::{BrowserStore, FloatSource};
use crate::model::browser::mini_player::{self as model, Frame, Gesture, Interaction, Placement, Point as FramePoint, Step};
use crate::model::browser::viewport::{Direction, Size, size};
use crate::model::right_panel::{DeviceTarget, Surface};
use crate::state::Stores;
use crate::ui::popup;
use crate::ui::right_panel::device::DeviceView;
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
    /// The thread and source key a press started on, and the gesture.
    gesture: Option<(String, String, Gesture)>,
    /// The pointer is over the handle or its pill (`group-hover`), which shows the pill.
    pill: bool,
    composer_height: f32,
    /// The floating device's view, as its panel tab shows it.
    device: Option<(DeviceTarget, Entity<DeviceView>)>,
    /// The chat lane's end inset the chat was last told of.
    inset: Cell<Option<f32>>,
    /// Where the player last covered the details card, which folds it.
    over_card: Cell<Option<(i32, i32, i32)>>,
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

/// What floats over the route's thread and isn't in its open panel.
fn shown(stores: &Stores, cx: &App) -> Option<(String, FloatSource)> {
    let thread = super::route_thread(stores, cx)?;
    let store = cx.try_global::<super::Global_>()?.0.read(cx);
    let source = match store.floating.get(&thread)?.source.clone() {
        FloatSource::Browser(_) => FloatSource::Browser(store.floating_tab(&thread)?.1),
        device => device,
    };
    (!shown_in_panel(stores, &thread, &source, cx)).then_some((thread, source))
}

/// The player over the chat canvas `host` draws, while the route's thread floats a tab or a
/// device its panel isn't showing.
pub fn render_mini_player(stores: &Stores, composer_height: Pixels, host: EntityId, cx: &mut App) -> Option<AnyElement> {
    cx.set_global(Host(host));
    let thread = super::route_thread(stores, cx)?;
    let store = cx.try_global::<super::Global_>()?.0.clone();
    if let Some(device) = store.read(cx).floating_device(&thread).cloned() {
        let devices = super::super::device::store(cx);
        let ended = {
            let devices = devices.read(cx);
            devices.loaded
                && devices
                    .state
                    .session_device(&thread, &device.host_id, &device.device_id)
                    .is_none()
        };
        // `dockFloatingPreviewInPanel`: the open panel shows the device again; and a device
        // whose session ended has nothing left to show.
        if ended || shown_in_panel(stores, &thread, &FloatSource::Device(device), cx) {
            store.update(cx, |store, cx| store.unfloat(&thread, cx));
        }
    }
    shown(stores, cx)?;
    let player = match cx.try_global::<Global_>() {
        Some(global) => global.0.clone(),
        None => {
            let screens = crate::ui::right_panel::device_screen::screens(cx);
            let player = cx.new(|cx| MiniPlayer {
                stores: stores.clone(),
                store: store.clone(),
                bounds: Rc::new(Cell::new(Bounds::default())),
                gesture: None,
                pill: false,
                composer_height: 0.,
                device: None,
                inset: Cell::new(None),
                over_card: Cell::new(None),
                _subscriptions: vec![
                    cx.observe(&store, |_, _, cx| cx.notify()),
                    cx.observe(&screens, |_, _, cx| cx.notify()),
                ],
            });
            cx.set_global(Global_(player.clone()));
            player
        }
    };
    player.update(cx, |player, _| player.composer_height = f32::from(composer_height));
    Some(div().absolute().inset_0().child(player).into_any_element())
}

/// The floating player's layout over the route's chat, while one shows there.
pub fn player_layout(stores: &Stores, window: &Window, cx: &App) -> Option<model::CanvasLayout> {
    let (thread, source) = shown(stores, cx)?;
    cx.try_global::<Global_>()?.0.read(cx).layout(&thread, &source, window, cx)
}

/// `--chat-lane-inset-end` beside the floating player, while one shows over the route's chat.
pub fn chat_inset(stores: &Stores, window: &Window, cx: &App) -> Option<f32> {
    let (thread, source) = shown(stores, cx)?;
    let player = cx.try_global::<Global_>()?.0.read(cx);
    let inset = player.layout(&thread, &source, window, cx)?.chat.inset_end as f32;
    player.inset.set(Some(inset));
    Some(inset)
}

fn shown_in_panel(stores: &Stores, thread: &str, source: &FloatSource, cx: &App) -> bool {
    let Some(panel) = stores.layout.read(cx).panel(thread).cloned() else {
        return false;
    };
    let surface = match source {
        FloatSource::Browser(tab_id) => Surface::Browser {
            tab_id: Some(tab_id.clone()),
        },
        FloatSource::Device(target) => Surface::Device {
            target: Some(target.clone()),
        },
    };
    panel.is_open && panel.active() == Some(&surface)
}

impl MiniPlayer {
    fn container(&self) -> Size {
        let bounds = self.bounds.get();
        size(f64::from(f32::from(bounds.size.width)), f64::from(f32::from(bounds.size.height)))
    }

    fn source(&self, thread: &str, source: &FloatSource, cx: &App) -> Size {
        let store = self.store.read(cx);
        match source {
            FloatSource::Browser(tab_id) => {
                let key = (thread.to_owned(), tab_id.clone());
                let zoom = store.page(&key).map_or(1., |p| p.zoom);
                let fitted = store.floating.get(thread).and_then(|f| f.fitted);
                model::browser_source(store.viewport(&key).size(), fitted, zoom)
            }
            FloatSource::Device(target) => {
                let screen = crate::ui::right_panel::device_screen::screen_of(&target.host_id, &target.device_id, cx);
                model::device_source(
                    &target.platform,
                    screen.map(|s| (size(s.width as f64, s.height as f64), s.orientation.landscape())),
                )
            }
        }
    }

    fn layout(&self, thread: &str, source: &FloatSource, window: &Window, cx: &App) -> Option<model::CanvasLayout> {
        let placement = self.store.read(cx).floating.get(thread)?.placement;
        let container = self.container();
        if container.width <= 0. || container.height <= 0. {
            return None;
        }
        let card = crate::ui::details::player_obstacle(&self.stores, window, cx);
        let canvas = model::Canvas {
            padding: f64::from(f32::from(crate::ui::chat::lane_gutter(window))),
            max_chat_width: f64::from(crate::ui::chat::lane_max(cx)),
            details_card: card.map(|(left, right, bottom)| {
                (model::Span { left: f64::from(left), right: f64::from(right) }, f64::from(bottom))
            }),
            ..model::Canvas::new(container, f64::from(self.composer_height))
        };
        Some(model::chat_canvas_layout(&canvas, Some((&placement, self.source(thread, source, cx)))))
    }

    /// Whether the player's cover of the details card changed since the chat was last told.
    fn track_card(&self, layout: Option<&model::CanvasLayout>) -> bool {
        let over = layout
            .filter(|layout| layout.overlaps_details_card)
            .and_then(|layout| layout.frame)
            .map(|frame| (frame.x.round() as i32, frame.y.round() as i32, frame.width.round() as i32));
        over != self.over_card.replace(over)
    }

    fn frame(&self, thread: &str, source: &FloatSource, window: &Window, cx: &App) -> Option<Frame> {
        self.layout(thread, source, window, cx)?.frame
    }

    fn begin(&mut self, thread: String, source: FloatSource, direction: Option<Direction>, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(frame) = self.frame(&thread, &source, window, cx) else { return };
        let size = self.source(&thread, &source, cx);
        self.gesture = Some((
            thread,
            source.key(),
            Gesture {
                pointer: FramePoint {
                    x: f64::from(f32::from(position.x)),
                    y: f64::from(f32::from(position.y)),
                },
                frame,
                direction,
                source: size,
                moved: false,
            },
        ));
        cx.notify();
    }

    fn place(&mut self, thread: &str, placement: impl FnOnce(&mut Placement), window: &Window, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            if let Some(floating) = store.floating.get_mut(thread) {
                placement(&mut floating.placement);
                cx.notify();
            }
        });
        // The chat lane follows the player while it narrows beside it, and the details card
        // folds above it.
        let layout = shown(&self.stores, cx).and_then(|(thread, source)| self.layout(&thread, &source, window, cx));
        let inset = layout.map(|layout| layout.chat.inset_end as f32);
        let folds = self.track_card(layout.as_ref());
        if inset != self.inset.get() || folds {
            self.inset.set(inset);
            notify_host(cx);
        }
    }

    fn moved(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let container = self.container();
        let Some((thread, key, gesture)) = &mut self.gesture else { return };
        if self.store.read(cx).floating.get(thread.as_str()).map(|f| f.source.key()).as_ref() != Some(key) {
            self.gesture = None;
            cx.notify();
            return;
        }
        let pointer = FramePoint {
            x: f64::from(f32::from(event.position.x)),
            y: f64::from(f32::from(event.position.y)),
        };
        let step = model::step(gesture, pointer, event.pressed_button == Some(MouseButton::Left), container);
        let thread = thread.clone();
        match step {
            Step::Ignore => {}
            Step::End => self.end(window, cx),
            Step::Move(position) => {
                gesture.moved = true;
                self.place(&thread, |placement| {
                    placement.position = Some(position);
                    placement.last = Interaction::Drag;
                }, window, cx);
            }
            Step::Resize(frame) => {
                gesture.moved = true;
                self.place(&thread, |placement| {
                    placement.width = Some(frame.width);
                    placement.position = Some(FramePoint { x: frame.x, y: frame.y });
                    placement.last = Interaction::Resize;
                }, window, cx);
            }
        }
    }

    /// `finishGesture`: a resize whose source changed shape under it settles to the new one.
    fn end(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some((thread, _, gesture)) = self.gesture.take() else { return };
        let source = self.store.read(cx).floating.get(&thread).map(|f| f.source.clone());
        if let (Some(direction), Some(source)) = (gesture.direction, source)
            && let Some(frame) = self.frame(&thread, &source, window, cx)
        {
            let size = self.source(&thread, &source, cx);
            if let Some(settled) = model::settle(frame, direction, gesture.source, size, self.container()) {
                self.place(&thread, |placement| {
                    placement.width = Some(settled.width);
                    placement.position = Some(FramePoint { x: settled.x, y: settled.y });
                }, window, cx);
            }
        }
        cx.notify();
    }

    fn open_in_panel(&mut self, thread: &str, source: &FloatSource, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.unfloat(thread, cx));
        let source = source.clone();
        super::super::update(&self.stores, thread, cx, move |panel| match source {
            FloatSource::Browser(tab_id) => panel.open_browser(&tab_id),
            FloatSource::Device(target) => {
                panel.open_device(target);
                panel.is_open = true;
            }
        });
    }

    fn device_view(&mut self, thread: &str, target: &DeviceTarget, cx: &mut Context<Self>) -> Entity<DeviceView> {
        if let Some((shown, view)) = &self.device
            && shown == target
        {
            return view.clone();
        }
        let (thread, target) = (thread.to_owned(), target.clone());
        let view = cx.new(|cx| DeviceView::floating(thread, target.clone(), cx));
        self.device = Some((target, view.clone()));
        view
    }
}

impl Render for MiniPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = self.bounds.clone();
        let measure = canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
            .absolute()
            .inset_0();
        let root = div().id("preview-mini-canvas").absolute().inset_0().child(measure);
        let Some((thread, source)) = shown(&self.stores, cx) else {
            self.device = None;
            return root.into_any_element();
        };
        // The canvas isn't measured until its first frame.
        if self.bounds.get().size.width <= px(0.) {
            window.request_animation_frame();
            return root.into_any_element();
        }
        let Some(layout) = self.layout(&thread, &source, window, cx) else {
            return root.into_any_element();
        };
        let Some(frame) = layout.frame else {
            return root.into_any_element();
        };
        // The chat lane narrows beside the player; a newly measured canvas moves it too.
        let inset = Some(layout.chat.inset_end as f32);
        let folds = self.track_card(Some(&layout));
        if inset != self.inset.get() || folds {
            self.inset.set(inset);
            notify_host(cx);
        }
        let theme = cx.theme().clone();
        let player = size(frame.width, frame.height);
        let mut recording = false;
        let (radius, body, separate) = match &source {
            FloatSource::Browser(tab_id) => {
                let key = (thread.clone(), tab_id.clone());
                recording = crate::media::recording::active(&key, window, cx);
                let store = self.store.read(cx);
                let page = store.page(&key).and_then(|p| p.page.clone());
                let zoom = store.page(&key).map_or(1., |p| p.zoom);
                let failed = matches!(
                    store.page(&key).map(|p| p.nav_status(store.snapshot(&key))),
                    Some(crate::model::browser::NavStatus::LoadFailed { .. })
                );
                let separate = store.separate_open(&key);
                let size = self.source(&thread, &source, cx);
                let strip = if DRAWS_OVER_PAGE { 0. } else { STRIP };
                // The page lays out at its source size, scaled into the player (`fitSourceContent`).
                let fit = (frame.width / size.width).min(1.);
                self.store.update(cx, |store, _| {
                    store.apply_zoom(&key, zoom * fit);
                    store.show_only(Some(key.clone()));
                });
                let radius = model::CORNER_RADIUS as f32;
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
                (radius, body, Some((key, separate)))
            }
            FloatSource::Device(target) => {
                self.store.update(cx, |store, _| store.show_only(None));
                let radius = model::device_corner_radius(&target.platform, player) as f32;
                let view = self.device_view(&thread, target, cx);
                let body = div()
                    .absolute()
                    .inset_0()
                    .overflow_hidden()
                    .rounded(px(radius))
                    .child(view)
                    .into_any_element();
                (radius, body, None)
            }
        };
        let pill_open = self.pill || self.gesture.as_ref().is_some_and(|(_, _, g)| g.direction.is_none());
        let inset = (radius * 0.55).round().max(8.);
        let open_source = source.clone();
        let open_thread = thread.clone();
        let close_thread = thread.clone();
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
                .when(recording, |d| {
                    d.child(
                        div()
                            .size(px(24.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(px(8.)).rounded_full().bg(theme.danger)),
                    )
                })
                .child(
                    icon_xs("mini-open-panel", Lucide::PanelRight, false, false, cx)
                        .tooltip(tip(t_jsx("Open in right panel")))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| this.open_in_panel(&open_thread, &open_source, cx))),
                )
                .children(separate.clone().map(|(key, separate)| {
                    icon_xs("mini-separate", Lucide::PictureInPicture2, false, separate, cx)
                        .tooltip(tip(crate::i18n::t(if separate { "Close separate window" } else { "Pop into separate window" })))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let key = key.clone();
                            this.store.update(cx, |store, cx| super::separate::toggle(store, &key, cx));
                        }))
                }))
                .child(
                    icon_xs("mini-close", Lucide::X, false, false, cx)
                        .tooltip(tip(t_jsx("Close floating preview")))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let thread = close_thread.clone();
                            this.store.update(cx, |store, cx| store.unfloat(&thread, cx));
                        })),
                )
        });
        let handle_source = source.clone();
        let handle_thread = thread.clone();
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
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.begin(handle_thread.clone(), handle_source.clone(), None, event.position, window, cx)
                }),
            )
            .map(|d| match buttons {
                Some(buttons) => d.child(buttons),
                // The web pulses the recording dot; it holds still here.
                None => d.child(
                    div()
                        .absolute()
                        .right_0()
                        .top_0()
                        .size(px(8.))
                        .rounded_full()
                        .bg(if recording { theme.danger } else { theme.foreground.opacity(0.25) })
                        .border_1()
                        .border_color(theme.background.opacity(0.7)),
                ),
            });
        let rails = RAILS.map(|(direction, id)| {
            let (thread, source) = (thread.clone(), source.clone());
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
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.begin(thread.clone(), source.clone(), Some(direction), event.position, window, cx)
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
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| this.moved(event, window, cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| this.end(window, cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, window, cx| this.end(window, cx)))
        });
        let (x, y, width, height) = (frame.x as f32, frame.y as f32, frame.width as f32, frame.height as f32);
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
