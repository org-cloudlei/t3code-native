//! T3 Connect in Settings: the sign-in at the foot of the navigation (`T3ConnectSidebarSignIn`),
//! the account's machines this app has not added (`CloudEnvironmentConnectList.tsx`), and the
//! removal of a T3 Connect environment (`RemoveT3ConnectEnvironmentDialog.tsx`).
//!
//! The Electron app signs in inside Clerk's own modal. This client has no browser engine, so it
//! finishes the sign-in in the system browser and shows a dialog while it waits.

use crate::i18n::t;
use crate::ui::settings::kit::jsx;
use super::super::kit;
use crate::environment::EnvId;
use crate::environment::cloud::{self, Availability, Discovered};
use crate::environment::store::EnvironmentView;
use crate::state::Stores;
use crate::ui::details::overlay;
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `Button size="sm"` in the primary style.
fn primary_sm(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, cx: &App) -> Stateful<Div> {
    dialog::button_with(id, None, label, Variant::Primary, enabled, cx)
        .h(px(28.))
        .px(px(9.))
}

/// `T3ConnectSidebarSignIn` and `T3ConnectSidebarAvatar` at the foot of the settings navigation.
pub(crate) fn render_sidebar(cx: &App) -> Option<AnyElement> {
    if !cloud::available() {
        return None;
    }
    let stores = Stores::get(cx);
    let identity = stores.environments.read(cx).cloud.identity.clone();
    let extra = crate::theme::extra(cx);
    let hover = extra.nav_row_hover;
    match identity {
        None => Some(
            h_flex()
                .id("t3-connect-sign-in")
                .h(px(32.))
                .px_2()
                .gap_2()
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(extra.nav_foreground)
                .child(
                    lucide(Lucide::LogIn)
                        .size(px(16.))
                        .flex_none()
                        .text_color(extra.nav_muted.opacity(0.8)),
                )
                .child(t("Sign in to T3 Connect"))
                .on_click(move |_, window, cx| SignInDialog::open(&stores, window, cx))
                .into_any_element(),
        ),
        Some(identity) => {
            let label = identity.label.clone().unwrap_or_else(|| identity.account_id.clone());
            let initial = label
                .chars()
                .find(|c| c.is_alphanumeric())
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            let theme = cx.theme();
            let avatar = div()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.primary)
                .tw_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.primary_foreground)
                .child(initial);
            let trigger = div()
                .id("t3-connect-account")
                .mb_1()
                .p_1()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(avatar);
            Some(
                h_flex()
                    .child(
                        Popover::new("t3-connect-account-menu")
                            .appearance(false)
                            .anchor(Anchor::BottomLeft)
                            .trigger(popup::trigger(trigger))
                            .content(move |_, _, cx| {
                                let popover = cx.entity();
                                let stores = stores.clone();
                                popup::menu(cx)
                                    .min_w(px(224.))
                                    .child(popup::label(label.clone(), cx))
                                    .child(popup::separator(cx))
                                    .child({
                                        let (stores, popover) = (stores.clone(), popover.clone());
                                        // Clerk's own words: its user button is not translated.
                                        popup::item("t3-connect-manage-account", cx)
                                            .child(lucide(Lucide::Settings).size(px(16.)))
                                            .child("Manage account")
                                            .on_click(move |_, window, cx| {
                                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                                super::account::AccountDialog::open(&stores, super::account::Page::T3Connect, window, cx);
                                            })
                                    })
                                    .child(
                                        popup::item("t3-connect-sign-out", cx)
                                            .child(lucide(Lucide::LogOut).size(px(16.)))
                                            .child(jsx("Sign out"))
                                            .on_click(move |_, window, cx| {
                                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                                                stores.sign_out_of_connect(cx);
                                            }),
                                    )
                            }),
                    )
                    .into_any_element(),
            )
        }
    }
}

/// The wait for the browser sign-in; it closes itself once T3 Connect answers.
pub(crate) struct SignInDialog {
    stores: Stores,
    focus: FocusHandle,
    started: bool,
    _observer: Subscription,
}

impl SignInDialog {
    pub(crate) fn open(stores: &Stores, window: &mut Window, cx: &mut App) {
        stores.sign_in_to_connect(cx);
        let dialog = cx.new(|cx| {
            let observer = cx.observe_in(&stores.environments, window, |this: &mut Self, store, window, cx| {
                let cloud = &store.read(cx).cloud;
                if this.started && cloud.signing_in.is_none() {
                    this.started = false;
                    overlay::close(window, cx);
                }
                cx.notify();
            });
            Self {
                stores: stores.clone(),
                focus: cx.focus_handle(),
                started: true,
                _observer: observer,
            }
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.into(), &focus, window, cx);
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.started = false;
        self.stores.cancel_connect_sign_in(cx);
        overlay::close(window, cx);
    }
}

impl Render for SignInDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        dialog::overlay("t3-connect-sign-in-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel(window, cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx)))
            .child(
                dialog::popup("t3-connect-sign-in-popup", 448., cx)
                    .child(dialog::header(
                        t("Sign in to T3 Connect"),
                        Some("Continue in your browser. T3 Code finishes signing in when you're done.".into()),
                        cx,
                    ))
                    .child(
                        h_flex()
                            .px_6()
                            .pb_6()
                            .gap_2()
                            .tw_sm()
                            .text_color(theme.muted_foreground)
                            .child(lucide(Lucide::LoaderCircle).size(px(16.)).flex_none())
                            .child("Waiting for the browser…"),
                    )
                    .child(
                        dialog::footer(cx).child(
                            dialog::button("t3-connect-sign-in-cancel", None, t("Cancel"), Variant::Outline, cx)
                                .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                        ),
                    )
                    .child(
                        dialog::close_button("t3-connect-sign-in-close", cx)
                            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                    ),
            )
    }
}

/// `RemoveT3ConnectEnvironmentDialog`: removing it here keeps its T3 Connect registration.
pub(crate) struct RemoveDialog {
    stores: Stores,
    env: EnvId,
    label: String,
    focus: FocusHandle,
}

impl RemoveDialog {
    pub(crate) fn open(stores: &Stores, env: &EnvId, label: &str, window: &mut Window, cx: &mut App) {
        let dialog = cx.new(|cx| Self {
            stores: stores.clone(),
            env: env.clone(),
            label: label.to_owned(),
            focus: cx.focus_handle(),
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.into(), &focus, window, cx);
    }
}

impl Render for RemoveDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let discovery = &self.stores.environments.read(cx).cloud.discovery;
        // `relayEnvironmentRegistration`.
        let settings = jsx("T3 Connect settings");
        let registration = if discovery.get(self.env.as_str()).is_some() {
            crate::i18n::t_text(
                "It stays on your T3 Connect account and keeps its host space. Deregister it in {1} to free it.",
                &[&settings],
                None,
            )
        } else if discovery.listed {
            t("It's no longer on your T3 Connect account.")
        } else {
            crate::i18n::t_text(
                "This doesn't change your T3 Connect account. To deregister it there, use {1}.",
                &[&settings],
                None,
            )
        };
        dialog::overlay("t3-connect-remove-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    overlay::close(window, cx);
                }
            }))
            .on_click(cx.listener(|_, _, window, cx| overlay::close(window, cx)))
            .child(
                dialog::popup("t3-connect-remove-popup", 512., cx)
                    .child(
                        dialog::header(
                            crate::i18n::t_text("Remove {1} from this device?", &[&self.label], None),
                            Some(jsx("This forgets its pairing, credentials, and cached threads here.").into()),
                            cx,
                        )
                        .child(div().tw_sm().text_color(theme.muted_foreground).child(registration)),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button("t3-connect-remove-cancel", None, jsx("Cancel"), Variant::Outline, cx)
                                    .on_click(cx.listener(|_, _, window, cx| overlay::close(window, cx))),
                            )
                            .child(
                                dialog::button(
                                    "t3-connect-remove-confirm",
                                    None,
                                    jsx("Remove from this device"),
                                    Variant::Destructive,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    overlay::close(window, cx);
                                    this.stores.remove_environment(&this.env, cx);
                                })),
                            ),
                    ),
            )
    }
}

/// `connectAvailabilityText`.
pub(super) fn availability_text(availability: Availability) -> String {
    t(match availability {
        Availability::Online => "Relay online",
        Availability::Offline => "Relay offline",
        Availability::Checking => "Checking relay status…",
        Availability::Error => "Relay status unavailable",
    })
}

/// The account's machines this app has not added through T3 Connect, as rows with an Add
/// button (`CloudEnvironmentConnectRows`); `only` shows one machine, for the map.
pub(super) fn cloud_rows(
    stores: &Stores,
    views: &[EnvironmentView],
    only: Option<&EnvId>,
    connecting: &std::collections::HashSet<EnvId>,
    on_connect: impl Fn(&Discovered, &mut App) + Clone + 'static,
    cx: &App,
) -> Vec<AnyElement> {
    let store = stores.environments.read(cx);
    let discovery = &store.cloud.discovery;
    let primary = store.primary_id.clone();
    let saved_with_relay = |id: &str| store.catalog.get(id).is_some_and(|e| e.relay_managed());
    let saved_without_relay = |id: &str| store.catalog.get(id).is_some_and(|e| !e.relay_managed());
    let theme = cx.theme().clone();
    let extra = crate::theme::extra(cx);
    let any_connecting = !connecting.is_empty();
    discovery
        .environments
        .iter()
        .filter(|d| {
            let id = d.environment.environment_id.as_str();
            only.is_none_or(|only| only.as_str() == id)
                && primary.as_deref() != Some(id)
                && !saved_with_relay(id)
        })
        .map(|discovered| {
            let id = discovered.environment.environment_id.clone();
            let env = EnvId::new(&id);
            let status = discovered.status.as_ref();
            let compatibility = status
                .and_then(|s| s.descriptor.as_ref())
                .and_then(crate::environment::compatibility_failure)
                .map(|failure| failure.detail);
            let unsupported = compatibility.is_some();
            let not_added = t(if saved_without_relay(&id) {
                "Saved without T3 Connect"
            } else {
                "Not added"
            });
            let offline_reason = (discovered.availability == Availability::Offline)
                .then(|| status.and_then(|s| s.offline_reason()))
                .flatten();
            let status_text = if unsupported {
                format!("T3 Connect · {not_added} · {}", t("Client not supported"))
            } else if let Some(reason) = offline_reason {
                reason.to_owned()
            } else if discovered.availability == Availability::Error {
                discovered
                    .error
                    .clone()
                    .unwrap_or_else(|| format!("T3 Connect · {not_added} · {}", t("Relay status unavailable")))
            } else {
                format!("T3 Connect · {not_added} · {}", availability_text(discovered.availability))
            };
            let dot = match discovered.availability {
                Availability::Online => super::map::success(cx),
                Availability::Error => theme.danger,
                Availability::Checking => extra.warning,
                Availability::Offline => theme.muted_foreground.opacity(0.35),
            };
            let tooltip = compatibility.clone().unwrap_or_else(|| {
                offline_reason
                    .map(str::to_owned)
                    .or_else(|| (discovered.availability == Availability::Error).then(|| discovered.error.clone()).flatten())
                    .unwrap_or_else(|| {
                        t(match discovered.availability {
                            Availability::Online => "Relay online",
                            Availability::Offline => "Relay offline",
                            Availability::Checking => "Checking relay status",
                            Availability::Error => "Relay status unavailable",
                        })
                    })
            });
            let machine = crate::environment::machine_icon(crate::environment::machine_kind(
                status.and_then(|s| s.descriptor.as_ref()),
                None,
            ));
            let label = t(if connecting.contains(&env) {
                "Adding…"
            } else if saved_without_relay(&id) {
                "Add route"
            } else {
                "Add"
            });
            let button = if unsupported {
                primary_sm(SharedString::from(format!("cloud-add-{id}")), t("Add"), false, cx)
                    .tooltip(tip(compatibility.clone().unwrap_or_else(|| t("Client not supported"))))
            } else {
                let on_connect = on_connect.clone();
                let discovered = discovered.clone();
                primary_sm(SharedString::from(format!("cloud-add-{id}")), label, !any_connecting, cx).when(
                    !any_connecting,
                    move |b| b.on_click(move |_, _, cx| on_connect(&discovered, cx)),
                )
            };
            let error = discovered.availability == Availability::Error;
            let _ = views;
            h_flex()
                .px_4()
                .py_3()
                .gap_3()
                .justify_between()
                .child(
                    v_flex()
                        .min_w_0()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .id(SharedString::from(format!("cloud-dot-{id}")))
                                        .size(px(12.))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .tooltip(tip(tooltip))
                                        .child(div().size(px(8.)).rounded_full().bg(dot)),
                                )
                                .child(lucide(machine).size(px(16.)).flex_none().text_color(theme.muted_foreground))
                                .child(
                                    div()
                                        .truncate()
                                        .tw_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(discovered.environment.label.clone()),
                                ),
                        )
                        .child(
                            div()
                                .mt_1()
                                .truncate()
                                .tw_xs()
                                .text_color(if error { theme.danger } else { theme.muted_foreground })
                                .child(status_text),
                        ),
                )
                .child(button)
                .into_any_element()
        })
        .collect()
}

/// A failed listing with nothing to show, and a way to ask again.
pub(super) fn discovery_problem(stores: &Stores, cx: &App) -> Option<AnyElement> {
    let discovery = &stores.environments.read(cx).cloud.discovery;
    let error = discovery.error.clone().filter(|_| !discovery.refreshing)?;
    let theme = cx.theme();
    let stores = stores.clone();
    Some(
        v_flex()
            .px_4()
            .py_3()
            .child(
                div()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.danger)
                    .child(jsx("Could not load T3 Connect environments")),
            )
            .child(div().mt_1().tw_xs().text_color(theme.muted_foreground).child(error))
            .child(
                div().mt_3().child(
                    kit::outline_button("cloud-retry", None, t("Try again"), true, cx)
                        .on_click(move |_, _, cx| stores.refresh_relay_discovery(cx)),
                ),
            )
            .into_any_element(),
    )
}

/// `RemoteEnvironmentRowsSkeleton`, drawn still.
pub(super) fn skeleton(cx: &App) -> AnyElement {
    let bar = |w: f32, h: f32| div().w(px(w)).h(px(h)).rounded_full().bg(cx.theme().muted);
    h_flex()
        .px_4()
        .py_3()
        .justify_between()
        .child(v_flex().gap_2().child(bar(128., 16.)).child(bar(80., 12.)))
        .child(div().w(px(64.)).h(px(28.)).rounded(px(8.)).bg(cx.theme().muted))
        .into_any_element()
}

/// `requestConfirmDialog`: the question in an alert dialog over the window.
pub(super) fn open_confirm(confirm: dialog::Confirm, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ConfirmView {
        confirm,
        focus: cx.focus_handle(),
    });
    let focus = view.read(cx).focus.clone();
    overlay::open(view.into(), &focus, window, cx);
}

struct ConfirmView {
    confirm: dialog::Confirm,
    focus: FocusHandle,
}

impl Render for ConfirmView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dialog::confirm(&self.confirm, &self.focus, overlay::close, cx)
    }
}
