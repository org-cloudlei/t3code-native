//! `ConnectDeviceApprovalSettings` and `RevokeConnectDeviceDialog`: T3 Connect devices waiting
//! for approval or already trusted here, and revoking one, which first offers to turn approval
//! on when it is off (a revoked device would otherwise sign straight back in).

use crate::i18n::t;
use crate::ui::settings::kit::jsx;
use super::super::SettingsView;
use super::super::kit;
use super::super::panes::xs_button;
use super::{str_of, timestamp};
use crate::environment::approvals::{describe_device, device_name};
use crate::model::toast::Toast;
use crate::ui::details::overlay;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// The `cloud-connect` session subject: a device that signed in through T3 Connect.
pub(super) const CLOUD_CONNECT_SUBJECT: &str = "cloud-connect";

#[derive(Clone)]
pub(in crate::ui::settings) enum Revoke {
    Device(String),
    Client(String),
    Others,
}

impl SettingsView {
    fn connect_requests(&self) -> Vec<Value> {
        self.panes
            .access
            .snapshot
            .as_ref()
            .and_then(|s| s.get("pairingLinks"))
            .and_then(Value::as_array)
            .map(|links| {
                links
                    .iter()
                    .filter(|link| link.get("connectDeviceRequest").is_some())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Older servers omit the list; they cannot hold devices for approval.
    pub(super) fn connect_devices(&self) -> Option<Vec<Value>> {
        self.panes
            .access
            .snapshot
            .as_ref()
            .and_then(|s| s.get("connectDevices"))
            .and_then(Value::as_array)
            .cloned()
    }

    fn connect_action(&mut self, id: String, path: &'static str, body: Value, failure: String, cx: &mut Context<Self>) {
        self.panes.access.connect_busy = Some(id);
        let reply = self.stores.client.http("POST", path, Some(body));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                this.panes.access.connect_busy = None;
                if let Err(error) = result {
                    this.stores.show_toast(Toast::error(failure).error_description(error), cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `requestConnectRevoke`: revokes now, or first asks to turn approval on when it is off.
    pub(in crate::ui::settings) fn request_connect_revoke(
        &mut self,
        title: String,
        revoke: Revoke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let approval_off = self
            .stores
            .config
            .read(cx)
            .config
            .settings
            .get("requireConnectDeviceApproval")
            == Some(&json!(false));
        if approval_off && self.panes.access.can("access:write") {
            let view = cx.entity().downgrade();
            let dialog = cx.new(|cx| RevokeDialog {
                view,
                title,
                revoke,
                turn_on: true,
                busy: false,
                focus: cx.focus_handle(),
            });
            let focus = dialog.read(cx).focus.clone();
            overlay::open(dialog.into(), &focus, window, cx);
        } else {
            self.run_revoke(revoke, cx);
        }
    }

    pub(in crate::ui::settings) fn run_revoke(&mut self, revoke: Revoke, cx: &mut Context<Self>) {
        match revoke {
            Revoke::Device(thumbprint) => self.connect_action(
                thumbprint.clone(),
                "/api/auth/connect-devices/revoke",
                json!({ "proofKeyThumbprint": thumbprint }),
                t("Could not revoke the device"),
                cx,
            ),
            Revoke::Client(session_id) => self.revoke_client(session_id, cx),
            Revoke::Others => self.revoke_others(cx),
        }
    }

    /// The "T3 Connect devices" section, when the host lists any.
    pub(super) fn render_connect_devices(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let access = &self.panes.access;
        let devices = self.connect_devices()?;
        let requests = self.connect_requests();
        if !access.can("access:read") || (devices.is_empty() && requests.is_empty()) {
            return None;
        }
        let theme = cx.theme().clone();
        let can_write = access.can("access:write");
        let busy_id = access.connect_busy.clone();
        let mut rows: Vec<AnyElement> = Vec::new();
        for request in &requests {
            let Some(connect) = request.get("connectDeviceRequest") else { continue };
            let id = str_of(request, "id").unwrap_or_default().to_owned();
            let busy = busy_id.as_deref() == Some(id.as_str());
            let code = str_of(connect, "verificationCode").unwrap_or_default().to_owned();
            let (deny_id, approve_id) = (id.clone(), id.clone());
            rows.push(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_3()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                h_flex()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .children(kit::rich_children("Waiting for approval · <span>{2}</span>", |_| {
                                        div().font_family(theme.mono_font_family.clone()).child(code.clone()).into_any_element()
                                    })),
                            )
                            .child(div().tw_xs().text_color(theme.muted_foreground).child(crate::i18n::t_text(
                                "{1}. Approve only if the device in front of you shows this code.",
                                &[&describe_device(connect)],
                                None,
                            ))),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .child(
                                xs_button(
                                    SharedString::from(format!("connect-deny-{id}")),
                                    None,
                                    t("Deny"),
                                    Variant::DestructiveOutline,
                                    can_write && !busy,
                                    cx,
                                )
                                .when(can_write && !busy, |b| {
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.connect_action(
                                            deny_id.clone(),
                                            "/api/auth/pairing-links/revoke",
                                            json!({ "id": deny_id }),
                                            t("Could not deny the device"),
                                            cx,
                                        )
                                    }))
                                }),
                            )
                            .child(
                                xs_button(
                                    SharedString::from(format!("connect-approve-{id}")),
                                    None,
                                    t(if busy { "Saving…" } else { "Approve" }),
                                    Variant::Primary,
                                    can_write && !busy,
                                    cx,
                                )
                                .when(can_write && !busy, |b| {
                                    b.on_click(cx.listener(move |this, _, _, cx| {
                                        this.connect_action(
                                            approve_id.clone(),
                                            "/api/auth/connect-devices/approve",
                                            json!({ "pairingLinkId": approve_id }),
                                            t("Could not approve the device"),
                                            cx,
                                        )
                                    }))
                                }),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let format = crate::i18n::intl::TimestampFormat::of(&self.stores.prefs.read(cx).prefs);
        for device in &devices {
            let thumbprint = str_of(device, "proofKeyThumbprint").unwrap_or_default().to_owned();
            let busy = busy_id.as_deref() == Some(thumbprint.as_str());
            let code = str_of(device, "verificationCode").unwrap_or_default().to_owned();
            let since = str_of(device, "approvedAt").map(|at| timestamp(at, format)).unwrap_or_default();
            let title = crate::i18n::t_with("Revoke {name}?", &[("name", &device_name(device))]);
            rows.push(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_3()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(describe_device(device)),
                            )
                            .child(
                                h_flex()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(div().font_family(theme.mono_font_family.clone()).child(code))
                                    .child(" · ")
                                    .child(crate::i18n::t_text("Trusted since {1}", &[&since], None)),
                            ),
                    )
                    .child(
                        xs_button(
                            SharedString::from(format!("connect-revoke-{thumbprint}")),
                            None,
                            t(if busy { "Revoking…" } else { "Revoke" }),
                            Variant::DestructiveOutline,
                            can_write && !busy,
                            cx,
                        )
                        .when(can_write && !busy, |b| {
                            b.on_click(cx.listener(move |this, _, window, cx| {
                                this.request_connect_revoke(
                                    title.clone(),
                                    Revoke::Device(thumbprint.clone()),
                                    window,
                                    cx,
                                )
                            }))
                        }),
                    )
                    .into_any_element(),
            );
        }
        Some(kit::section(t("T3 Connect devices")).children(rows).into_any_element())
    }
}

struct RevokeDialog {
    view: WeakEntity<SettingsView>,
    title: String,
    revoke: Revoke,
    turn_on: bool,
    busy: bool,
    focus: FocusHandle,
}

impl RevokeDialog {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy {
            overlay::close(window, cx);
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let Some(view) = self.view.upgrade() else { return };
        let turn_on = self.turn_on;
        let revoke = self.revoke.clone();
        let stores = view.read(cx).stores.clone();
        let saved = turn_on.then(|| {
            stores.client.call_with_reply(
                "server.updateSettings",
                json!({ "patch": { "requireConnectDeviceApproval": true } }),
            )
        });
        cx.spawn(async move |this, cx| {
            if let Some(saved) = saved
                && let Err(error) = saved.recv().await.unwrap_or_else(|_| Err("Not connected".into()))
            {
                let _ = this.update(cx, |this, cx| {
                    this.busy = false;
                    stores.show_toast(Toast::error("Could not update settings").error_description(error), cx);
                    cx.notify();
                });
                return;
            }
            view.update(cx, |view, cx| view.run_revoke(revoke, cx));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if let Some(window) = cx.active_window() {
                    let _ = window.update(cx, |_, window, cx| overlay::close(window, cx));
                }
            });
        })
        .detach();
    }
}

impl Render for RevokeDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.busy;
        let turn_on = self.turn_on;
        let check = div()
            .mt_0p5()
            .size(px(16.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .map(|d| {
                if turn_on {
                    d.bg(theme.primary).border_color(theme.primary)
                } else {
                    d.border_color(theme.input).bg(dialog::control_fill(cx))
                }
            })
            .when(turn_on, |d| {
                d.child(lucide(Lucide::Check).size(px(12.)).text_color(theme.primary_foreground))
            });
        dialog::overlay("revoke-connect-device-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .child(
                dialog::popup("revoke-connect-device-popup", 512., cx)
                    .child(
                        dialog::header(
                            self.title.clone(),
                            Some(jsx("Approval for new devices is off, so a revoked device signed in to your T3 Connect account can connect again on its own.").into()),
                            cx,
                        )
                        .child(
                            h_flex()
                                .id("revoke-connect-require-approval")
                                .mt_2()
                                .items_start()
                                .gap_3()
                                .when(!busy, |d| d.cursor_pointer())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.busy {
                                        this.turn_on ^= true;
                                        cx.notify();
                                    }
                                }))
                                .child(check)
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .tw_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.foreground)
                                                .child(t("Require approval for new devices")),
                                        )
                                        .child(
                                            div()
                                                .tw_xs()
                                                .text_color(theme.muted_foreground)
                                                .child(jsx("The device has to be approved here before it can connect again.")),
                                        ),
                                ),
                        ),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button_with("revoke-connect-cancel", None, t("Cancel"), Variant::Outline, !busy, cx)
                                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                            )
                            .child(
                                dialog::button_with(
                                    "revoke-connect-confirm",
                                    busy.then_some(Lucide::LoaderCircle),
                                    t("Revoke"),
                                    Variant::Destructive,
                                    !busy,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                            ),
                    ),
            )
    }
}
