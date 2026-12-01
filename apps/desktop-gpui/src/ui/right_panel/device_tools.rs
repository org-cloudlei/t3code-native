//! `DeviceToolsPanel`: the foreground app, simulator settings, accessibility frames, location,
//! permissions, push notifications and serve-sim's event log, beside a device's screen. Every
//! control is a `device.action` the host runs (`useDeviceControls`).

use super::device_screen::DeviceScreen;
use super::icon_xs;
use crate::i18n::{t, t_ctx, t_jsx, t_jsx_ctx};
use crate::media::device_hub::{self as hub, EventLogEntry};
use crate::ui::popup;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, input_focus_ring, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

/// The panel's `max-w-72`, and where it stops covering the screen (`@[700px]:static`).
pub const WIDTH: f32 = 288.;
pub const BESIDE_FROM: f32 = 700.;

const TEXT_SIZES: [(&str, &str); 4] =
    [("small", "Small"), ("default", "Default"), ("large", "Large"), ("extra-large", "Extra large")];
const COLOR_FILTERS: [(&str, &str); 5] = [
    ("none", "None"),
    ("grayscale", "Grayscale"),
    ("red-green", "Red / green (protanopia)"),
    ("green-red", "Green / red (deuteranopia)"),
    ("blue-yellow", "Blue / yellow (tritanopia)"),
];
const ORIENTATIONS: [(&str, &str); 4] = [
    ("portrait", "Portrait"),
    ("landscape_left", "Landscape left"),
    ("portrait_upside_down", "Upside down"),
    ("landscape_right", "Landscape right"),
];
const IOS_PERMISSIONS: [(&str, &str); 11] = [
    ("camera", "Camera"),
    ("microphone", "Microphone"),
    ("photos", "Photos"),
    ("contacts", "Contacts"),
    ("calendar", "Calendar"),
    ("reminders", "Reminders"),
    ("location", "Location"),
    ("notifications", "Notifications"),
    ("motion", "Motion"),
    ("media-library", "Media library"),
    ("faceid", "Face ID"),
];
const ANDROID_PERMISSIONS: [(&str, &str); 8] = [
    ("camera", "Camera"),
    ("microphone", "Microphone"),
    ("photos", "Photos"),
    ("contacts", "Contacts"),
    ("calendar", "Calendar"),
    ("location", "Location"),
    ("notifications", "Notifications"),
    ("motion", "Physical activity"),
];
/// `LOCATION_PRESETS`: label, latitude, longitude.
const LOCATION_PRESETS: [(&str, f64, f64); 5] = [
    ("San Francisco", 37.7749, -122.4194),
    ("New York", 40.7128, -74.006),
    ("London", 51.5074, -0.1278),
    ("Stockholm", 59.3293, 18.0686),
    ("Tokyo", 35.6762, 139.6503),
];

fn city(label: &str) -> String {
    t_ctx(label, "city name")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Url,
    Launch,
    Latitude,
    Longitude,
    AppId,
    Push,
}

/// The panel's own state: its fields, the permission picked, and the event log while open.
pub struct Tools {
    url: Entity<InputState>,
    launch: Entity<InputState>,
    latitude: Entity<InputState>,
    longitude: Entity<InputState>,
    app_id: Entity<InputState>,
    push: Entity<InputState>,
    permission: &'static str,
    log_open: bool,
    events: Vec<EventLogEntry>,
    _log: Option<(hub::Watch, Task<()>)>,
    /// Fields an action emptied, cleared on the next frame (which has the window).
    pub clear: Vec<Field>,
    /// The preset a pick filled in, written into the fields on the next frame.
    pub fill: Option<(f64, f64)>,
    app_placeholder: String,
    _subscriptions: Vec<Subscription>,
}

impl Tools {
    pub fn new(ios: bool, window: &mut Window, cx: &mut Context<DeviceScreen>) -> Self {
        let mut subscriptions = Vec::new();
        let mut field = |placeholder: String, submit: Option<Field>, window: &mut Window, cx: &mut Context<DeviceScreen>| {
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            subscriptions.push(cx.subscribe_in(&state, window, move |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    if let Some(field) = submit {
                        this.submit(field, cx);
                    }
                }
                _ => {}
            }));
            state
        };
        let url = field(t("https://… or myapp://"), Some(Field::Url), window, cx);
        let launch = field(
            if ios { t("Bundle ID to launch") } else { t("Package name to launch") },
            Some(Field::Launch),
            window,
            cx,
        );
        let latitude = field(t("Latitude"), None, window, cx);
        let longitude = field(t("Longitude"), None, window, cx);
        let app_id = field(t("App ID"), None, window, cx);
        let push = field(t("Alert text"), Some(Field::Push), window, cx);
        Self {
            url,
            launch,
            latitude,
            longitude,
            app_id,
            push,
            permission: "camera",
            log_open: false,
            events: Vec::new(),
            _log: None,
            clear: Vec::new(),
            fill: None,
            app_placeholder: String::new(),
            _subscriptions: subscriptions,
        }
    }

    fn state(&self, field: Field) -> &Entity<InputState> {
        match field {
            Field::Url => &self.url,
            Field::Launch => &self.launch,
            Field::Latitude => &self.latitude,
            Field::Longitude => &self.longitude,
            Field::AppId => &self.app_id,
            Field::Push => &self.push,
        }
    }

    fn text(&self, field: Field, cx: &App) -> String {
        self.state(field).read(cx).value().trim().to_owned()
    }
}

/// `LocationSection`'s `valid`: both numbers, within the globe.
pub fn location(latitude: &str, longitude: &str) -> Option<(f64, f64)> {
    let parse = |text: &str| {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        text.parse::<f64>().ok().filter(|n| n.is_finite())
    };
    let (latitude, longitude) = (parse(latitude)?, parse(longitude)?);
    (latitude.abs() <= 90. && longitude.abs() <= 180.).then_some((latitude, longitude))
}

impl DeviceScreen {
    fn tools(&self) -> Option<&Tools> {
        self.tools.as_ref()
    }

    /// `SubmitRow`'s submit: the action, and an empty field once it succeeds.
    fn submit(&mut self, field: Field, cx: &mut Context<Self>) {
        let Some(tools) = self.tools() else { return };
        let value = tools.text(field, cx);
        if value.is_empty() {
            return;
        }
        let body = match field {
            Field::Url => json!({"type": "openUrl", "url": value}),
            Field::Launch => json!({"type": "launchApp", "appId": value}),
            Field::Push => match self.foreground_app() {
                Some(app) => json!({"type": "sendPush", "appId": app, "payload": value}),
                None => return,
            },
            _ => return,
        };
        let view = cx.entity().downgrade();
        self.act(
            body,
            Some(Box::new(move |sent, cx| {
                if sent {
                    let _ = view.update(cx, |this, cx| {
                        if let Some(tools) = &mut this.tools {
                            tools.clear.push(field);
                        }
                        cx.notify();
                    });
                }
            })),
            cx,
        );
    }

    /// Clears and fills fields as actions asked, and keeps their state in step with the panel.
    fn sync_fields(&mut self, disabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        let default_app = self.foreground_app().unwrap_or_default();
        let no_app = default_app.is_empty();
        let Some(tools) = &mut self.tools else { return };
        for field in std::mem::take(&mut tools.clear) {
            tools.state(field).update(cx, |state, cx| state.set_value("", window, cx));
        }
        if let Some((latitude, longitude)) = tools.fill.take() {
            tools.latitude.update(cx, |state, cx| state.set_value(latitude.to_string(), window, cx));
            tools.longitude.update(cx, |state, cx| state.set_value(longitude.to_string(), window, cx));
        }
        let placeholder = if default_app.is_empty() { t("App ID") } else { default_app };
        if tools.app_placeholder != placeholder {
            tools.app_placeholder = placeholder.clone();
            tools.app_id.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
        }
        for field in [Field::Url, Field::Launch, Field::Latitude, Field::Longitude, Field::AppId, Field::Push] {
            let off = disabled || (field == Field::Push && no_app);
            tools.state(field).update(cx, |state, cx| state.set_disabled(off, cx));
        }
    }

    fn toggle_log(&mut self, cx: &mut Context<Self>) {
        let target = self.device.target.clone();
        let client = self.stores.client.clone();
        let Some(tools) = &mut self.tools else { return };
        tools.log_open = !tools.log_open;
        if !tools.log_open {
            tools._log = None;
            tools.events.clear();
            cx.notify();
            return;
        }
        let (watch, messages) = hub::watch(&client, &target, "/api/event-log/events", "&limit=100");
        let task = cx.spawn(async move |this, cx| {
            while let Ok(message) = messages.recv().await {
                let Some((incoming, reset)) = hub::event_log_message(&message) else { continue };
                let alive = this.update(cx, |this, cx| {
                    if let Some(tools) = &mut this.tools {
                        tools.events = hub::append_event_log(&tools.events, incoming, reset);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        tools._log = Some((watch, task));
        cx.notify();
    }

    pub(super) fn render_tools(&mut self, beside: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let ios = self.device.target.platform == "ios";
        if self.tools.is_none() {
            self.tools = Some(Tools::new(ios, window, cx));
        }
        let view = self.controls(cx);
        let disabled = view.pending || view.detail.is_none();
        self.sync_fields(disabled, window, cx);
        let settings = view.detail.as_ref().map(|d| d.settings.clone()).unwrap_or_default();
        let foreground = self.foreground_app();
        let Some(tools) = self.tools() else {
            return div().into_any_element();
        };
        let enabled = !disabled;
        let act = |body: Value| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| this.act(body.clone(), None, cx))
        };
        let submit_button = |id: &'static str, label: String, field: Field, extra: bool| {
            let has_text = !tools.text(field, cx).is_empty();
            let on = enabled && extra && has_text;
            kit::outline_button_xs(id, None, label, on, cx).when(on, |b| {
                b.on_click(cx.listener(move |this, _, _, cx| this.submit(field, cx)))
            })
        };
        let submit_row = |id: &'static str, label: String, field: Field, extra: bool| {
            h_flex()
                .gap_1p5()
                .child(div().flex_1().min_w_0().child(compact_input(tools.state(field), enabled && extra, cx)))
                .child(submit_button(id, label, field, extra))
        };
        let mut sections: Vec<AnyElement> = Vec::new();
        if let Some(diagnostics) = self.host_diagnostics.clone() {
            sections.push(section(
                t("Host diagnostics"),
                vec![div().tw_xs().text_color(theme.muted_foreground).child(diagnostics).into_any_element()],
                false,
                cx,
            ));
        }
        let mut app: Vec<AnyElement> = vec![row(
            t_ctx("Foreground", "the app currently in the foreground"),
            div()
                .truncate()
                .tw_xs()
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.foreground)
                .child(foreground.clone().unwrap_or_else(|| "-".into())),
            cx,
        )];
        if let Some(app_id) = &foreground {
            app.push(
                h_flex()
                    .gap_1p5()
                    .child(
                        kit::outline_button_xs("device-terminate", None, t_jsx("Terminate"), enabled, cx)
                            .when(enabled, |b| b.on_click(act(json!({"type": "terminateApp", "appId": app_id})))),
                    )
                    .child(
                        kit::outline_button_xs("device-relaunch", None, t_jsx("Relaunch"), enabled, cx)
                            .when(enabled, |b| b.on_click(act(json!({"type": "launchApp", "appId": app_id})))),
                    )
                    .into_any_element(),
            );
        }
        app.push(submit_row("device-open-url", t_ctx("Open", "verb, opens a URL"), Field::Url, true).into_any_element());
        app.push(
            submit_row("device-launch-app", t_ctx("Launch", "verb, launches an app"), Field::Launch, true)
                .into_any_element(),
        );
        sections.push(section(t_ctx("App", "section heading for the foreground app"), app, false, cx));

        let mut simulator: Vec<AnyElement> = vec![
            row(
                t("Appearance"),
                toggle_group(
                    "device-appearance",
                    vec![("light", t_jsx_ctx("Light", "appearance mode")), ("dark", t_jsx_ctx("Dark", "appearance mode"))],
                    settings.appearance.as_deref(),
                    enabled,
                    Rc::new(cx.listener(|this, value: &&'static str, _, cx| {
                        this.act(json!({"type": "setAppearance", "value": value}), None, cx)
                    })),
                    cx,
                ),
                cx,
            ),
            row(
                t("Text size"),
                choice_select(
                    "device-text-size",
                    settings.text_size.as_deref(),
                    TEXT_SIZES.iter().map(|(v, l)| (*v, t(l))).collect(),
                    None,
                    enabled,
                    160.,
                    Rc::new(cx.listener(|this, value: &&'static str, _, cx| {
                        this.act(json!({"type": "setTextSize", "value": value}), None, cx)
                    })),
                    cx,
                ),
                cx,
            ),
        ];
        if ios {
            simulator.push(row(
                "Liquid Glass".into(),
                toggle_group(
                    "device-liquid-glass",
                    vec![
                        ("clear", t_jsx_ctx("Clear", "Liquid Glass style")),
                        ("tinted", t_jsx_ctx("Tinted", "Liquid Glass style")),
                    ],
                    settings.liquid_glass.as_deref(),
                    enabled && settings.liquid_glass.is_some(),
                    Rc::new(cx.listener(|this, value: &&'static str, _, cx| {
                        this.act(json!({"type": "setLiquidGlass", "value": value}), None, cx)
                    })),
                    cx,
                ),
                cx,
            ));
            simulator.push(row(
                t("Color filter"),
                choice_select(
                    "device-color-filter",
                    settings.color_filter.as_deref(),
                    COLOR_FILTERS.iter().map(|(v, l)| (*v, t(l))).collect(),
                    None,
                    enabled,
                    160.,
                    Rc::new(cx.listener(|this, value: &&'static str, _, cx| {
                        this.act(json!({"type": "setColorFilter", "value": value}), None, cx)
                    })),
                    cx,
                ),
                cx,
            ));
        } else {
            simulator.push(row(
                t("Orientation"),
                choice_select(
                    "device-orientation",
                    None,
                    ORIENTATIONS.iter().map(|(v, l)| (*v, t(l))).collect(),
                    Some(t("Rotate to…")),
                    enabled,
                    160.,
                    Rc::new(cx.listener(|this, value: &&'static str, _, cx| {
                        this.act(json!({"type": "setOrientation", "value": value}), None, cx)
                    })),
                    cx,
                ),
                cx,
            ));
        }
        let toggles: Vec<(&'static str, String)> = if ios {
            vec![
                ("reduceMotion", t("Reduce Motion")),
                ("increaseContrast", t("Increase Contrast")),
                ("reduceTransparency", t("Reduce Transparency")),
                ("showBorders", t("Show Borders")),
                ("voiceOver", "VoiceOver".into()),
            ]
        } else {
            vec![("reduceMotion", t("Reduce Motion")), ("networkEnabled", t("Network"))]
        };
        for (setting, label) in toggles {
            let checked = settings.toggle(setting);
            simulator.push(row(
                label,
                kit::switch(
                    SharedString::from(format!("device-toggle-{setting}")),
                    checked.unwrap_or(false),
                    enabled && checked.is_some(),
                    bool_listener(cx.listener(move |this, value: &bool, _, cx| {
                        this.act(json!({"type": "setToggle", "setting": setting, "value": value}), None, cx)
                    })),
                    cx,
                ),
                cx,
            ));
        }
        sections.push(section(if ios { t("Simulator") } else { t("Emulator") }, simulator, false, cx));

        sections.push(section(
            t("Accessibility"),
            vec![row(
                t("Overlay element frames"),
                kit::switch(
                    "device-ax-overlay",
                    self.ax_overlay,
                    true,
                    bool_listener(cx.listener(|this, value: &bool, _, cx| this.set_ax_overlay(*value, cx))),
                    cx,
                ),
                cx,
            )],
            false,
            cx,
        ));

        let fix = location(&tools.text(Field::Latitude, cx), &tools.text(Field::Longitude, cx));
        let set_location = enabled && fix.is_some();
        let preset = choice_select(
            "device-location-preset",
            None,
            LOCATION_PRESETS.iter().map(|(label, _, _)| (*label, city(label))).collect(),
            Some(t_jsx("Preset…")),
            enabled,
            128.,
            Rc::new(cx.listener(|this, value: &&'static str, _, cx| {
                let Some((_, latitude, longitude)) = LOCATION_PRESETS.iter().find(|(label, _, _)| label == value) else {
                    return;
                };
                if let Some(tools) = &mut this.tools {
                    tools.fill = Some((*latitude, *longitude));
                }
                this.act(json!({"type": "setLocation", "latitude": latitude, "longitude": longitude}), None, cx);
            })),
            cx,
        );
        sections.push(section(
            t("Location"),
            vec![
                h_flex()
                    .gap_1p5()
                    .child(div().flex_1().min_w_0().child(compact_input(&tools.latitude, enabled, cx)))
                    .child(div().flex_1().min_w_0().child(compact_input(&tools.longitude, enabled, cx)))
                    .into_any_element(),
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .child(preset)
                    .child(
                        kit::outline_button_xs("device-set-location", None, t_jsx_ctx("Set", "verb, applies the location"), set_location, cx)
                            .when_some(fix.filter(|_| set_location), |b, (latitude, longitude)| {
                                b.on_click(act(json!({"type": "setLocation", "latitude": latitude, "longitude": longitude})))
                            }),
                    )
                    .when(ios, |d| {
                        d.child(
                            ghost_xs("device-clear-location", t_jsx_ctx("Clear", "verb, clears the location"), enabled, cx)
                                .when(enabled, |b| {
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(tools) = &mut this.tools {
                                            tools.clear.extend([Field::Latitude, Field::Longitude]);
                                        }
                                        this.act(json!({"type": "clearLocation"}), None, cx);
                                    }))
                                }),
                        )
                    })
                    .into_any_element(),
            ],
            false,
            cx,
        ));

        let app_id = Some(tools.text(Field::AppId, cx))
            .filter(|id| !id.is_empty())
            .or_else(|| foreground.clone())
            .unwrap_or_default();
        let decide_on = enabled && !app_id.is_empty();
        let permissions: Vec<(&'static str, String)> = if ios {
            IOS_PERMISSIONS.iter().map(|(v, l)| (*v, t(l))).collect()
        } else {
            ANDROID_PERMISSIONS.iter().map(|(v, l)| (*v, t(l))).collect()
        };
        let permission = tools.permission;
        let decide = |decision: &'static str| {
            act(json!({"type": "setPermission", "appId": app_id, "permission": permission, "decision": decision}))
        };
        sections.push(section(
            t("Permissions"),
            vec![
                compact_input(&tools.app_id, enabled, cx).into_any_element(),
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .child(choice_select(
                        "device-permission",
                        Some(permission),
                        permissions,
                        None,
                        enabled,
                        160.,
                        Rc::new(cx.listener(|this, value: &&'static str, _, cx| {
                            if let Some(tools) = &mut this.tools {
                                tools.permission = value;
                            }
                            cx.notify();
                        })),
                        cx,
                    ))
                    .child(
                        kit::outline_button_xs("device-grant", None, t_jsx("Grant"), decide_on, cx)
                            .when(decide_on, |b| b.on_click(decide("grant"))),
                    )
                    .child(
                        kit::outline_button_xs("device-revoke", None, t_jsx("Revoke"), decide_on, cx)
                            .when(decide_on, |b| b.on_click(decide("revoke"))),
                    )
                    .when(ios, |d| {
                        d.child(
                            ghost_xs("device-reset-permission", t_jsx_ctx("Reset", "verb, resets the permission"), decide_on, cx)
                                .when(decide_on, |b| b.on_click(decide("reset"))),
                        )
                    })
                    .into_any_element(),
            ],
            !ios,
            cx,
        ));
        if ios {
            let has_app = foreground.is_some();
            let mut push: Vec<AnyElement> = vec![submit_row(
                "device-send-push",
                t_ctx("Send", "verb, sends a push notification"),
                Field::Push,
                has_app,
            )
            .into_any_element()];
            if !has_app {
                push.push(div().tw_xs().text_color(theme.muted_foreground).child(t_jsx("Open an app first.")).into_any_element());
            }
            sections.push(section(t("Push notification"), push, false, cx));
            let open = tools.log_open;
            sections.push(
                h_flex()
                    .id("device-event-log")
                    .w_full()
                    .gap_1p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .px_3()
                    .py_2p5()
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .child(t_jsx("Event log"))
                    .child(
                        lucide(if open { Lucide::ChevronUp } else { Lucide::ChevronDown })
                            .ml_auto()
                            .size(px(14.)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_log(cx)))
                    .into_any_element(),
            );
            if open {
                let mono = theme.mono_font_family.clone();
                sections.push(
                    v_flex()
                        .id("device-event-log-entries")
                        .max_h(px(256.))
                        .overflow_y_scroll()
                        .px_3()
                        .py_2()
                        .font_family(mono)
                        .tw(11., 11. * 1.625)
                        .text_color(theme.foreground)
                        .map(|d| {
                            if tools.events.is_empty() {
                                d.child(div().text_color(theme.muted_foreground).child(t_jsx("No events yet.")))
                            } else {
                                d.children(tools.events.iter().map(|entry| {
                                    let time: String = entry.timestamp.chars().skip(11).take(8).collect();
                                    h_flex()
                                        .gap_2()
                                        .child(div().flex_none().text_color(theme.muted_foreground).child(time))
                                        .child(div().min_w_0().truncate().child(entry.summary.clone()))
                                }))
                            }
                        })
                        .into_any_element(),
                );
            }
        }

        let close = icon_xs("device-tools-close", Lucide::X, true, false, cx)
            .ml_auto()
            .tooltip(tip(t("Close tools")))
            .on_click(cx.listener(|this, _, _, cx| this.set_tools(false, cx)));
        v_flex()
            .id("device-tools")
            .debug_selector(|| "device-tools".into())
            .min_h_0()
            .h_full()
            .w(px(WIDTH))
            .flex_none()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.background)
            .tw_sm()
            .text_color(theme.foreground)
            .when(!beside, |d| d.absolute().top_0().bottom_0().right_0().max_w_full().shadow_lg())
            .occlude()
            .child(
                h_flex()
                    .h(px(36.))
                    .flex_none()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .px_3()
                    .child(div().font_weight(FontWeight::MEDIUM).child(t_jsx("Tools")))
                    .when(view.pending, |d| d.child(super::preview::spinner(16., cx)))
                    .child(close),
            )
            .child(
                v_flex()
                    .id("device-tools-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when_some(view.error.clone(), |d, error| {
                        d.child(
                            div()
                                .border_b_1()
                                .border_color(theme.border)
                                .bg(theme.danger.opacity(0.1))
                                .px_3()
                                .py_2()
                                .tw_xs()
                                .text_color(theme.danger)
                                .child(error),
                        )
                    })
                    .when(view.detail.is_none() && view.error.is_none(), |d| {
                        d.child(
                            h_flex()
                                .gap_2()
                                .px_3()
                                .py_3()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(super::preview::spinner(16., cx))
                                .child(t_jsx("Reading device settings…")),
                        )
                    })
                    .children(sections),
            )
            .into_any_element()
    }
}

fn bool_listener(listener: impl Fn(&bool, &mut Window, &mut App) + 'static) -> impl Fn(bool, &mut Window, &mut App) + 'static {
    move |value, window, cx| listener(&value, window, cx)
}

/// `Section`: a muted heading over its rows; the last one has no rule under it.
fn section(title: String, children: Vec<AnyElement>, last: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .gap_2()
        .when(!last, |d| d.border_b_1().border_color(theme.border))
        .px_3()
        .py_2p5()
        .child(div().tw_xs().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(title))
        .children(children)
        .into_any_element()
}

fn row(label: String, control: impl IntoElement, cx: &App) -> AnyElement {
    h_flex()
        .min_h(px(28.))
        .justify_between()
        .gap_3()
        .child(div().flex_none().tw_xs().text_color(cx.theme().muted_foreground).child(label))
        .child(h_flex().min_w_0().justify_end().child(control))
        .into_any_element()
}

/// `Input size="compact" font="mono"`.
fn compact_input(state: &Entity<InputState>, enabled: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let frame = h_flex()
        .w_full()
        .min_w_0()
        .h(px(30.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.input)
        .bg(if theme.is_dark() { theme.input.opacity(0.32) } else { theme.background })
        .shadow(kit::shadow_xs())
        .font_family(theme.mono_font_family.clone())
        .when(!enabled, |d| d.opacity(0.64));
    input_focus_ring(frame, &state.read(cx).focus_handle(cx), cx).child(
        Input::new(state)
            .appearance(false)
            .small()
            .h(px(28.))
            .px(px(9.))
            .py_0()
            .text_size(px(12.)),
    )
}

/// `Button size="xs" variant="ghost"`.
fn ghost_xs(id: &'static str, label: String, enabled: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    h_flex()
        .id(id)
        .flex_none()
        .h(px(24.))
        .px(px(7.))
        .rounded(px(8.))
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .child(label)
        .map(|d| if enabled { d.cursor_pointer().hover(move |s| s.bg(accent)) } else { d.opacity(0.64) })
}

type Pick = Rc<dyn Fn(&&'static str, &mut Window, &mut App)>;

/// `ToggleGroup` (segmented) with one value pressed.
fn toggle_group(
    id: &'static str,
    items: Vec<(&'static str, String)>,
    value: Option<&str>,
    enabled: bool,
    on_pick: Pick,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let dark = theme.is_dark();
    let hover = if dark { theme.input.opacity(0.32) } else { theme.background.opacity(0.55) };
    let foreground = theme.foreground;
    h_flex()
        .flex_none()
        .gap_0p5()
        .p_0p5()
        .rounded(px(8.))
        .bg(theme.input.opacity(0.4))
        .when(!enabled, |d| d.opacity(0.64))
        .children(items.into_iter().map(|(item, label)| {
            let pressed = value == Some(item);
            let on_pick = on_pick.clone();
            div()
                .id(SharedString::from(format!("{id}-{item}")))
                .h(px(24.))
                .px_2p5()
                .flex()
                .items_center()
                .rounded(px(6.))
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .map(|d| {
                    if pressed {
                        d.bg(if dark { theme.input.opacity(0.72) } else { theme.background })
                            .text_color(theme.foreground)
                            .shadow(kit::shadow_xs())
                    } else {
                        d.text_color(theme.muted_foreground)
                    }
                })
                .when(enabled && !pressed, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(hover).text_color(foreground))
                        .on_click(move |_, window, cx| on_pick(&item, window, cx))
                })
                .child(label)
        }))
}

/// `ChoiceSelect`: an `xs` select whose empty value shows a muted placeholder.
#[allow(clippy::too_many_arguments)]
fn choice_select(
    id: &'static str,
    value: Option<&str>,
    options: Vec<(&'static str, String)>,
    placeholder: Option<String>,
    enabled: bool,
    width: f32,
    on_pick: Pick,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let current = options.iter().find(|(option, _)| Some(*option) == value).map(|(_, label)| label.clone());
    let shown = current.clone().unwrap_or_else(|| placeholder.clone().unwrap_or_else(|| t("Unknown")));
    let trigger = h_flex()
        .id(SharedString::from(format!("{id}-trigger")))
        .h(px(24.))
        .w(px(width))
        .pl(px(7.))
        .pr(px(3.))
        .gap(px(4.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.input)
        .bg(kit::control_bg(cx))
        .shadow(kit::shadow_xs())
        .tw_xs()
        .text_color(if current.is_some() { theme.foreground } else { theme.muted_foreground })
        .child(div().flex_1().min_w_0().truncate().child(shown))
        .child(
            lucide(Lucide::ChevronDown)
                .size(px(14.))
                .flex_none()
                .text_color(theme.muted_foreground.opacity(0.7)),
        );
    if !enabled {
        return div().opacity(0.64).child(trigger).into_any_element();
    }
    let accent = theme.accent;
    let trigger = trigger.cursor_pointer().hover(move |s| s.bg(accent.opacity(0.5)));
    let selected = value.map(str::to_owned);
    Popover::new(SharedString::from(format!("{id}-popover")))
        .anchor(Anchor::TopRight)
        .appearance(false)
        .trigger(popup::trigger(trigger))
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let highlight = cx.theme().foreground.opacity(0.08);
            popup::surface(cx)
                .min_w(px(width))
                .p_1()
                .children(options.iter().enumerate().map(|(index, (option, label))| {
                    let (option, on_pick, popover) = (*option, on_pick.clone(), popover.clone());
                    let current = selected.as_deref() == Some(option);
                    popup::item(SharedString::from(format!("{id}-choice-{index}")), cx)
                        .when(current, |d| d.bg(highlight))
                        .child(label.clone())
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |state, cx| state.dismiss(window, cx));
                            if !current {
                                on_pick(&option, window, cx);
                            }
                        })
                }))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::location;

    #[test]
    fn locations_need_both_numbers_on_the_globe() {
        assert_eq!(location("37.7749", " -122.4194 "), Some((37.7749, -122.4194)));
        assert_eq!(location("", "10"), None);
        assert_eq!(location("91", "0"), None);
        assert_eq!(location("0", "-180"), Some((0., -180.)));
        assert_eq!(location("north", "0"), None);
    }
}
