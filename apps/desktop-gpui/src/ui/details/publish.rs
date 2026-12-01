//! "Publish repository" (`PublishRepositoryDialog` in `GitActionsControl.tsx`): pick a host,
//! name the repository and its visibility, then `sourceControl.publishRepository`.

use crate::i18n::{t, t_with};
use crate::i18n::{t_jsx, t_jsx_ctx};
use super::actions::GitTarget;
use super::overlay;
use crate::model::vcs;
use crate::state::Stores;
use crate::theme;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// The publish fields of `builtInSourceControlDefinitions`: kind, picker label, host, path hint.
const PROVIDERS: [(&str, &str, &str, &str); 8] = [
    ("github", "GitHub", "github.com", "owner/repo"),
    ("cursor-origin", "Cursor Origin", "origin.cursor.com", "owner/repo"),
    ("gitlab", "GitLab", "gitlab.com", "group/project"),
    ("gitcafe", "GitCafe", "git.cafe", "owner/repo"),
    ("tanstack-source", "TanStack Source", "source.tanstack.com", "owner/repo"),
    ("forgejo", "Forgejo / Gitea", "", "owner/repo"),
    ("bitbucket", "Bitbucket", "bitbucket.org", "workspace/repository"),
    ("azure-devops", "Azure DevOps", "dev.azure.com", "project/repository"),
];

/// `sourceControlIcon`: GitHub's mark; the other hosts' marks are not bundled.
fn provider_icon(kind: &str) -> Lucide {
    match kind {
        "github" => Lucide::Github,
        _ => Lucide::GitBranch,
    }
}

/// `Schema.Option` on the wire: `{"_tag": "Some", "value": …}`.
fn option_str(value: Option<&Value>) -> Option<&str> {
    let value = value?;
    value
        .as_str()
        .or_else(|| (value.get("_tag")?.as_str()? == "Some").then(|| value.get("value")?.as_str())?)
}

/// One offered host and whether it can publish now (`getPublishProviderReadiness`).
#[derive(Clone, Debug, PartialEq)]
struct Provider {
    kind: &'static str,
    label: &'static str,
    host: String,
    hint: &'static str,
    ready: bool,
    account: Option<String>,
}

fn providers(discovery: Option<&Value>, offered: &Value) -> Vec<Provider> {
    let found = |kind: &str| {
        discovery
            .and_then(|d| d.get("sourceControlProviders"))
            .and_then(Value::as_array)
            .and_then(|list| list.iter().find(|p| p.get("kind").and_then(Value::as_str) == Some(kind)))
    };
    let mut list: Vec<Provider> = PROVIDERS
        .iter()
        .filter(|(kind, ..)| {
            offered
                .get(*kind)
                .and_then(Value::as_bool)
                .unwrap_or(*kind == "github")
        })
        .map(|(kind, label, host, hint)| {
            let item = found(kind);
            let ready = item.is_some_and(|p| {
                p.get("status").and_then(Value::as_str) == Some("available")
                    && p.pointer("/auth/status").and_then(Value::as_str) != Some("unauthenticated")
            });
            let signed_in = item.and_then(|p| option_str(p.pointer("/auth/host")));
            Provider {
                kind,
                label,
                host: if host.is_empty() {
                    signed_in.unwrap_or("your server").to_owned()
                } else {
                    (*host).to_owned()
                },
                hint,
                ready,
                account: item
                    .and_then(|p| option_str(p.pointer("/auth/account")))
                    .map(str::to_owned),
            }
        })
        .collect();
    list.sort_by(|a, b| b.ready.cmp(&a.ready).then(a.label.cmp(b.label)));
    list
}

pub struct PublishDialog {
    stores: Stores,
    target: GitTarget,
    focus: FocusHandle,
    discovery: Option<Value>,
    step: usize,
    provider: Option<&'static str>,
    repository: Entity<InputState>,
    edited: bool,
    remote: Entity<InputState>,
    public: bool,
    https: bool,
    advanced: bool,
    pending: bool,
    error: Option<String>,
    result: Option<Value>,
    _subscriptions: Vec<Subscription>,
}

impl PublishDialog {
    pub fn open(stores: &Stores, target: &GitTarget, window: &mut Window, cx: &mut App) {
        let dialog = cx.new(|cx| {
            let repository = cx.new(|cx| InputState::new(window, cx));
            let remote = cx.new(|cx| InputState::new(window, cx).placeholder("origin").default_value("origin"));
            let subscriptions = vec![cx.subscribe_in(
                &repository,
                window,
                |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        this.edited = true;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.publish(window, cx),
                    _ => {}
                },
            )];
            let reply = stores.client.call_with_reply("server.discoverSourceControl", json!({}));
            cx.spawn(async move |this, cx| {
                let result = reply.recv().await;
                let _ = this.update(cx, |this, cx| {
                    if let Ok(Ok(value)) = result {
                        this.discovery = Some(value);
                    }
                    cx.notify();
                });
            })
            .detach();
            Self {
                stores: stores.clone(),
                target: target.clone(),
                focus: cx.focus_handle(),
                discovery: None,
                step: 0,
                provider: None,
                repository,
                edited: false,
                remote,
                public: false,
                https: false,
                advanced: false,
                pending: false,
                error: None,
                result: None,
                _subscriptions: subscriptions,
            }
        });
        let focus = dialog.read(cx).focus.clone();
        overlay::open(dialog.into(), &focus, window, cx);
    }

    fn offered(&self, cx: &App) -> Vec<Provider> {
        let config = &self.stores.view_config(cx).read(cx).config;
        let offered = config
            .settings
            .get("offeredSourceControlProviders")
            .cloned()
            .unwrap_or(Value::Null);
        providers(self.discovery.as_ref(), &offered)
    }

    /// The picked host while it is ready, else the first ready one.
    fn current(&self, cx: &App) -> Option<Provider> {
        let list = self.offered(cx);
        list.iter()
            .find(|p| Some(p.kind) == self.provider && p.ready)
            .or_else(|| list.iter().find(|p| p.ready))
            .or_else(|| list.first())
            .cloned()
    }

    /// The repository field, prefilled with `account/` until edited.
    fn repository(&self, provider: Option<&Provider>, cx: &App) -> String {
        let typed = self.repository.read(cx).value().to_string();
        if self.edited {
            return typed;
        }
        provider
            .and_then(|p| p.account.clone())
            .map(|a| format!("{a}/"))
            .unwrap_or_default()
    }

    fn go_to(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        if step == 1 && !self.edited {
            let prefill = self.repository(self.current(cx).as_ref(), cx);
            self.repository
                .update(cx, |state, cx| state.set_value(prefill, window, cx));
            self.edited = false;
        }
        cx.notify();
    }

    fn publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(provider) = self.current(cx).filter(|p| p.ready) else {
            return;
        };
        let repository = self.repository(Some(&provider), cx).trim().to_owned();
        let (owner, name) = repository.split_once('/').unwrap_or((repository.as_str(), ""));
        if self.pending || owner.trim().is_empty() || name.trim().is_empty() {
            return;
        }
        let remote = self.remote.read(cx).value().trim().to_owned();
        self.pending = true;
        self.error = None;
        cx.notify();
        let reply = self.stores.client.call_with_reply(
            "sourceControl.publishRepository",
            json!({
                "cwd": self.target.cwd,
                "provider": provider.kind,
                "repository": repository,
                "visibility": if self.public { "public" } else { "private" },
                "remoteName": if remote.is_empty() { "origin".to_owned() } else { remote },
                "protocol": if self.https { "https" } else { "ssh" },
            }),
        );
        let _ = window;
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                match result {
                    Ok(Ok(value)) => {
                        this.result = Some(value);
                        this.step = 2;
                    }
                    Ok(Err(error)) => this.error = Some(vcs::error_message(&error)),
                    Err(_) => this.error = Some(t("An error occurred.")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_steps(&self, provider: Option<&Provider>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let names = [t("Provider"), t("Repository"), t("Summary")];
        let summaries = [
            provider.map(|p| p.label.to_owned()),
            self.result
                .as_ref()
                .and_then(|r| r.pointer("/repository/nameWithOwner"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            None,
        ];
        let mut list = h_flex()
            .w_full()
            .gap_1()
            .p_1()
            .rounded(px(12.))
            .bg(if dark { white().opacity(0.04) } else { theme.background })
            .border_1()
            .border_color(if dark { white().opacity(0.05) } else { black().opacity(0.05) });
        for (index, name) in names.iter().enumerate() {
            let current = index == self.step;
            let done = index < self.step;
            let enabled = self.step != 2 && index < names.len() - 1 && index <= self.step;
            let label = match (&summaries[index], done) {
                (Some(summary), true) => format!("{name}: {summary}"),
                _ => name.clone(),
            };
            let card = theme.popover;
            list = list.child(
                h_flex()
                    .id(("publish-step", index))
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .px(px(10.))
                    .py_2()
                    .rounded(px(8.))
                    .when(current, |s| {
                        s.bg(card).border_1().border_color(if dark {
                            white().opacity(0.05)
                        } else {
                            black().opacity(0.05)
                        })
                    })
                    .when(enabled && !current, |s| {
                        s.cursor_pointer().hover(move |s| s.bg(card)).on_click(cx.listener(
                            move |this, _, window, cx| this.go_to(index, window, cx),
                        ))
                    })
                    .child(
                        div()
                            .size_5()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .tw_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .border_1()
                            .map(|d| {
                                if done {
                                    d.bg(theme.primary)
                                        .border_color(theme.primary)
                                        .text_color(theme.primary_foreground)
                                        .child(lucide(Lucide::Check).size_4())
                                } else if current {
                                    d.bg(theme.primary.opacity(0.1))
                                        .border_color(theme.primary.opacity(0.3))
                                        .text_color(theme.primary)
                                        .child((index + 1).to_string())
                                } else {
                                    d.bg(card)
                                        .border_color(theme.foreground.opacity(0.1))
                                        .text_color(theme.muted_foreground)
                                        .child((index + 1).to_string())
                                }
                            }),
                    )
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
                            .child(label),
                    ),
            );
        }
        list
    }

    /// The radio cards (`RadioPrimitive.Root`): bordered, ringed in primary while selected.
    fn card(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let dark = theme.is_dark();
        let rest = if dark { white().opacity(0.035) } else { theme.background };
        let hover = if dark { theme.accent } else { theme.muted.opacity(0.5) };
        h_flex()
            .id(id.into())
            .flex_1()
            .min_w_0()
            .gap_3()
            .px_3()
            .rounded(px(8.))
            .border_1()
            .cursor_pointer()
            .map(|c| {
                if selected {
                    c.border_color(if dark { transparent_black() } else { theme.primary })
                        .bg(if dark { theme.primary.opacity(0.1) } else { theme.background })
                        .shadow(vec![BoxShadow {
                            color: theme.primary.opacity(if dark { 0.3 } else { 0.35 }),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(if dark { 1. } else { 2. }),
                            inset: true,
                        }])
                } else {
                    c.border_color(if dark { transparent_black() } else { theme.border })
                        .bg(rest)
                        .hover(move |s| s.bg(hover))
                }
            })
    }
}

impl Render for PublishDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let provider = self.current(cx);
        let offered = self.offered(cx);
        let any_ready = offered.iter().any(|p| p.ready);
        let repository = self.repository(provider.as_ref(), cx);
        let (owner, name) = repository.trim().split_once('/').unwrap_or((repository.trim(), ""));
        let can_publish = any_ready
            && provider.as_ref().is_some_and(|p| p.ready)
            && !self.pending
            && !owner.trim().is_empty()
            && !name.trim().is_empty();
        let section = |label: String| {
            div()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .child(label)
        };
        let body = match self.step {
            0 => {
                let mut grid = h_flex().flex_wrap().gap_2();
                for (index, p) in offered.iter().enumerate() {
                    let selected = provider.as_ref().is_some_and(|c| c.kind == p.kind) && p.ready;
                    let kind = p.kind;
                    // `grid-cols-2` across the 528px panel.
                    let card = Self::card(("publish-provider", index), selected, cx)
                        .py_3()
                        .flex_none()
                        .w(px(260.))
                        .when(!p.ready, |c| c.opacity(0.64))
                        .child(lucide(provider_icon(p.kind)).size_5().flex_none())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .tw_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(p.label),
                        )
                        .when(!p.ready, |c| {
                            c.child(
                                div()
                                    .flex_none()
                                    .px(px(5.))
                                    .h_5()
                                    .flex()
                                    .items_center()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(extra.warning.opacity(0.32))
                                    .text_size(px(11.))
                                    .text_color(extra.warning_foreground)
                                    .child(t_jsx("Setup Required")),
                            )
                        })
                        .when(p.ready, |c| {
                            c.on_click(cx.listener(move |this, _, _, cx| {
                                this.provider = Some(kind);
                                this.edited = false;
                                cx.notify();
                            }))
                        });
                    grid = grid.child(card);
                }
                v_flex().gap_2().child(section(t_jsx("Provider"))).child(grid).into_any_element()
            }
            1 => {
                let host = provider.as_ref().map(|p| p.host.clone()).unwrap_or_default();
                let visibility = |id: &'static str, public: bool, icon: Lucide, label: String, desc: String, cx: &mut Context<Self>| {
                    Self::card(id, self.public == public, cx)
                        .py(px(10.))
                        .child(lucide(icon).size_4().flex_none().text_color(theme.muted_foreground))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(label))
                                .child(div().tw_xs().text_color(theme.muted_foreground).child(desc)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.public = public;
                            cx.notify();
                        }))
                };
                v_flex()
                    .gap_5()
                    .child(
                        v_flex().gap_2().child(section(t_jsx("Repository"))).child(
                            h_flex()
                                .w_full()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme.input)
                                .bg(theme.background)
                                .overflow_hidden()
                                .child(
                                    h_flex()
                                        .flex_none()
                                        .h_full()
                                        .gap_1p5()
                                        .px(px(10.))
                                        .border_r_1()
                                        .border_color(theme.input)
                                        .bg(theme.muted.opacity(0.5))
                                        .font_family(theme.mono_font_family.clone())
                                        .tw_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(lucide(provider.as_ref().map_or(Lucide::GitBranch, |p| provider_icon(p.kind))).size(px(14.)))
                                        .child(format!("{host}/")),
                                )
                                .child(
                                    div().flex_1().min_w_0().px_3().py_2().child(
                                        Input::new(&self.repository)
                                            .appearance(false)
                                            .p_0()
                                            .font_family(theme.mono_font_family.clone())
                                            .tw_sm(),
                                    ),
                                ),
                        ),
                    )
                    .child(
                        v_flex().gap_2().child(section(t_jsx("Visibility"))).child(
                            h_flex()
                                .gap_2()
                                .child(visibility("publish-private", false, Lucide::Lock, t("Private"), t("Only invited people"), cx))
                                .child(visibility("publish-public", true, Lucide::Globe, t("Public"), t("Anyone on the web"), cx)),
                        ),
                    )
                    .child(
                        v_flex()
                            .child(
                                h_flex()
                                    .id("publish-advanced")
                                    .gap_1()
                                    .tw_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.muted_foreground)
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(theme.foreground))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.advanced = !this.advanced;
                                        cx.notify();
                                    }))
                                    .child(lucide(if self.advanced {
                                        Lucide::ChevronDown
                                    } else {
                                        Lucide::ChevronRight
                                    })
                                    .size(px(14.)))
                                    .child(t_jsx_ctx("Advanced", "publish dialog section of advanced options")),
                            )
                            .when(self.advanced, |v| {
                                v.child(
                                    h_flex()
                                        .mt_3()
                                        .gap_3()
                                        .items_start()
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .gap(px(6.))
                                                .child(section(t_jsx_ctx("Remote", "git remote name")))
                                                .child(super::field_frame(cx).h(px(32.)).px(px(11.)).child(
                                                    Input::new(&self.remote).appearance(false).p_0().tw_sm(),
                                                )),
                                        )
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .gap(px(6.))
                                                .child(section(t_jsx("Protocol")))
                                                .child(
                                                    h_flex()
                                                        .gap_1()
                                                        .child(super::small(dialog::button(
                                                            "publish-ssh",
                                                            None,
                                                            "SSH",
                                                            if self.https { Variant::Ghost } else { Variant::Outline },
                                                            cx,
                                                        ))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.https = false;
                                                            cx.notify();
                                                        })))
                                                        .child(super::small(dialog::button(
                                                            "publish-https",
                                                            None,
                                                            "HTTPS",
                                                            if self.https { Variant::Outline } else { Variant::Ghost },
                                                            cx,
                                                        ))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.https = true;
                                                            cx.notify();
                                                        }))),
                                                ),
                                        ),
                                )
                            }),
                    )
                    .when(self.pending, |v| {
                        v.child(
                            h_flex()
                                .gap_2()
                                .px_3()
                                .py_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme.input)
                                .bg(theme.muted.opacity(0.4))
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(super::spinner(14., cx))
                                .child(crate::i18n::t_text(
                                    "Publishing repository to {1}...",
                                    &[provider.as_ref().map_or("", |p| p.label)],
                                    None,
                                )),
                        )
                    })
                    .when_some(self.error.clone().filter(|_| !self.pending), |v, error| {
                        v.child(
                            v_flex()
                                .px_3()
                                .py_2()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(theme.danger.opacity(0.4))
                                .bg(theme.danger.opacity(0.1))
                                .tw_xs()
                                .text_color(theme.danger)
                                .child(div().font_weight(FontWeight::MEDIUM).child(t_jsx("Publish failed")))
                                .child(div().mt(px(2.)).child(error)),
                        )
                    })
                    .into_any_element()
            }
            _ => {
                let result = self.result.clone().unwrap_or(Value::Null);
                let pushed = result.get("status").and_then(Value::as_str) == Some("pushed");
                let text = |key: &str| result.pointer(key).and_then(Value::as_str).unwrap_or_default().to_owned();
                let url = text("/repository/url");
                v_flex()
                    .gap_4()
                    .child(
                        v_flex()
                            .items_center()
                            .gap_2()
                            .py_1()
                            .child(
                                div()
                                    .size_8()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(extra.success_foreground.opacity(0.15))
                                    .child(lucide(Lucide::Check).size_4().text_color(extra.success_foreground)),
                            )
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(if pushed { t("Repository published") } else { t("Repository created") }),
                            )
                            .child(
                                div().max_w(px(320.)).tw_xs().text_color(theme.muted_foreground).child(
                                    if pushed {
                                        t_with(
                                            "{branch} is now live on {provider}.",
                                            &[
                                                ("branch", &text("/branch")),
                                                ("provider", provider.as_ref().map_or("", |p| p.label)),
                                            ],
                                        )
                                    } else {
                                        t_with(
                                            "Remote \"{remote}\" is set up. Make a commit and push it to share your code.",
                                            &[("remote", &text("/remoteName"))],
                                        )
                                    },
                                ),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.input)
                            .bg(theme.muted.opacity(0.4))
                            .child(lucide(provider.as_ref().map_or(Lucide::GitBranch, |p| provider_icon(p.kind))).size(px(14.)).text_color(theme.muted_foreground))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(theme.mono_font_family.clone())
                                    .tw_xs()
                                    .child(text("/repository/nameWithOwner")),
                            ),
                    )
                    .child(
                        super::small(dialog::button(
                            "publish-open",
                            None,
                            crate::i18n::t_text("Open on {1}", &[provider.as_ref().map_or("", |p| p.label)], None),
                            Variant::Outline,
                            cx,
                        ))
                        .w_full()
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                    .into_any_element()
            }
        };
        let footer = h_flex().justify_end().gap_2().px_6().py_4().map(|f| {
            if self.step == 2 {
                f.child(
                    dialog::button("publish-done", None, t_jsx_ctx("Done", "button, closes the finished publish dialog"), Variant::Primary, cx)
                        .on_click(|_, window, cx| overlay::close(window, cx)),
                )
            } else {
                let back = dialog::button_with(
                    "publish-back",
                    None,
                    if self.step == 0 { t_jsx("Cancel") } else { t_jsx("Back") },
                    Variant::Outline,
                    !self.pending,
                    cx,
                )
                .when(!self.pending, |b| {
                    b.on_click(cx.listener(|this, _, window, cx| {
                        if this.step == 0 {
                            overlay::close(window, cx);
                        } else {
                            this.go_to(this.step - 1, window, cx);
                        }
                    }))
                });
                let next_enabled = any_ready && provider.as_ref().is_some_and(|p| p.ready);
                let next = if self.step == 0 {
                    dialog::button_with("publish-next", None, t_jsx("Next"), Variant::Primary, next_enabled, cx)
                        .when(next_enabled, |b| {
                            b.on_click(cx.listener(|this, _, window, cx| this.go_to(1, window, cx)))
                        })
                } else {
                    dialog::button_with(
                        "publish-submit",
                        None,
                        if self.pending { t_jsx("Publishing...") } else { t_jsx_ctx("Publish", "verb") },
                        Variant::Primary,
                        can_publish,
                        cx,
                    )
                    .when(can_publish, |b| {
                        b.on_click(cx.listener(|this, _, window, cx| this.publish(window, cx)))
                    })
                };
                f.child(back).child(next)
            }
        });
        let dark = theme.is_dark();
        dialog::overlay("publish-dialog", cx)
            // The fields bind Escape as an action, which runs before key-down listeners.
            .capture_action(|_: &gpui_kit::component::input::Escape, window, cx| {
                cx.stop_propagation();
                overlay::close(window, cx);
            })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    overlay::close(window, cx);
                }
            }))
            .on_click(|_, window, cx| overlay::close(window, cx))
            .child(
                dialog::popup("publish-popup", 576., cx)
                    .child(
                        dialog::header(
                            t("Publish repository"),
                            Some(t("Pick where to host it, then point us at a repo to push to.").into()),
                            cx,
                        )
                        .child(self.render_steps(provider.as_ref(), cx)),
                    )
                    .child(
                        v_flex()
                            .px_6()
                            .py_5()
                            .bg(if dark { white().opacity(0.02) } else { theme.background.opacity(0.8) })
                            .border_t_1()
                            .border_b_1()
                            .border_color(if dark { white().opacity(0.05) } else { black().opacity(0.05) })
                            .child(body),
                    )
                    .child(footer)
                    .child(
                        dialog::close_button("publish-close", cx)
                            .on_click(|_, window, cx| overlay::close(window, cx)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{option_str, providers};
    use serde_json::json;

    #[test]
    fn github_alone_is_offered_until_settings_offer_more() {
        let discovery = json!({"sourceControlProviders": [{
            "kind": "github", "status": "available",
            "auth": {"status": "authenticated", "account": {"_tag": "Some", "value": "octo"},
                "host": {"_tag": "None"}}
        }]});
        let list = providers(Some(&discovery), &json!(null));
        assert_eq!(list.len(), 1);
        assert!(list[0].ready);
        assert_eq!(list[0].account.as_deref(), Some("octo"));
        let list = providers(Some(&discovery), &json!({"gitlab": true}));
        assert_eq!(list.iter().map(|p| p.kind).collect::<Vec<_>>(), vec!["github", "gitlab"]);
        assert!(!list[1].ready);
        assert_eq!(option_str(Some(&json!("x"))), Some("x"));
    }
}
