//! An open device's screen: `DeviceStreamView` in flat view with `DeviceControlsRail`, over
//! `media::device_stream`. Touches, keys and pasted text go to the device; the stream runs
//! only while the tab shows it, as the web's session atom does.

use super::device::loading;
use crate::i18n::{t, t_ctx, t_jsx, t_with};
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
use std::cell::Cell;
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

pub struct DeviceScreen {
    stores: Stores,
    device: Device,
    close: Action,
    power_off: Action,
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
    screenshot_pending: bool,
    screenshot_error: Option<String>,
    focus: FocusHandle,
    _tasks: Vec<Task<()>>,
    _waiting: Option<Task<()>>,
}

impl DeviceScreen {
    pub fn new(device: Device, close: Action, power_off: Action, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            stores: Stores::get(cx),
            device,
            close,
            power_off,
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
            screenshot_pending: false,
            screenshot_error: None,
            focus: cx.focus_handle(),
            _tasks: Vec::new(),
            _waiting: None,
        };
        this.start(cx);
        cx.on_release(|this, cx| this.retire(cx)).detach();
        this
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
            }
            Event::Screen(screen) => self.screen = Some(screen),
            Event::Input(connected, detail) => {
                if !connected {
                    self.pointer = None;
                }
                self.input = (connected, detail);
            }
        }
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

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
        let _ = window;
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
        let theme = cx.theme();
        let accent = theme.accent;
        let color = if pressed { theme.secondary_foreground } else { crate::theme::extra(cx).icon_muted };
        div()
            .id(id)
            .debug_selector(|| id.into())
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .when(pressed, |d| d.bg(theme.secondary))
            .tooltip(tip(label))
            .child(lucide(icon).size(px(16.)).text_color(color))
            .map(|d| {
                if enabled {
                    d.cursor_pointer().hover(move |s| s.bg(accent))
                } else {
                    d.opacity(0.64)
                }
            })
    }

    /// `DeviceControlsRail`, without the controls that run commands on the device's host.
    fn render_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let input = self.input.0;
        let streaming = self.status == Status::Streaming;
        let platform = self.device.target.platform.clone();
        let simlock = self.device.host_kind == "simlock";
        let divider = || div().my_1().h_px().w(px(20.)).flex_none().bg(theme.border.opacity(0.7));
        let press = |button: Button| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, _| this.send(Input::Button(button)))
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
        } else if !simlock {
            buttons.push(
                self.rail_button("device-rotate", Lucide::RotateCcw, t("Rotate device"), input, false, cx)
                    .when(input, |d| d.on_click(cx.listener(|this, _, _, _| this.send(Input::Rotate))))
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
        let (close, power_off) = (self.close.clone(), self.power_off.clone());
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
                let (close, power_off) = (close.clone(), power_off.clone());
                let dismiss = popover.clone();
                popup::menu(cx)
                    .child(
                        popup::item("device-close-panel", cx)
                            .child(lucide(Lucide::X).size(px(16.)))
                            .child(t_jsx("Close device panel"))
                            .on_click(move |_, window, cx| {
                                dismiss.update(cx, |state, cx| state.dismiss(window, cx));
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
            .into_any_element()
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

impl Render for DeviceScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let platform = self.device.target.platform.clone();
        let retaining = self.status == Status::Connecting
            && self.has_frame
            && self.input.0
            && self.screen.is_some();
        let host = self.host_box.get().size;
        let aspect = stream::aspect(&platform, self.screen);
        let (width, height) =
            stream::fit_frame(aspect, f32::from(host.width), f32::from(host.height), RAIL_WIDTH);
        let measure_host = self.host_box.clone();
        let measure_frame = self.frame_box.clone();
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
        let screenshot_error = self.screenshot_error.clone();
        let _ = window;
        v_flex()
            .size_full()
            .min_h_0()
            .when_some(screenshot_error, |d, error| {
                d.child(div().px_3().py_2().tw_xs().text_color(theme.danger).child(error))
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .size_full()
                    .min_h_0()
                    .min_w_0()
                    .bg(theme.background)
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
                            .pr(px(RAIL_WIDTH))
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
                    .child(self.render_rail(cx)),
            )
    }
}
