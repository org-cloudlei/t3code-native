//! `ChatBannerLane`: the alerts pinned above the timeline, `ProviderStatusBanner` then
//! `ThreadErrorBanner`, each a glass `Alert` (`surface="glass"`, `controlAlignment="first-line"`).

use super::widgets::{Typography, icon_button, lucide, provider_logo, tip};
use crate::i18n::{t, t_with};
use crate::i18n::t_jsx;
use crate::model::config::Provider;
use crate::state::{Route, Stores};
use crate::theme;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashSet;

const CHATGPT_USAGE_LIMIT_CODE: &str = "subscription_sharing_usage_limit_exceeded";
const CHATGPT_WORKSPACE_USAGE_LIMIT_CODE: &str =
    "subscription_sharing_workplace_individual_usage_limit_exceeded";

/// Session-wide lane state: dismissals outlive the thread they were made on, as the web's
/// module-level sets do.
#[derive(Default)]
struct Lane {
    dismissed: HashSet<String>,
    expanded: HashSet<String>,
    refreshing: HashSet<String>,
}

impl Global for Lane {}

#[derive(Clone, Copy, PartialEq)]
enum Variant {
    Warning,
    Error,
}

fn lane(cx: &App) -> Option<&Lane> {
    cx.try_global::<Lane>()
}

fn with_lane(view: EntityId, cx: &mut App, f: impl FnOnce(&mut Lane)) {
    f(cx.default_global::<Lane>());
    cx.notify(view);
}

/// `getIncompatibleVersion`.
fn incompatible(status: &Provider) -> Option<(&str, Option<&str>)> {
    let auth = status.raw.pointer("/auth/status").and_then(Value::as_str);
    if status.status == "error" && auth == Some("unauthenticated") {
        return None;
    }
    let advisory = status.raw.get("compatibilityAdvisory")?;
    let kind = advisory.get("status").and_then(Value::as_str)?;
    (kind == "broken" || (status.status == "ready" && kind == "unsupported"))
        .then(|| (kind, advisory.get("message").and_then(Value::as_str)))
}

/// `getProviderStatusBannerKey`: why the provider needs attention, or `None`.
pub fn provider_banner_key(status: &Provider) -> Option<String> {
    if status.status == "disabled" {
        return None;
    }
    let version = status.raw.get("version").and_then(Value::as_str).unwrap_or("");
    if let Some((kind, message)) = incompatible(status) {
        return Some(
            [status.instance_id.as_str(), kind, version, message.unwrap_or("")].join("\u{0}"),
        );
    }
    if status.status == "ready" {
        return None;
    }
    let auth = status.raw.pointer("/auth/status").and_then(Value::as_str).unwrap_or("");
    // Antigravity validates credentials at session start; unknown restart auth is not failure.
    if status.driver == "antigravity" && status.installed && status.status == "warning" && auth == "unknown" {
        return None;
    }
    Some(
        [
            status.instance_id.as_str(),
            status.status.as_str(),
            auth,
            status.message.as_deref().unwrap_or(""),
        ]
        .join("\u{0}"),
    )
}

fn has_setup(status: &Provider) -> bool {
    status.driver == "antigravity"
        || status.raw.pointer("/setup/canAuthenticate").and_then(Value::as_bool) == Some(true)
        || status.raw.pointer("/setup/canInstall").and_then(Value::as_bool) == Some(true)
}

/// `getProviderStatusMessage`.
pub fn provider_message(status: &Provider) -> String {
    let name = status
        .raw
        .get("displayName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| crate::model::config::driver_label(&status.driver).to_owned());
    let auth = status.raw.pointer("/auth/status").and_then(Value::as_str);
    let unauthenticated = auth == Some("unauthenticated");
    if let Some(message) = status
        .raw
        .pointer("/compatibilityAdvisory/message")
        .and_then(Value::as_str)
        .filter(|_| {
            status.raw.pointer("/compatibilityAdvisory/status").and_then(Value::as_str)
                == Some("broken")
                && !unauthenticated
        })
    {
        return message.to_owned();
    }
    if let Some(message) = &status.message {
        return message.clone();
    }
    let setup = has_setup(status);
    if !status.installed && setup {
        return t_with(
            "Open provider setup to install {provider} on this environment.",
            &[("provider", crate::model::config::driver_label(&status.driver))],
        );
    }
    if unauthenticated {
        return if !setup {
            t("Sign in via the CLI to authenticate again.")
        } else if status.driver == "antigravity" {
            t("Open provider setup to sign in with Google.")
        } else {
            t("Open provider setup to sign in.")
        };
    }
    match status.status.as_str() {
        "ready" => t("No models are available for this provider."),
        "error" => t_with("{provider} provider is unavailable.", &[("provider", &name)]),
        _ => t_with("{provider} provider has limited availability.", &[("provider", &name)]),
    }
}

/// `getThreadErrorBannerMessage`: a JSON `{error: {message}}` reads as its message.
pub fn error_message(error: &str) -> String {
    serde_json::from_str::<Value>(error)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_owned))
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| error.to_owned())
}

/// The `Alert`'s glass surface in a variant: the page at `--glass-opacity` tinted 4%.
fn alert(variant: Variant, cx: &App) -> Div {
    let theme = cx.theme();
    let extra = theme::extra(cx);
    let tint = match variant {
        Variant::Warning => extra.warning,
        Variant::Error => theme.danger,
    };
    let dark = theme.is_dark();
    div()
        .rounded(px(12.))
        .border_1()
        .border_color(tint.opacity(0.32))
        .px(px(14.))
        .py_3()
        .tw_sm()
        .backdrop_blur(px(if dark { 16. } else { 12. }))
        .backdrop_saturate(if dark { 1.08 } else { 1.14 })
        .bg(theme.background.opacity(0.8).blend(tint.opacity(0.04)))
        .text_color(match variant {
            Variant::Warning => extra.warning_foreground,
            Variant::Error => extra.error_foreground,
        })
}

fn variant_colors(variant: Variant, cx: &App) -> (Hsla, Hsla) {
    let theme = cx.theme();
    let extra = theme::extra(cx);
    match variant {
        Variant::Warning => (extra.warning, extra.warning_foreground.opacity(0.8)),
        Variant::Error => (theme.danger, extra.error_foreground.opacity(0.8)),
    }
}

/// `InlineButton` (default tone): a text button.
fn inline_button(id: impl Into<ElementId>, label: impl Into<SharedString>, muted: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let color = if muted { theme.muted_foreground } else { theme.foreground };
    let hover = theme.foreground;
    div()
        .id(id.into())
        .flex_none()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .cursor_pointer()
        .hover(move |d| d.text_color(hover).underline())
        .child(label.into())
}

/// `Button variant="outline" size="xs"`.
fn outline_xs(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.accent.opacity(0.5);
    h_flex()
        .id(id.into())
        .flex_none()
        .h_6()
        .px_2()
        .gap_1p5()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(theme.popover)
        .shadow_xs()
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |b| b.bg(hover))
}

fn row(icon: AnyElement, content: AnyElement, action: AnyElement) -> Div {
    h_flex()
        .flex_wrap()
        .items_start()
        .gap_2()
        .min_h_6()
        .pt(px(2.))
        .child(h_flex().h_5().w_4().flex_none().justify_center().child(icon))
        .child(v_flex().flex_1().min_w(px(160.)).gap_0p5().child(content))
        .child(h_flex().ml_auto().h_5().flex_none().child(action))
}

fn provider_banner(stores: &Stores, view: EntityId, status: &Provider, cx: &App) -> Option<AnyElement> {
    let key = provider_banner_key(status)?;
    if lane(cx).is_some_and(|l| l.dismissed.contains(&key)) {
        return None;
    }
    let name = status
        .raw
        .get("displayName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| crate::model::config::driver_label(&status.driver).to_owned());
    let unauthenticated = status.status == "error"
        && status.raw.pointer("/auth/status").and_then(Value::as_str) == Some("unauthenticated");
    let version = status.raw.get("version").and_then(Value::as_str).unwrap_or("");
    let advisory = incompatible(status);
    let provider = ("provider", name.as_str());
    let title = if unauthenticated {
        t_with("{provider} is unauthenticated", &[provider])
    } else {
        match advisory {
            Some(("broken", _)) => t_with("{provider} {version} is known to be broken", &[provider, ("version", version)]),
            Some(_) => t_with("{provider} {version} is unsupported", &[provider, ("version", version)]),
            None => t_with("{provider} provider status", &[provider]),
        }
    };
    let message = advisory
        .and_then(|(_, m)| m.map(str::to_owned))
        .unwrap_or_else(|| provider_message(status));
    let warning = !matches!(advisory, Some(("broken", _)))
        && (status.status == "warning" || advisory.is_some());
    let variant = if warning { Variant::Warning } else { Variant::Error };
    let (icon_color, description) = variant_colors(variant, cx);
    let instance = status.instance_id.clone();
    let refreshing = lane(cx).is_some_and(|l| l.refreshing.contains(&instance));
    let setup = has_setup(status).then(|| {
        let instance = status.instance_id.clone();
        inline_button("provider-setup", t_jsx("Open provider setup"), false, cx)
            .on_click(move |_, _, cx| super::settings::providers::open_provider_setup(&instance, cx))
    });
    let refresh = {
        let stores = stores.clone();
        let instance = instance.clone();
        outline_xs("provider-refresh", cx)
            .when(refreshing, |b| b.opacity(0.64))
            .child(lucide(Lucide::RefreshCw).size(px(14.)).text_color(cx.theme().muted_foreground))
            .child(if refreshing { t("Refreshing...") } else { t("Refresh") })
            .on_click(move |_, _, cx| {
                if cx.try_global::<Lane>().is_some_and(|l| l.refreshing.contains(&instance)) {
                    return;
                }
                with_lane(view, cx, |l| {
                    l.refreshing.insert(instance.clone());
                });
                let reply = stores.client.call_with_reply(
                    "server.refreshProviders",
                    json!({"instanceId": instance, "refreshModels": true}),
                );
                let instance = instance.clone();
                cx.spawn(async move |cx| {
                    let _ = reply.recv().await;
                    cx.update(|cx| {
                        with_lane(view, cx, |l| {
                            l.refreshing.remove(&instance);
                        })
                    });
                })
                .detach();
            })
    };
    let dismiss_label = match status.status.as_str() {
        "error" => t_with("Dismiss {provider} provider error", &[provider]),
        "warning" => t_with("Dismiss {provider} provider warning", &[provider]),
        "ready" => t_with("Dismiss {provider} provider ready", &[provider]),
        _ => t_with("Dismiss {provider} provider disabled", &[provider]),

    };
    let dismiss = icon_button("provider-dismiss", Lucide::X, 24., 14., cx)
        .tooltip(tip(dismiss_label))
        .on_click(move |_, _, cx| {
            with_lane(view, cx, |l| {
                l.dismissed.insert(key.clone());
            })
        });
    let content = v_flex()
        .child(div().font_weight(FontWeight::MEDIUM).child(title))
        .child(
            v_flex()
                .gap_2()
                .text_color(description)
                .child(
                    div()
                        .id("provider-message")
                        .line_clamp(3)
                        .tooltip(tip(message.clone()))
                        .child(message),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .justify_end()
                        .gap_3()
                        .children(setup)
                        .child(refresh),
                ),
        );
    Some(
        alert(variant, cx)
            .child(row(
                lucide(Lucide::Info).size(px(16.)).text_color(icon_color).into_any_element(),
                content.into_any_element(),
                dismiss.into_any_element(),
            ))
            .into_any_element(),
    )
}

fn error_banner(stores: &Stores, view: EntityId, thread_id: &str, cx: &App) -> Option<AnyElement> {
    let shell = &stores.shell.read(cx).shell;
    let thread = shell.thread(thread_id)?;
    let error = thread.last_error.clone().filter(|e| !e.is_empty())?;
    let status = thread.activity_run_status.as_deref().unwrap_or(&thread.status);
    let usage_limit = thread.last_error_class.as_deref() == Some("usage_limit");
    // The usage-limit notice above the composer covers this error.
    if status == "failed" && usage_limit {
        return None;
    }
    let source = format!(
        "{}@{}",
        thread.latest_run_id.as_deref().unwrap_or(""),
        thread.latest_run_completed_at.as_deref().unwrap_or("")
    );
    let key = format!("{thread_id}\u{0}{source}\u{0}{error}");
    if lane(cx).is_some_and(|l| l.dismissed.contains(&key)) {
        return None;
    }
    let code = thread.last_error_code.as_deref();
    let workspace = code == Some(CHATGPT_WORKSPACE_USAGE_LIMIT_CODE);
    let chatgpt = workspace || code == Some(CHATGPT_USAGE_LIMIT_CODE);
    let variant = if usage_limit || chatgpt { Variant::Warning } else { Variant::Error };
    let (icon_color, description) = variant_colors(variant, cx);
    let icon = if chatgpt {
        provider_logo("codex", 16., cx)
    } else {
        lucide(Lucide::CircleAlert).size(px(16.)).text_color(icon_color).into_any_element()
    };
    let content = if chatgpt {
        v_flex()
            .gap_1()
            .text_color(description)
            .child(div().font_weight(FontWeight::MEDIUM).child(t_jsx("ChatGPT usage limit reached")))
            .when(workspace, |v| {
                v.child(t("You've reached your workspace's limit for using your ChatGPT plan in other apps. Copy a request to ask your workspace admin for increased usage limits."))
            })
            .into_any_element()
    } else {
        // `ExpandableText`: three lines of the short form until expanded.
        let collapsed = error_message(&error);
        let can_expand = collapsed != error || error.chars().count() > 180 || error.contains('\n');
        let expanded = lane(cx).is_some_and(|l| l.expanded.contains(&key));
        let toggle_key = key.clone();
        v_flex()
            .min_w_0()
            .text_color(description)
            .child(
                div()
                    .when(can_expand && !expanded, |d| d.line_clamp(3))
                    .child(if expanded { error.clone() } else { collapsed }),
            )
            .when(can_expand, |v| {
                v.child(
                    div().mt_1().child(
                        inline_button(
                            "error-expand",
                            if expanded { t("Show less") } else { t("Show full error") },
                            true,
                            cx,
                        )
                        .on_click(move |_, _, cx| {
                            let key = toggle_key.clone();
                            with_lane(view, cx, |l| {
                                if !l.expanded.remove(&key) {
                                    l.expanded.insert(key);
                                }
                            })
                        }),
                    ),
                )
            })
            .into_any_element()
    };
    let dismiss = icon_button("error-dismiss", Lucide::X, 24., 14., cx)
        .tooltip(tip(t("Dismiss error")))

        .on_click(move |_, _, cx| {
            with_lane(view, cx, |l| {
                l.dismissed.insert(key.clone());
            })
        });
    Some(
        alert(variant, cx)
            .child(row(icon, content, dismiss.into_any_element()))
            .into_any_element(),
    )
}

/// The lane over the top of the routed thread's timeline. `view` is the chat view, which
/// repaints when a banner is dismissed or expanded.
pub fn render(stores: &Stores, view: EntityId, inset: Pixels, cx: &App) -> Option<AnyElement> {
    let Route::Thread(thread_id) = stores.nav.read(cx).view().clone() else {
        return None;
    };
    let config = &stores.config.read(cx).config;
    // The composer's resolved provider: its pick, else the thread's, else the default.
    let instance = super::composer::ComposerView::main(cx)
        .and_then(|composer| composer.read(cx).send_settings(cx).1)
        .and_then(|selection| selection.get("instanceId").and_then(Value::as_str).map(str::to_owned));
    let shell = &stores.shell.read(cx).shell;
    let thread = shell.thread(&thread_id);
    let instance = instance
        .or_else(|| {
            thread
                .and_then(|t| t.model_selection.as_ref())
                .and_then(|m| m.get("instanceId").and_then(Value::as_str).map(str::to_owned))
        })
        .or_else(|| thread.and_then(|t| t.provider_instance_id.clone()))
        .or_else(|| {
            config
                .picker_providers()
                .into_iter()
                .find(|p| p.is_available)
                .map(|p| p.instance_id.clone())
        });
    let provider = instance
        .as_deref()
        .and_then(|id| config.provider(id))
        .and_then(|status| provider_banner(stores, view, status, cx));
    let error = error_banner(stores, view, &thread_id, cx);
    if provider.is_none() && error.is_none() {
        return None;
    }
    let banner = |content: AnyElement| {
        // `mx-auto w-fit max-w-[min(48rem,calc(100%-2rem))] pt-3`.
        h_flex()
            .w_full()
            .justify_center()
            .pt_3()
            .child(div().max_w(px(768.)).mx_4().child(content))
    };
    Some(
        v_flex()
            .absolute()
            .top_0()
            .left_0()
            .right(inset)
            .children(provider.map(banner))
            .children(error.map(banner))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::{error_message, provider_banner_key, provider_message};
    use serde_json::json;

    fn provider(raw: serde_json::Value) -> crate::model::config::Provider {
        let mut config = crate::model::config::ServerConfig::default();
        config.apply(&json!({"type": "snapshot", "config": {"providers": [raw]}}));
        config.providers.remove(0)
    }

    #[test]
    fn a_ready_provider_needs_no_banner_unless_its_version_is_flagged() {
        let ready = provider(json!({"instanceId": "codex", "driver": "codex", "status": "ready"}));
        assert_eq!(provider_banner_key(&ready), None);
        let broken = provider(json!({"instanceId": "codex", "driver": "codex", "status": "ready",
            "version": "1.2", "compatibilityAdvisory": {"status": "broken", "message": "Upgrade"}}));
        assert!(provider_banner_key(&broken).is_some());
        assert_eq!(provider_message(&broken), "Upgrade");
    }

    #[test]
    fn unauthenticated_providers_point_at_setup_or_the_cli() {
        let cli = provider(json!({"instanceId": "codex", "driver": "codex", "status": "error",
            "auth": {"status": "unauthenticated"}}));
        assert!(provider_banner_key(&cli).is_some());
        assert_eq!(provider_message(&cli), "Sign in via the CLI to authenticate again.");
        let setup = provider(json!({"instanceId": "codex", "driver": "codex", "status": "error",
            "auth": {"status": "unauthenticated"}, "setup": {"canAuthenticate": true}}));
        assert_eq!(provider_message(&setup), "Open provider setup to sign in.");
        let disabled = provider(json!({"instanceId": "codex", "driver": "codex", "status": "disabled"}));
        assert_eq!(provider_banner_key(&disabled), None);
    }

    #[test]
    fn nested_json_errors_read_as_their_message() {
        assert_eq!(error_message(r#"{"error":{"message":"Rate limited"}}"#), "Rate limited");
        assert_eq!(error_message("plain"), "plain");
    }
}
