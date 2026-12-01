//! The T3 Connect account pages (`components/clerk/T3ConnectAccountPages.tsx` and its pages):
//! Mobile clients, T3 Connect and T3 Chat. The Electron app mounts them inside Clerk's user
//! profile modal; Clerk's own Account and Security pages need its web SDK, so this dialog holds
//! only these three, in the same navigation.

use crate::environment::account::{PREMIER_TUNNELS, PRO_TUNNELS, Upgrade, tunnel_cap};
use crate::environment::connect::relay::RelayEnvironment;
use crate::i18n::intl::{self, DateStyle, TimestampFormat};
use crate::i18n::{t, t_ctx_with, t_with};
use crate::state::Stores;
use crate::ui::details::overlay;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::kit::jsx;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;

/// `T3ConnectAccountPageUrl`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Page {
    MobileClients,
    T3Connect,
    T3Chat,
}

/// `T3CHAT_SUBSCRIPTION_URL`.
pub(crate) const T3CHAT_SUBSCRIPTION_URL: &str = "https://t3.chat/settings/subscription";
/// `MAX_SEGMENTS`: past this one slot per tunnel is too thin to read, so the bar fills.
const MAX_SEGMENTS: u32 = 10;

pub(crate) struct AccountDialog {
    stores: Stores,
    page: Page,
    confirming: Option<String>,
    focus: FocusHandle,
    _observer: Subscription,
}

impl AccountDialog {
    pub(crate) fn open(stores: &Stores, page: Page, window: &mut Window, cx: &mut App) {
        let dialog = cx.new(|cx| {
            let observer = cx.observe(&stores.environments, |_, _, cx| cx.notify());
            let mut this = Self {
                stores: stores.clone(),
                page,
                confirming: None,
                focus: cx.focus_handle(),
                _observer: observer,
            };
            this.load(cx);
            this
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.into(), &focus, window, cx);
    }

    /// Each page asks for what it shows once it opens.
    fn load(&mut self, cx: &mut Context<Self>) {
        let stores = self.stores.clone();
        match self.page {
            Page::MobileClients => {
                if !stores.environments.read(cx).account.devices.asked {
                    stores.refresh_account_devices(cx);
                }
            }
            Page::T3Connect | Page::T3Chat => stores.ensure_tunnel_usage(cx),
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        overlay::close(window, cx);
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let pages = [
            (Page::MobileClients, t("Mobile clients"), Lucide::Smartphone),
            (Page::T3Connect, "T3 Connect".to_owned(), Lucide::Server),
            (Page::T3Chat, "T3 Chat".to_owned(), Lucide::MessageSquare),
        ];
        v_flex()
            .w(px(225.))
            .flex_none()
            .p_4()
            .gap_1()
            .border_r_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .pb_4()
                    .px_2()
                    .child(div().tw(20., 28.).font_weight(FontWeight::SEMIBOLD).child("Account"))
                    .child(div().tw_sm().text_color(theme.muted_foreground).child("Manage your account info.")),
            )
            .children(pages.into_iter().map(|(page, label, icon)| {
                let selected = self.page == page;
                let (accent, foreground) = (theme.accent, theme.foreground);
                h_flex()
                    .id(SharedString::from(format!("account-page-{page:?}")))
                    .h(px(32.))
                    .px_2()
                    .gap_2()
                    .rounded(px(8.))
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .text_color(if selected { theme.foreground } else { theme.muted_foreground })
                    .when(selected, |d| d.bg(theme.accent))
                    .when(!selected, |d| d.hover(move |s| s.bg(accent.opacity(0.5)).text_color(foreground)))
                    .child(lucide(icon).size(px(16.)).flex_none())
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.page = page;
                        this.load(cx);
                        cx.notify();
                    }))
            }))
    }
}

/// `ClerkUserProfilePage`'s header: the title, the description and the page's action.
fn page_header(title: String, description: String, action: AnyElement, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .items_center()
        .justify_between()
        .gap_4()
        .pb_4()
        .pr_8()
        .child(
            v_flex()
                .min_w_0()
                .child(div().tw(16., 24.).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .mt_1()
                        .max_w(px(544.))
                        .min_h(px(36.))
                        .tw(12., 18.)
                        .text_color(theme.muted_foreground)
                        .child(description),
                ),
        )
        .child(div().flex_none().child(action))
}

/// `ClerkUserProfileRefreshButton`.
fn refresh_button(id: &'static str, enabled: bool, on_click: impl Fn(&mut App) + 'static, cx: &App) -> AnyElement {
    super::super::kit::outline_button(id, Some(Lucide::RefreshCw), jsx("Refresh"), enabled, cx)
        .when(enabled, |b| b.on_click(move |_, _, cx| on_click(cx)))
        .into_any_element()
}

/// `ClerkUserProfileRow`: an icon tile and the row's content, under a top border.
fn profile_row(icon: Lucide, first: bool, content: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .py_4()
        .when(!first, |d| d.border_t_1().border_color(theme.border))
        .child(
            h_flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .size(px(32.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted.opacity(0.32))
                        .child(lucide(icon).size(px(16.)).text_color(theme.muted_foreground)),
                )
                .child(div().min_w_0().flex_1().child(content)),
        )
}

/// `Empty size="compact"` with an icon tile.
fn empty(icon: Lucide, title: String, description: String, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .items_center()
        .gap_4()
        .p_6()
        .child(
            div()
                .size(px(40.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .bg(theme.muted)
                .child(lucide(icon).size(px(16.)).text_color(theme.foreground)),
        )
        .child(
            v_flex()
                .items_center()
                .gap_1()
                .child(div().tw_base().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().tw_sm().text_center().text_color(theme.muted_foreground).child(description)),
        )
}

/// `TunnelUsageMeter`: "2 of 3 tunnels in use" over one slot per tunnel.
pub(crate) fn tunnel_meter(used: usize, limit: u32, action: Option<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let full = used as u32 >= limit;
    let fill = if full { extra.warning } else { theme.foreground.opacity(0.72) };
    let bar = if limit <= MAX_SEGMENTS {
        h_flex().h(px(6.)).gap_1().children((0..limit).map(|index| {
            div()
                .flex_1()
                .h_full()
                .rounded_full()
                .bg(if (index as usize) < used { fill } else { theme.muted })
        }))
    } else {
        let share = (used as f32 / limit as f32).min(1.);
        h_flex().h(px(6.)).child(
            div()
                .flex_1()
                .h_full()
                .rounded_full()
                .bg(theme.muted)
                .child(div().h_full().rounded_full().bg(fill).w(relative(share))),
        )
    };
    v_flex()
        .max_w(px(384.))
        .gap(px(6.))
        .child(
            h_flex()
                .items_baseline()
                .justify_between()
                .gap_3()
                .tw_xs()
                .child(
                    div()
                        .text_color(if full { extra.warning_foreground } else { theme.foreground })
                        .child(t_with(
                            "{used} of {limit} tunnels in use",
                            &[("used", &crate::i18n::number(used)), ("limit", &crate::i18n::number(limit))],
                        )),
                )
                .children(action),
        )
        .child(bar)
}

/// `tunnelUpgradeCopy`.
pub(crate) fn upgrade_copy(upgrade: Upgrade) -> String {
    let (pro, premier) = (PRO_TUNNELS.to_string(), PREMIER_TUNNELS.to_string());
    match upgrade {
        Upgrade::Link => t_with(
            "Link T3 Chat Pro for up to {pro} tunnels, or Premier for up to {premier}.",
            &[("pro", &pro), ("premier", &premier)],
        ),
        Upgrade::Pro => t_with(
            "Upgrade to T3 Chat Pro for up to {pro} tunnels, or Premier for up to {premier}.",
            &[("pro", &pro), ("premier", &premier)],
        ),
        Upgrade::Premier => t_with("Upgrade to T3 Chat Premier for up to {premier} tunnels.", &[("premier", &premier)]),
    }
}

/// An underlined inline link that opens `url` in the browser.
fn link(id: impl Into<ElementId>, label: String, url: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .underline()
        .cursor_pointer()
        .child(label)
        .on_click(move |_, _, cx| cx.open_url(url))
}

/// `<T>Confirm on <a>t3.chat</a>, then select Refresh.</T>`.
fn confirm_on(url: String) -> AnyElement {
    let mut line = h_flex().flex_wrap();
    for part in crate::i18n::t_parts("Confirm on <a>t3.chat</a>, then select Refresh.") {
        line = line.child(rich(part, &url));
    }
    line.into_any_element()
}

fn rich(part: crate::i18n::Rich, url: &str) -> AnyElement {
    match part {
        crate::i18n::Rich::Text(text) => div().child(text).into_any_element(),
        crate::i18n::Rich::Element { tag, children, .. } if tag == "a" => {
            let url = url.to_owned();
            let label: String = children
                .into_iter()
                .filter_map(|c| match c {
                    crate::i18n::Rich::Text(text) => Some(text),
                    _ => None,
                })
                .collect();
            div()
                .id("t3chat-confirm")
                .underline()
                .cursor_pointer()
                .child(label)
                .on_click(move |_, _, cx| cx.open_url(&url))
                .into_any_element()
        }
        crate::i18n::Rich::Element { children, .. } => h_flex()
            .flex_wrap()
            .children(children.into_iter().map(|c| rich(c, url)))
            .into_any_element(),
        _ => div().into_any_element(),
    }
}

impl AccountDialog {
    /// `MobileClientsUserProfilePage`.
    fn render_mobile_clients(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let stores = self.stores.clone();
        let account = &self.stores.environments.read(cx).account;
        let devices = account.devices.clone();
        let refresh = {
            let stores = stores.clone();
            refresh_button("mobile-clients-refresh", !devices.pending, move |cx| stores.refresh_account_devices(cx), cx)
        };
        let mut body = vec![page_header(
            t("Mobile clients"),
            t("Mobile devices that get notifications from your environments."),
            refresh,
            cx,
        )
        .into_any_element()];
        if let Some(error) = &devices.error {
            let stores = stores.clone();
            body.push(
                h_flex()
                    .mb_4()
                    .py_3()
                    .gap_3()
                    .justify_between()
                    .border_t_1()
                    .border_color(theme.danger.opacity(0.35))
                    .tw_xs()
                    .child(
                        v_flex()
                            .child(div().font_weight(FontWeight::MEDIUM).text_color(crate::theme::extra(cx).error_foreground).child(jsx("Could not load mobile clients")))
                            .child(div().mt_0p5().text_color(theme.muted_foreground).child(error.clone())),
                    )
                    .child(
                        super::super::panes::xs_button("mobile-clients-retry", None, jsx("Try again"), Variant::Outline, true, cx)
                            .on_click(move |_, _, cx| stores.refresh_account_devices(cx)),
                    )
                    .into_any_element(),
            );
        }
        let format = TimestampFormat::of(&self.stores.prefs.read(cx).prefs);
        if devices.first_load() && devices.error.is_none() {
            body.push(
                v_flex()
                    .border_t_1()
                    .border_color(theme.border)
                    .children((0..2).map(|index| {
                        div()
                            .py_4()
                            .when(index > 0, |d| d.border_t_1().border_color(theme.border))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .child(div().size(px(32.)).rounded(px(8.)).bg(theme.muted))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .gap_2()
                                            .child(div().h(px(14.)).w(px(144.)).rounded(px(4.)).bg(theme.muted))
                                            .child(div().h(px(12.)).w(px(112.)).rounded(px(4.)).bg(theme.muted))
                                            .child(
                                                h_flex()
                                                    .gap_2()
                                                    .child(div().h(px(18.)).w(px(112.)).rounded(px(4.)).bg(theme.muted))
                                                    .child(div().h(px(18.)).w(px(96.)).rounded(px(4.)).bg(theme.muted)),
                                            ),
                                    ),
                            )
                    }))
                    .into_any_element(),
            );
        } else if devices.error.is_some() && devices.data.is_none() {
        } else if let Some(list) = devices.data.as_ref().filter(|d| !d.is_empty()) {
            body.push(
                v_flex()
                    .border_t_1()
                    .border_color(theme.border)
                    .children(list.iter().enumerate().map(|(index, device)| {
                        mobile_client_row(device, index == 0, format, cx).into_any_element()
                    }))
                    .into_any_element(),
            );
        } else {
            body.push(
                div()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(empty(
                        Lucide::Smartphone,
                        jsx("No mobile clients"),
                        jsx("Install T3 Code on your phone and sign in to T3 Connect to get push notifications and Live Activities."),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        body
    }

    /// `T3ConnectUserProfilePage`.
    fn render_t3_connect(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let stores = self.stores.clone();
        let store = self.stores.environments.read(cx);
        let signed_in = store.cloud.signed_in();
        let account = &store.account;
        let environments = account.environments.clone();
        let usage = account.tunnel_usage(signed_in);
        let t3chat_url = account.t3chat_link_url.clone();
        let t3chat_pending = account.t3chat_pending;
        let deregistering = account.deregistering.clone();
        let refresh = {
            let stores = stores.clone();
            refresh_button(
                "t3-connect-refresh",
                deregistering.is_none() && !environments.pending,
                move |cx| stores.refresh_tunnel_usage(cx),
                cx,
            )
        };
        let mut body = vec![page_header(
            "T3 Connect".into(),
            t("Environments registered to your account. Connections on this device are managed in Settings."),
            refresh,
            cx,
        )
        .into_any_element()];
        if let (Some(used), Some(limit)) = (usage.used, usage.limit) {
            let mut block = v_flex().border_t_1().border_color(theme.border).py_4().child(tunnel_meter(used, limit, None, cx));
            if let Some(upgrade) = usage.upgrade {
                let line = match (upgrade, &t3chat_url) {
                    (Upgrade::Link, Some(url)) => confirm_on(url.clone()),
                    (Upgrade::Link, None) => {
                        let stores = stores.clone();
                        h_flex()
                            .flex_wrap()
                            .gap_1()
                            .child(upgrade_copy(upgrade))
                            .child(
                                div()
                                    .id("t3-connect-link-t3chat")
                                    .underline()
                                    .when(t3chat_pending.is_none(), |d| d.cursor_pointer())
                                    .child(t(if t3chat_pending == Some("link") { "Opening…" } else { "Link T3 Chat" }))
                                    .on_click(move |_, _, cx| stores.link_t3chat(cx)),
                            )
                            .into_any_element()
                    }
                    (_, _) => h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(upgrade_copy(upgrade))
                        .child(link("t3-connect-upgrade", jsx("Upgrade on T3 Chat"), T3CHAT_SUBSCRIPTION_URL))
                        .into_any_element(),
                };
                block = block.child(div().mt_2().tw(12., 18.).text_color(theme.muted_foreground).child(line));
            }
            body.push(block.into_any_element());
        }
        if let Some(error) = &environments.error {
            body.push(
                v_flex()
                    .mb_4()
                    .py_3()
                    .border_t_1()
                    .border_color(theme.danger.opacity(0.35))
                    .tw_xs()
                    .child(div().font_weight(FontWeight::MEDIUM).text_color(crate::theme::extra(cx).error_foreground).child(jsx("Could not load T3 Connect environments")))
                    .child(div().mt_1().text_color(theme.muted_foreground).child(error.clone()))
                    .into_any_element(),
            );
        }
        let initial = !signed_in || (environments.data.is_none() && environments.error.is_none());
        let list = environments.data.clone().unwrap_or_default();
        if initial {
            body.push(
                div()
                    .border_t_1()
                    .border_color(theme.border)
                    .py_4()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(jsx("Loading environments…"))
                    .into_any_element(),
            );
        } else if !list.is_empty() {
            body.push(
                v_flex()
                    .border_t_1()
                    .border_color(theme.border)
                    .children(list.iter().enumerate().map(|(index, environment)| {
                        self.render_connect_environment(environment, index == 0, deregistering.is_some(), cx)
                    }))
                    .into_any_element(),
            );
        } else if environments.error.is_none() {
            body.push(
                div()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(empty(
                        Lucide::Server,
                        jsx("No T3 Connect environments"),
                        jsx("Link an environment from its local Settings to make it available through T3 Connect."),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        body
    }

    /// `T3ConnectEnvironmentRow`, with its deregistration confirmation folded under it.
    fn render_connect_environment(&self, environment: &RelayEnvironment, first: bool, pending: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = environment.environment_id.clone();
        let open = self.confirming.as_deref() == Some(id.as_str());
        let linked = intl::local(&environment.linked_at).map_or_else(
            || t("Link date unavailable"),
            |at| t_with("Linked {date}", &[("date", &intl::date(DateStyle::Medium, at.date(), crate::i18n::formatting_locale()))]),
        );
        let kind = t(if environment.provider_kind == "cloudflare_tunnel" {
            "Managed tunnel"
        } else {
            "Activity publishing only"
        });
        let toggle_id = id.clone();
        let mut content = v_flex().child(
            h_flex()
                .items_start()
                .gap_4()
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .child(div().truncate().tw(14., 18.).font_weight(FontWeight::MEDIUM).child(environment.label.clone()))
                        .child(div().mt_1().tw(12., 18.).text_color(theme.muted_foreground).child(format!("{linked} · {kind}"))),
                )
                .child(
                    super::super::panes::sm_button("deregister-open", jsx("Deregister"), Variant::DestructiveOutline, !pending, cx)
                        .when(!pending, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.confirming = if this.confirming.as_deref() == Some(toggle_id.as_str()) { None } else { Some(toggle_id.clone()) };
                                cx.notify();
                            }))
                        }),
                ),
        );
        if open {
            let stores = self.stores.clone();
            let target = environment.clone();
            content = content.child(
                div().pt_3().child(
                    v_flex()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.input)
                        .bg(theme.muted.opacity(0.32))
                        .px_5()
                        .py_4()
                        .child(div().tw(14., 18.).font_weight(FontWeight::SEMIBOLD).child(jsx("Deregister server")))
                        .child(div().mt_1().tw(12., 18.).text_color(theme.muted_foreground).child(crate::i18n::t_text(
                            "“{1}” will be removed from this account.",
                            &[&environment.label],
                            None,
                        )))
                        .child(div().mt_4().max_w(px(576.)).tw(12., 18.).text_color(theme.muted_foreground).child(jsx(
                            "T3 Connect access will be revoked, any managed tunnel will be removed, and a host space will become available. Local connections on your devices are not changed.",
                        )))
                        .child(
                            h_flex()
                                .mt_4()
                                .justify_end()
                                .gap_2()
                                .child(
                                    super::super::panes::sm_button("deregister-cancel", jsx("Cancel"), Variant::Ghost, !pending, cx)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirming = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    super::super::panes::sm_button(
                                        "deregister-confirm",
                                        t(if pending { "Deregistering…" } else { "Deregister" }),
                                        Variant::Destructive,
                                        !pending,
                                        cx,
                                    )
                                    .when(!pending, |b| {
                                        b.on_click(cx.listener(move |this, _, _, cx| {
                                            this.confirming = None;
                                            stores.deregister_environment(&target, cx);
                                        }))
                                    }),
                                ),
                        ),
                ),
            );
        }
        profile_row(Lucide::Server, first, content, cx).into_any_element()
    }

    /// `T3ChatUserProfilePage`.
    fn render_t3_chat(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let stores = self.stores.clone();
        let store = self.stores.environments.read(cx);
        let signed_in = store.cloud.signed_in();
        let account = &store.account;
        let state = account.t3chat.clone();
        let usage = account.tunnel_usage(signed_in);
        let pending = account.t3chat_pending;
        let link_url = account.t3chat_link_url.clone();
        let refresh = {
            let stores = stores.clone();
            refresh_button("t3chat-refresh", pending.is_none() && !state.pending, move |cx| stores.refresh_tunnel_usage(cx), cx)
        };
        let mut body = vec![page_header(
            "T3 Chat".into(),
            t_with(
                "Link a paid T3 Chat account for more T3 Connect tunnels: up to {pro} with Pro, {premier} with Premier.",
                &[("pro", &PRO_TUNNELS.to_string()), ("premier", &PREMIER_TUNNELS.to_string())],
            ),
            refresh,
            cx,
        )
        .into_any_element()];
        if let Some(error) = &state.error {
            body.push(
                v_flex()
                    .border_t_1()
                    .border_color(theme.border)
                    .py_3()
                    .tw_xs()
                    .child(div().font_weight(FontWeight::MEDIUM).text_color(crate::theme::extra(cx).error_foreground).child(jsx("Could not load T3 Chat link")))
                    .child(div().mt_0p5().text_color(theme.muted_foreground).child(error.clone()))
                    .into_any_element(),
            );
            return body;
        }
        let Some(data) = state.data.clone() else { return body };
        if data.get("available").and_then(Value::as_bool) != Some(true) {
            body.push(
                div()
                    .border_t_1()
                    .border_color(theme.border)
                    .py_4()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(jsx("This T3 Connect server does not support T3 Chat linking."))
                    .into_any_element(),
            );
            return body;
        }
        let link = data.get("link").filter(|l| !l.is_null()).cloned();
        let detail: AnyElement = match (&link, &link_url) {
            (Some(link), _) => plan_label(link),
            (None, Some(url)) => confirm_on(url.clone()),
            (None, None) => div().child(t("You confirm the link on t3.chat.")).into_any_element(),
        };
        let button = match &link {
            Some(_) => {
                let stores = stores.clone();
                super::super::panes::sm_button(
                    "t3chat-unlink",
                    t(if pending == Some("unlink") { "Unlinking…" } else { "Unlink" }),
                    Variant::DestructiveOutline,
                    pending.is_none(),
                    cx,
                )
                .on_click(move |_, _, cx| stores.unlink_t3chat(cx))
            }
            None => {
                let stores = stores.clone();
                super::super::panes::sm_button(
                    "t3chat-link",
                    t(if pending == Some("link") { "Opening…" } else { "Link T3 Chat" }),
                    Variant::Primary,
                    pending.is_none(),
                    cx,
                )
                .on_click(move |_, _, cx| stores.link_t3chat(cx))
            }
        };
        let row = h_flex()
            .items_start()
            .gap_4()
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .truncate()
                            .tw(14., 18.)
                            .font_weight(FontWeight::MEDIUM)
                            .child(link.as_ref().and_then(|l| l.get("email")).and_then(Value::as_str).map_or_else(|| t("Not linked"), str::to_owned)),
                    )
                    .child(div().mt_1().tw(12., 18.).text_color(theme.muted_foreground).child(detail)),
            )
            .child(button);
        let mut list = v_flex().border_t_1().border_color(theme.border).child(profile_row(Lucide::MessageSquare, true, row, cx));
        if let (Some(used), Some(limit)) = (usage.used, usage.limit) {
            list = list.child(div().border_t_1().border_color(theme.border).py_4().child(tunnel_meter(used, limit, None, cx)));
        }
        let _ = tunnel_cap;
        body.push(list.into_any_element());
        body
    }
}

/// `planLabel`.
fn plan_label(link: &Value) -> AnyElement {
    let (pro, premier) = (PRO_TUNNELS.to_string(), PREMIER_TUNNELS.to_string());
    match link.get("plan").and_then(Value::as_str) {
        Some("premier") => div()
            .child(crate::i18n::t_text("Premier · up to {1} tunnels", &[&premier], None))
            .into_any_element(),
        Some("pro") => {
            let mut line = h_flex().flex_wrap();
            for part in crate::i18n::t_parts("Pro · up to {1} tunnels. <a>Upgrade on T3 Chat</a> to Premier for {3}.") {
                line = line.child(rich_values(part, &[&pro, "", &premier]));
            }
            line.into_any_element()
        }
        _ => {
            let mut line = h_flex().flex_wrap();
            for part in crate::i18n::t_parts("<a>Upgrade on T3 Chat</a> for more tunnels") {
                line = line.child(rich_values(part, &[]));
            }
            line.into_any_element()
        }
    }
}

fn rich_values(part: crate::i18n::Rich, values: &[&str]) -> AnyElement {
    match part {
        crate::i18n::Rich::Text(text) => div().child(text).into_any_element(),
        crate::i18n::Rich::Value(index) => div()
            .child(values.get(index.saturating_sub(1) as usize).copied().unwrap_or_default().to_owned())
            .into_any_element(),
        crate::i18n::Rich::Element { tag, children, .. } if tag == "a" => {
            let label: String = children
                .into_iter()
                .filter_map(|c| match c {
                    crate::i18n::Rich::Text(text) => Some(text),
                    _ => None,
                })
                .collect();
            link("t3chat-plan-upgrade", label, T3CHAT_SUBSCRIPTION_URL).into_any_element()
        }
        crate::i18n::Rich::Element { children, .. } => h_flex()
            .flex_wrap()
            .children(children.into_iter().map(|c| rich_values(c, values)))
            .into_any_element(),
    }
}

/// `MobileClientRow`.
fn mobile_client_row(device: &Value, first: bool, format: TimestampFormat, cx: &App) -> Div {
    let theme = cx.theme();
    let text = |key: &str| device.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let notifications = device.get("notifications").cloned().unwrap_or(Value::Null);
    let on = |value: &Value, key: &str| value.get(key).and_then(Value::as_bool) == Some(true);
    let badge = |enabled: bool, label: String| {
        let success = super::map::success(cx);
        div()
            .h(px(18.))
            .px(px(5.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .border_1()
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .map(|d| {
                if enabled {
                    d.border_color(transparent_black()).bg(success.opacity(0.08)).text_color(crate::theme::extra(cx).success_foreground)
                } else {
                    d.border_color(theme.border).text_color(theme.foreground)
                }
            })
            .child(if enabled {
                t_ctx_with("{label}: On", "a setting is on", &[("label", &label)])
            } else {
                t_ctx_with("{label}: Off", "a setting is off", &[("label", &label)])
            })
    };
    let updated = intl::local(&text("updatedAt")).map_or_else(
        || t("Update time unavailable"),
        |at| t_with("Updated {date}", &[("date", &intl::date_time_timestamp(at, format))]),
    );
    let content = v_flex()
        .child(
            h_flex()
                .items_start()
                .justify_between()
                .gap_3()
                .child(
                    v_flex()
                        .min_w_0()
                        .child(div().truncate().tw(14., 18.).font_weight(FontWeight::MEDIUM).child(text("label")))
                        .child(div().tw(12., 18.).text_color(theme.muted_foreground).child(platform_label(device))),
                )
                .child(div().flex_none().tw(10., 16.).text_color(theme.muted_foreground.opacity(0.75)).child(updated)),
        )
        .child(
            h_flex()
                .mt_2()
                .flex_wrap()
                .gap(px(6.))
                .child(badge(on(&notifications, "enabled"), t("Push notifications")))
                .child(badge(device.pointer("/liveActivities/enabled").and_then(Value::as_bool) == Some(true), t("Live Activities"))),
        )
        .child(div().mt(px(6.)).tw(12., 18.).text_color(theme.muted_foreground.opacity(0.8)).child(notification_detail(device)));
    profile_row(Lucide::Smartphone, first, content, cx)
}

/// `mobileClientPlatformLabel`.
pub(crate) fn platform_label(device: &Value) -> String {
    let platform = if device.get("platform").and_then(Value::as_str) == Some("android") {
        "Android".to_owned()
    } else {
        match device.get("iosMajorVersion").and_then(Value::as_u64) {
            Some(version) => format!("iOS {version}"),
            None => "iOS".to_owned(),
        }
    };
    match device.get("appVersion").and_then(Value::as_str) {
        Some(version) => format!("{platform} · T3 Code {version}"),
        None => platform,
    }
}

/// `mobileClientNotificationDetail`.
pub(crate) fn notification_detail(device: &Value) -> String {
    let notifications = device.get("notifications").cloned().unwrap_or(Value::Null);
    if notifications.get("enabled").and_then(Value::as_bool) != Some(true) {
        return t("Push notifications are disabled on this device.");
    }
    let labels: Vec<String> = [
        ("notifyOnApproval", "approvals"),
        ("notifyOnInput", "input requests"),
        ("notifyOnCompletion", "completions"),
        ("notifyOnFailure", "failures"),
    ]
    .into_iter()
    .filter(|(key, _)| notifications.get(*key).and_then(Value::as_bool) == Some(true))
    .map(|(_, label)| t(label))
    .collect();
    if labels.is_empty() {
        t("Push notifications are enabled, but no alert types are selected.")
    } else {
        t_with("Alerts enabled for {alerts}.", &[("alerts", &labels.join(", "))])
    }
}

impl Render for AccountDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.page {
            Page::MobileClients => self.render_mobile_clients(cx),
            Page::T3Connect => self.render_t3_connect(cx),
            Page::T3Chat => self.render_t3_chat(cx),
        };
        dialog::overlay("account-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .child(
                dialog::popup("account-popup", 880., cx)
                    .h(px(704.))
                    .child(
                        h_flex()
                            .size_full()
                            .items_start()
                            .child(self.render_nav(cx).h_full())
                            .child(
                                div()
                                    .id("account-page")
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .overflow_y_scroll()
                                    .px_8()
                                    .py_7()
                                    .child(v_flex().w_full().children(content)),
                            ),
                    )
                    .child(
                        dialog::close_button("account-close", cx)
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{notification_detail, platform_label};
    use serde_json::json;

    #[test]
    fn mobile_clients_read_like_the_web() {
        let device = json!({"platform": "ios", "iosMajorVersion": 18, "appVersion": "1.2.0",
            "notifications": {"enabled": true, "notifyOnApproval": true, "notifyOnInput": false, "notifyOnCompletion": true, "notifyOnFailure": false}});
        assert_eq!(platform_label(&device), "iOS 18 · T3 Code 1.2.0");
        assert_eq!(notification_detail(&device), "Alerts enabled for approvals, completions.");
        let android = json!({"platform": "android", "iosMajorVersion": null, "appVersion": null, "notifications": {"enabled": false}});
        assert_eq!(platform_label(&android), "Android");
        assert_eq!(notification_detail(&android), "Push notifications are disabled on this device.");
        let quiet = json!({"notifications": {"enabled": true}});
        assert_eq!(notification_detail(&quiet), "Push notifications are enabled, but no alert types are selected.");
    }
}
