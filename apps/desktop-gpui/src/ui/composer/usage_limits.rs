//! `/usage-limits`: the client answers it with a usage-limits notice above the composer
//! (`useUsageLimitsPanel.ts`, `ComposerUsageLimits.tsx`) instead of sending it to the agent.

use super::ComposerView;
use super::notices::{self, Notice};
use crate::i18n::{t, t_with};
use crate::model::usage::LimitWindow;
use crate::model::usage_limits::{self as limits, Account, Report};
use crate::state::{Route, ToastKind};
use crate::theme;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;

/// An opened panel: what it was opened for, and when.
pub(super) struct Panel {
    key: String,
    now_ms: i64,
}

fn now_ms() -> i64 {
    crate::model::timeline::now_ms()
}

impl ComposerView {
    /// The instance and model the composer would send with.
    fn usage_target(&self, cx: &App) -> Option<(String, Option<String>)> {
        let selection = self.model_selection(cx)?;
        let instance = selection.get("instanceId")?.as_str()?.to_owned();
        let model = selection
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Some((instance, model))
    }

    fn usage_sources(&self, cx: &App) -> Vec<Value> {
        self.stores
            .config
            .read(cx)
            .config
            .raw
            .get("usageLimitSources")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// The thread, provider, latest run and open request the panel is for; answering an
    /// approval or question anywhere resumes quota spending, so it closes the panel.
    fn usage_limits_key(&self, cx: &App) -> Option<String> {
        let (instance, _) = self.usage_target(cx)?;
        let mut latest_run = "";
        if let Route::Thread(id) = self.route(cx) {
            let shell = &self.stores.shell.read(cx).shell;
            latest_run = shell.thread(&id)?.latest_run_id.as_deref().unwrap_or("");
        }
        let detail = &self.thread.read(cx).detail;
        let pending = detail.pending_requests();
        let request = pending
            .iter()
            .find(|p| p.request.kind != "user_input")
            .or_else(|| pending.iter().find(|p| p.request.kind == "user_input"))
            .map(|p| p.request.id.as_str())
            .unwrap_or("");
        Some(format!("{}:{instance}:{latest_run}:{request}", self.route_key))
    }

    /// `onUsageLimitsCommand` is offered: the provider has limits to show, and the draft holds
    /// nothing but the command.
    pub(super) fn usage_limits_offered(&self, cx: &App) -> bool {
        let Some((instance, _)) = self.usage_target(cx) else {
            return false;
        };
        let config = &self.stores.view_config(cx).read(cx).config;
        let Some(provider) = config.provider(&instance) else {
            return false;
        };
        limits::has_provider_usage_limits(&provider.driver, &config.providers, &self.usage_sources(cx))
            && self.usage_limits_key(cx).is_some()
            && self.route_attachments().is_empty()
            && self
                .thread_contexts
                .get(&self.route_key)
                .is_none_or(Vec::is_empty)
            && !self.replies.contains_key(&self.route_key)
    }

    /// Opens the panel, or says the provider has no limits to show.
    pub(super) fn open_usage_limits(&mut self, cx: &mut Context<Self>) -> bool {
        let now = now_ms();
        let key = self.usage_limits_key(cx);
        let report = self.usage_report(now, cx);
        if let (Some(_), Some(key)) = (report, key) {
            self.usage_panel = Some(Panel { key, now_ms: now });
            cx.notify();
            return true;
        }
        self.usage_panel = None;
        self.stores.toast(
            ToastKind::Info,
            t("Usage limits are unavailable for this provider"),
            None,
            Some(5),
            cx,
        );
        cx.notify();
        false
    }

    fn usage_report(&self, now: i64, cx: &App) -> Option<Report> {
        let (instance, model) = self.usage_target(cx)?;
        let config = &self.stores.view_config(cx).read(cx).config;
        limits::collect(
            &instance,
            &config.providers,
            &self.usage_sources(cx),
            now,
            model.as_deref(),
        )
    }

    /// `usageLimitsBannerItem` while the panel is open for what the composer shows now.
    pub(super) fn usage_limits_notice(&self, cx: &mut Context<Self>) -> Option<Notice> {
        let panel = self.usage_panel.as_ref()?;
        if self.usage_limits_key(cx).as_deref() != Some(panel.key.as_str()) {
            return None;
        }
        let report = self.usage_report(panel.now_ms, cx)?;
        let summary = match report.accounts.as_slice() {
            [account] => account_summary(account),
            accounts if accounts.len() == 1 => String::new(),
            accounts => t_with(
                "{count, plural, one {{count} account} other {{count} accounts}}",
                &[("count", &crate::i18n::number(accounts.len()))],
            ),
        };
        let body = usage_body(&report, cx);
        Some(
            Notice::new("usage-limits", notices::glyph(Lucide::Gauge, cx), t("Usage limits"))
                .describe(summary)
                .dismiss(
                    t("Dismiss usage limits"),
                    cx.listener(|this, _, _, cx| {
                        this.usage_panel = None;
                        cx.notify();
                    }),
                )
                .body(body),
        )
    }
}

/// `AccountSummary`: the account's label and plan. A label holding an email stays masked, as
/// `RedactedSensitiveText` shows it until clicked.
fn account_summary(account: &Account) -> String {
    let label = limits::account_label(account);
    let label = if label.contains('@') {
        "•".repeat(label.chars().count().min(24))
    } else {
        label
    };
    match &account.plan {
        Some(plan) => format!("{label} · {plan}"),
        None => label,
    }
}

/// `PROVIDER_PRESENTATION[...].color`, or the account's accent.
fn bar_color(account: &Account, cx: &App) -> Hsla {
    account
        .accent_color
        .as_deref()
        .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
        .map(|hex| rgb(hex).into())
        .or_else(|| {
            crate::model::usage::driver_provider(&account.driver)
                .and_then(crate::model::usage::provider_color)
                .map(|hex| rgb(hex).into())
        })
        .unwrap_or(cx.theme().foreground)
}

/// `UsageLimitsBannerBody`: each account's windows, or why it has none.
fn usage_body(report: &Report, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let several = report.accounts.len() > 1;
    let mut column = v_flex().gap_2().pt_1().pb(px(6.)).pr_2();
    for account in &report.accounts {
        let mut row = v_flex().min_w_0().gap_1();
        if several {
            row = row.child(
                div()
                    .truncate()
                    .tw_xs()
                    .text_color(muted)
                    .child(account_summary(account)),
            );
        }
        row = match limits::limits_notice(&account.limits) {
            Some(notice) => row.child(div().tw_xs().text_color(muted).child(notice)),
            None => row.child(limit_windows(account, report.created_ms, cx)),
        };
        if let Some(url) = account
            .limits
            .pointer("/externalUsage/url")
            .and_then(Value::as_str)
            .map(str::to_owned)
        {
            let foreground = theme.foreground;
            row = row.child(
                div()
                    .id(SharedString::from(format!("manage-usage-{}", account.id)))
                    .h_7()
                    .flex()
                    .items_center()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(foreground)
                    .cursor_pointer()
                    .hover(|d| d.underline())
                    .child(crate::i18n::t_jsx("Manage usage"))
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        column = column.child(row);
    }
    for notice in &report.notices {
        column = column.child(div().tw_xs().text_color(muted).child(notice.clone()));
    }
    notices::body(column).into_any_element()
}

/// `LimitWindows compact`: label and remaining, the bar, then pace and reset, per window.
fn limit_windows(account: &Account, now: i64, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let color = bar_color(account, cx);
    // The pace gap shows what is under the bar: the composer glass over the page.
    let gap = theme.background.blend(theme::extra(cx).composer);
    let windows: Vec<LimitWindow> = account
        .limits
        .get("windows")
        .and_then(|w| serde_json::from_value(w.clone()).ok())
        .unwrap_or_default();
    // A grid: the label column at most 9rem, the bars sharing what is left, and the reset
    // column as wide as its widest cell, so every row's bar starts and ends together.
    let mut labels = v_flex().max_w(px(144.)).min_w_0().flex_shrink(1.).gap(px(2.));
    let mut bars = v_flex().flex_1().min_w(px(48.)).gap(px(2.));
    let mut trailing = v_flex().flex_none().gap(px(2.));
    for window in windows {
        let remaining = window.remaining();
        let time_left = window.pace_remaining(now);
        let resets = window.resets_in(now);
        let (label, remaining_text) = (window.label.as_str(), remaining.to_string());
        let summary = match (&resets, time_left.map(|left| left.to_string())) {
            (Some(resets), Some(left)) => t_with(
                "{label}: {remaining}% left, {timeLeft}% of the window left, {resetsIn}",
                &[("label", label), ("remaining", &remaining_text), ("timeLeft", &left), ("resetsIn", resets)],
            ),
            (Some(resets), None) => t_with(
                "{label}: {remaining}% left, {resetsIn}",
                &[("label", label), ("remaining", &remaining_text), ("resetsIn", resets)],
            ),
            (None, Some(left)) => t_with(
                "{label}: {remaining}% left, {timeLeft}% of the window left",
                &[("label", label), ("remaining", &remaining_text), ("timeLeft", &left)],
            ),
            (None, None) => {
                t_with("{label}: {remaining}% left", &[("label", label), ("remaining", &remaining_text)])
            }
        };
        let pace = window.pace(now).map(|p| match p {
            "ahead" => (Lucide::TrendingUp, t("Ahead of pace: spending faster than the window elapses")),
            "under" => (Lucide::TrendingDown, t("Under pace: headroom left for the rest of the window")),
            _ => (Lucide::Gauge, t("On pace with the window")),
        });
        let id = format!("{}-{}", account.id, window.id);
        let bar = div()
            .id(SharedString::from(format!("usage-bar-{id}")))
            .relative()
            .h_6()
            .w_full()
            .tooltip(tip(summary))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(6.))
                    .bottom(px(6.))
                    .rounded_full()
                    .bg(theme.muted),
            )
            .when(remaining > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(6.))
                        .bottom(px(6.))
                        .w(relative(remaining as f32 / 100.))
                        .rounded_full()
                        .bg(color),
                )
            })
            .when_some(time_left, |d, t| {
                let at = relative((t as f32 / 100.).clamp(0., 1.));
                d.child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .bottom(px(6.))
                        .left(at)
                        .ml(px(-3.))
                        .w(px(6.))
                        .bg(gap),
                )
                .child(
                    div()
                        .absolute()
                        .top_1()
                        .bottom_1()
                        .left(at)
                        .ml(px(-1.))
                        .w(px(2.))
                        .rounded_full()
                        .bg(theme.foreground),
                )
            });
        labels = labels.child(
            h_flex()
                .h_6()
                .min_w_0()
                .gap_2()
                .tw_xs()
                .child(div().min_w_0().truncate().text_color(muted).child(window.label.clone()))
                .child(
                    div()
                        .ml_auto()
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(t_with("{remaining}% left", &[("remaining", &remaining.to_string())])),
                ),
        );
        bars = bars.child(bar);
        trailing = trailing.child(
            h_flex()
                .h_6()
                .gap_2()
                .tw_xs()
                .text_color(muted)
                .when_some(pace, |h, (icon, label)| {
                    h.child(
                        div()
                            .id(SharedString::from(format!("usage-pace-{id}")))
                            .tooltip(tip(label))
                            .child(lucide(icon).size(px(14.)).text_color(muted)),
                    )
                })
                .child(div().ml_auto().child(resets.unwrap_or_default())),
        );
    }
    let grid = h_flex().items_start().gap_3().child(labels).child(bars).child(trailing);
    grid.into_any_element()
}
