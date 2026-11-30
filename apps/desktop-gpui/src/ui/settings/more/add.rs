//! `AddEnvironmentDialog.tsx`: pair another environment with a host and pairing code (or a
//! pasted pairing link), or pair a saved one again over another address as a new route.

use crate::environment::EnvId;
use crate::environment::pairing::parse_pairing_url_fields;
use crate::state::{Stores, ToastKind};
use crate::ui::details::overlay;
use crate::ui::dialog;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

pub struct AddEnvironmentDialog {
    stores: Stores,
    /// "Add a route to {environment}": the machine the new address must reach.
    route_target: Option<(EnvId, String)>,
    host: Entity<InputState>,
    code: Entity<InputState>,
    adding: bool,
    error: Option<String>,
    focus: FocusHandle,
    /// Bumped when the dialog closes, so a late answer is dropped.
    session: u64,
    _subscriptions: Vec<Subscription>,
}

/// Opens the dialog; `route_target` pairs that environment again instead of adding one.
pub(crate) fn open_add_environment(
    stores: &Stores,
    route_target: Option<(EnvId, String)>,
    window: &mut Window,
    cx: &mut App,
) {
    let dialog = cx.new(|cx| AddEnvironmentDialog::new(stores, route_target, window, cx));
    let focus = dialog.read(cx).host.read(cx).focus_handle(cx);
    overlay::open(dialog.into(), &focus, window, cx);
}

impl AddEnvironmentDialog {
    fn new(
        stores: &Stores,
        route_target: Option<(EnvId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let host = cx.new(|cx| InputState::new(window, cx).placeholder("backend.example.com"));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("PAIRCODE"));
        let subscriptions = vec![
            // `handleSavedBackendHostChange`: a pasted pairing link fills both fields.
            cx.subscribe_in(&host, window, |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let value = state.read(cx).value().to_string();
                    if let Some((host, code)) = parse_pairing_url_fields(&value) {
                        state.update(cx, |state, cx| state.set_value(host, window, cx));
                        this.code
                            .update(cx, |state, cx| state.set_value(code, window, cx));
                    }
                }
                InputEvent::PressEnter { .. } => this.add(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&code, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.add(window, cx);
                }
            }),
        ];
        Self {
            stores: stores.clone(),
            route_target,
            host,
            code,
            adding: false,
            error: None,
            focus: cx.focus_handle(),
            session: 0,
            _subscriptions: subscriptions,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session += 1;
        overlay::close(window, cx);
    }

    /// `handleAddSavedBackend` for a remote link.
    fn add(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.adding {
            return;
        }
        let host = self.host.read(cx).value().to_string();
        let code = self.code.read(cx).value().to_string();
        // `parseRemotePairingFields` refuses empty fields before anything is sent.
        if let Err(message) = crate::environment::pairing::resolve_pairing_target(&host, &code) {
            self.fail(message, cx);
            return;
        }
        self.adding = true;
        self.error = None;
        cx.notify();
        let http = self.stores.client.http_client();
        let expected = self.route_target.as_ref().map(|(env, _)| env.as_str().to_owned());
        let primary = self.stores.environments.read(cx).primary_id.clone();
        let reply = self.stores.client.spawn(async move {
            crate::client::pair(&http, &host, &code, expected.as_deref()).await
        });
        let session = self.session;
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("Failed to add backend.".into()));
            let _ = this.update(cx, |this, cx| {
                if this.session != session {
                    return;
                }
                this.adding = false;
                match result {
                    Ok(saved) if primary.as_deref() == Some(saved.environment_id.as_str()) => {
                        this.fail("That address reaches this device's own environment.".into(), cx);
                    }
                    Ok(saved) => {
                        let label = saved.label.clone();
                        this.stores.register_environment(saved, cx);
                        let (title, description) = match &this.route_target {
                            Some((_, target)) => (
                                "Route added",
                                format!("{target} now has another way to connect."),
                            ),
                            None => (
                                "Backend added",
                                "The environment is saved and will reconnect on app startup."
                                    .to_owned(),
                            ),
                        };
                        let _ = label;
                        this.stores.toast(
                            ToastKind::Success,
                            title,
                            Some(description.into()),
                            Some(5),
                            cx,
                        );
                        this.session += 1;
                        if let Some(window) = cx.active_window() {
                            let _ = window.update(cx, |_, window, cx| overlay::close(window, cx));
                        }
                    }
                    Err(message) => this.fail(message, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = Some(message.clone());
        self.stores.toast(
            ToastKind::Error,
            "Could not add backend",
            Some(message.into()),
            Some(5),
            cx,
        );
        cx.notify();
    }

    /// `renderConnectionModeCard`.
    #[allow(clippy::too_many_arguments)]
    fn mode_card(
        &self,
        id: &'static str,
        title: &'static str,
        description: &'static str,
        icon: Lucide,
        selected: bool,
        enabled: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let hover = theme.muted.opacity(0.4);
        h_flex()
            .id(id)
            .flex_1()
            .min_h(px(96.))
            .items_start()
            .gap_3()
            .rounded(px(8.))
            .border_1()
            .p_4()
            .map(|d| {
                if selected {
                    d.border_color(theme.primary.opacity(0.5))
                        .bg(theme.primary.opacity(0.05))
                } else {
                    d.border_color(theme.border.opacity(0.6))
                        .when(enabled, |d| d.hover(move |s| s.bg(hover)))
                }
            })
            .when(!enabled, |d| d.opacity(0.64))
            .child(
                div()
                    .mt_0p5()
                    .size(px(32.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border_1()
                    .map(|d| {
                        if selected {
                            d.border_color(theme.primary.opacity(0.3))
                                .bg(theme.primary.opacity(0.1))
                                .text_color(theme.primary)
                        } else {
                            d.border_color(theme.border.opacity(0.7))
                                .bg(theme.background)
                                .text_color(theme.muted_foreground)
                        }
                    })
                    .child(lucide(icon).size(px(16.))),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(title),
                    )
                    .child(
                        div()
                            .mt_1()
                            .tw(12., 19.5)
                            .text_color(theme.muted_foreground)
                            .child(description),
                    ),
            )
    }
}

impl Render for AddEnvironmentDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (title, description) = match &self.route_target {
            Some((_, label)) => (
                format!("Add a route to {label}"),
                "Pair this machine again over another address, such as its Tailscale name. It joins the existing routes instead of adding a second machine.".to_owned(),
            ),
            None => (
                "Add Environment".to_owned(),
                "Pair another environment to this client.".to_owned(),
            ),
        };
        let field = |label: &'static str, input: &Entity<InputState>, width: Option<f32>, cx: &App| {
            v_flex()
                .when_some(width, |d, w| d.w(px(w)).flex_none())
                .when(width.is_none(), |d| d.flex_1().min_w_0())
                .child(
                    div()
                        .mb(px(6.))
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(label),
                )
                .child(
                    kit::input_field(input, width.unwrap_or(400.) - 2., false, cx)
                        .w_full(),
                )
        };
        let adding = self.adding;
        let button_label = if adding {
            "Adding…"
        } else if self.route_target.is_some() {
            "Add route"
        } else {
            "Add environment"
        };
        let body = v_flex()
            .gap_4()
            .child(
                h_flex()
                    .gap_3()
                    .child(self.mode_card(
                        "add-mode-remote",
                        "Remote link",
                        "Enter a backend host and pairing code.",
                        Lucide::ChevronsLeftRightEllipsis,
                        true,
                        true,
                        cx,
                    ))
                    .child(
                        self.mode_card(
                            "add-mode-ssh",
                            "SSH",
                            "Use local SSH config, agent, and tunnels for the backend.",
                            Lucide::Terminal,
                            false,
                            false,
                            cx,
                        )
                        .tooltip(tip(
                            "SSH environments are not available in the native desktop client yet.",
                        )),
                    ),
            )
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .items_start()
                            .gap_3()
                            .child(field("Host", &self.host, None, cx))
                            .child(field("Pairing code", &self.code, Some(160.), cx)),
                    )
                    .child(
                        div()
                            .mt_1()
                            .tw(10., 14.)
                            .text_color(theme.muted_foreground)
                            .child("Paste a full pairing URL here to fill both fields automatically."),
                    ),
            )
            .children(self.error.clone().map(|error| {
                div().tw_xs().text_color(theme.danger).child(error)
            }))
            .child(
                kit::outline_button(
                    "add-environment-submit",
                    Some(Lucide::Plus),
                    button_label,
                    !adding,
                    cx,
                )
                .w_full()
                .justify_center()
                .when(!adding, |b| {
                    b.on_click(cx.listener(|this, _, window, cx| this.add(window, cx)))
                }),
            );
        dialog::overlay("add-environment-dialog", cx)
            .track_focus(&self.focus)
            .capture_action(cx.listener(
                |this, _: &gpui_kit::component::input::Escape, window, cx| {
                    cx.stop_propagation();
                    this.close(window, cx);
                },
            ))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .child(
                dialog::popup("add-environment-popup", 768., cx)
                    .child(dialog::header(title, Some(description.into()), cx))
                    .child(div().px_6().pb_6().child(body))
                    .child(
                        dialog::close_button("add-environment-close", cx)
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
    }
}
