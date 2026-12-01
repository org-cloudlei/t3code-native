//! The Device surface (`components/device/DevicePanel.tsx`) and the "Set up devices" dialog
//! (`DeviceSetup.tsx` in `WizardPopup`), over `subscribeDeviceState` and the `device.*` RPCs.
//! An opened device's screen streams in `device_screen`.

use crate::i18n::t_jsx;
use super::{MenuState, icon_xs};
use crate::i18n::{t, t_ctx, t_text};
use crate::model::device::{self as model, Device, State};
use crate::model::right_panel::{DeviceTarget, Surface};
use crate::state::Stores;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const STREAM: &str = "device-state";

type Toggle = Box<dyn Fn(bool, &mut App)>;

/// The setup wizard while it shows.
pub struct Setup {
    step: usize,
    pending: Option<&'static str>,
    /// The panel to open the device tab in once setup is done.
    panel_key: String,
    /// Shown by the device tab itself (`onDismissSetup`), which goes when it is cancelled.
    from_tab: bool,
    focus: FocusHandle,
}

/// `DeviceDetailView`: settings the host last confirmed, and the last action's error.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DetailView {
    pub detail: Option<model::Detail>,
    pub error: Option<String>,
    pub pending: bool,
}

pub type Done = Box<dyn FnOnce(bool, &mut App)>;

pub struct DeviceStore {
    stores: Stores,
    pub state: State,
    pub loaded: bool,
    pub setup: Option<Setup>,
    /// The device a thread is opening, and the last error of an open or power-off.
    opening: Option<(String, Device)>,
    error: Option<(String, String)>,
    stopping: HashSet<String>,
    /// `deviceDetailAtom`, by device key; actions stay serialized per device until they settle.
    details: HashMap<String, DetailView>,
    _subscriptions: Vec<Subscription>,
}

struct Global_(Entity<DeviceStore>);
impl Global for Global_ {}

pub fn store(cx: &mut App) -> Entity<DeviceStore> {
    if let Some(global) = cx.try_global::<Global_>() {
        return global.0.clone();
    }
    let store = cx.new(|cx: &mut Context<DeviceStore>| {
        let stores = Stores::get(cx);
        stores.client.subscribe(STREAM, "subscribeDeviceState", json!({}));
        let subscriptions = vec![cx.observe(&stores.streams, |this: &mut DeviceStore, _, cx| {
            let item = this.stores.streams.read(cx).items.get(STREAM).cloned();
            if let Some(state) = item.as_ref().and_then(State::parse)
                && (state != this.state || !this.loaded)
            {
                this.state = state;
                this.loaded = true;
                cx.notify();
            }
        })];
        DeviceStore {
            stores,
            state: State::default(),
            loaded: false,
            setup: None,
            opening: None,
            error: None,
            stopping: HashSet::new(),
            details: HashMap::new(),
            _subscriptions: subscriptions,
        }
    });
    cx.set_global(Global_(store.clone()));
    store
}

/// `addDeviceSurface`: the setup dialog until the hub is on and set up, then the tab.
pub fn add(stores: &Stores, key: &str, window: &mut Window, cx: &mut App) {
    let store = store(cx);
    let needs_setup = {
        let store = store.read(cx);
        !store.loaded || store.state.needs_setup()
    };
    if needs_setup {
        open_setup(&store, key, false, window, cx);
        return;
    }
    super::update(stores, key, cx, |panel| panel.upsert(Surface::Device { target: None }));
}

fn open_setup(
    store: &Entity<DeviceStore>,
    key: &str,
    from_tab: bool,
    window: &mut Window,
    cx: &mut App,
) {
    // A page in a child window would cover the dialog.
    super::browser::set_covered("device-setup", true, cx);
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    let key = key.to_owned();
    store.update(cx, |store, cx| {
        store.setup = Some(Setup {
            step: 0,
            pending: None,
            panel_key: key,
            from_tab,
            focus,
        });
        // `deviceHostProbeAtom`: probe the hosts while setup shows.
        if store.state.enabled() {
            store.stores.client.call("device.list", json!({}));
        }
        cx.notify();
    });
}

fn detail_key(host_id: &str, device_id: &str) -> String {
    format!("{host_id}\u{0}{device_id}")
}

impl DeviceStore {
    pub fn detail(&self, host_id: &str, device_id: &str) -> DetailView {
        self.details.get(&detail_key(host_id, device_id)).cloned().unwrap_or_default()
    }

    /// `deviceDetailReadAtom`: the host's settings for a shown device.
    pub fn read_detail(&mut self, host_id: &str, device_id: &str, cx: &mut Context<Self>) {
        let key = detail_key(host_id, device_id);
        let reply = self
            .stores
            .client
            .call_with_reply("device.detail", json!({"hostId": host_id, "deviceId": device_id}));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let view = this.details.entry(key).or_default();
                match result {
                    Ok(Ok(detail)) => {
                        view.detail = model::Detail::parse(&detail);
                        view.error = None;
                    }
                    Ok(Err(error)) => {
                        view.detail = None;
                        view.error = Some(error);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `useDeviceControls().act`: a `device.action` whose answer is the new detail. While one
    /// is in flight, or before the first read, nothing is sent and `done` hears `false`.
    pub fn act(&mut self, host_id: &str, device_id: &str, body: Value, done: Option<Done>, cx: &mut Context<Self>) {
        let key = detail_key(host_id, device_id);
        let view = self.details.entry(key.clone()).or_default();
        if view.pending || view.detail.is_none() {
            if let Some(done) = done {
                cx.defer(move |cx| done(false, cx));
            }
            return;
        }
        view.pending = true;
        view.error = None;
        let mut input = json!({"hostId": host_id, "deviceId": device_id});
        if let (Some(input), Some(body)) = (input.as_object_mut(), body.as_object()) {
            input.extend(body.clone());
        }
        let reply = self.stores.client.call_with_reply("device.action", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let view = this.details.entry(key).or_default();
                view.pending = false;
                let ok = match result {
                    Ok(Ok(detail)) => {
                        view.detail = model::Detail::parse(&detail).or(view.detail.take());
                        view.error = None;
                        true
                    }
                    Ok(Err(error)) => {
                        view.error = Some(error);
                        false
                    }
                    Err(_) => false,
                };
                cx.notify();
                if let Some(done) = done {
                    done(ok, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn configure(&mut self, kind: &'static str, input: Value, cx: &mut Context<Self>) {
        if let Some(setup) = &mut self.setup {
            setup.pending = Some(kind);
        }
        let reply = self.stores.client.call_with_reply("device.configure", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if let Some(setup) = &mut this.setup {
                    setup.pending = None;
                }
                match result {
                    Ok(Ok(state)) => {
                        if let Some(state) = State::parse(&state) {
                            this.state = state;
                            this.loaded = true;
                        }
                        if kind == "complete"
                            && let Some(setup) = this.setup.take()
                        {
                            super::browser::set_covered("device-setup", false, cx);
                            super::update(&this.stores, &setup.panel_key, cx, |panel| {
                                panel.upsert(Surface::Device { target: None })
                            });
                        }
                    }
                    Ok(Err(error)) => this.stores.notify_error(error, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn list(&mut self, input: Value, check: bool, cx: &mut Context<Self>) {
        if check && let Some(setup) = &mut self.setup {
            setup.pending = Some("check");
        }
        let reply = self.stores.client.call_with_reply("device.list", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                if let Some(setup) = &mut this.setup
                    && setup.pending == Some("check")
                {
                    setup.pending = None;
                }
                if let Ok(Ok(state)) = result
                    && let Some(state) = State::parse(&state)
                {
                    this.state = state;
                    this.loaded = true;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `selectDevice`: boots or opens a device for the thread, then its tab.
    fn open_device(&mut self, thread_id: &str, key: &str, device: Device, cx: &mut Context<Self>) {
        self.opening = Some((thread_id.to_owned(), device.clone()));
        self.error = None;
        let reply = self.stores.client.call_with_reply(
            "device.open",
            json!({"threadId": thread_id, "hostId": device.host_id, "deviceId": device.id,
                "platform": device.platform}),
        );
        let (thread_id, key) = (thread_id.to_owned(), key.to_owned());
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.opening = None;
                match result {
                    Ok(Ok(session)) => {
                        let text = |name: &str| {
                            session.get(name).and_then(Value::as_str).map(str::to_owned)
                        };
                        let target = DeviceTarget {
                            host_id: text("hostId").unwrap_or(device.host_id.clone()),
                            device_id: text("deviceId").unwrap_or(device.id.clone()),
                            platform: device.platform.clone(),
                            name: device.name.clone(),
                        };
                        super::update(&this.stores, &key, cx, |panel| panel.open_device(target));
                    }
                    Ok(Err(error)) => this.error = Some((thread_id, error)),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn stop(&mut self, devices: Vec<Device>, cx: &mut Context<Self>) {
        for device in devices {
            let id = device.key();
            if !self.stopping.insert(id.clone()) {
                continue;
            }
            let reply = self.stores.client.call_with_reply(
                "device.shutdown",
                json!({"hostId": device.host_id, "deviceId": device.id, "platform": device.platform}),
            );
            cx.spawn(async move |this, cx| {
                let result = reply.recv().await;
                let _ = this.update(cx, |this, cx| {
                    this.stopping.remove(&id);
                    if let Ok(Err(error)) = result {
                        this.error = Some((String::new(), error));
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// `closeActive`: the tab closes; with `power_off` the device shuts down first.
    fn close_device(
        &mut self,
        thread_id: &str,
        key: &str,
        target: &DeviceTarget,
        power_off: bool,
        cx: &mut Context<Self>,
    ) {
        let surface = Surface::Device {
            target: Some(target.clone()),
        };
        if !power_off {
            super::update(&self.stores, key, cx, |panel| panel.close(&[surface.id()]));
            return;
        }
        let reply = self.stores.client.call_with_reply(
            "device.close",
            json!({"threadId": thread_id, "hostId": target.host_id, "deviceId": target.device_id,
                "shutdown": true}),
        );
        let (thread_id, key) = (thread_id.to_owned(), key.to_owned());
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(_)) => {
                        super::update(&this.stores, &key, cx, |panel| {
                            panel.close(&[surface.id()])
                        });
                    }
                    Ok(Err(error)) => this.error = Some((thread_id, error)),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// The dialog over the window while setup shows, for the panel to paint last.
pub fn render_setup(window: &Window, cx: &mut App) -> Option<AnyElement> {
    let store = cx.try_global::<Global_>()?.0.clone();
    let setup_shown = store.read(cx).setup.is_some();
    if !setup_shown {
        return None;
    }
    let viewport = window.viewport_size();
    let dialog = setup_dialog(&store, cx);
    Some(
        deferred(
            anchored().position(point(px(0.), px(0.))).child(
                div()
                    .w(viewport.width)
                    .h(viewport.height)
                    .child(dialog),
            ),
        )
        .with_priority(3)
        .into_any_element(),
    )
}

fn close_setup(store: &WeakEntity<DeviceStore>, cx: &mut App) {
    super::browser::set_covered("device-setup", false, cx);
    let _ = store.update(cx, |store, cx| {
        if let Some(setup) = store.setup.take()
            && setup.from_tab
        {
            let list = Surface::Device { target: None }.id();
            super::update(&store.stores, &setup.panel_key, cx, |panel| panel.close(&[list]));
        }
        cx.notify();
    });
}

/// `DeviceSetup` in `WizardPopup`.
fn setup_dialog(store: &Entity<DeviceStore>, cx: &mut App) -> AnyElement {
    let theme = cx.theme().clone();
    let read = store.read(cx);
    let state = read.state.clone();
    let Some(setup) = &read.setup else {
        return div().into_any_element();
    };
    let (step, pending, focus) = (setup.step, setup.pending, setup.focus.clone());
    let weak = store.downgrade();
    let enabled = state.enabled();
    let (ready, busy) = state.readiness();
    let blocked = busy || pending.is_some();

    let close = {
        let weak = weak.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| close_setup(&weak, cx)
    };
    let set_step = |step: usize| {
        let weak = weak.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |store, cx| {
                if let Some(setup) = &mut store.setup {
                    setup.step = step;
                }
                cx.notify();
            });
        }
    };
    let configure = |kind: &'static str, input: Value| {
        let weak = weak.clone();
        move |cx: &mut App| {
            let _ = weak.update(cx, |store, cx| store.configure(kind, input.clone(), cx));
        }
    };

    // `WizardSteps`.
    let steps = ["Device hub", "Simulators", "Agent access"];
    let step_buttons: Vec<AnyElement> = steps
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let current = index == step;
            let done = index < step;
            let disabled = blocked || index > step;
            let ring = theme.foreground.opacity(0.1);
            let circle = div()
                .size(px(20.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .map(|d| {
                    if done {
                        d.bg(theme.primary)
                            .border_color(theme.primary)
                            .text_color(theme.primary_foreground)
                            .child(lucide(Lucide::Check).size(px(16.)))
                    } else if current {
                        d.bg(theme.background.blend(theme.primary.opacity(0.1)))
                            .border_color(theme.primary.opacity(0.3))
                            .text_color(theme.primary)
                            .child((index + 1).to_string())
                    } else {
                        d.bg(theme.popover)
                            .border_color(ring)
                            .text_color(theme.muted_foreground)
                            .child((index + 1).to_string())
                    }
                });
            let card = theme.popover;
            div()
                .id(SharedString::from(format!("device-setup-step-{index}")))
                .debug_selector(|| format!("{label}, step {}", index + 1))
                .flex_1()
                .min_w_0()
                .h(px(36.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(8.))
                .when(current, |d| {
                    d.bg(card)
                        .border_1()
                        .border_color(theme.foreground.opacity(0.05))
                        .shadow(dialog::control_shadow())
                })
                .when(!current && !disabled, |d| d.cursor_pointer().hover(move |s| s.bg(card)))
                .when(!disabled && !current, |d| d.on_click(set_step(index)))
                .child(circle)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if current {
                            theme.foreground
                        } else {
                            theme.muted_foreground
                        })
                        .child(t(label)),
                )
                .into_any_element()
        })
        .collect();
    let stepper = h_flex()
        .gap_1()
        .p_1()
        .rounded(px(12.))
        .bg(theme.background)
        .border_1()
        .border_color(theme.foreground.opacity(0.05))
        .children(step_buttons);

    let status_line = |text: String, spinner: bool| {
        h_flex()
            .gap_2()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(if spinner {
                lucide(Lucide::LoaderCircle).size(px(12.))
            } else {
                lucide(Lucide::Check)
                    .size(px(12.))
                    .text_color(crate::theme::extra(cx).success_foreground)
            })
            .child(text)
    };
    let hub_pending = pending == Some("hub") || (busy && pending != Some("agent"));
    let hub_status = (hub_pending || ready).then(|| {
        let text = if hub_pending {
            match state.host_status.as_str() {
                "installing" => "Installing device hub…",
                "starting" => "Starting device hub…",
                _ => "Updating device hub…",
            }
        } else {
            "Device hub is ready."
        };
        status_line(t(text), hub_pending)
    });
    let switch_row = |text: &'static str, checked: bool, enabled: bool, label: &'static str, on: Toggle| {
        h_flex()
            .items_start()
            .justify_between()
            .gap_4()
            .child(div().flex_1().min_w_0().text_color(theme.muted_foreground).child(t(text)))
            .child(
                switch(label, checked, enabled, move |checked, _, cx| on(checked, cx), cx),
            )
    };

    let mut panel: Vec<AnyElement> = Vec::new();
    // `DeviceHostUpdates`.
    for host in &state.hosts {
        let Some(status) = state.host_statuses.get(&host.id) else {
            continue;
        };
        if !["installing", "starting", "failed"].contains(&status.status.as_str()) {
            continue;
        }
        let failed = status.status == "failed";
        let detail = status.detail.clone().unwrap_or_else(|| {
            t(match status.status.as_str() {
                "failed" => "Device support could not start.",
                "installing" => "Installing device tools…",
                _ => "Starting device tools…",
            })
        });
        panel.push(
            v_flex()
                .mb_4()
                .px_3()
                .py_2()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .tw_xs()
                .child(div().font_weight(FontWeight::MEDIUM).child(host.label.clone()))
                .child(div().text_color(theme.muted_foreground).child(detail))
                .when(failed, |d| {
                    d.child(div().mt_1().text_color(theme.muted_foreground).child(t_jsx(
                        "Check the host connection and network access, then retry. Your device settings are saved.",
                    )))
                })
                .into_any_element(),
        );
    }
    if step == 0 {
        let weak = weak.clone();
        panel.push(
            v_flex()
                .gap_3()
                .tw_sm()
                .child(div().font_weight(FontWeight::MEDIUM).child(t_jsx("Enable the device hub")))
                .child(switch_row(
                    "Enable this environment to open simulators and emulators, whether they run here or on a remote device host.",
                    enabled,
                    !blocked,
                    "Enable device hub",
                    Box::new(move |checked, cx| {
                        let input = if checked {
                            json!({"enabled": true})
                        } else {
                            json!({"enabled": false, "agentAccessEnabled": false})
                        };
                        let _ = weak.update(cx, |store, cx| store.configure("hub", input, cx));
                    }),
                ))
                .children(hub_status)
                .into_any_element(),
        );
    }
    if step == 1 || (step == 0 && enabled && state.local_platforms_unavailable()) {
        let platform = |name: &'static str, platform: &str| {
            let (ready, message) = state.platform_status(platform);
            h_flex()
                .items_start()
                .gap_2()
                .px_3()
                .py_2()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .child(
                    lucide(if ready { Lucide::Check } else { Lucide::CircleAlert })
                        .mt(px(2.))
                        .size(px(16.))
                        .flex_none()
                        .text_color(if ready {
                            crate::theme::extra(cx).success_foreground
                        } else {
                            theme.muted_foreground
                        }),
                )
                .child(
                    v_flex()
                        .child(div().font_weight(FontWeight::MEDIUM).child(name))
                        .child(div().tw_xs().text_color(theme.muted_foreground).child(message)),
                )
        };
        let checking = pending == Some("check");
        let check_enabled = enabled && !blocked;
        let weak = weak.clone();
        panel.push(
            v_flex()
                .gap_3()
                .tw_sm()
                .when(step == 0, |d| d.mt_4())
                .child(div().font_weight(FontWeight::MEDIUM).child(t_jsx("Check simulator support")))
                .child(platform("iOS", "ios"))
                .child(platform("Android", "android"))
                .children(state.diagnostics().into_iter().map(|(label, detail, _)| {
                    div().tw_xs().text_color(theme.muted_foreground).child(t_text("{1}: {2}", &[&label, &detail], None))
                }))
                .child(div().tw_xs().text_color(theme.muted_foreground).child(t_jsx(
                    "You can use either platform. Fixing a missing platform does not block the other one.",
                )))
                .child(
                    div().child(
                        dialog::button(
                            "device-setup-check",
                            checking.then_some(Lucide::LoaderCircle),
                            if checking { t("Checking…") } else { t("Check again") },
                            Variant::Outline,
                            cx,
                        )
                        .h(px(28.))
                        .px(px(9.))
                        .when(!check_enabled, |b| b.opacity(0.64).cursor_default())
                        .when(check_enabled, |b| {
                            b.on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |store, cx| store.list(json!({}), true, cx));
                            })
                        }),
                    ),
                )
                .into_any_element(),
        );
    }
    if step == 2 {
        let agent_pending = pending == Some("agent");
        let agent_status = if agent_pending {
            Some(status_line(
                t(match state.host_status.as_str() {
                    "installing" => "Installing agent tools…",
                    "starting" => "Starting agent tools…",
                    _ => "Updating agent access…",
                }),
                true,
            ))
        } else if state.agent_access_enabled
            && ready
            && state.hosts.iter().any(|h| h.agent_device_installed)
        {
            Some(status_line(t_jsx("Agent tools are ready."), false))
        } else {
            None
        };
        let weak = weak.clone();
        panel.push(
            v_flex()
                .gap_3()
                .tw_sm()
                .child(div().font_weight(FontWeight::MEDIUM).child(t_jsx("Allow agent control")))
                .child(switch_row(
                    "Allow new agent sessions in this environment to start and control local and remote devices, with required tools set up automatically.",
                    state.agent_access_enabled,
                    enabled && !blocked,
                    "Allow agents to control devices",
                    Box::new(move |checked, cx| {
                        let _ = weak.update(cx, |store, cx| {
                            store.configure("agent", json!({"agentAccessEnabled": checked}), cx)
                        });
                    }),
                ))
                .children(agent_status)
                .child(div().tw_xs().text_color(theme.muted_foreground).child(t_jsx(
                    "Leave this off to keep manual device controls without giving agents access.",
                )))
                .into_any_element(),
        );
    }
    if state.host_status == "failed"
        && let Some(detail) = &state.host_status_detail
    {
        panel.push(
            div()
                .mt_3()
                .tw_xs()
                .text_color(theme.danger)
                .child(detail.clone())
                .into_any_element(),
        );
    }

    let footer_button = |id: &'static str, label: String, variant: Variant, enabled: bool| {
        dialog::button(id, None, label, variant, cx).when(!enabled, |b| b.opacity(0.64).cursor_default())
    };
    let back = if step == 0 {
        footer_button("device-setup-cancel", t_jsx("Cancel"), Variant::Outline, true).on_click(close.clone())
    } else {
        footer_button("device-setup-back", t_jsx("Back"), Variant::Outline, !blocked)
            .when(!blocked, |b| b.on_click(set_step(step - 1)))
    };
    let forward = if step < 2 {
        let enabled = ready && pending.is_none();
        footer_button("device-setup-continue", t_jsx("Continue"), Variant::Primary, enabled)
            .when(enabled, |b| b.on_click(set_step(step + 1)))
    } else {
        let enabled = ready && pending.is_none();
        let done = configure("complete", json!({"onboardingCompleted": true}));
        footer_button(
            "device-setup-done",
            if pending == Some("complete") { t("Saving…") } else { t("Done") },
            Variant::Primary,
            enabled,
        )
        .when(enabled, |b| b.on_click(move |_, _, cx| done(cx)))
    };

    let escape = weak.clone();
    dialog::overlay("device-setup", cx)
        .track_focus(&focus)
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                close_setup(&escape, cx);
            }
        })
        .on_click(close.clone())
        .child(
            dialog::popup("device-setup-popup", 576., cx)
                .child(
                    v_flex()
                        .gap_2()
                        .px_6()
                        .pt_6()
                        .pb_3()
                        .child(
                            div()
                                .tw(20., 27.5)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("Set up devices")),
                        )
                        .child(div().tw_sm().text_color(theme.muted_foreground).child(t(
                            "Review what runs on this environment before using simulators and emulators.",
                        )))
                        .child(stepper),
                )
                .child(
                    v_flex()
                        .px_6()
                        .py_5()
                        .bg(theme.background.opacity(0.8))
                        .border_t_1()
                        .border_b_1()
                        .border_color(theme.foreground.opacity(0.05))
                        .children(panel),
                )
                .child(h_flex().justify_end().gap_2().px_6().py_4().child(back).child(forward))
                .child(dialog::close_button("device-setup-close", cx).on_click(close)),
        )
        .into_any_element()
}

/// `ui/switch.tsx` at its `sm` breakpoint, as Settings draws it.
fn switch(
    label: &'static str,
    checked: bool,
    enabled: bool,
    on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let thumb = if !checked && theme.is_dark() {
        theme.muted_foreground
    } else {
        theme.background
    };
    div()
        .id(label)
        .debug_selector(|| label.into())
        .flex_none()
        .w(px(30.))
        .h(px(18.))
        .p(px(2.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(if checked { theme.primary } else { theme.input })
        .when(checked, |d| d.justify_end())
        .child(
            div()
                .size(px(14.))
                .rounded_full()
                .bg(thumb)
                .shadow(dialog::control_shadow()),
        )
        .map(|d| {
            if enabled {
                d.cursor_pointer()
                    .on_click(move |_, window, cx| on_toggle(!checked, window, cx))
            } else {
                d.opacity(0.64)
            }
        })
}

/// `DeviceLoadingView`: opening a device is step one of two, connecting its video step two.
pub(super) fn loading(
name: String,
description: String,
message: String,
error: bool,
stream_stage: bool,
actions: Vec<AnyElement>,
cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let bar = |on: bool| {
        div()
            .h(px(4.))
            .flex_1()
            .rounded_full()
            .bg(if on { theme.foreground.opacity(0.6) } else { theme.muted })
    };
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px_6()
        .py_10()
        .bg(theme.background)
        .child(
            v_flex()
                .max_w(px(384.))
                .items_center()
                .gap_3()
                .text_center()
                .child(
                    div()
                        .size(px(48.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted.opacity(0.3))
                        .child(lucide(Lucide::Smartphone).size(px(24.)).text_color(theme.muted_foreground)),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(name))
                        .when(!description.is_empty(), |d| {
                            d.child(div().tw_xs().text_color(theme.muted_foreground).child(description))
                        }),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .when(!error, |d| d.child(lucide(Lucide::LoaderCircle).size(px(12.))))
                        .child(message),
                )
                .children(actions)
                .when(!error, |d| d.child(h_flex().w(px(96.)).gap_1().child(bar(true)).child(bar(stream_stage)))),
        )
        .into_any_element()
}

pub struct ScreenHolder(Entity<super::device_screen::DeviceScreen>);

/// A device tab: `DevicePanel`.
pub struct DeviceView {
    store: Entity<DeviceStore>,
    thread_id: Option<String>,
    panel_key: String,
    target: Option<DeviceTarget>,
    /// The floating player's: the stream alone (`DeviceMiniPlayer`).
    floating: bool,
    asked_setup: bool,
    _menu: MenuState,
    _subscriptions: Vec<Subscription>,
}

impl DeviceView {
    pub fn new(
        thread_id: Option<String>,
        panel_key: String,
        target: Option<DeviceTarget>,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = store(cx);
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        Self {
            store,
            thread_id,
            panel_key,
            target,
            floating: false,
            asked_setup: false,
            _menu: MenuState::default(),
            _subscriptions: subscriptions,
        }
    }

    /// The device floating over a thread's chat.
    pub fn floating(thread_id: String, target: DeviceTarget, cx: &mut Context<Self>) -> Self {
        Self {
            floating: true,
            ..Self::new(Some(thread_id.clone()), thread_id, Some(target), cx)
        }
    }

    /// `floatActive`: the device floats over the chat, and the panel closes.
    fn float(&mut self, cx: &mut Context<Self>) {
        let (Some(thread_id), Some(target)) = (self.thread_id.clone(), self.target.clone()) else {
            return;
        };
        let stores = self.store.read(cx).stores.clone();
        let browser = super::browser::store(cx);
        browser.update(cx, |browser, cx| {
            browser.float_source(&thread_id, super::browser::FloatSource::Device(target), None, cx)
        });
        super::update(&stores, &self.panel_key, cx, |panel| panel.is_open = false);
    }

    /// The floating player's stream, while the device's session lasts.
    fn render_floating(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(target) = self.target.clone() else {
            return div().into_any_element();
        };
        let state = &self.store.read(cx).state;
        let device = state
            .devices
            .iter()
            .find(|d| d.host_id == target.host_id && d.id == target.device_id);
        let host = state.hosts.iter().find(|h| h.id == target.host_id);
        let description = format!(
            "{} · {}",
            host.map_or_else(|| t("Device host"), |h| h.label.clone()),
            device.map_or(target.platform.as_str(), |d| d.version.as_str())
        );
        let screen = super::device_screen::Device {
            target: crate::media::device_stream::Target {
                platform: target.platform.clone(),
                device_id: target.device_id.clone(),
                host_id: target.host_id.clone(),
                serve_sim_only: host.is_some_and(|h| h.kind == "simlock"),
            },
            name: device.map_or_else(|| target.name.clone(), |d| d.name.clone()),
            description,
            host_kind: host.map(|h| h.kind.clone()).unwrap_or_default(),
        };
        let key = SharedString::from(format!("device-float-{}\u{0}{}", target.host_id, target.device_id));
        let holder = window.use_keyed_state(key, cx, |_, cx| {
            ScreenHolder(cx.new(|cx| super::device_screen::DeviceScreen::new(screen, None, None, cx)))
        });
        holder.read(cx).0.clone().into_any_element()
    }

    fn notice(&self, text: String, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        h_flex()
            .items_start()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.danger.opacity(0.05))
            .px_3()
            .py_2()
            .tw_xs()
            .text_color(theme.danger)
            .child(lucide(Lucide::CircleAlert).mt_1().size(px(14.)).flex_none())
            .child(div().min_w_0().flex_1().child(text))
            .child(
                icon_xs("device-error-dismiss", Lucide::X, false, false, cx)
                    .tooltip(tip(t("Dismiss device error")))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.store.update(cx, |store, cx| {
                            store.error = None;
                            cx.notify();
                        })
                    })),
            )
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let store = self.store.read(cx);
        let state = &store.state;
        let groups = state.groups();
        let (ready, busy) = state.readiness();
        let pending = store.opening.as_ref().map(|(_, d)| d.key());
        let stopping = store.stopping.clone();
        let row_border = theme.border.opacity(0.6);
        let mut sections: Vec<AnyElement> = Vec::new();
        if groups.is_empty() {
            sections.push(lucide(Lucide::Smartphone).size(px(24.)).opacity(0.6).into_any_element());
            sections.push(
                div()
                    .max_w(px(384.))
                    .child(if state.host_status == "failed" {
                        state
                            .host_status_detail
                            .clone()
                            .unwrap_or_else(|| t("The device hub failed to start."))
                    } else {
                        t("No simulators or emulators were found on this environment.")
                    })
                    .into_any_element(),
            );
        }
        if ready && !groups.is_empty() {
            for (platform, devices) in &groups {
                let mut rows: Vec<AnyElement> = Vec::new();
                for (index, device) in devices.iter().enumerate() {
                    if index > 0 {
                        rows.push(div().h_px().bg(row_border).into_any_element());
                    }
                    let key = device.key();
                    let busy_row = pending.is_some() || stopping.contains(&key);
                    let host = state.host_label(&device.host_id);
                    let physical = if device.physical {
                        format!("· {} ", t_ctx("Physical", "physical device, not a simulator"))
                    } else {
                        String::new()
                    };
                    let meta = format!(
                        "· {} {physical}· {}",
                        device.version,
                        t_ctx(if device.booted { "Running" } else { "Stopped" }, "device state")
                    );
                    let open_device = (*device).clone();
                    let stop_device = (*device).clone();
                    let label = if device.booted {
                        t_ctx("Open", "verb, opens a running device")
                    } else {
                        t_ctx("Start", "verb, boots a device")
                    };
                    rows.push(
                        h_flex()
                            .gap_3()
                            .px_3()
                            .py_3()
                            .child(
                                div()
                                    .size(px(32.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(theme.border.opacity(0.6))
                                    .child(lucide(Lucide::Smartphone).size(px(16.))),
                            )
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .child(div().truncate().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(device.name.clone()))
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .gap_1()
                                            .tw_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(div().truncate().child(host))
                                            .child(div().flex_none().child(meta)),
                                    ),
                            )
                            .when(device.booted && !device.physical, |d| {
                                d.child(
                                    dialog::button(SharedString::from(format!("stop-{key}")), Some(Lucide::Square), "", Variant::Outline, cx)
                                        .size(px(28.))
                                        .px_0()
                                        .tooltip(tip(t_ctx("Stop", "verb, powers off a running device")))
                                        .when(busy_row, |b| b.opacity(0.64).cursor_default())
                                        .when(!busy_row, |b| {
                                            b.on_click(cx.listener(move |this, _, _, cx| {
                                                let device = stop_device.clone();
                                                this.store.update(cx, |store, cx| store.stop(vec![device], cx));
                                            }))
                                        }),
                                )
                            })
                            .child(
                                dialog::button(
                                    SharedString::from(format!("open-{key}")),
                                    Some(if pending.as_deref() == Some(key.as_str()) {
                                        Lucide::LoaderCircle
                                    } else if device.booted {
                                        Lucide::ArrowUpRight
                                    } else {
                                        Lucide::Play
                                    }),
                                    label,
                                    Variant::Outline,
                                    cx,
                                )
                                .h(px(28.))
                                .px(px(9.))
                                .gap(px(6.))
                                .when(busy_row, |b| b.opacity(0.64).cursor_default())
                                .when(!busy_row, |b| {
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        let Some(thread_id) = this.thread_id.clone() else {
                                            return;
                                        };
                                        let device = open_device.clone();
                                        let key = this.panel_key.clone();
                                        this.store.update(cx, |store, cx| store.open_device(&thread_id, &key, device, cx));
                                    }))
                                }),
                            )
                            .into_any_element(),
                    );
                }
                sections.push(
                    v_flex()
                        .w_full()
                        .gap_3()
                        .child(
                            h_flex()
                                .gap_2()
                                .tw_sm()
                                .text_color(theme.muted_foreground)
                                .child(lucide(Lucide::Smartphone).size(px(16.)).flex_none())
                                .child(div().font_weight(FontWeight::MEDIUM).child(t(model::group_title(platform, devices)))),
                        )
                        .child(
                            v_flex()
                                .overflow_hidden()
                                .rounded(px(12.))
                                .border_1()
                                .border_color(theme.border.opacity(0.7))
                                .bg(theme.background)
                                .children(rows),
                        )
                        .into_any_element(),
                );
            }
        }
        if ready && !state.android_uncertain() && !state.has_android_devices_or_reason() {
            sections.push(
                div()
                    .max_w(px(384.))
                    .tw_xs()
                    .child(t_jsx("No Android virtual devices found. Create one in Android Studio's Device Manager, then refresh."))
                    .into_any_element(),
            );
        }
        if store.loaded && !busy {
            let stoppable: Vec<Device> = state
                .devices
                .iter()
                .filter(|d| d.booted && !d.physical)
                .cloned()
                .collect();
            let all_stopping = !stoppable.is_empty() && stoppable.iter().all(|d| stopping.contains(&d.key()));
            sections.push(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .when(groups.is_empty(), |d| d.justify_center())
                    .child(
                        dialog::button("devices-refresh", None, t_jsx("Refresh devices"), Variant::Outline, cx)
                            .h(px(28.))
                            .px(px(9.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.store.update(cx, |store, cx| store.list(json!({}), false, cx))
                            })),
                    )
                    .when(!stoppable.is_empty(), |d| {
                        d.child(
                            dialog::button("devices-stop-all", None, t_jsx("Stop all devices"), Variant::Outline, cx)
                                .h(px(28.))
                                .px(px(9.))
                                .when(all_stopping, |b| b.opacity(0.64).cursor_default())
                                .when(!all_stopping, |b| {
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        let devices = stoppable.clone();
                                        this.store.update(cx, |store, cx| store.stop(devices, cx))
                                    }))
                                }),
                        )
                    })
                    .into_any_element(),
            );
        }
        div()
            .id("device-list")
            .size_full()
            .overflow_y_scroll()
            .px(px(26.))
            .py_8()
            .tw_sm()
            .text_color(theme.muted_foreground)
            .child(
                v_flex()
                    .mx_auto()
                    .w_full()
                    .max_w(px(576.))
                    .gap_6()
                    .when(groups.is_empty(), |d| d.my_auto().items_center().text_center())
                    .children(sections),
            )
            .into_any_element()
    }
}

impl Render for DeviceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.floating {
            return self.render_floating(window, cx);
        }
        let theme = cx.theme().clone();
        let (loaded, needs_setup, setup_open) = {
            let store = self.store.read(cx);
            (store.loaded, store.state.needs_setup(), store.setup.is_some())
        };
        // `DevicePanel` shows setup in place of the tab until the hub is ready to use.
        if loaded && needs_setup {
            if !self.asked_setup && !setup_open {
                self.asked_setup = true;
                let key = self.panel_key.clone();
                let store = self.store.clone();
                window.defer(cx, move |window, cx| open_setup(&store, &key, true, window, cx));
            }
            return div().size_full().into_any_element();
        }
        let store = self.store.read(cx);
        let state = &store.state;
        let (_, busy) = state.readiness();
        let thread = self.thread_id.clone().unwrap_or_default();
        let opening = store
            .opening
            .as_ref()
            .filter(|(t, _)| *t == thread)
            .map(|(_, d)| d.clone());
        let error = store
            .error
            .as_ref()
            .filter(|(t, _)| t.is_empty() || *t == thread)
            .map(|(_, e)| e.clone());
        let active = self.target.as_ref().and_then(|target| {
            state
                .session_device(&thread, &target.host_id, &target.device_id)
                .cloned()
        });
        let booting: Vec<String> = state
            .booting_devices
            .iter()
            .filter(|d| d.thread_id.as_deref() == Some(thread.as_str()))
            .map(|d| d.name.clone())
            .collect();
        let mut top: Vec<AnyElement> = Vec::new();
        if !booting.is_empty() {
            top.push(
                div()
                    .border_b_1()
                    .border_color(theme.border)
                    .px_3()
                    .py_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(t_text("Starting {1}… This can take a minute.", &[&booting.join(", ")], None))
                    .into_any_element(),
            );
        }
        let host_label = |device: &Device| state.host_label(&device.host_id);
        let body = if let (Some(device), Some(target)) = (active, self.target.clone()) {
            let description = format!("{} · {}", host_label(&device), device.version);
            let host_kind = state
                .hosts
                .iter()
                .find(|host| host.id == device.host_id)
                .map(|host| host.kind.clone())
                .unwrap_or_default();
            let diagnostics = state
                .diagnostics_for(&device.host_id);
            let view = cx.entity().downgrade();
            let float = {
                let view = view.clone();
                std::rc::Rc::new(move |cx: &mut App| {
                    let _ = view.update(cx, |this, cx| this.float(cx));
                }) as super::device_screen::Action
            };
            let close_device = move |power_off: bool| -> super::device_screen::Action {
                let view = view.clone();
                let target = target.clone();
                std::rc::Rc::new(move |cx: &mut App| {
                    let target = target.clone();
                    let _ = view.update(cx, |this, cx| {
                        let (thread, key) = (this.thread_id.clone().unwrap_or_default(), this.panel_key.clone());
                        this.store.update(cx, |store, cx| store.close_device(&thread, &key, &target, power_off, cx));
                    });
                })
            };
            let screen = super::device_screen::Device {
                target: crate::media::device_stream::Target {
                    platform: device.platform.clone(),
                    device_id: device.id.clone(),
                    host_id: device.host_id.clone(),
                    serve_sim_only: host_kind == "simlock",
                },
                name: device.name.clone(),
                description,
                host_kind,
            };
            let key = SharedString::from(format!("device-screen-{}", device.key()));
            // The stream lives while the tab draws it, as the web's session atom does.
            let holder = window.use_keyed_state(key, cx, |_, cx| {
                let actions = super::device_screen::Actions {
                    close: close_device(false),
                    power_off: close_device(true),
                    float,
                };
                ScreenHolder(cx.new(|cx| super::device_screen::DeviceScreen::new(screen, Some(actions), diagnostics, cx)))
            });
            holder.read(cx).0.clone().into_any_element()
        } else if opening.is_some() || busy || !loaded {
            let (name, description, message) = match &opening {
                Some(device) => (
                    device.name.clone(),
                    format!("{} · {}", host_label(device), device.version),
                    t(if device.booted { "Opening device…" } else { "Starting device…" }),
                ),
                None => (
                    t("Devices"),
                    String::new(),
                    if state.host_status == "installing" {
                        state
                            .host_status_detail
                            .clone()
                            .unwrap_or_else(|| t("Installing device support…"))
                    } else {
                        t("Finding devices…")
                    },
                ),
            };
            loading(name, description, message, false, false, Vec::new(), cx)
        } else {
            self.render_list(cx)
        };
        if let Some(error) = error {
            top.push(self.notice(error, cx));
        }
        v_flex()
            .flex_1()
            .min_h_0()
            .bg(theme.background)
            .children(top)
            .child(div().relative().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}
