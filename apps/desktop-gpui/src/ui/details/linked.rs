//! The pull request and issue rows under the details card's Branch: `chat/ThreadDetailsPrRows.tsx`
//! (`ThreadDetailsThreadPrRows`), `chat/ThreadDetailsPrRow.tsx` and
//! `chat/ThreadDetailsIssueRows.tsx`. A row opens its detail in the thread's right panel; the
//! displayed pull request's row carries its checks, watch and next step.

use crate::i18n::{t, t_ctx, t_with};
use super::{ROW, fill, icon};
use crate::model::change_request::{self as cr, Reference};
use crate::model::issue_detail as issue;
use crate::state::Stores;
use crate::ui::pull_request::{parts, store as pr_store};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

/// A title row over its meta line (`part="title"`, `h-5`, `pb-1.5`).
const TALL: f32 = ROW + 20. + 6.;

thread_local! {
    /// `expanded`: whose "Show N more" lists are open, per thread.
    static EXPANDED: RefCell<HashSet<String>> = RefCell::default();
}

fn expanded(key: &str) -> bool {
    EXPANDED.with(|e| e.borrow().contains(key))
}

fn toggle(key: &str) {
    EXPANDED.with(|e| {
        let mut e = e.borrow_mut();
        if !e.remove(key) {
            e.insert(key.to_owned());
        }
    });
}

/// The displayed pull request: the thread's current link, else its branch's
/// (`useThreadDisplayedPullRequest`).
#[derive(Clone)]
struct Current {
    reference: Reference,
    url: String,
    title: Option<String>,
    /// The snapshot's state until the detail is read.
    state: Option<(String, bool)>,
    link: Option<Value>,
}

pub struct Linked {
    thread_id: String,
    current: Option<Current>,
    rest: Vec<Value>,
    issues: Vec<Value>,
}

fn text(value: &Value, pointer: &str) -> Option<String> {
    value.pointer(pointer).and_then(Value::as_str).map(str::to_owned)
}

impl Linked {
    pub fn resolve(stores: &Stores, thread_id: &str, cx: &App) -> Option<Self> {
        let shell = &stores.shell.read(cx).shell;
        let thread = shell.thread(thread_id)?;
        let links = crate::ui::right_panel::linked_items::visible(thread);
        let current = match cr::current_link(&links) {
            Some(link) => {
                let number = link.get("number").and_then(Value::as_u64)?;
                Some(Current {
                    reference: Reference {
                        project_id: thread.project_id.clone(),
                        host: text(link, "/host").map(|h| h.to_lowercase()),
                        repository: text(link, "/repository")?,
                        number,
                    },
                    url: text(link, "/url").unwrap_or_default(),
                    title: text(link, "/snapshot/title"),
                    state: link.get("snapshot").filter(|s| !s.is_null()).map(|s| {
                        (
                            text(s, "/state").unwrap_or_else(|| "open".into()),
                            s.get("isDraft").and_then(Value::as_bool) == Some(true),
                        )
                    }),
                    link: Some(link.clone()),
                })
            }
            None => {
                // The branch's own pull request, from its status (`branchPr`).
                let pr = stores
                    .streams
                    .read(cx)
                    .items
                    .get("vcs-status")
                    .and_then(|item| item.pointer("/remote/pr"))
                    .filter(|pr| !pr.is_null())
                    .cloned();
                pr.and_then(|pr| {
                    let url = text(&pr, "/url")?;
                    let parsed = cr::parse_change_request_url(&url)?;
                    Some(Current {
                        reference: Reference {
                            project_id: thread.project_id.clone(),
                            host: Some(parsed.host),
                            repository: parsed.repository,
                            number: pr.get("number").and_then(Value::as_u64)?,
                        },
                        url,
                        title: text(&pr, "/title"),
                        state: Some((
                            text(&pr, "/state").unwrap_or_else(|| "open".into()),
                            pr.get("isDraft").and_then(Value::as_bool) == Some(true),
                        )),
                        link: None,
                    })
                })
            }
        };
        let current_key = current.as_ref().map(|c| (c.reference.repository.to_lowercase(), c.reference.number));
        let rest = if current.as_ref().is_some_and(|c| c.link.is_some()) {
            crate::ui::right_panel::linked_items::lines(&links)
                .into_iter()
                .map(|line| line.link)
                .filter(|link| {
                    let key = (
                        text(link, "/repository").unwrap_or_default().to_lowercase(),
                        link.get("number").and_then(Value::as_u64).unwrap_or(0),
                    );
                    Some(key) != current_key
                })
                .collect()
        } else {
            Vec::new()
        };
        let issues = thread.issues.clone().unwrap_or_default();
        (current.is_some() || !issues.is_empty()).then(|| Self {
            thread_id: thread_id.to_owned(),
            current,
            rest,
            issues,
        })
    }

    fn detail(&self, cx: &App) -> Option<Rc<cr::Detail>> {
        let current = self.current.as_ref()?;
        pr_store::read(cx)?.slot(&current.reference)?.detail.clone()
    }

    fn watching(&self, detail: Option<&cr::Detail>) -> bool {
        let state = detail.map(|d| d.state.as_str()).or(self.current.as_ref().and_then(|c| c.state.as_ref().map(|s| s.0.as_str())));
        self.current
            .as_ref()
            .and_then(|c| c.link.as_ref())
            .is_some_and(|link| link.get("watch").is_some_and(|w| !w.is_null()))
            && state.unwrap_or("open") == "open"
    }

    /// `resolveThreadPanelPullRequestAction`.
    fn action(detail: &cr::Detail) -> Option<&'static str> {
        if detail.state != "open" {
            return None;
        }
        if detail.conflicting() {
            return Some("resolve");
        }
        if detail.is_draft {
            return detail.can("ready").then_some("ready");
        }
        match cr::checks_state(&detail.checks) {
            Some("failing") => Some("fix"),
            Some("pending") => None,
            _ => (detail.can("merge") && !detail.allowed_merge_methods().is_empty()).then_some("merge"),
        }
    }

    fn rich(&self, cx: &App) -> bool {
        let Some(detail) = self.detail(cx) else {
            return false;
        };
        let checks = cr::checks_state(&detail.checks).is_some() && !detail.conflicting() && !detail.is_draft;
        checks || Self::action(&detail).is_some() || self.watching(Some(&detail))
    }

    /// The rows' height, which the card's size counts.
    pub fn height(&self, cx: &App) -> f32 {
        let mut height = 0.;
        if self.current.is_some() {
            height += if self.rich(cx) { TALL } else { ROW };
            if !self.rest.is_empty() {
                height += ROW;
                if expanded(&format!("{}:prs", self.thread_id)) {
                    height += ROW * self.rest.len() as f32;
                }
            }
        }
        if !self.issues.is_empty() {
            height += TALL;
            if self.issues.len() > 1 {
                height += ROW;
                if expanded(&format!("{}:issues", self.thread_id)) {
                    height += TALL * (self.issues.len() - 1) as f32;
                }
            }
        }
        height
    }

    fn open_pull_request(stores: &Stores, thread_id: &str, reference: &Reference, url: &str, cx: &mut App) {
        let in_app = crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "pullRequestLinksOpenInApp")
            .as_bool()
            .unwrap_or(true);
        if !in_app {
            cx.open_url(url);
            return;
        }
        let url = url.to_owned();
        crate::ui::right_panel::update(stores, thread_id, cx, |panel| panel.open_pull_request(reference, Some(&url)));
    }

    /// The details card rows, the displayed pull request first, then the linked issues.
    pub fn render(&self, stores: &Stores, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let view = window.current_view();
        let mut rows = Vec::new();
        if let Some(current) = &self.current {
            let store = pr_store::store(cx);
            let reference = current.reference.clone();
            store.update(cx, |store, cx| {
                store.watch(view);
                store.ensure(&reference, cx);
            });
            rows.push(self.render_current(stores, current, window, cx));
            if !self.rest.is_empty() {
                let key = format!("{}:prs", self.thread_id);
                let open = expanded(&key);
                if open {
                    for (index, link) in self.rest.iter().enumerate() {
                        rows.push(self.render_link(stores, link, index, cx));
                    }
                }
                rows.push(more_button(&key, open, self.rest.len(), view, cx));
            }
        }
        if !self.issues.is_empty() {
            let key = format!("{}:issues", self.thread_id);
            let open = expanded(&key);
            let store = crate::ui::issue_detail::store(cx);
            store.update(cx, |store, _| store.watch(view));
            for (index, link) in self.issues.iter().enumerate() {
                if index > 0 && !open {
                    break;
                }
                rows.push(self.render_issue(stores, link, index, window, cx));
            }
            if self.issues.len() > 1 {
                rows.push(more_button(&key, open, self.issues.len() - 1, view, cx));
            }
        }
        rows
    }

    fn title_row(id: SharedString, glyph: AnyElement, title: String, tooltip: String, on_click: impl Fn(&mut App) + 'static, cx: &App) -> Stateful<Div> {
        let fill = fill(cx);
        super::row(id, cx)
            .cursor_pointer()
            .hover(move |s| s.bg(fill))
            .tooltip(tip(tooltip))
            .child(glyph)
            .child(super::label(title))
            .on_click(move |_, _, cx| on_click(cx))
    }

    fn render_current(&self, stores: &Stores, current: &Current, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = cx.theme().clone();
        let detail = self.detail(cx);
        let state = detail
            .as_ref()
            .map(|d| (d.state.clone(), d.is_draft))
            .or_else(|| current.state.clone());
        let glyph = match &state {
            Some((state, draft)) => {
                let (icon, tone) = parts::state_glyph(cr::state_key(state, *draft), cx);
                icon.size(px(16.)).flex_none().text_color(tone).into_any_element()
            }
            None => icon(Lucide::GitPullRequestArrow, 16., cx).into_any_element(),
        };
        let number = current.reference.number;
        let title = detail
            .as_ref()
            .map(|d| d.title.clone())
            .or_else(|| current.title.clone())
            .filter(|t| !t.trim().is_empty());
        let label = match &title {
            Some(title) => format!("#{number}: {title}"),
            None => format!("#{number}"),
        };
        let term = cr::term(detail.as_ref().map_or("github", |d| d.provider.as_str()));
        let tooltip = match (&state, &title) {
            (Some((s, d)), Some(t)) => format!(
                "{} #{number}, {}: {t}",
                term.title,
                cr::state_label(cr::state_key(s, *d)).to_lowercase()
            ),
            _ => format!("{} #{number}", term.title),
        };
        let open = {
            let (stores, thread, reference, url) = (stores.clone(), self.thread_id.clone(), current.reference.clone(), current.url.clone());
            move |cx: &mut App| Self::open_pull_request(&stores, &thread, &reference, &url, cx)
        };
        if !self.rich(cx) {
            return Self::title_row("details-pr".into(), glyph, label, tooltip, open, cx).into_any_element();
        }
        let detail = detail.expect("a rich row has its detail");
        let checks = cr::checks_state(&detail.checks).filter(|_| !detail.conflicting() && !detail.is_draft);
        let action = Self::action(&detail);
        let pending = pr_store::read(cx)
            .and_then(|s| s.slot(&current.reference))
            .and_then(|s| s.action.clone());
        let watching = self.watching(Some(&detail));
        let meta_fill = fill(cx);
        let mut meta = h_flex()
            .h(px(20.))
            .min_w_0()
            .gap(px(2.))
            .pl_9()
            .pr(px(10.))
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(div().mr_1().flex_none().child(format!("#{number}")));
        if let Some(state) = checks {
            let summary = cr::summarize_checks(&detail.checks);
            meta = meta.child(
                h_flex()
                    .id("details-pr-checks")
                    .h(px(24.))
                    .min_w_0()
                    .flex_shrink(1.)
                    .gap_1()
                    .px(px(6.))
                    .rounded(px(6.))
                    .font_weight(FontWeight::MEDIUM)
                    .hover(move |s| s.bg(meta_fill))
                    .tooltip(tip(t_with("Open checks: {summary}", &[("summary", &summary)])))
                    .child(parts::checks_state_icon(state, 14., cx))
                    .children(cr::checks_count_label(&detail.checks).map(|l| div().min_w_0().truncate().child(l))),
            );
        }
        if watching {
            let (stores, thread, link) = (stores.clone(), self.thread_id.clone(), current.link.clone());
            meta = meta.child(
                div()
                    .id("details-pr-watch")
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(meta_fill))
                    .tooltip(tip(crate::i18n::t_jsx("Watching: the agent wakes when checks finish, someone comments, or the branch conflicts. Click to stop.")))
                    .child(lucide(Lucide::Eye).size(px(14.)))
                    .on_click(move |_, _, _| {
                        if let Some(link) = &link {
                            stores.dispatch(json!({
                                "type": "thread.pull-request.watch",
                                "commandId": crate::client::new_id(),
                                "threadId": thread,
                                "host": link.get("host"),
                                "repository": link.get("repository"),
                                "number": link.get("number"),
                                "watching": false,
                            }));
                        }
                    }),
            );
        }
        meta = meta.child(div().flex_1());
        if let Some(action) = action {
            let busy = pending.is_some();
            let method = cr::resolve_merge_method(
                &detail.allowed_merge_methods(),
                &[stores
                    .config
                    .read(cx)
                    .config
                    .settings
                    .get("pullRequestMergeMethod")
                    .and_then(Value::as_str)],
            );
            let term_key = if term.short == "MR" { "mr" } else { "pr" };
            let method_key = |method: &str| if method == "fast-forward" { "fastForward".to_owned() } else { method.to_owned() };
            let (label, tone, tooltip) = match action {
                "resolve" => (
                    t_ctx("Resolve", "verb, resolves merge conflicts"),
                    theme.danger,
                    t("Check the branch out and resolve the conflicts in a new thread"),
                ),
                "ready" => (
                    if pending.as_deref() == Some("ready") {
                        t("Marking...")
                    } else {
                        t_ctx("Ready", "verb, marks a draft pull request ready for review")
                    },
                    theme.primary,
                    t_with(
                        "Mark this {term, select, mr {merge request} cr {change request} other {pull request}} as ready for review",
                        &[("term", term_key)],
                    ),
                ),
                "fix" => (
                    t_ctx("Fix", "verb, fixes failing checks"),
                    theme.danger,
                    t("Fix the failing checks in a new thread"),
                ),
                _ => (
                    if pending.as_deref() == Some("merge") {
                        t("Merging...")
                    } else {
                        t_ctx("Merge", "verb, merges a pull request")
                    },
                    theme.primary,
                    t_with(
                        "Merge this {term, select, mr {merge request} cr {change request} other {pull request}} ({method, select, merge {merge} squash {squash} rebase {rebase} fastForward {fast-forward} other {merge}})",
                        &[
                            ("term", term_key),
                            ("method", &method_key(&method)),
                        ],
                    ),
                ),
            };
            // Resolve and Fix hand the work to a thread, which this client cannot start yet.
            let enabled = !busy && matches!(action, "ready" | "merge");
            let reference = current.reference.clone();
            meta = meta.child(
                h_flex()
                    .id("details-pr-action")
                    .h(px(24.))
                    .flex_none()
                    .gap_1()
                    .px(px(6.))
                    .rounded(px(6.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tone)
                    .tooltip(tip(tooltip))
                    .when(!enabled, |d| d.opacity(0.64))
                    .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(meta_fill)))
                    .child(label)
                    .when(matches!(action, "resolve" | "fix"), |d| d.child(lucide(Lucide::ArrowUpRight).size(px(12.))))
                    .when(enabled, |d| {
                        d.on_click(move |_, window, cx| {
                            let store = pr_store::store(cx);
                            if action == "ready" {
                                store.update(cx, |s, cx| s.run_action(&reference, "ready", None, None, cx));
                                return;
                            }
                            let (reference, method) = (reference.clone(), method.clone());
                            parts::open_confirm(
                                crate::ui::dialog::Confirm {
                                    title: t_with(
                                        "Merge {term, select, mr {merge request} cr {change request} other {pull request}}?",
                                        &[("term", term_key)],
                                    )
                                    .into(),
                                    description: Some(
                                        t_with(
                                            "This merges #{number} using {method, select, merge {merge} squash {squash} rebase {rebase} fastForward {fast-forward} other {merge}}.",
                                            &[("number", &number.to_string()), ("method", &method_key(&method))],
                                        )
                                        .into(),
                                    ),
                                    destructive: false,
                                    on_confirm: Rc::new(move |_, cx| {
                                        let store = pr_store::store(cx);
                                        store.update(cx, |s, cx| {
                                            s.run_action(&reference, "merge", Some(method.clone()), None, cx)
                                        });
                                    }),
                                },
                                window,
                                cx,
                            );
                        })
                    }),
            );
        }
        let _ = window;
        v_flex()
            .w_full()
            .flex_none()
            .pb(px(6.))
            .child(Self::title_row("details-pr".into(), glyph, detail.title.clone(), tooltip, open, cx))
            .child(meta)
            .into_any_element()
    }

    /// `ThreadDetailsPrLinkRow`: another linked pull request, from its snapshot.
    fn render_link(&self, stores: &Stores, link: &Value, index: usize, cx: &mut App) -> AnyElement {
        let number = link.get("number").and_then(Value::as_u64).unwrap_or(0);
        let title = text(link, "/snapshot/title");
        let glyph = match link.get("snapshot").filter(|s| !s.is_null()) {
            Some(snapshot) => {
                let state = text(snapshot, "/state").unwrap_or_else(|| "open".into());
                let draft = snapshot.get("isDraft").and_then(Value::as_bool) == Some(true);
                let (icon, tone) = parts::state_glyph(cr::state_key(&state, draft), cx);
                icon.size(px(16.)).flex_none().text_color(tone).into_any_element()
            }
            None => icon(Lucide::GitPullRequestArrow, 16., cx).into_any_element(),
        };
        let label = match &title {
            Some(title) => format!("#{number}: {title}"),
            None => format!("#{number}"),
        };
        let shell = &stores.shell.read(cx).shell;
        let project = shell.thread(&self.thread_id).map(|t| t.project_id.clone()).unwrap_or_default();
        let reference = Reference {
            project_id: project,
            host: text(link, "/host").map(|h| h.to_lowercase()),
            repository: text(link, "/repository").unwrap_or_default(),
            number,
        };
        let (stores, thread, url) = (stores.clone(), self.thread_id.clone(), text(link, "/url").unwrap_or_default());
        Self::title_row(
            SharedString::from(format!("details-pr-link-{index}")),
            glyph,
            label.clone(),
            format!("Pull request {label}"),
            move |cx| Self::open_pull_request(&stores, &thread, &reference, &url, cx),
            cx,
        )
        .into_any_element()
    }

    /// `LinkedIssueRow` compact: the title over its key, tracker and comment count.
    fn render_issue(&self, stores: &Stores, link: &Value, index: usize, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = cx.theme().clone();
        let _ = window;
        let Some(reference) = issue::link_reference(link) else {
            return div().into_any_element();
        };
        let store = crate::ui::issue_detail::store(cx);
        store.update(cx, |store, cx| store.ensure(&reference, cx));
        let detail = store.read(cx).slot(&reference).and_then(|s| s.detail.clone());
        let (glyph, title) = match &detail {
            Some(detail) => {
                let (icon, tone) = crate::ui::issue_detail::state_glyph(&detail.state, cx);
                (icon.size(px(16.)).flex_none().text_color(tone).into_any_element(), detail.title.clone())
            }
            None => (
                icon(Lucide::CircleDot, 16., cx).into_any_element(),
                text(link, "/title").unwrap_or_default(),
            ),
        };
        let display_key = text(link, "/displayKey").unwrap_or_else(|| reference.title());
        let comments = detail.as_ref().map_or(0, |d| d.comment_count);
        let (stores, thread, url) = (stores.clone(), self.thread_id.clone(), text(link, "/url").unwrap_or_default());
        let open_reference = reference.clone();
        let tracker = crate::ui::pages::pull_requests::source_control_icon(&reference.tracker, 12.);
        v_flex()
            .w_full()
            .flex_none()
            .pb(px(6.))
            .child(Self::title_row(
                SharedString::from(format!("details-issue-{index}")),
                glyph,
                title.clone(),
                t_with("Issue {key}: {title}", &[("key", &display_key), ("title", &title)]),
                move |cx| {
                    let url = url.clone();
                    crate::ui::right_panel::update(&stores, &thread, cx, |panel| {
                        panel.open_issue(&open_reference, Some(&url))
                    })
                },
                cx,
            ))
            .child(
                h_flex()
                    .h(px(20.))
                    .min_w_0()
                    .gap(px(6.))
                    .pl_9()
                    .pr(px(10.))
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().flex_none().child(display_key))
                    .child(tracker)
                    .when(comments > 0, |d| {
                        d.child(
                            h_flex()
                                .flex_none()
                                .gap(px(2.))
                                .child(lucide(Lucide::MessageSquare).size(px(12.)))
                                .child(comments.to_string()),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// `ThreadDetailsMoreButton`.
fn more_button(key: &str, open: bool, remaining: usize, view: EntityId, cx: &App) -> AnyElement {
    let fill = fill(cx);
    let key = key.to_owned();
    super::row(SharedString::from(format!("details-more-{key}")), cx)
        .cursor_pointer()
        .text_color(cx.theme().muted_foreground)
        .hover(move |s| s.bg(fill))
        .child(icon(if open { Lucide::ChevronUp } else { Lucide::ChevronDown }, 16., cx))
        .child(super::label(if open {
            t("Show less")
        } else {
            t_with("Show {count} more", &[("count", &crate::i18n::number(remaining))])
        }))
        .on_click(move |_, _, cx| {
            toggle(&key);
            App::notify(cx, view);
        })
        .into_any_element()
}
