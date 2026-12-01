//! An open device's screen: `DeviceWorkspace` with `DeviceStreamView` in flat view,
//! `DeviceControlsRail` and `DeviceToolsPanel`, over `media::device_stream`. Touches, keys and
//! pasted text go to the device; the stream runs only while the tab shows it, as the web's
//! session atom does. The floating player shows the bare stream (`DeviceMiniPlayer`).

use super::device::{self as devices, DetailView, Done, loading};
use super::device_tools::{self, Tools};
use crate::i18n::{t, t_ctx, t_jsx, t_with};
use crate::media::device_hub::{self as hub, AxElement, Fold};
use crate::media::device_stream::{self as stream, Button, Event, Input, Phase, Screen, Status};
use crate::media::{Frame, Image, Sink};
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// `CONTROLS_RAIL_WIDTH`.
const RAIL_WIDTH: f32 = 56.;
/// How long a reconnect keeps the last frame before saying it waits for video.
const WAITING_AFTER: Duration = Duration::from_secs(2);

pub type Action = Rc<dyn Fn(&mut App)>;

pub struct Device {
    pub target: stream::Target,
    pub name: String,
    pub description: String,
    /// `local`, `ssh`, `eas` or `simlock`.
    pub host_kind: String,
}

/// What the rail's menu does with the device's tab.
pub struct Actions {
    pub close: Action,
    pub power_off: Action,
    /// `onFloat`.
    pub float: Action,
}

/// The screen each device's stream reported last (`deviceStreamScreenAtom`), which the
/// floating player sizes itself by.
#[derive(Default)]
pub struct Screens(HashMap<String, Screen>);

struct ScreensGlobal(Entity<Screens>);
impl Global for ScreensGlobal {}

pub fn screens(cx: &mut App) -> Entity<Screens> {
    if let Some(global) = cx.try_global::<ScreensGlobal>() {
        return global.0.clone();
    }
    let entity = cx.new(|_| Screens::default());
    cx.set_global(ScreensGlobal(entity.clone()));
    entity
}

fn screen_key(host_id: &str, device_id: &str) -> String {
    format!("{host_id}\u{0}{device_id}")
}

/// The device's last reported screen, if a stream reported one.
pub fn screen_of(host_id: &str, device_id: &str, cx: &App) -> Option<Screen> {
    let global = cx.try_global::<ScreensGlobal>()?;
    global.0.read(cx).0.get(&screen_key(host_id, device_id)).copied()
}

/// `AndroidFoldView`, with the change in flight and why the last one failed.
#[derive(Default)]
struct FoldView {
    fold: Option<Fold>,
    /// What the controls show, an optimistic posture while a change is in flight.
    angle: Option<f64>,
    pending: bool,
    error: Option<String>,
    /// The screen size the fold was last read at; a new size may mean a new posture.
    read_at: Option<(u32, u32)>,
    _read: Option<Task<()>>,
}

pub struct DeviceScreen {
    pub(super) stores: Stores,
    pub(super) device: Device,
    actions: Option<Actions>,
    stream: Option<stream::Stream>,
    sink: Option<std::sync::Arc<Sink>>,
    status: Status,
    detail: Option<String>,
    has_frame: bool,
    screen: Option<Screen>,
    input: (bool, Option<String>),
    frame: Option<Frame>,
    waiting_shown: bool,
    pointer: Option<(f32, f32)>,
    modifiers: Modifiers,
    frame_box: Rc<Cell<Bounds<Pixels>>>,
    host_box: Rc<Cell<Bounds<Pixels>>>,
    root_box: Rc<Cell<Bounds<Pixels>>>,
    screenshot_pending: bool,
    screenshot_error: Option<String>,
    focus: FocusHandle,
    /// The host's settings and the last action's error (`useDeviceControls`).
    pub(super) view: DetailView,
    pub(super) host_diagnostics: Option<String>,
    /// `deviceForegroundAtom`: `None` until serve-sim reports an app.
    foreground: Option<Option<hub::Foreground>>,
    _foreground: Option<(hub::Watch, Task<()>)>,
    tools_open: bool,
    pub(super) tools: Option<Tools>,
    pub(super) ax_overlay: bool,
    ax: Vec<AxElement>,
    _ax_poll: Option<Task<()>>,
    fold: FoldView,
    _tasks: Vec<Task<()>>,
    _waiting: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl DeviceScreen {
    /// A device tab's screen with its rail, or (without `actions`) the floating player's.
    pub fn new(device: Device, actions: Option<Actions>, host_diagnostics: Option<String>, cx: &mut Context<Self>) -> Self {
        let store = devices::store(cx);
        let subscriptions = vec![cx.observe(&store, |this: &mut Self, store, cx| {
            let target = &this.device.target;
            let view = store.read(cx).detail(&target.host_id, &target.device_id);
            if view != this.view {
                this.view = view;
                cx.notify();
            }
        })];
        let mut this = Self {
            stores: Stores::get(cx),
            device,
            actions,
            stream: None,
            sink: None,
            status: Status::Connecting,
            detail: None,
            has_frame: false,
            screen: None,
            input: (false, None),
            frame: None,
            waiting_shown: false,
            pointer: None,
            modifiers: Modifiers::default(),
            frame_box: Rc::default(),
            host_box: Rc::default(),
            root_box: Rc::default(),
            screenshot_pending: false,
            screenshot_error: None,
            focus: cx.focus_handle(),
            view: DetailView::default(),
            host_diagnostics,
            foreground: None,
            _foreground: None,
            tools_open: false,
            tools: None,
            ax_overlay: false,
            ax: Vec::new(),
            _ax_poll: None,
            fold: FoldView::default(),
            _tasks: Vec::new(),
            _waiting: None,
            _subscriptions: subscriptions,
        };
        this.start(cx);
        if this.runs_host_commands() {
            this.watch_controls(cx);
        }
        cx.on_release(|this, cx| this.retire(cx)).detach();
        this
    }

    fn bare(&self) -> bool {
        self.actions.is_none()
    }

    /// Settings and tools run commands on the device's own machine, which Expo and Simlock
    /// don't expose.
    fn runs_host_commands(&self) -> bool {
        !self.bare() && matches!(self.device.host_kind.as_str(), "local" | "ssh")
    }

    /// `deviceDetailReadAtom` and `deviceForegroundAtom` while the tab shows the device.
    fn watch_controls(&mut self, cx: &mut Context<Self>) {
        let target = self.device.target.clone();
        let store = devices::store(cx);
        self.view = store.read(cx).detail(&target.host_id, &target.device_id);
        store.update(cx, |store, cx| store.read_detail(&target.host_id, &target.device_id, cx));
        if target.platform != "ios" {
            return;
        }
        let (watch, messages) = hub::watch(&self.stores.client, &target, "/appstate", "");
        let task = cx.spawn(async move |this, cx| {
            while let Ok(message) = messages.recv().await {
                let Some(app) = hub::foreground_message(&message) else { continue };
                if this
                    .update(cx, |this, cx| {
                        this.foreground = Some(app);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        self._foreground = Some((watch, task));
    }

    pub(super) fn controls(&self, _: &App) -> DetailView {
        self.view.clone()
    }

    /// `foregroundApp`: serve-sim's report once it made one, else the detail's.
    pub(super) fn foreground_app(&self) -> Option<String> {
        match &self.foreground {
            Some(app) => app.as_ref().map(|app| app.id.clone()),
            None => self.view.detail.as_ref()?.foreground_app.as_ref().map(|app| app.id.clone()),
        }
    }

    /// `controls.disabled`.
    fn controls_disabled(&self) -> bool {
        !self.runs_host_commands() || self.view.pending || self.view.detail.is_none()
    }

    pub(super) fn act(&mut self, body: Value, done: Option<Done>, cx: &mut Context<Self>) {
        if !self.runs_host_commands() {
            if let Some(done) = done {
                done(false, cx);
            }
            return;
        }
        let target = self.device.target.clone();
        devices::store(cx).update(cx, |store, cx| store.act(&target.host_id, &target.device_id, body, done, cx));
    }

    pub(super) fn set_tools(&mut self, open: bool, cx: &mut Context<Self>) {
        self.tools_open = open;
        if !open {
            self.tools = None;
        }
        cx.notify();
    }

    /// The accessibility overlay: the hub's element frames, read again every two seconds.
    pub(super) fn set_ax_overlay(&mut self, on: bool, cx: &mut Context<Self>) {
        self.ax_overlay = on;
        if !on {
            self._ax_poll = None;
            self.ax.clear();
            cx.notify();
            return;
        }
        let (client, target) = (self.stores.client.clone(), self.device.target.clone());
        self._ax_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let (client, target) = (client.clone(), target.clone());
                let runner = client.clone();
                let tree = runner.spawn(async move { hub::ax_tree(&client, &target).await });
                // A failed read keeps the last frames on screen.
                if let Ok(Ok(elements)) = tree.recv().await
                    && this
                        .update(cx, |this, cx| {
                            this.ax = elements;
                            cx.notify();
                        })
                        .is_err()
                {
                    return;
                }
                cx.background_executor().timer(hub::AX_POLL_INTERVAL).await;
            }
        }));
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.status = Status::Connecting;
        self.detail = None;
        self.has_frame = false;
        self.retire(cx);
        let (sink, woken) = Sink::new();
        let (stream, events) =
            stream::Stream::start(&self.stores.client, self.device.target.clone(), sink.clone());
        self.stream = Some(stream);
        self.sink = Some(sink);
        let frames = cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                let alive = this.update(cx, |this, cx| {
                    let update = this.sink.as_ref().map(|sink| sink.take());
                    if let Some(frame) = update.and_then(|u| u.frame) {
                        this.retire(cx);
                        this.frame = Some(frame);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        let news = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this.update(cx, |this, cx| this.event(event, cx)).is_err() {
                    return;
                }
            }
        });
        self._tasks = vec![frames, news];
    }

    fn retire(&mut self, cx: &mut App) {
        if let Some(Frame { image: Image::Bgra(image), .. }) = self.frame.take() {
            cx.drop_image(image, None);
        }
    }

    fn event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Status(status, detail) => {
                if status == Status::Streaming {
                    self.has_frame = true;
                }
                self.status = status;
                self.detail = detail;
                self.waiting_shown = false;
                self._waiting = (status == Status::Connecting && self.has_frame).then(|| {
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(WAITING_AFTER).await;
                        let _ = this.update(cx, |this, cx| {
                            this.waiting_shown = true;
                            cx.notify();
                        });
                    })
                });
                self.read_fold(cx);
            }
            Event::Screen(screen) => {
                self.screen = Some(screen);
                let key = screen_key(&self.device.target.host_id, &self.device.target.device_id);
                screens(cx).update(cx, |screens, cx| {
                    if screens.0.insert(key, screen) != Some(screen) {
                        cx.notify();
                    }
                });
                self.read_fold(cx);
            }
            Event::Input(connected, detail) => {
                if !connected {
                    self.pointer = None;
                }
                self.input = (connected, detail);
            }
        }
        cx.notify();
    }

    /// `androidFoldReadAtom`: reads an emulator's fold once it streams at a new screen size,
    /// retrying failures until the hub refuses the ticket.
    fn read_fold(&mut self, cx: &mut Context<Self>) {
        if self.bare() || self.device.target.platform != "android" || self.status != Status::Streaming || self.fold.pending {
            return;
        }
        let Some(screen) = self.screen else { return };
        let size = (screen.width as u32, screen.height as u32);
        if self.fold.read_at == Some(size) {
            return;
        }
        self.fold.read_at = Some(size);
        let (client, target) = (self.stores.client.clone(), self.device.target.clone());
        self.fold._read = Some(cx.spawn(async move |this, cx| {
            loop {
                let (client, target) = (client.clone(), target.clone());
                let runner = client.clone();
                let read = runner.spawn(async move { hub::fold(&client, &target, None).await });
                match read.recv().await {
                    Ok(Ok(fold)) => {
                        let _ = this.update(cx, |this, cx| {
                            if !this.fold.pending {
                                this.fold.angle = fold.supported.then(|| hub::fold_angle(&fold));
                                this.fold.fold = Some(fold);
                                cx.notify();
                            }
                        });
                        return;
                    }
                    Ok(Err(error)) if error.status == 401 => return,
                    Ok(Err(_)) => cx.background_executor().timer(hub::FOLD_RETRY).await,
                    Err(_) => return,
                }
            }
        }));
    }

    /// `DeviceAndroidFoldControls.change`.
    fn change_fold(&mut self, posture: &'static str, cx: &mut Context<Self>) {
        if self.fold.pending || self.status != Status::Streaming {
            return;
        }
        self.fold.pending = true;
        self.fold.error = None;
        self.fold._read = None;
        self.fold.angle = Some(if posture == "closed" { 0. } else { 180. });
        let (client, target) = (self.stores.client.clone(), self.device.target.clone());
        let runner = client.clone();
        let change = runner.spawn(async move {
            tokio::time::timeout(hub::FOLD_TIMEOUT, hub::fold(&client, &target, Some(posture))).await
        });
        cx.spawn(async move |this, cx| {
            let result = change.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.fold.pending = false;
                match result {
                    Ok(Ok(Ok(fold))) => {
                        this.fold.angle = Some(hub::fold_angle(&fold));
                        this.fold.fold = Some(fold);
                    }
                    failed => {
                        this.fold.angle = this.fold.fold.as_ref().map(hub::fold_angle);
                        this.fold.error = Some(match failed {
                            Ok(Err(_)) => t("Fold command timed out."),
                            Ok(Ok(Err(error))) if !error.message.is_empty() => error.message,
                            _ => t("Could not change fold posture."),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn send(&self, input: Input) {
        if let Some(stream) = &self.stream {
            stream.send(input);
        }
    }

    fn reconnect(&mut self, cx: &mut Context<Self>) {
        self.status = Status::Connecting;
        self.detail = None;
        self.send(Input::Reconnect);
        cx.notify();
    }

    /// `normalizedPoint`: the pointer within the shown frame, clamped to it.
    fn point(&self, position: Point<Pixels>) -> (f32, f32) {
        let bounds = self.frame_box.get();
        let x = f32::from(position.x - bounds.origin.x) / f32::from(bounds.size.width).max(1.);
        let y = f32::from(position.y - bounds.origin.y) / f32::from(bounds.size.height).max(1.);
        (x.clamp(0., 1.), y.clamp(0., 1.))
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform && keystroke.key != "r" {
            return;
        }
        // Paste chords paste.
        if (keystroke.modifiers.control && keystroke.key == "v")
            || (keystroke.modifiers.shift && keystroke.key == "insert")
        {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.send(Input::Text(text));
            }
            cx.stop_propagation();
            return;
        }
        cx.stop_propagation();
        self.send(Input::Key {
            key: keystroke.key.clone(),
            text: keystroke.key_char.clone(),
            down: true,
        });
    }

    fn on_key_up(&mut self, event: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.send(Input::Key {
            key: event.keystroke.key.clone(),
            text: None,
            down: false,
        });
    }

    /// Modifier keys go to the device as their own HID presses.
    fn on_modifiers(&mut self, event: &ModifiersChangedEvent, _: &mut Window, _: &mut Context<Self>) {
        let before = self.modifiers;
        let after = event.modifiers;
        for (was, is, usage) in [
            (before.control, after.control, 0xe0),
            (before.shift, after.shift, 0xe1),
            (before.alt, after.alt, 0xe2),
            (before.platform, after.platform, 0xe3),
        ] {
            if was != is {
                self.send(Input::Modifier { usage, down: is });
            }
        }
        self.modifiers = after;
    }

    /// `saveScreenshot`: the hub's PNG, saved where the person picks, as a download is.
    fn screenshot(&mut self, cx: &mut Context<Self>) {
        if self.screenshot_pending {
            return;
        }
        self.screenshot_pending = true;
        self.screenshot_error = None;
        let client = self.stores.client.clone();
        let target = self.device.target.clone();
        let millis = chrono::Utc::now().timestamp_millis();
        let name: String = self
            .device
            .name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
            .collect();
        let file_name = format!("{name}-{millis}.png");
        let runner = client.clone();
        let capture = runner.spawn(async move { stream::screenshot(&client, &target).await });
        cx.spawn(async move |this, cx| {
            let result = capture.recv().await.unwrap_or_else(|_| Err(String::new()));
            let png = match result {
                Ok(png) => png,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.screenshot_pending = false;
                        this.screenshot_error = Some(if error.is_empty() {
                            t("Screenshot capture failed. Try again.")
                        } else {
                            error
                        });
                        cx.notify();
                    });
                    return;
                }
            };
            let directory = dirs::download_dir().unwrap_or_else(std::env::temp_dir);
            let picked = cx.update(|cx| cx.prompt_for_new_path(&directory, Some(&file_name)));
            if let Ok(Ok(Some(path))) = picked.await {
                let _ = std::fs::write(path, png);
            }
            let _ = this.update(cx, |this, cx| {
                this.screenshot_pending = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rail_button(
        &self,
        id: &'static str,
        icon: Lucide,
        label: String,
        enabled: bool,
        pressed: bool,
        cx: &App,
    ) -> Stateful<Div> {
        rail_button(id, lucide(icon).size(px(16.)).into_any_element(), label, enabled, pressed, 28., cx)
    }

    /// A rail button that opens a menu to its side.
    #[allow(clippy::too_many_arguments)]
    fn rail_menu(
        &self,
        id: &'static str,
        icon: Lucide,
        label: String,
        enabled: bool,
        anchor: Anchor,
        content: impl Fn(Entity<gpui_kit::component::popover::PopoverState>, &mut App) -> Div + 'static,
        cx: &App,
    ) -> AnyElement {
        let trigger = self.rail_button(id, icon, label, enabled, false, cx);
        if !enabled {
            return trigger.into_any_element();
        }
        let content = Rc::new(content);
        Popover::new(SharedString::from(format!("{id}-menu")))
            .appearance(false)
            .anchor(anchor)
            .trigger(popup::trigger(trigger.cursor_pointer()))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                content(popover, cx)
            })
            .into_any_element()
    }

    /// `DeviceControlsRail`.
    fn render_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let input = self.input.0;
        let streaming = self.status == Status::Streaming;
        let platform = self.device.target.platform.clone();
        let simlock = self.device.host_kind == "simlock";
        let host_commands = self.runs_host_commands();
        let controls_disabled = self.controls_disabled();
        let settings = self.view.detail.as_ref().map(|d| d.settings.clone()).unwrap_or_default();
        let divider = || div().my_1().h_px().w(px(20.)).flex_none().bg(theme.border.opacity(0.7));
        let press = |button: Button| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, _| this.send(Input::Button(button)))
        };
        let view = cx.entity().downgrade();
        let act = move |body: Value| {
            let view = view.clone();
            move |cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.act(body.clone(), None, cx));
            }
        };
        let mut buttons: Vec<AnyElement> = vec![
            self.rail_button("device-home", Lucide::House, t_ctx("Home", "device home button"), input, false, cx)
                .when(input, |d| d.on_click(press(Button::Home)))
                .into_any_element(),
        ];
        if platform == "android" {
            buttons.push(
                self.rail_button("device-back", Lucide::ChevronLeft, t_ctx("Back", "device back button"), input, false, cx)
                    .when(input, |d| d.on_click(press(Button::Back)))
                    .into_any_element(),
            );
            buttons.push(
                self.rail_button("device-recents", Lucide::Square, t_ctx("Recents", "Android recent apps button"), input, false, cx)
                    .when(input, |d| d.on_click(press(Button::Recents)))
                    .into_any_element(),
            );
            if host_commands {
                let act = act.clone();
                buttons.push(self.rail_menu(
                    "device-rotate",
                    Lucide::RotateCcw,
                    t("Rotate device"),
                    !controls_disabled,
                    Anchor::TopRight,
                    move |popover, cx| {
                        let item = |id: &'static str, label: String, value: &'static str| {
                            let (act, popover) = (act.clone(), popover.clone());
                            popup::item(id, cx).child(label).on_click(move |_, window, cx| {
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                act(json!({"type": "setOrientation", "value": value}))(cx);
                            })
                        };
                        popup::menu(cx)
                            .child(item("device-rotate-portrait", t_jsx("Portrait"), "portrait"))
                            .child(item("device-rotate-landscape", t_jsx("Landscape"), "landscape_left"))
                    },
                    cx,
                ));
            }
        } else if !simlock {
            buttons.push(
                self.rail_button("device-rotate", Lucide::RotateCcw, t("Rotate device"), input, false, cx)
                    .when(input, |d| d.on_click(cx.listener(|this, _, _, _| this.send(Input::Rotate))))
                    .into_any_element(),
            );
        }
        if host_commands {
            buttons.push(divider().into_any_element());
            let dark = settings.appearance.as_deref() == Some("dark");
            let next = if dark { "light" } else { "dark" };
            let enabled = !controls_disabled && settings.appearance.is_some();
            let label = if next == "light" { t("Switch device to light mode") } else { t("Switch device to dark mode") };
            buttons.push(
                self.rail_button("device-appearance", if dark { Lucide::Sun } else { Lucide::Moon }, label, enabled, false, cx)
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.act(json!({"type": "setAppearance", "value": next}), None, cx)
                        }))
                    })
                    .into_any_element(),
            );
            let current = settings.text_size.clone();
            let act = act.clone();
            buttons.push(self.rail_menu(
                "device-text-size",
                Lucide::Type,
                t("Device text size"),
                !controls_disabled && settings.text_size.is_some(),
                Anchor::TopRight,
                move |popover, cx| {
                    let highlight = cx.theme().foreground.opacity(0.08);
                    popup::menu(cx).children(
                        [("small", "Small"), ("default", "Default"), ("large", "Large"), ("extra-large", "Extra large")]
                            .into_iter()
                            .map(|(value, label)| {
                                let checked = current.as_deref() == Some(value);
                                let (act, popover) = (act.clone(), popover.clone());
                                popup::item(SharedString::from(format!("device-text-size-{value}")), cx)
                                    .when(checked, |d| d.bg(highlight))
                                    .child(div().flex_1().child(t(label)))
                                    .when(checked, |d| d.child(lucide(Lucide::Check).size(px(14.)).flex_none()))
                                    .on_click(move |_, window, cx| {
                                        popover.update(cx, |state, cx| state.dismiss(window, cx));
                                        if !checked {
                                            act(json!({"type": "setTextSize", "value": value}))(cx);
                                        }
                                    })
                            }),
                    )
                },
                cx,
            ));
            let open = self.tools_open;
            buttons.push(
                self.rail_button("device-tools", Lucide::SlidersHorizontal, t("Device tools"), true, open, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_tools(!open, cx)))
                    .into_any_element(),
            );
        }
        if !simlock {
            let enabled = streaming && !self.screenshot_pending;
            let label = if self.screenshot_pending { t("Capturing screenshot") } else { t("Save screenshot") };
            buttons.push(
                self.rail_button("device-screenshot", Lucide::Camera, label, enabled, false, cx)
                    .when(enabled, |d| d.on_click(cx.listener(|this, _, _, cx| this.screenshot(cx))))
                    .into_any_element(),
            );
        }
        if let Some(actions) = &self.actions {
            let (close, power_off, float) = (actions.close.clone(), actions.power_off.clone(), actions.float.clone());
            let power_label = if simlock { t("Return device to the pool") } else { t("Power off device") };
            let more = Popover::new("device-more")
                .appearance(false)
                .anchor(Anchor::BottomRight)
                .trigger(popup::trigger(
                    self.rail_button("device-more-trigger", Lucide::Ellipsis, t("More device actions"), true, false, cx)
                        .cursor_pointer(),
                ))
                .content(move |_, _, cx| {
                    let popover = cx.entity();
                    let destructive = cx.theme().danger;
                    let (close, power_off, float) = (close.clone(), power_off.clone(), float.clone());
                    let (dismiss_float, dismiss_close) = (popover.clone(), popover.clone());
                    popup::menu(cx)
                        .child(
                            popup::item("device-float", cx)
                                .child(lucide(Lucide::PictureInPicture2).size(px(16.)))
                                .child(t_jsx("Float device over chat"))
                                .on_click(move |_, window, cx| {
                                    dismiss_float.update(cx, |state, cx| state.dismiss(window, cx));
                                    float(cx);
                                }),
                        )
                        .child(
                            popup::item("device-close-panel", cx)
                                .child(lucide(Lucide::X).size(px(16.)))
                                .child(t_jsx("Close device panel"))
                                .on_click(move |_, window, cx| {
                                    dismiss_close.update(cx, |state, cx| state.dismiss(window, cx));
                                    close(cx);
                                }),
                        )
                        .child(popup::separator(cx))
                        .child(
                            popup::item("device-power-off", cx)
                                .text_color(destructive)
                                .child(lucide(Lucide::Power).size(px(16.)).text_color(destructive))
                                .child(power_label.clone())
                                .on_click(move |_, window, cx| {
                                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                                    power_off(cx);
                                }),
                        )
                });
            buttons.push(more.into_any_element());
        }
        buttons.push(divider().into_any_element());
        buttons.push(
            self.rail_button("device-3d", Lucide::Box, t("3D is unavailable on this browser"), false, false, cx)
                .into_any_element(),
        );
        buttons.push(
            self.rail_button("device-flat", Lucide::Smartphone, t("Flat view"), streaming, true, cx)
                .into_any_element(),
        );
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(RAIL_WIDTH))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .py_3()
            .pr_2()
            .child(
                v_flex()
                    .id("device-controls")
                    .items_center()
                    .gap_1()
                    .p_2()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border.opacity(0.5))
                    .bg(theme.background.opacity(0.8))
                    .shadow(dialog::control_shadow())
                    .children(buttons),
            )
            .children(self.render_fold(cx))
            .into_any_element()
    }

    /// `DeviceAndroidFoldControls`, under the rail while the emulator folds.
    fn render_fold(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let fold = self.fold.fold.as_ref().filter(|f| f.supported)?;
        if self.device.target.platform != "android" {
            return None;
        }
        let theme = cx.theme().clone();
        let enabled = !self.fold.pending && self.status == Status::Streaming;
        let glyph = |path: &'static str, pressed: bool| {
            svg().path(path).size(px(28.)).flex_none().text_color(rail_color(pressed, cx)).into_any_element()
        };
        let closed = fold.posture.as_deref() == Some("closed");
        let opened = fold.posture.as_deref() == Some("opened");
        let fold_button = rail_button("device-fold", glyph("app-icons/DeviceFoldClosed.svg", closed), t_jsx("Fold device"), enabled, closed, 32., cx)
            .when(enabled, |d| d.on_click(cx.listener(|this, _, _, cx| this.change_fold("closed", cx))));
        let unfold_button = rail_button("device-unfold", glyph("app-icons/DeviceFoldOpen.svg", opened), t_jsx("Unfold device"), enabled, opened, 32., cx)
            .when(enabled, |d| d.on_click(cx.listener(|this, _, _, cx| this.change_fold("opened", cx))));
        Some(
            v_flex()
                .items_center()
                .gap_2()
                .child(
                    v_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .p_1()
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border.opacity(0.5))
                        .bg(theme.background.opacity(0.8))
                        .shadow(dialog::control_shadow())
                        .child(fold_button)
                        .child(unfold_button),
                )
                .children(self.fold.error.clone().map(|error| {
                    div()
                        .id("device-fold-error")
                        .tw_xs()
                        .text_color(theme.danger)
                        .tooltip(tip(error))
                        .child("!")
                }))
                .into_any_element(),
        )
    }

    fn render_frame(&self) -> AnyElement {
        match self.frame.as_ref().map(|frame| &frame.image) {
            Some(Image::Bgra(image)) => img(ImageSource::Render(image.clone()))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            #[cfg(target_os = "macos")]
            Some(Image::Surface(buffer)) => surface(buffer.0.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// The accessibility frames over the screen, each with its label above it.
    fn render_ax(&self, width: f32, height: f32, cx: &App) -> Option<AnyElement> {
        if self.ax.is_empty() {
            return None;
        }
        let info = cx.theme().info;
        Some(
            div()
                .absolute()
                .inset_0()
                .children(self.ax.iter().map(|element| {
                    div()
                        .absolute()
                        .left(px(element.x * width))
                        .top(px(element.y * height))
                        .w(px(element.width * width))
                        .h(px(element.height * height))
                        .border_1()
                        .border_color(info.opacity(0.8))
                        .bg(info.opacity(0.1))
                        .when(!element.label.is_empty(), |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(-14.))
                                    .left_0()
                                    .max_w_full()
                                    .truncate()
                                    .rounded(px(2.))
                                    .bg(info)
                                    .px_1()
                                    .tw(10., 14.)
                                    .text_color(white())
                                    .child(element.label.clone()),
                            )
                        })
                }))
                .into_any_element(),
        )
    }

    fn pill(text: String, cx: &App) -> Div {
        let theme = cx.theme();
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .justify_center()
            .p_2()
            .child(
                div()
                    .rounded(px(6.))
                    .bg(theme.background.opacity(0.85))
                    .px_2()
                    .py_1()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(text),
            )
    }
}

fn rail_color(pressed: bool, cx: &App) -> Hsla {
    if pressed { cx.theme().secondary_foreground } else { crate::theme::extra(cx).icon_muted }
}

/// `RailButton`: `icon-sm` (28px) or `icon` (32px), `secondary` while pressed.
fn rail_button(id: &'static str, icon: AnyElement, label: String, enabled: bool, pressed: bool, size: f32, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let color = rail_color(pressed, cx);
    div()
        .id(id)
        .debug_selector(|| id.into())
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .when(pressed, |d| d.bg(theme.secondary))
        .tooltip(tip(label))
        .text_color(color)
        .child(icon)
        .map(|d| {
            if enabled {
                d.cursor_pointer().hover(move |s| s.bg(accent))
            } else {
                d.opacity(0.64)
            }
        })
}

impl Render for DeviceScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let bare = self.bare();
        let platform = self.device.target.platform.clone();
        let retaining = self.status == Status::Connecting
            && self.has_frame
            && self.input.0
            && self.screen.is_some();
        let inset = if bare { 0. } else { RAIL_WIDTH };
        let host = self.host_box.get().size;
        let aspect = stream::aspect(&platform, self.screen);
        let (width, height) =
            stream::fit_frame(aspect, f32::from(host.width), f32::from(host.height), inset);
        let measure_host = self.host_box.clone();
        let measure_frame = self.frame_box.clone();
        let measure_root = self.root_box.clone();
        let pointer_active = self.pointer.is_some();
        let input_connected = self.input.0;
        let frame_box = div()
            .id("device-frame")
            .relative()
            .w(px(width))
            .h(px(height))
            .child(
                canvas(move |bounds, _, _| measure_frame.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(div().absolute().top_0().left_0().size_full().child(self.render_frame()))
            .children(self.render_ax(width, height, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if !input_connected || this.pointer.is_some() {
                        return;
                    }
                    window.focus(&this.focus, cx);
                    let (x, y) = this.point(event.position);
                    this.pointer = Some((x, y));
                    this.send(Input::Touch(Phase::Begin, x, y));
                    cx.notify();
                }),
            )
            // `setPointerCapture`: while pressed, moves and the release anywhere belong here.
            .when(pointer_active, |d| {
                let view = cx.entity().downgrade();
                d.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let moves = view.clone();
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                                if phase != DispatchPhase::Bubble {
                                    return;
                                }
                                let _ = moves.update(cx, |this, _| {
                                    if this.pointer.is_some() {
                                        let (x, y) = this.point(event.position);
                                        this.pointer = Some((x, y));
                                        this.send(Input::Touch(Phase::Move, x, y));
                                    }
                                });
                            });
                            let ups = view.clone();
                            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                                    return;
                                }
                                let _ = ups.update(cx, |this, cx| {
                                    if this.pointer.take().is_some() {
                                        let (x, y) = this.point(event.position);
                                        this.send(Input::Touch(Phase::End, x, y));
                                        cx.notify();
                                    }
                                });
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            });
        let mut overlays: Vec<AnyElement> = Vec::new();
        if self.status == Status::Streaming && !self.input.0 {
            let text = match &self.input.1 {
                Some(detail) => t_with("Input disconnected ({detail}), reconnecting…", &[("detail", detail)]),
                None => t("Input disconnected, reconnecting…"),
            };
            overlays.push(Self::pill(text, cx).into_any_element());
        }
        if retaining && self.waiting_shown {
            overlays.push(Self::pill(t_jsx("Waiting for device video…"), cx).into_any_element());
        }
        if self.status != Status::Streaming && !retaining {
            let error = self.status == Status::Error;
            let message = if error {
                self.detail.clone().unwrap_or_else(|| t("Stream failed."))
            } else {
                t("Connecting video…")
            };
            let actions = if error {
                vec![
                    dialog::button("device-reconnect", None, t_jsx("Reconnect"), Variant::Outline, cx)
                        .h(px(32.))
                        .px(px(10.))
                        .on_click(cx.listener(|this, _, _, cx| this.reconnect(cx)))
                        .into_any_element(),
                ]
            } else {
                Vec::new()
            };
            overlays.push(
                div()
                    .absolute()
                    .inset_0()
                    .child(loading(
                        self.device.name.clone(),
                        self.device.description.clone(),
                        message,
                        error,
                        true,
                        actions,
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        let label = if platform == "ios" { t("iOS Simulator screen") } else { t("Android Emulator screen") };
        let stream_view = div()
            .relative()
            .flex()
            .flex_1()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(if bare { black().opacity(0.9) } else { theme.background })
            .child(
                div()
                    .id("device-host")
                    .debug_selector(move || label.clone())
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .pr(px(inset))
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_key_up(cx.listener(Self::on_key_up))
                    .on_modifiers_changed(cx.listener(Self::on_modifiers))
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                if measure_host.get() != bounds {
                                    measure_host.set(bounds);
                                    window.refresh();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(frame_box)
                    .children(overlays),
            )
            .when(!bare, |d| d.child(self.render_rail(cx)));
        if bare {
            return stream_view.into_any_element();
        }
        let error = self
            .screenshot_error
            .clone()
            .or_else(|| self.view.error.clone().filter(|_| !self.tools_open));
        let beside = f32::from(self.root_box.get().size.width) >= device_tools::BESIDE_FROM;
        let tools = self.tools_open.then(|| self.render_tools(beside, window, cx));
        div()
            .relative()
            .flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(
                canvas(
                    move |bounds, window, _| {
                        if measure_root.get() != bounds {
                            measure_root.set(bounds);
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .when_some(error, |d, error| {
                        d.child(div().px_3().py_2().tw_xs().text_color(theme.danger).child(error))
                    })
                    .child(div().flex().flex_1().min_h_0().child(stream_view)),
            )
            .children(tools)
            .into_any_element()
    }
}
