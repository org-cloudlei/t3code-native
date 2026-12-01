//! The Usage modal (`UsagePage.tsx`, `UsageAccessDialog.tsx`, `UsageLimits.tsx`,
//! `UsageLimitsPooled.tsx`, `UsageShareBar.tsx`): cost and tokens from `server.getUsageSummary`,
//! subscription limits from the providers' `usageLimits`, and the usage access question.

use crate::i18n::{t_jsx, t_jsx_ctx};
use super::{Menus, item, menu_layer, menu_panel};
use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::model::page_prefs::{self, USAGE_PREFERENCES};
use crate::model::usage::{self as model, AccessRequest, Merged, Prefs, Summary};
use crate::state::{Page, Route, Stores};
use crate::theme;
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::settings::kit;
use crate::ui::widgets::{Typography, lucide, provider_logo, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// `refreshUsageLimits`' automatic refreshes wait five minutes after the last one.
const LIMITS_AUTO_AFTER: Duration = Duration::from_secs(5 * 60);

pub struct UsageView {
    stores: Stores,
    pub focus: FocusHandle,
    prefs: Prefs,
    window: Value,
    summary: Option<Summary>,
    summary_key: String,
    request: u64,
    loading: bool,
    error: Option<String>,
    refreshing: bool,
    limits_now: i64,
    limits_refreshed: Option<Instant>,
    declined: HashSet<String>,
    saving: bool,
    breakdown_by_time: bool,
    menus: Menus,
    was_open: bool,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl UsageView {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let prefs = page_prefs::read::<Prefs>(USAGE_PREFERENCES)
            .unwrap_or_default()
            .valid();
        let subscriptions = vec![
            cx.observe(&stores.config, |_, _, cx| cx.notify()),
            cx.observe(&stores.nav, |this, nav, cx| {
                let open = nav.read(cx).route == Route::Page(Page::Usage);
                if open && !this.was_open {
                    this.opened(cx);
                }
                if !open {
                    this.menus.close();
                }
                this.was_open = open;
                cx.notify();
            }),
        ];
        let window = model::make_window(prefs.window_days, chrono::Local::now());
        Self {
            stores,
            focus: cx.focus_handle(),
            prefs,
            window,
            summary: None,
            summary_key: String::new(),
            request: 0,
            loading: false,
            error: None,
            refreshing: false,
            limits_now: chrono::Utc::now().timestamp_millis(),
            limits_refreshed: None,
            declined: HashSet::new(),
            saving: false,
            breakdown_by_time: false,
            menus: Menus::default(),
            was_open: false,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    fn opened(&mut self, cx: &mut Context<Self>) {
        self.window = model::make_window(self.prefs.window_days, chrono::Local::now());
        self.limits_now = chrono::Utc::now().timestamp_millis();
        self.read(false, cx);
        if self.prefs.metric == "limits" {
            self.refresh_limits(true, cx);
        }
    }

    fn save_prefs(&self) {
        page_prefs::write(USAGE_PREFERENCES, &self.prefs);
    }

    fn select_metric(&mut self, metric: &str, cx: &mut Context<Self>) {
        if metric == "limits" {
            self.limits_now = chrono::Utc::now().timestamp_millis();
            self.refresh_limits(true, cx);
        }
        self.prefs.metric = metric.into();
        self.save_prefs();
        cx.notify();
    }

    fn select_window(&mut self, days: u32, cx: &mut Context<Self>) {
        self.prefs.window_days = days;
        self.save_prefs();
        self.window = model::make_window(days, chrono::Local::now());
        self.read(false, cx);
        cx.notify();
    }

    /// `serverEnvironment.usageSummary`: a provisional answer from the last scan first, then
    /// the scan, then (if some source still refreshes) the scan awaited.
    fn read(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let mut input = self.window.clone();
        if let Some(filter) = self
            .stores
            .config
            .read(cx)
            .config
            .settings
            .get("usageModelFilter")
            .filter(|f| !f.is_null())
        {
            input["modelFilter"] = filter.clone();
        }
        let key = model::window_key(&self.window);
        self.request += 1;
        let request = self.request;
        self.loading = true;
        let client = self.stores.client.clone();
        let first = if refresh || self.summary_key == key {
            json!({})
        } else {
            json!({"provisional": true})
        };
        cx.spawn(async move |this, cx| {
            let settled = |summary: &Value| {
                !summary
                    .get("sources")
                    .and_then(Value::as_array)
                    .is_some_and(|sources| {
                        sources
                            .iter()
                            .any(|s| s.get("refreshing").and_then(Value::as_bool) == Some(true))
                    })
            };
            let ask = |extra: Value| {
                let mut input = input.clone();
                if let (Some(input), Some(extra)) = (input.as_object_mut(), extra.as_object()) {
                    input.extend(extra.clone());
                }
                client.call_with_reply("server.getUsageSummary", input)
            };
            let mut steps = vec![first, json!({}), json!({"awaitRefresh": true})];
            if refresh {
                steps.remove(0);
            }
            for step in steps {
                let answer = ask(step).recv().await;
                let done = this.update(cx, |this, cx| {
                    if this.request != request {
                        return true;
                    }
                    match &answer {
                        Ok(Ok(value)) => {
                            this.summary = Some(Summary::parse(value));
                            this.summary_key = key.clone();
                            this.error = None;
                            let finished = settled(value);
                            this.loading = !finished;
                            cx.notify();
                            finished
                        }
                        _ if this.summary.is_some() && this.summary_key == key => {
                            this.loading = false;
                            cx.notify();
                            true
                        }
                        _ => {
                            this.loading = false;
                            this.error = Some(t("This environment could not report usage."));
                            cx.notify();
                            true
                        }
                    }
                });
                if done.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// `refreshUsageLimits`: `server.refreshProviders` with `limitsOnly`; the config stream
    /// carries the answer.
    fn refresh_limits(&mut self, automatic: bool, cx: &mut Context<Self>) {
        if automatic
            && self
                .limits_refreshed
                .is_some_and(|at| at.elapsed() < LIMITS_AUTO_AFTER)
        {
            return;
        }
        self.limits_refreshed = Some(Instant::now());
        let reply = self
            .stores
            .client
            .call_with_reply("server.refreshProviders", json!({"limitsOnly": true}));
        if !automatic {
            self.refreshing = true;
        }
        cx.spawn(async move |this, cx| {
            let _ = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.refreshing = false;
                this.limits_now = chrono::Utc::now().timestamp_millis();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        if self.prefs.metric == "limits" {
            self.refresh_limits(false, cx);
            return;
        }
        self.window = model::make_window(self.prefs.window_days, chrono::Local::now());
        self.refreshing = true;
        let reply = self
            .stores
            .client
            .call_with_reply("server.refreshUsageRates", json!({}));
        cx.spawn(async move |this, cx| {
            let _ = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.refreshing = false;
                this.read(true, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn hidden(&self) -> impl Fn(&str) -> bool + '_ {
        move |provider: &str| self.prefs.hidden(provider)
    }

    fn access_prompts(&self, cx: &App) -> Vec<AccessRequest> {
        let config = &self.stores.config.read(cx).config;
        if config.raw.is_null() {
            return Vec::new();
        }
        model::unanswered_access(self.summary.as_ref(), &config.settings, &config.providers)
    }

    /// `useUsageAccessChoices.answer`: saves allowed or denied for every listed agent.
    fn answer(&mut self, allow: bool, prompts: Vec<AccessRequest>, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        let settings = self.stores.config.read(cx).config.settings.clone();
        let replies: Vec<_> = prompts
            .iter()
            .map(|prompt| {
                let access = if allow && !self.declined.contains(&prompt.instance_id) {
                    "allowed"
                } else {
                    "denied"
                };
                let instance = model::with_usage_access(&settings, &prompt.instance_id, &prompt.driver, access);
                self.stores.client.call_with_reply(
                    "server.updateSettings",
                    json!({
                        "patch": {},
                        "providerInstanceMutation": {
                            "operation": "upsert",
                            "instanceId": prompt.instance_id,
                            "instance": instance,
                        },
                    }),
                )
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let mut failure = None;
            for reply in replies {
                match reply.recv().await {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => failure = Some(error),
                    Err(_) => failure = Some(String::new()),
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                if let Some(error) = failure {
                    let text = if error.is_empty() {
                        t("Could not save usage access")
                    } else {
                        format!("{}: {error}", t("Could not save usage access"))
                    };
                    this.stores.notify_error(text, cx);
                } else {
                    this.declined.clear();
                    this.read(true, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn close(&self, cx: &mut App) {
        self.stores.go_back(cx);
    }

    /// `ToggleGroup variant="segmented"`.
    fn segmented(
        &self,
        id: &'static str,
        options: Vec<(String, String)>,
        current: &str,
        pick: impl Fn(&mut Self, String, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let pick = std::rc::Rc::new(pick);
        let group_bg = theme.background.blend(theme.input.opacity(0.4));
        h_flex()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(8.))
            .bg(group_bg)
            .children(options.into_iter().map(|(value, label)| {
                let pressed = value == current;
                // `shortcutTitle`: "{label} ({shortcut})" for the metric and period chords.
                let title = usage_command(id, &value).map(|command| {
                    let context = crate::ui::keys::context().set("usagePageOpen", true);
                    crate::ui::keys::with_shortcut(
                        &label,
                        crate::ui::keys::label_in(&command, context, cx),
                    )
                });
                let pick = pick.clone();
                let hover = if dark {
                    group_bg.blend(theme.input.opacity(0.32))
                } else {
                    group_bg.blend(theme.background.opacity(0.55))
                };
                let foreground = theme.foreground;
                div()
                    .id(SharedString::from(format!("{id}-{value}")))
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(transparent_black())
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .map(|d| {
                        if pressed {
                            d.bg(if dark {
                                group_bg.blend(theme.input.opacity(0.72))
                            } else {
                                theme.background
                            })
                            .text_color(theme.foreground)
                            .shadow(vec![BoxShadow {
                                color: hsla(0., 0., 0., 0.1),
                                offset: point(px(0.), px(1.)),
                                blur_radius: px(2.),
                                spread_radius: px(0.),
                                inset: false,
                            }])
                        } else {
                            d.text_color(theme.muted_foreground)
                                .hover(move |s| s.bg(hover).text_color(foreground))
                        }
                    })
                    .when_some(title, |d, title| d.tooltip(tip(title)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| pick(this, value.clone(), cx)))
            }))
    }

    fn render_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let limits = self.prefs.metric == "limits";
        let visible: Vec<&str> = model::PROVIDERS
            .iter()
            .map(|p| p.0)
            .filter(|p| !self.prefs.hidden(p))
            .collect();
        let providers_label = match visible.len() {
            n if n == model::PROVIDERS.len() => t("All providers"),
            0 => t("No providers"),
            1 => model::provider_label(visible[0]).to_owned(),
            n => t_with(
                "{count, plural, one {{count} providers} other {{count} providers}}",
                &[("count", &crate::i18n::number(n))],
            ),
        };
        let has_issue = !limits && (self.error.is_some() || self.summary.as_ref().is_some_and(|s| !s.compatible()));
        let inline = |id: &'static str, label: String, warn: bool, this: &Self, cx: &mut Context<Self>| {
            let muted = theme.muted_foreground;
            h_flex()
                .id(id)
                .relative()
                .min_w_0()
                .gap_1()
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(theme.foreground)
                .child(div().min_w_0().truncate().child(label))
                .child(
                    div()
                        .size(px(14.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if warn {
                            lucide(Lucide::CircleAlert)
                                .size(px(14.))
                                .text_color(theme::extra(cx).warning_foreground)
                        } else {
                            lucide(Lucide::ChevronDown).size(px(14.)).text_color(muted.opacity(0.6))
                        }),
                )
                .child(this.menus.anchors.recorder(id))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menus.toggle(id);
                    cx.notify();
                }))
        };
        let environments = inline("usage-environments", t("All environments"), has_issue, self, cx);
        let providers = inline("usage-providers", providers_label, false, self, cx);
        let separator = || {
            div()
                .flex_none()
                .font_weight(FontWeight::NORMAL)
                .text_color(theme.muted_foreground)
                .child("/")
        };
        let periods = (!limits).then(|| {
            self.segmented(
                "usage-period",
                model::WINDOWS
                    .iter()
                    .map(|(days, label)| (days.to_string(), t(label)))
                    .collect(),
                &self.prefs.window_days.to_string(),
                |this, value, cx| {
                    if let Ok(days) = value.parse() {
                        this.select_window(days, cx);
                    }
                },
                cx,
            )
        });
        let metrics = self.segmented(
            "usage-metric",
            model::METRICS
                .iter()
                .map(|(value, label)| ((*value).to_owned(), t(label)))
                .collect(),
            &self.prefs.metric.clone(),
            |this, value, cx| this.select_metric(&value, cx),
            cx,
        );
        let refresh_label = if limits { t("Refresh limits") } else { t("Refresh usage") };
        let ghost = |id: &'static str, icon: Lucide, size: f32| {
            let accent = theme.accent;
            div()
                .id(id)
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(accent))
                .child(lucide(icon).size(px(size)).text_color(theme.muted_foreground))
        };
        h_flex()
            .min_h(px(48.))
            .flex_none()
            .pl_5()
            .pr_2()
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .py_2()
                    .gap_3()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_3()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(div().flex_none().text_color(theme.muted_foreground).child(t_jsx("Usage")))
                            .child(separator())
                            .child(environments)
                            .child(separator())
                            .child(providers),
                    )
                    .child(
                        h_flex()
                            .ml_auto()
                            .flex_none()
                            .gap_2()
                            .children(periods)
                            .child(metrics)
                            .child(
                                ghost("usage-refresh", Lucide::RefreshCw, 14.)
                                    .tooltip(tip(refresh_label))
                                    .when(self.refreshing, |d| d.opacity(0.64))
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                            ),
                    ),
            )
            .child(
                ghost("usage-close", Lucide::X, 16.)
                    .tooltip(tip(t_jsx("Close (Esc)")))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
    }

    /// `UsageAccessQuestion`: the page's own content until every listed agent has an answer.
    fn render_access(&self, prompts: Vec<AccessRequest>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let config = &self.stores.config.read(cx).config;
        let none_selected = prompts.iter().all(|p| self.declined.contains(&p.instance_id));
        let rows: Vec<AnyElement> = prompts
            .iter()
            .map(|prompt| {
                let label = config
                    .provider(&prompt.instance_id)
                    .map(|p| p.display_name.clone())
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| crate::model::config::driver_label(&prompt.driver).to_owned());
                let id = prompt.instance_id.clone();
                let checked = !self.declined.contains(&id);
                let view = cx.entity().downgrade();
                h_flex()
                    .gap_3()
                    .px(px(14.))
                    .py_3()
                    .child(
                        div()
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(provider_logo(&prompt.driver, 20., cx)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(model::access_reads_label(&prompt.driver)),
                            ),
                    )
                    .child(kit::switch(
                        SharedString::from(format!("usage-access-{id}")),
                        checked,
                        !self.saving,
                        move |on, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if on {
                                    this.declined.remove(&id);
                                } else {
                                    this.declined.insert(id.clone());
                                }
                                cx.notify();
                            });
                        },
                        cx,
                    ))
                    .into_any_element()
            })
            .collect();
        let deny = prompts.clone();
        let allow = prompts;
        v_flex()
            .w_full()
            .max_w(px(384.))
            .mx_auto()
            .min_h(px(544.))
            .justify_center()
            .gap_5()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .tw(20., 27.5)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(t_jsx("Show agent usage?")),
                    )
                    .child(
                        div()
                            .tw_sm()
                            .text_color(theme.muted_foreground)
                            .child(t_jsx("T3 Code reads these from each agent, system-wide. Pick which agents to allow.")),
                    ),
            )
            .child(kit::group(rows, cx))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        dialog::button("usage-deny", None, t_jsx("Don't allow"), Variant::Outline, cx)
                            .when(self.saving, |d| d.opacity(0.64))
                            .on_click(cx.listener(move |this, _, _, cx| this.answer(false, deny.clone(), cx))),
                    )
                    .child(
                        dialog::button("usage-allow", None, t_jsx("Allow"), Variant::Primary, cx)
                            .when(self.saving || none_selected, |d| d.opacity(0.64).cursor_default())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let none = allow.iter().all(|p| this.declined.contains(&p.instance_id));
                                if !none {
                                    this.answer(true, allow.clone(), cx)
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    /// `UsageLimitsSection`: each agent's windows as cards with a remaining bar.
    fn render_limits(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let config = &self.stores.config.read(cx).config;
        let (pools, notices) = model::limit_pools(&config.providers, &self.hidden());
        let now = self.limits_now;
        let mut column = v_flex().gap_8();
        if pools.is_empty() && notices.is_empty() {
            column = column.child(
                div()
                    .tw_sm()
                    .text_color(theme.muted_foreground)
                    .child(t_jsx("No provider on the selected environments reports subscription limits.")),
            );
        }
        for pool in pools {
            let color: Hsla = pool
                .accent
                .as_deref()
                .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
                .map(|hex| rgb(hex).into())
                .or_else(|| {
                    model::driver_provider(&pool.driver)
                        .and_then(model::provider_color)
                        .map(|hex| rgb(hex).into())
                })
                .unwrap_or(theme.foreground);
            let mut section = v_flex().gap_3().child(
                h_flex()
                    .gap_2()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(
                        div()
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(provider_logo(&pool.driver, 16., cx)),
                    )
                    .child(pool.label.clone()),
            );
            for window in &pool.windows {
                let remaining = window.remaining();
                let pace = window.pace(now);
                let pace_icon = pace.map(|p| match p {
                    "ahead" => (Lucide::TrendingUp, t("Ahead of pace: spending faster than the window elapses")),
                    "under" => (Lucide::TrendingDown, t("Under pace: headroom left for the rest of the window")),
                    _ => (Lucide::Gauge, t("On pace with the window")),
                });
                let time_left = window.pace_remaining(now);
                let resets = window.resets_in(now);
                let label = window.label.as_str();
                let percent = remaining.to_string();
                let summary = match (&resets, time_left.map(|l| l.to_string())) {
                    (Some(r), Some(left)) => t_with(
                        "{label}: {remaining}% left, {timeLeft}% of the window left, {resetsIn}",
                        &[("label", label), ("remaining", &percent), ("timeLeft", &left), ("resetsIn", r)],
                    ),
                    (Some(r), None) => t_with(
                        "{label}: {remaining}% left, {resetsIn}",
                        &[("label", label), ("remaining", &percent), ("resetsIn", r)],
                    ),
                    (None, Some(left)) => t_with(
                        "{label}: {remaining}% left, {timeLeft}% of the window left",
                        &[("label", label), ("remaining", &percent), ("timeLeft", &left)],
                    ),
                    (None, None) => t_with(
                        "{label}: {remaining}% left",
                        &[("label", label), ("remaining", &percent)],
                    ),
                };
                let bar = div()
                    .id(SharedString::from(format!("limit-{}-{}", pool.driver, window.id)))
                    .relative()
                    .h(px(24.))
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
                        d.child(
                            div()
                                .absolute()
                                .top(px(4.))
                                .bottom(px(4.))
                                .left(relative(t as f32 / 100.))
                                .ml(px(-1.))
                                .w(px(2.))
                                .rounded_full()
                                .bg(theme.foreground),
                        )
                    });
                section = section.child(
                    h_flex()
                        .items_center()
                        .gap_6()
                        .p_4()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(theme.border.opacity(0.6))
                        .child(
                            v_flex()
                                .w(px(176.))
                                .flex_none()
                                .gap_1()
                                .child(
                                    div()
                                        .tw_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .child(window.label.clone()),
                                )
                                .child(
                                    h_flex()
                                        .items_baseline()
                                        .gap_2()
                                        .child(
                                            div()
                                                .tw_3xl()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.foreground)
                                                .child(format!("{remaining}%")),
                                        )
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .tw_sm()
                                                .text_color(theme.muted_foreground)
                                                .child(t_jsx_ctx("left", "remaining usage percentage"))
                                                .when_some(pace_icon, |d, (icon, label)| {
                                                    d.child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "pace-{}-{}",
                                                                pool.driver, window.id
                                                            )))
                                                            .tooltip(tip(label))
                                                            .child(lucide(icon).size(px(14.))),
                                                    )
                                                }),
                                        ),
                                )
                                .when_some(resets, |d, resets| {
                                    d.child(div().tw_xs().text_color(theme.muted_foreground).child(resets))
                                }),
                        )
                        .child(div().flex_1().min_w_0().child(bar)),
                );
            }
            column = column.child(section);
        }
        if !notices.is_empty() {
            let extra = theme::extra(cx);
            column = column.child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(extra.warning.opacity(0.32))
                    .bg(theme.background.blend(extra.warning.opacity(0.08)))
                    .child(
                        lucide(Lucide::TriangleAlert)
                            .size(px(16.))
                            .mt(px(2.))
                            .text_color(extra.warning_foreground),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .children(notices),
                    ),
            );
        }
        column.into_any_element()
    }

    fn render_overview(&self, merged: &Merged, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let metric = if self.prefs.metric == "tokens" { "tokens" } else { "cost" };
        let loading = self.loading;
        let fade = |d: Div| if loading { d.opacity(0.4) } else { d };
        let hourly = self.window.get("resolution").and_then(Value::as_str) == Some("hour");
        let messages = self
            .summary
            .as_ref()
            .map(|s| model::source_messages(s, &self.hidden()))
            .unwrap_or_default();
        let providers = model::ranked_providers(merged, metric);
        let mut left = v_flex().w(px(288.)).flex_none().min_w_0().gap_5().child(
            v_flex()
                .gap_1()
                .child(fade(
                    div()
                        .tw(36., 40.)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(if metric == "cost" {
                            model::format_usd_local(merged.cost_usd)
                        } else {
                            model::format_tokens(merged.total_tokens)
                        }),
                ))
                .child(
                    h_flex()
                        .gap_1()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(fade(div().child(model::sessions_label(merged.sessions))))
                        .when(metric == "cost", |d| d.child(format!("· {}", t("API estimate"))))
                        .when(metric == "cost" && merged.unpriced_share > 0., |d| {
                            d.child(
                                div()
                                    .id("usage-unpriced")
                                    .tooltip(tip(t_text(
                                        "API estimate excludes {1} unpriced records.",
                                        &[&model::format_percent(merged.unpriced_share)],
                                        None,
                                    )))
                                    .child(lucide(Lucide::Info).size(px(12.))),
                            )
                        }),
                ),
        );
        for provider in &providers {
            let totals = merged.providers.iter().find(|p| p.provider == *provider);
            let color = provider_color(provider, cx);
            left = left.child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_4()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap_2()
                                    .tw_sm()
                                    .text_color(theme.foreground)
                                    .child(div().size(px(8.)).flex_none().rounded_full().bg(color))
                                    .child(provider_logo(model::provider_driver(provider), 16., cx))
                                    .child(div().min_w_0().truncate().child(model::provider_label(provider).to_owned()))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(px(11.))
                                            .text_color(theme.muted_foreground)
                                            .child(model::sessions_label(totals.map_or(0., |t| t.sessions))),
                                    ),
                            )
                            .child(fade(
                                div()
                                    .flex_none()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(if metric == "cost" {
                                        model::format_usd_local(totals.map_or(0., |t| t.cost_usd))
                                    } else {
                                        model::format_tokens(totals.map_or(0., |t| t.total_tokens))
                                    }),
                            )),
                    )
                    .child(fade(
                        div()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(model::provider_line(totals, metric)),
                    )),
            );
        }
        let chart_title = match (hourly, metric) {
            (true, "tokens") => t("Hourly processed tokens"),
            (true, _) => t("Hourly cost"),
            (false, "tokens") => t("Daily processed tokens"),
            (false, _) => t("Daily cost"),
        };
        let right = v_flex()
            .flex_1()
            .min_w_0()
            .gap_3()
            .child(
                div()
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(chart_title),
            )
            .child(self.render_chart(merged, &providers, metric, hourly, cx));
        let metric_cell = |label: String, value: String| {
            v_flex()
                .min_w_0()
                .gap(px(2.))
                .child(div().tw_xs().text_color(theme.muted_foreground).child(label))
                .child(fade(
                    div()
                        .tw_base()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(value),
                ))
        };
        let totals = v_flex()
            .gap_2()
            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(t_jsx("Totals")))
            .child(
                h_flex()
                    .py_1()
                    .gap_6()
                    .child(metric_cell(t("Processed tokens"), model::format_tokens(merged.total_tokens)).flex_1())
                    .child(metric_cell(t("Cached input"), model::format_tokens(merged.cached_input_tokens)).flex_1())
                    .child(metric_cell(t("Uncached input"), model::format_tokens(merged.uncached_input_tokens)).flex_1())
                    .child(metric_cell(t_ctx("Output", "output tokens"), model::format_tokens(merged.output_tokens)).flex_1())
                    .child(metric_cell(t("Cache savings"), model::format_usd_local(merged.cache_savings_usd)).flex_1()),
            );
        let shares = (merged.total_tokens > 0.).then(|| {
            let ink = |percent: f32| theme.background.blend(theme.foreground.opacity(percent / 100.));
            let segments: Vec<(&str, f64, Hsla)> = if metric == "tokens" {
                vec![
                    ("Input", merged.uncached_input_tokens, ink(60.)),
                    ("Cache read", merged.cached_input_tokens, ink(30.)),
                    ("Cache write", merged.cache_creation_tokens, ink(72.)),
                    ("Output", merged.output_tokens, ink(100.)),
                ]
            } else {
                let (input, read, write, output, unsplit) = merged.category;
                vec![
                    ("Input", input, ink(60.)),
                    ("Cache read", read, ink(30.)),
                    ("Cache write", write, ink(72.)),
                    ("Output", output, ink(100.)),
                    ("Other", if unsplit >= 0.005 { unsplit } else { 0. }, ink(44.)),
                ]
            };
            let label = if metric == "tokens" { t("Tokens by type") } else { t("Cost by type") };
            let format = move |value: f64| {
                if metric == "tokens" {
                    model::format_tokens(value)
                } else {
                    model::format_usd_local(value)
                }
            };
            let mut row = h_flex().items_start().gap_12().children(share_bar(label, segments, format, cx));
            let (_, fast, ultrafast, _) = merged.speed;
            if metric == "cost" && fast + ultrafast > 0. {
                let (standard, fast, ultrafast, _) = merged.speed;
                row = row.children(share_bar(
                    t("Cost by speed"),
                    vec![
                        ("Standard", standard, ink(34.)),
                        ("Fast", fast, ink(66.)),
                        ("Ultrafast", ultrafast, ink(100.)),
                    ],
                    model::format_usd_local,
                    cx,
                ));
            }
            fade(row.w_full())
        });
        v_flex()
            .gap_6()
            .children(messages.into_iter().map(|message| {
                div().mb_4().tw_sm().text_color(theme.muted_foreground).child(message)
            }))
            .child(h_flex().items_start().gap_6().child(left).child(right))
            .child(totals)
            .children(shares)
            .child(self.render_breakdown(merged, &providers, metric, hourly, cx))
            .into_any_element()
    }

    /// `UsageProviderChart`, simplified: one stacked bar per day (or hour) by provider.
    /// `resolveHour12(timestampFormat)`.
    fn hour12(&self, cx: &App) -> bool {
        let prefs = &self.stores.prefs.read(cx).prefs;
        crate::i18n::intl::hour12(crate::i18n::intl::TimestampFormat::of(prefs))
    }

    fn render_chart(
        &self,
        merged: &Merged,
        providers: &[String],
        metric: &str,
        hourly: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let hour12 = self.hour12(cx);
        let keys: Vec<String> = if hourly {
            model::enumerate_hours(
                self.window.get("sinceTime").and_then(Value::as_str).unwrap_or_default(),
                self.window.get("untilTime").and_then(Value::as_str).unwrap_or_default(),
            )
        } else {
            model::enumerate_days(
                self.window.get("sinceDay").and_then(Value::as_str).unwrap_or_default(),
                self.window.get("untilDay").and_then(Value::as_str).unwrap_or_default(),
            )
        };
        let periods = if hourly { &merged.hourly } else { &merged.daily };
        let value = |p: &model::Period, provider: &str| {
            p.by_provider
                .get(provider)
                .map_or(0., |(cost, tokens)| if metric == "cost" { *cost } else { *tokens })
        };
        let find = |key: &str| {
            periods.iter().find(|p| {
                if hourly {
                    chrono::DateTime::parse_from_rfc3339(&p.key)
                        .ok()
                        .zip(chrono::DateTime::parse_from_rfc3339(key).ok())
                        .is_some_and(|(a, b)| a == b)
                } else {
                    p.key == key
                }
            })
        };
        let peak = keys
            .iter()
            .filter_map(|k| find(k))
            .map(|p| providers.iter().map(|pr| value(p, pr)).sum::<f64>())
            .fold(0., f64::max);
        let format = |v: f64| {
            if metric == "cost" {
                model::format_usd_local(v)
            } else {
                model::format_tokens(v)
            }
        };
        let bars = keys.iter().map(|key| {
            let period = find(key);
            let mut stack = v_flex().flex_1().min_w(px(2.)).h_full().justify_end().gap(px(1.));
            if let Some(period) = period {
                for provider in providers.iter().rev() {
                    let v = value(period, provider);
                    if v > 0. && peak > 0. {
                        stack = stack.child(
                            div()
                                .w_full()
                                .h(relative((v / peak) as f32))
                                .min_h(px(2.))
                                .rounded(px(2.))
                                .bg(provider_color(provider, cx)),
                        );
                    }
                }
            }
            let label = if hourly {
                model::format_hour_short(key, hour12)
            } else {
                model::format_day_short(key)
            };
            let total = period.map_or(0., |p| providers.iter().map(|pr| value(p, pr)).sum());
            stack
                .id(SharedString::from(format!("bar-{key}")))
                .tooltip(tip(format!("{label} · {}", format(total))))
        });
        let first = keys.first().map(|k| if hourly { model::format_hour_short(k, hour12) } else { model::format_day_short(k) });
        let last = keys.last().map(|k| if hourly { model::format_hour_short(k, hour12) } else { model::format_day_short(k) });
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .h(px(224.))
                    .items_stretch()
                    .child(
                        v_flex()
                            .w(px(64.))
                            .flex_none()
                            .justify_between()
                            .pr_2()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(div().text_right().child(format(peak)))
                            .child(div().text_right().child(format(0.))),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .h_full()
                            .items_end()
                            .gap(px(2.))
                            .border_b_1()
                            .border_color(theme.border)
                            .children(bars),
                    ),
            )
            .child(
                h_flex()
                    .ml(px(64.))
                    .justify_between()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .children(first)
                    .children(last),
            )
            .into_any_element()
    }

    fn render_breakdown(
        &self,
        merged: &Merged,
        providers: &[String],
        metric: &str,
        hourly: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let hour12 = self.hour12(cx);
        let by_time = self.breakdown_by_time;
        let toggle = self.segmented(
            "usage-breakdown",
            vec![
                ("model".into(), t("Model")),
                ("time".into(), if hourly { t("Hour") } else { t("Day") }),
            ],
            if by_time { "time" } else { "model" },
            |this, value, cx| {
                this.breakdown_by_time = value == "time";
                cx.notify();
            },
            cx,
        );
        let head = |cells: Vec<(String, bool)>| {
            h_flex()
                .border_b_1()
                .border_color(theme.border)
                .tw_xs()
                .text_color(theme.muted_foreground)
                .children(cells.into_iter().enumerate().map(|(i, (label, grow))| {
                    div()
                        .py_2()
                        .when(i == 0, |d| d.pl_2().pr_3())
                        .when(i > 0, |d| d.pl_6())
                        .when(grow, |d| d.flex_1())
                        .when(!grow && i > 0, |d| d.w(px(96.)).text_right())
                        .child(label)
                }))
        };
        let empty_row = || {
            div()
                .py_6()
                .text_center()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(t_jsx("No activity in this window."))
        };
        let table = if !by_time {
            let mut models = merged.models.clone();
            if metric == "tokens" {
                models.sort_by(|a, b| b.total_tokens.total_cmp(&a.total_tokens).then(b.cost_usd.total_cmp(&a.cost_usd)));
            }
            let peak = models
                .iter()
                .map(|m| if metric == "tokens" { m.total_tokens } else { m.cost_usd })
                .fold(0., f64::max);
            let mut table = v_flex().w_full().tw_sm().child(head(vec![
                ("#".into(), false),
                (t_jsx("Model"), true),
                (t_jsx("Cost"), false),
                (t_jsx_ctx("Share", "column heading, percentage share"), false),
                (t_jsx("Tokens"), false),
            ]));
            if models.is_empty() {
                table = table.child(empty_row());
            }
            let muted = theme.muted.opacity(0.5);
            for (index, model_row) in models.iter().enumerate() {
                let value = if metric == "tokens" { model_row.total_tokens } else { model_row.cost_usd };
                let share = model::model_share(model_row, metric);
                table = table.child(
                    h_flex()
                        .id(SharedString::from(format!("usage-model-{index}")))
                        .border_b_1()
                        .border_color(theme.border.opacity(0.5))
                        .text_color(theme.muted_foreground)
                        .hover(move |s| s.bg(muted))
                        .child(div().py(px(10.)).pl_2().pr_3().tw_xs().child((index + 1).to_string()))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .py(px(10.))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .text_color(theme.foreground)
                                        .child(provider_logo(model::provider_driver(&model_row.provider), 14., cx))
                                        .child(model_row.model.clone()),
                                )
                                .when(value > 0. && peak > 0., |d| {
                                    d.child(
                                        div().mt(px(6.)).h(px(2.)).max_w(px(192.)).child(
                                            div()
                                                .h_full()
                                                .min_w(px(8.))
                                                .w(relative((value / peak) as f32))
                                                .rounded_full()
                                                .bg(provider_color(&model_row.provider, cx)),
                                        ),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .w(px(96.))
                                .pl_6()
                                .text_right()
                                .text_color(if model_row.cost_unknown() { theme.muted_foreground } else { theme.foreground })
                                .child(if model_row.cost_unknown() {
                                    t_jsx("Unpriced")
                                } else {
                                    model::format_usd_local(model_row.cost_usd)
                                }),
                        )
                        .child(
                            div()
                                .w(px(96.))
                                .pl_6()
                                .text_right()
                                .child(share.map(model::format_percent).unwrap_or_default()),
                        )
                        .child(
                            div()
                                .w(px(96.))
                                .pl_6()
                                .pr_2()
                                .text_right()
                                .child(model::format_tokens(model_row.total_tokens)),
                        ),
                );
            }
            table
        } else {
            let mut cells = vec![(if hourly { t("Hour") } else { t("Day") }, true)];
            cells.extend(providers.iter().map(|p| (model::provider_label(p).to_owned(), false)));
            cells.push((t_jsx("Total"), false));
            cells.push((t_jsx("Tokens"), false));
            let mut table = v_flex().w_full().tw_sm().child(head(cells));
            let periods: Vec<&model::Period> = if hourly { merged.hourly.iter().rev().collect() } else { merged.daily.iter().rev().collect() };
            if periods.is_empty() {
                table = table.child(empty_row());
            }
            let muted = theme.muted.opacity(0.5);
            for period in periods {
                let label = if hourly {
                    model::format_hour_short(&period.key, hour12)
                } else {
                    model::format_day_short(&period.key)
                };
                table = table.child(
                    h_flex()
                        .id(SharedString::from(format!("usage-period-{}", period.key)))
                        .border_b_1()
                        .border_color(theme.border.opacity(0.5))
                        .hover(move |s| s.bg(muted))
                        .child(div().flex_1().py_2().pl_2().text_color(theme.foreground).child(label))
                        .children(providers.iter().map(|p| {
                            div()
                                .w(px(96.))
                                .py_2()
                                .pl_4()
                                .text_right()
                                .text_color(theme.muted_foreground)
                                .child(model::format_usd_local(period.by_provider.get(p).map_or(0., |c| c.0)))
                        }))
                        .child(
                            div()
                                .w(px(96.))
                                .py_2()
                                .pl_4()
                                .text_right()
                                .text_color(theme.foreground)
                                .child(model::format_usd_local(period.cost_usd)),
                        )
                        .child(
                            div()
                                .w(px(96.))
                                .py_2()
                                .pl_4()
                                .pr_2()
                                .text_right()
                                .text_color(theme.muted_foreground)
                                .child(model::format_tokens(period.total_tokens)),
                        ),
                );
            }
            table
        };
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .child(div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(t_jsx("Breakdown")))
                    .child(toggle),
            )
            .child(table)
            .into_any_element()
    }

    /// `UsageSkeleton`, held still.
    fn render_skeleton(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let bar = theme.muted_foreground.opacity(0.15);
        let skel = move |w: Length, h: f32| div().w(w).h(px(h)).rounded(px(6.)).bg(bar);
        let labels = [
            t("Processed tokens"),
            t("Cached input"),
            t("Uncached input"),
            t_ctx("Output", "output tokens"),
            t("Cache savings"),
        ];
        v_flex()
            .gap_6()
            .child(
                h_flex()
                    .items_start()
                    .gap_6()
                    .child(
                        v_flex()
                            .w(px(288.))
                            .gap_5()
                            .child(v_flex().gap_1().child(skel(px(144.).into(), 40.)).child(skel(px(128.).into(), 16.)))
                            .children(model::PROVIDERS.iter().map(|_| {
                                v_flex()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .min_h(px(20.))
                                            .justify_between()
                                            .child(
                                                h_flex()
                                                    .gap_2()
                                                    .child(skel(px(8.).into(), 8.).rounded_full())
                                                    .child(skel(px(16.).into(), 16.).rounded_full())
                                                    .child(skel(px(80.).into(), 14.)),
                                            )
                                            .child(skel(px(56.).into(), 14.)),
                                    )
                                    .child(skel(px(144.).into(), 16.))
                            })),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_3()
                            .child(skel(px(96.).into(), 20.))
                            .child(v_flex().gap_1().child(skel(relative(1.).into(), 224.).ml(px(64.))).child(skel(relative(1.).into(), 16.).ml(px(64.)))),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(t_jsx("Totals")))
                    .child(h_flex().py_1().gap_6().children(labels.into_iter().map(|label| {
                        v_flex()
                            .flex_1()
                            .gap(px(2.))
                            .child(div().tw_xs().text_color(theme.muted_foreground).child(label))
                            .child(skel(px(64.).into(), 24.))
                    }))),
            )
            .into_any_element()
    }

    fn render_environment_menu(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let config = &self.stores.config.read(cx).config;
        let label = config.environment_label();
        let limits = self.prefs.metric == "limits";
        let status = if self.error.is_some() {
            t("Unavailable")
        } else if self.summary.as_ref().is_some_and(|s| !s.compatible()) {
            t("Update required")
        } else if self.loading && self.summary.is_none() {
            t("Scanning…")
        } else if self.loading {
            t("Refreshing…")
        } else {
            t_ctx("Ready", "environment usage status")
        };
        let mut panel = menu_panel(224., cx)
            .child(
                item("usage-env-all", false, true, cx)
                    .child(super::check_slot(true, cx))
                    .child(t_jsx("All environments")),
            )
            .child(popup::separator(cx))
            .child(
                item("usage-env-local", false, true, cx)
                    .child(super::check_slot(true, cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .when(!limits, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .tw_xs()
                                        .text_color(if self.error.is_some() {
                                            theme::extra(cx).error_foreground
                                        } else {
                                            theme.muted_foreground
                                        })
                                        .child(status),
                                )
                            }),
                    ),
            );
        if let Some(error) = self.error.clone().filter(|_| !limits) {
            panel = panel.child(
                div()
                    .mt_1()
                    .px_2()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(t_with(
                        "{environment}: {error}",
                        &[("environment", &config.environment_label()), ("error", &error)],
                    )),
            );
        }
        panel
    }

    fn render_provider_menu(&self, cx: &mut Context<Self>) -> Div {
        let all = self.prefs.hidden_providers.as_ref().is_none_or(Vec::is_empty);
        let mut panel = menu_panel(200., cx)
            .child(
                item("usage-providers-all", false, true, cx)
                    .child(super::check_slot(all, cx))
                    .child(t_jsx("All providers"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.prefs.hidden_providers = if all {
                            Some(model::PROVIDERS.iter().map(|p| p.0.to_owned()).collect())
                        } else {
                            None
                        };
                        this.save_prefs();
                        cx.notify();
                    })),
            )
            .child(popup::separator(cx));
        for (kind, label, driver) in model::PROVIDERS {
            let checked = !self.prefs.hidden(kind);
            panel = panel.child(
                item(SharedString::from(format!("usage-provider-{kind}")), false, true, cx)
                    .child(super::check_slot(checked, cx))
                    .child(provider_logo(driver, 14., cx))
                    .child(div().min_w_0().truncate().child(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut hidden = this.prefs.hidden_providers.clone().unwrap_or_default();
                        if hidden.iter().any(|p| p == kind) {
                            hidden.retain(|p| p != kind);
                        } else {
                            hidden.push(kind.to_owned());
                        }
                        this.prefs.hidden_providers = (!hidden.is_empty()).then_some(hidden);
                        this.save_prefs();
                        cx.notify();
                    })),
            );
        }
        panel
    }

    fn render_menus(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.menus.open.clone()?;
        let target = self.menus.anchors.get(&open)?;
        let panel = match open.as_ref() {
            "usage-environments" => self.render_environment_menu(cx).into_any_element(),
            "usage-providers" => self.render_provider_menu(cx).into_any_element(),
            _ => return None,
        };
        let view = cx.entity().downgrade();
        Some(
            menu_layer(
                target,
                false,
                panel,
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.menus.close();
                        cx.notify();
                    });
                },
                window,
            )
            .into_any_element(),
        )
    }
}

/// `PROVIDER_PRESENTATION[...].color`: Codex is the contrast ink, Grok that ink 72% into the page.
fn provider_color(kind: &str, cx: &App) -> Hsla {
    let theme = cx.theme();
    match model::provider_color(kind) {
        Some(hex) => rgb(hex).into(),
        None if kind == "grok" => theme.background.blend(theme.foreground.opacity(0.72)),
        None => theme.foreground,
    }
}

/// `UsageShareBar`: a split bar over its legend.
fn share_bar(
    label: String,
    segments: Vec<(&'static str, f64, Hsla)>,
    format: impl Fn(f64) -> String,
    cx: &App,
) -> Option<AnyElement> {
    let theme = cx.theme();
    let visible: Vec<_> = segments.into_iter().filter(|s| s.1 > 0.).collect();
    let total: f64 = visible.iter().map(|s| s.1).sum();
    if total <= 0. {
        return None;
    }
    let count = visible.len();
    Some(
        v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(10.))
            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(label.clone()))
            .child(
                h_flex()
                    .h(px(8.))
                    .gap(px(2.))
                    .children(visible.iter().enumerate().map(|(index, (name, value, color))| {
                        div()
                            .id(SharedString::from(format!("share-{label}-{name}")))
                            .h_full()
                            .min_w(px(4.))
                            .flex_grow(1.)
                            .flex_basis(relative((*value / total) as f32))
                            .rounded(px(2.))
                            .when(index == 0, |d| d.rounded_l_full())
                            .when(index + 1 == count, |d| d.rounded_r_full())
                            .bg(*color)
                            .tooltip(tip(format!(
                                "{} · {} · {}",
                                t(name),
                                format(*value),
                                model::format_percent(*value / total)
                            )))
                    })),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y_1()
                    .tw_xs()
                    .children(visible.iter().map(|(name, value, color)| {
                        h_flex()
                            .gap(px(6.))
                            .child(div().size(px(8.)).rounded(px(2.)).bg(*color))
                            .child(div().text_color(theme.muted_foreground).child(t(name)))
                            .child(div().text_color(theme.foreground).child(format(*value)))
                    })),
            )
            .into_any_element(),
    )
}

impl Render for UsageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let header = self.render_header(cx).into_any_element();
        let prompts = self.access_prompts(cx);
        let content: AnyElement = if !prompts.is_empty() {
            self.render_access(prompts, cx)
        } else if self.stores.config.read(cx).config.raw.is_null() {
            div()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(if self.prefs.metric == "limits" {
                    t("Connect an environment to see limits.")
                } else {
                    t("Connect an environment to see usage.")
                })
                .into_any_element()
        } else if self.prefs.metric == "limits" {
            self.render_limits(cx)
        } else if self.summary.is_none() && self.error.is_none() {
            self.render_skeleton(cx)
        } else if self.summary.is_none() {
            div()
                .py_12()
                .text_center()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(self.error.clone().unwrap_or_default())
                .into_any_element()
        } else {
            let merged = model::merge(self.summary.as_ref(), &self.hidden());
            self.render_overview(&merged, cx)
        };
        let menus = self.render_menus(window, cx);
        div()
            .id("usage-overlay")
            .absolute()
            .inset_0()
            .p(px(40.))
            .bg(theme.background.opacity(0.6))
            .track_focus(&self.focus)
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if this.menus.open.is_some() {
                        this.menus.close();
                        cx.notify();
                    } else {
                        this.close(cx);
                    }
                }
            }))
            // `resolveUsageShortcut`: the page's chords, bound from the keybindings, outside
            // text fields and open menus.
            .on_action(cx.listener(|this, action: &crate::ui::keys::UsageShortcut, window, cx| {
                let in_field = window.context_stack().iter().any(|c| c.contains("Input"));
                if in_field || this.menus.open.is_some() {
                    cx.propagate();
                    return;
                }
                let command = action.command.as_str();
                if let Some(metric) = command.strip_prefix("usage.").filter(|m| !m.contains('.')) {
                    this.select_metric(metric, cx);
                    return;
                }
                let days = match command {
                    "usage.period.day" => 1,
                    "usage.period.week" => 7,
                    "usage.period.month" => 30,
                    "usage.period.quarter" => 90,
                    _ => return,
                };
                if this.prefs.metric != "limits" {
                    this.select_window(days, cx);
                }
            }))
            .child(
                v_flex()
                    .size_full()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .shadow_xl()
                    .overflow_hidden()
                    .child(header)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .child(
                                div()
                                    .id("usage-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .child(
                                        div().w_full().flex().justify_center().px_6().child(
                                            v_flex()
                                                .w_full()
                                                .max_w(px(1024. - 48.))
                                                .pt_6()
                                                .pb(px(48.))
                                                .child(content),
                                        ),
                                    ),
                            )
                            .child(crate::ui::widgets::scrollbar("usage-scrollbar", &self.scroll, cx)),
                    ),
            )
            .children(menus)
    }
}

/// The keybinding command a Usage toggle stands for (`METRIC_OPTIONS`, `WINDOW_OPTIONS`).
fn usage_command(id: &str, value: &str) -> Option<String> {
    match (id, value) {
        ("usage-metric", metric) => Some(format!("usage.{metric}")),
        ("usage-period", "1") => Some("usage.period.day".into()),
        ("usage-period", "7") => Some("usage.period.week".into()),
        ("usage-period", "30") => Some("usage.period.month".into()),
        ("usage-period", "90") => Some("usage.period.quarter".into()),
        _ => None,
    }
}
