//! The "Linked items" tab: `pullRequest/ThreadPullRequestsPanel.tsx`, the thread's linked issues
//! and pull requests as the shell last synced them, in their stacks
//! (`resolveThreadPullRequestChains`, `pullRequestListLines`).

use crate::model::ThreadShell;
use crate::i18n::{t_jsx, t_jsx_ctx};
use super::l10n::relative_label as ago;
use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::i18n::number as localized;
use crate::state::Stores;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// One `ThreadPullRequestLink` and where it sits in its stack.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub link: Value,
    pub depth: usize,
    /// The stack's kind (`native` or `derived`) and size, on its top line only.
    pub stack: Option<(bool, usize)>,
}

fn key_of(link: &Value) -> String {
    format!(
        "{}/{}#{}",
        text(link, "host").unwrap_or("").to_lowercase(),
        text(link, "repository").unwrap_or("").to_lowercase(),
        link.get("number").and_then(Value::as_u64).unwrap_or(0)
    )
}

fn repo_of(link: &Value) -> String {
    format!(
        "{}/{}",
        text(link, "host").unwrap_or("").to_lowercase(),
        text(link, "repository").unwrap_or("").to_lowercase()
    )
}

/// `threadPullRequestUpdatedAtMs`.
fn updated_ms(link: &Value) -> i64 {
    link.pointer("/snapshot/updatedAt")
        .and_then(Value::as_str)
        .or(text(link, "linkedAt"))
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map_or(0, |at| at.timestamp_millis())
}

/// `visibleThreadPullRequests`: dismissed stack members stay out.
pub fn visible(thread: &ThreadShell) -> Vec<Value> {
    thread
        .pull_requests
        .iter()
        .flatten()
        .filter(|link| text(link, "source") != Some("stack-dismissed"))
        .cloned()
        .collect()
}

/// `resolveThreadPullRequestChains` then `pullRequestListLines`: native stacks in their layer
/// order, then pull requests chained by base branch, newest chain first.
pub fn lines(links: &[Value]) -> Vec<Line> {
    let mut chains: Vec<(bool, Vec<(Value, usize)>)> = Vec::new();
    let mut placed: HashSet<String> = HashSet::new();
    let mut native: Vec<(String, Vec<Value>)> = Vec::new();
    for link in links {
        let Some(id) = link.pointer("/stack/id").and_then(Value::as_str) else {
            continue;
        };
        let key = format!("{}#stack:{id}", repo_of(link));
        match native.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(link.clone()),
            None => native.push((key, vec![link.clone()])),
        }
    }
    for (_, mut members) in native {
        let numbers: HashSet<u64> = members
            .iter()
            .filter_map(|m| m.get("number").and_then(Value::as_u64))
            .collect();
        let layers_of = |m: &Value| -> Vec<u64> {
            m.pointer("/stack/layers")
                .and_then(Value::as_array)
                .map(|l| {
                    l.iter()
                        .filter_map(|l| l.get("number").and_then(Value::as_u64))
                        .collect()
                })
                .unwrap_or_default()
        };
        // Saved snapshots can lag behind newer members of the same stack.
        let mut layers = layers_of(&members[0]);
        let mut coverage = layers.iter().filter(|n| numbers.contains(n)).count();
        for member in &members[1..] {
            let candidate = layers_of(member);
            let candidate_coverage = candidate.iter().filter(|n| numbers.contains(n)).count();
            if candidate_coverage > coverage
                || (candidate_coverage == coverage && candidate.len() > layers.len())
            {
                layers = candidate;
                coverage = candidate_coverage;
            }
        }
        let order = |m: &Value| {
            let number = m.get("number").and_then(Value::as_u64).unwrap_or(0);
            layers
                .iter()
                .position(|n| *n == number)
                .unwrap_or(layers.len())
        };
        members.sort_by_key(order);
        for member in &members {
            placed.insert(key_of(member));
        }
        chains.push((
            true,
            members
                .into_iter()
                .enumerate()
                .map(|(i, m)| (m, i))
                .collect(),
        ));
    }
    let remaining: Vec<&Value> = links
        .iter()
        .filter(|l| !placed.contains(&key_of(l)))
        .collect();
    let branch_key = |link: &Value, branch: &str| format!("{}:{branch}", repo_of(link));
    let mut by_head: HashMap<String, Option<&Value>> = HashMap::new();
    for link in &remaining {
        let Some(head) = link.pointer("/snapshot/headBranch").and_then(Value::as_str) else {
            continue;
        };
        let key = branch_key(link, head);
        let entry = by_head.contains_key(&key);
        by_head.insert(key, if entry { None } else { Some(*link) });
    }
    let parent_of = |link: &Value| -> Option<String> {
        let base = link
            .pointer("/snapshot/baseBranch")
            .and_then(Value::as_str)?;
        let parent = by_head.get(&branch_key(link, base)).copied().flatten()?;
        (key_of(parent) != key_of(link)).then(|| key_of(parent))
    };
    let mut children: HashMap<String, Vec<&Value>> = HashMap::new();
    for link in &remaining {
        if let Some(parent) = parent_of(link) {
            children.entry(parent).or_default().push(link);
        }
    }
    for base in &remaining {
        if parent_of(base).is_some() {
            continue;
        }
        let mut layers = Vec::new();
        let mut pending = vec![(*base, 0)];
        while let Some((link, depth)) = pending.pop() {
            if !placed.insert(key_of(link)) {
                continue;
            }
            layers.push((link.clone(), depth));
            for child in children.get(&key_of(link)).into_iter().flatten().rev() {
                pending.push((child, depth + 1));
            }
        }
        if !layers.is_empty() {
            chains.push((false, layers));
        }
    }
    for link in &remaining {
        if placed.insert(key_of(link)) {
            chains.push((false, vec![((*link).clone(), 0)]));
        }
    }
    let newest = |chain: &(bool, Vec<(Value, usize)>)| {
        chain
            .1
            .iter()
            .map(|(l, _)| updated_ms(l))
            .max()
            .unwrap_or(0)
    };
    chains.sort_by_key(|chain| std::cmp::Reverse(newest(chain)));
    chains
        .into_iter()
        .flat_map(|(native, layers)| {
            let size = layers.len();
            layers
                .into_iter()
                .enumerate()
                .map(move |(index, (link, depth))| Line {
                    link,
                    depth,
                    stack: (index == 0 && size > 1).then_some((native, size)),
                })
        })
        .collect()
}

/// `SOURCE_LABELS`.
fn source_label(source: Option<&str>) -> String {
    match source {
        Some("created") => t("Created from this thread"),
        Some("agent") => t("Linked by the agent"),
        Some("stack") => t("Found in the stack"),
        Some("stack-dismissed") => t_ctx("Dismissed", "pull request link source"),
        _ => t("Linked by you"),
    }
}

/// Tailwind's `-600` tones (light) and their dark variants, for the state glyphs.
fn tone(light: u32, dark: u32, opacity: f32, cx: &App) -> Hsla {
    let color: Hsla = rgb(if cx.theme().is_dark() { dark } else { light }).into();
    if cx.theme().is_dark() {
        color.opacity(opacity)
    } else {
        color
    }
}

/// `PULL_REQUEST_STATE_PRESENTATION`: the glyph, its tone and its name.
fn state_glyph(state: &str, draft: bool, cx: &App) -> (Icon, Hsla, String) {
    match (state, draft) {
        ("open", true) => (
            Icon::empty().path("icons/git-pull-request-draft.svg"),
            tone(0x71717b, 0x9f9fa9, 0.8, cx),
            t_ctx("Draft", "pull request state"),
        ),
        ("closed", _) => (
            Icon::empty().path("icons/git-pull-request-closed.svg"),
            tone(0xe7000b, 0xffa2a2, 0.9, cx),
            t_ctx("Closed", "pull request state"),
        ),
        ("merged", _) => (
            lucide(Lucide::GitMerge),
            tone(0x7f22fe, 0xc4b4ff, 0.9, cx),
            t_ctx("Merged", "pull request state"),
        ),
        _ => (
            lucide(Lucide::GitPullRequestArrow),
            tone(0x009966, 0x5ee9b5, 0.9, cx),
            t_ctx("Open", "pull request state"),
        ),
    }
}

/// `hostLabelForChangeRequestUrl`, by the hosts' public domains.
fn host_label(host: &str) -> &str {
    match host.trim_start_matches("www.") {
        "github.com" => "GitHub",
        "gitlab.com" => "GitLab",
        "bitbucket.org" => "Bitbucket",
        "dev.azure.com" => "Azure DevOps",
        other => other,
    }
}

/// `thread.pull-request.watch` and `thread.pull-request.unlink` for one link.
fn dispatch_link(stores: &Stores, thread_id: &str, kind: &str, link: &Value, extra: Value) {
    let mut command = json!({
        "type": kind,
        "commandId": crate::client::new_id(),
        "threadId": thread_id,
        "host": link.get("host"),
        "repository": link.get("repository"),
        "number": link.get("number"),
    });
    if let (Some(command), Some(extra)) = (command.as_object_mut(), extra.as_object()) {
        command.extend(extra.clone());
    }
    stores.dispatch(command);
}

/// The view behind the tab; it follows the thread's shell.
pub struct LinkedItemsView {
    stores: Stores,
    thread_id: String,
    _subscriptions: Vec<Subscription>,
}

impl LinkedItemsView {
    pub fn new(thread_id: String, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let subscriptions = vec![cx.observe(&stores.shell, |_, _, cx| cx.notify())];
        Self {
            stores,
            thread_id,
            _subscriptions: subscriptions,
        }
    }

    fn thread(&self, cx: &App) -> Option<ThreadShell> {
        self.stores
            .shell
            .read(cx)
            .shell
            .thread(&self.thread_id)
            .cloned()
    }

    /// `LinkRow`: the state glyph, `#number` and title, its signals and size, then who, where
    /// and when; the hover "…" holds the row's actions.
    fn render_line(
        &self,
        line: &Line,
        supports_watch: bool,
        can_start_watch: bool,
        now: chrono::DateTime<chrono::Utc>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let extra = crate::theme::extra(cx);
        let link = &line.link;
        let number = link.get("number").and_then(Value::as_u64).unwrap_or(0);
        let url = text(link, "url").unwrap_or("").to_owned();
        let snapshot = link.get("snapshot").filter(|s| !s.is_null());
        let snap = |key: &str| snapshot.and_then(|s| s.get(key));
        let snap_text = |key: &str| snap(key).and_then(Value::as_str);
        let state = snap_text("state").unwrap_or("open");
        let draft = snap("isDraft").and_then(Value::as_bool) == Some(true);
        let open = snapshot.is_none() || state == "open";
        let watching = link.get("watch").is_some_and(|w| !w.is_null());
        let group: SharedString = format!("pr-row-{}", key_of(link)).into();
        let (glyph, glyph_color, glyph_label) = match snapshot {
            None => (
                lucide(Lucide::GitPullRequestArrow),
                theme.muted_foreground,
                t("Waiting for host state"),
            ),
            Some(_) => state_glyph(state, draft, cx),
        };
        let conflict = (state == "open"
            && !draft
            && snap_text("mergeability") == Some("conflicting"))
        .then(|| {
            div().absolute().right(px(-4.)).bottom(px(-4.)).child(
                Icon::empty()
                    .path("icons/triangle-alert.svg")
                    .size(px(12.))
                    .text_color(theme.danger),
            )
        });
        let glyph = div()
            .id(SharedString::from(format!("pr-glyph-{number}")))
            .relative()
            .w(px(16.))
            .flex_none()
            .tooltip(tip(glyph_label))
            .child(glyph.size(px(16.)).text_color(glyph_color))
            .children(conflict);
        let linked_at = text(link, "linkedAt").map(|at| ago(at, now)).unwrap_or_default();
        let number_label = div()
            .id(SharedString::from(format!("pr-number-{number}")))
            .flex_none()
            .tw_xs()
            .font_family(theme.mono_font_family.clone())
            .text_color(theme.muted_foreground)
            .tooltip(tip(format!("{} · {linked_at}", source_label(text(link, "source")))))
            .child(format!("#{number}"));
        let title = snap_text("title")
            .or(text(link, "repository"))
            .unwrap_or("")
            .to_owned();
        let signal = |icon: Icon, color: Hsla, label: String, id: String| {
            div()
                .id(SharedString::from(id))
                .flex_none()
                .tooltip(tip(label))
                .child(icon.size(px(14.)).text_color(color))
        };
        let amber = tone(0xe17100, 0xffb900, 0.9, cx);
        let emerald = tone(0x009966, 0x5ee9b5, 0.9, cx);
        let mut signals = Vec::new();
        if open {
            if watching {
                signals.push(signal(
                    lucide(Lucide::Eye),
                    theme.muted_foreground,
                    t_jsx("Watching: the agent wakes when checks finish, someone comments, or the branch conflicts"),
                    format!("pr-watch-{number}"),
                ));
            }
            match snap_text("checksState") {
                Some("passing") => signals.push(signal(
                    Icon::empty().path("icons/circle-check.svg"),
                    emerald,
                    t("All checks have passed"),
                    format!("pr-checks-{number}"),
                )),
                Some("failing") => signals.push(signal(
                    Icon::empty().path("icons/circle-x.svg"),
                    theme.danger,
                    t("Some checks were not successful"),
                    format!("pr-checks-{number}"),
                )),
                Some("pending") => signals.push(signal(
                    Icon::empty().path("icons/circle-dot.svg"),
                    amber,
                    t("Some checks haven't completed yet"),
                    format!("pr-checks-{number}"),
                )),
                _ => {}
            }
            match snap_text("reviewDecision") {
                Some("approved") => signals.push(signal(
                    Icon::empty().path("icons/user-check.svg"),
                    emerald,
                    t_ctx("Approved", "review decision"),
                    format!("pr-review-{number}"),
                )),
                Some("changes-requested") => signals.push(signal(
                    Icon::empty().path("icons/user-round-x.svg"),
                    amber,
                    t("Changes requested"),
                    format!("pr-review-{number}"),
                )),
                Some("review-required") => signals.push(signal(
                    Icon::empty().path("icons/user-round.svg"),
                    theme.muted_foreground.opacity(0.6),
                    t("Awaiting review"),
                    format!("pr-review-{number}"),
                )),
                _ => {}
            }
        }
        let additions = snap("additions").and_then(Value::as_u64).unwrap_or(0);
        let deletions = snap("deletions").and_then(Value::as_u64).unwrap_or(0);
        let stat = (additions > 0 || deletions > 0).then(|| {
            h_flex()
                .ml_auto()
                .flex_none()
                .gap_1()
                .tw_2xs()
                .font_family(theme.mono_font_family.clone())
                .child(
                    div()
                        .text_color(extra.success_foreground)
                        .child(format!("+{}", crate::ui::details::format_count(additions))),
                )
                .child(
                    div()
                        .text_color(extra.error_foreground)
                        .child(format!("-{}", crate::ui::details::format_count(deletions))),
                )
        });
        let mono = theme.mono_font_family.clone();
        let repository = text(link, "repository").unwrap_or("").to_owned();
        let host = text(link, "host").unwrap_or("").to_lowercase();
        let meta = h_flex()
            .min_w_0()
            .gap(px(6.))
            .overflow_hidden()
            .tw_2xs()
            .text_color(theme.muted_foreground)
            .when_some(line.stack, |m, (native, size)| {
                m.child(
                    h_flex()
                        .id(SharedString::from(format!("pr-stack-{number}")))
                        .flex_none()
                        .gap(px(2.))
                        .text_color(theme.foreground.opacity(0.7))
                        .tooltip(tip(if native {
                            t_with(
                                "{host} stack of {size}: merging a layer lands the ones below it.",
                                &[("host", host_label(&host)), ("size", &localized(size))],
                            )
                        } else {
                            t_with(
                                "{size} {terms, select, mr {merge requests} cr {change requests} other {pull requests}} chained by base branch.",
                                &[
                                    ("size", &localized(size)),
                                    ("terms", if host.contains("gitlab") { "mr" } else { "pr" }),
                                ],
                            )
                        }))
                        .child(Icon::empty().path("icons/layers.svg").size(px(12.)))
                        .child(size.to_string()),
                )
            })
            .when_some(snap("author").and_then(|a| text(a, "login")), |m, login| {
                m.child(
                    div()
                        .flex_none()
                        .max_w(px(112.))
                        .truncate()
                        .child(login.to_owned()),
                )
            })
            .map(|m| match snapshot {
                Some(_) => m
                    .child(
                        div()
                            .id(SharedString::from(format!("pr-repo-{number}")))
                            .min_w_0()
                            .max_w(px(128.))
                            .truncate()
                            .font_family(mono.clone())
                            .tooltip(tip(repository.clone()))
                            .child(repository.clone()),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_1()
                            .font_family(mono.clone())
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(snap_text("headBranch").unwrap_or("").to_owned()),
                            )
                            .child(div().flex_none().child("→"))
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(relative(0.45))
                                    .truncate()
                                    .child(snap_text("baseBranch").unwrap_or("").to_owned()),
                            ),
                    ),
                None => m.child(div().truncate().font_family(mono.clone()).child(format!(
                    "{}/{}",
                    text(link, "host").unwrap_or(""),
                    repository
                ))),
            })
            .when_some(snap_text("updatedAt"), |m, at| {
                m.child(div().ml_auto().flex_none().child(ago(at, now)))
            });
        let lines = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .child(number_label)
                    .child(div().min_w_0().truncate().tw_sm().child(title))
                    .when(!signals.is_empty(), |l| {
                        l.child(h_flex().flex_none().gap_1().children(signals))
                    })
                    .children(stat),
            )
            .child(meta);
        let open_url = url.clone();
        let accent = theme.accent.opacity(0.6);
        let depth = line.depth.min(3) as f32;
        h_flex()
            .id(SharedString::from(format!("pr-row-{}", key_of(link))))
            .group(group.clone())
            .relative()
            .w_full()
            .gap_2()
            .py_1()
            .pr_1()
            .pl(px(8. + depth * 20.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(accent))
            .when(line.depth > 0, |r| {
                r.child(
                    div()
                        .ml(px(-8.))
                        .h(px(24.))
                        .w(px(1.))
                        .flex_none()
                        .bg(theme.border.opacity(0.7)),
                )
            })
            .child(glyph)
            .child(lines)
            // `openPrLink`: the detail beside the thread, unless links open in the browser.
            .on_click({
                let (stores, thread_id) = (self.stores.clone(), self.thread_id.clone());
                let reference = self.thread(cx).and_then(|thread| {
                    Some(crate::model::change_request::Reference {
                        project_id: thread.project_id.clone(),
                        host: text(link, "host").map(str::to_lowercase),
                        repository: text(link, "repository")?.to_owned(),
                        number: link.get("number").and_then(Value::as_u64)?,
                    })
                });
                move |_, _, cx| {
                    let in_app = crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, "pullRequestLinksOpenInApp")
                        .as_bool()
                        .unwrap_or(true);
                    match reference.as_ref().filter(|_| in_app) {
                        Some(reference) => super::update(&stores, &thread_id, cx, |panel| {
                            panel.open_pull_request(reference, Some(&open_url))
                        }),
                        None => cx.open_url(&open_url),
                    }
                }
            })
            .child(self.row_menu(
                link,
                Watch {
                    open,
                    watching,
                    offered: supports_watch && (watching || can_start_watch),
                },
                &group,
                cx,
            ))
            .into_any_element()
    }

    /// The hover "…" and its menu: copy, open, watch, unlink.
    fn row_menu(&self, link: &Value, watch: Watch, group: &SharedString, cx: &App) -> AnyElement {
        let Watch {
            open,
            watching,
            offered,
        } = watch;
        let theme = cx.theme();
        let number = link.get("number").and_then(Value::as_u64).unwrap_or(0);
        let page = theme.background;
        let fill = page.blend(theme.accent.opacity(0.6));
        let accent = theme.accent;
        let view_link = link.clone();
        let stores = self.stores.clone();
        let thread_id = self.thread_id.clone();
        let source = text(link, "source").map(str::to_owned);
        let trigger = More(
            div()
                .id(SharedString::from(format!("pr-more-{number}")))
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(move |s| s.bg(accent))
                .tooltip(tip(t_with("Actions for #{number}", &[("number", &number.to_string())])))
                .child(
                    lucide(Lucide::Ellipsis)
                        .size(px(14.))
                        .text_color(theme.foreground),
                ),
            false,
        );
        let menu = Popover::new(SharedString::from(format!("pr-menu-{number}")))
            .appearance(false)
            .anchor(Anchor::TopRight)
            .trigger(trigger)
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let item = |id: &'static str, icon: Icon, label: String| {
                    crate::ui::popup::item(id, cx)
                        .child(icon.size(px(14.)).text_color(cx.theme().muted_foreground))
                        .child(label)
                };
                let url = text(&view_link, "url").unwrap_or("").to_owned();
                let (copy_url, open_url) = (url.clone(), url);
                let dismiss = {
                    let popover = popover.clone();
                    move |window: &mut Window, cx: &mut App| {
                        popover.update(cx, |state, cx| state.dismiss(window, cx))
                    }
                };
                let view = LinkCommands {
                    stores: stores.clone(),
                    thread_id: thread_id.clone(),
                    link: view_link.clone(),
                };
                let mut menu = crate::ui::popup::menu(cx)
                    .child(
                        item("pr-copy-link", lucide(Lucide::Link), t_jsx("Copy link")).on_click({
                            let dismiss = dismiss.clone();
                            move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
                                dismiss(window, cx);
                            }
                        }),
                    )
                    .child(
                        item(
                            "pr-open",
                            Icon::empty().path("icons/arrow-up-right.svg"),
                            t_jsx_ctx("Open", "verb, open a link"),
                        )
                        .on_click({
                            let dismiss = dismiss.clone();
                            move |_, window, cx| {
                                cx.open_url(&open_url);
                                dismiss(window, cx);
                            }
                        }),
                    );
                if offered && open {
                    let view = view.clone();
                    let dismiss = dismiss.clone();
                    menu = menu.child(
                        item(
                            "pr-watch",
                            if watching {
                                Icon::empty().path("icons/eye-off.svg")
                            } else {
                                lucide(Lucide::Eye)
                            },
                            if watching {
                                t("Stop watching")
                            } else {
                                t("Watch for changes")
                            },
                        )
                        .on_click(move |_, window, cx| {
                            view.run("thread.pull-request.watch", json!({"watching": !watching}));
                            dismiss(window, cx);
                        }),
                    );
                }
                let unlink = if source.as_deref() == Some("stack") {
                    t("Dismiss from thread")
                } else {
                    t("Unlink from thread")
                };
                menu.child(
                    item(
                        "pr-unlink",
                        Icon::empty().path("icons/unlink-2.svg"),
                        unlink,
                    )
                    .on_click(move |_, window, cx| {
                        view.run("thread.pull-request.unlink", json!({}));
                        dismiss(window, cx);
                    }),
                )
            });
        // `absolute right-0 bottom-0.5`, over a fill that fades in from the left. Its clicks stay
        // off the row, which opens the link.
        div()
            .id(SharedString::from(format!("pr-actions-{number}")))
            .on_click(|_, _, cx| cx.stop_propagation())
            .absolute()
            .right_0()
            .bottom(px(2.))
            .flex()
            .items_center()
            .pr_1()
            .pl(px(20.))
            .rounded_r(px(6.))
            .bg(linear_gradient(
                90.,
                linear_color_stop(fill.opacity(0.), 0.),
                linear_color_stop(fill, 0.8),
            ))
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .child(menu)
            .into_any_element()
    }

    /// `ThreadDetailsIssueRows` at full size: the issue's key, title and where it lives.
    fn render_issue(
        &self,
        issue: &Value,
        now: chrono::DateTime<chrono::Utc>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let url = text(issue, "url").unwrap_or("").to_owned();
        let accent = theme.accent.opacity(0.6);
        let key = text(issue, "displayKey").unwrap_or("").to_owned();
        h_flex()
            .id(SharedString::from(format!("issue-{key}")))
            .w_full()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(accent))
            .child(
                Icon::empty()
                    .path("icons/circle-dot.svg")
                    .size(px(16.))
                    .flex_none()
                    .text_color(theme.muted_foreground),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_none()
                                    .tw_xs()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(theme.muted_foreground)
                                    .child(key),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .tw_sm()
                                    .child(text(issue, "title").unwrap_or("").to_owned()),
                            ),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(6.))
                            .tw_2xs()
                            .text_color(theme.muted_foreground)
                            .child(
                                div()
                                    .truncate()
                                    .child(text(issue, "scope").unwrap_or("").to_owned()),
                            )
                            .when_some(text(issue, "linkedAt"), |m, at| {
                                m.child(div().ml_auto().flex_none().child(ago(at, now)))
                            }),
                    ),
            )
            // `openIssue`: the issue's detail beside the thread.
            .on_click({
                let (stores, thread_id) = (self.stores.clone(), self.thread_id.clone());
                let reference = crate::model::issue_detail::link_reference(issue);
                move |_, _, cx| match &reference {
                    Some(reference) => super::update(&stores, &thread_id, cx, |panel| {
                        panel.open_issue(reference, Some(&url))
                    }),
                    None => cx.open_url(&url),
                }
            })
            .into_any_element()
    }
}

/// Whether a row offers "Watch for changes" or "Stop watching".
#[derive(Clone, Copy)]
struct Watch {
    open: bool,
    watching: bool,
    /// The server watches pull requests, and this thread may start a watch or holds one.
    offered: bool,
}

/// The row commands the menu sends for one link.
#[derive(Clone)]
struct LinkCommands {
    stores: Stores,
    thread_id: String,
    link: Value,
}

impl LinkCommands {
    fn run(&self, kind: &str, extra: Value) {
        dispatch_link(&self.stores, &self.thread_id, kind, &self.link, extra);
    }
}

/// The "…" trigger, filled while its menu is open.
#[derive(IntoElement)]
struct More(Stateful<Div>, bool);

impl Selectable for More {
    fn selected(mut self, selected: bool) -> Self {
        self.1 = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.1
    }
}

impl RenderOnce for More {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let accent = cx.theme().accent;
        self.0.when(self.1, |e| e.bg(accent))
    }
}

/// `latestSyncedAt`.
fn latest_synced(links: &[Value]) -> Option<String> {
    links
        .iter()
        .filter_map(|l| l.pointer("/snapshot/syncedAt").and_then(Value::as_str))
        .max()
        .map(str::to_owned)
}

impl Render for LinkedItemsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let thread = self.thread(cx);
        let links = thread.as_ref().map(visible).unwrap_or_default();
        let issues: Vec<Value> = thread
            .as_ref()
            .and_then(|t| t.issues.clone())
            .unwrap_or_default();
        if links.is_empty() && issues.is_empty() {
            // `ThreadPullRequestsPanel`'s empty state.
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .p_6()
                .text_center()
                .child(lucide(Lucide::Link2).size(px(24.)).text_color(theme.muted_foreground.opacity(0.6)))
                .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(t_jsx("No linked pull requests")))
                .child(
                    div()
                        .max_w(px(240.))
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Pull requests the agent opens from this thread land here. Link one yourself from a URL or a number.")),
                )
                .into_any_element();
        }
        let now = chrono::Utc::now();
        // `canStartThreadPullRequestWatch`, on servers that watch pull requests.
        let supports_watch = self
            .stores
            .config
            .read(cx)
            .config
            .capability("threadPullRequestWatch");
        let can_start_watch = thread.as_ref().is_some_and(|t| {
            t.settled_at.is_none()
                && t.settled_override.as_deref() != Some("settled")
                && t.lineage.relationship_to_parent.as_deref() != Some("subagent")
        });
        let lines = lines(&links);
        let open_count = links
            .iter()
            .filter(|l| {
                l.get("snapshot").is_none_or(Value::is_null)
                    || l.pointer("/snapshot/state").and_then(Value::as_str) == Some("open")
            })
            .count();
        let header: Vec<AnyElement> = if issues.is_empty() {
            Vec::new()
        } else {
            let mut header = vec![
                div()
                    .px_2()
                    .py_1()
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child(t_jsx("Issues"))
                    .into_any_element(),
            ];
            header.extend(issues.iter().map(|issue| self.render_issue(issue, now, cx)));
            if !links.is_empty() {
                header.push(
                    div()
                        .mt_2()
                        .border_t_1()
                        .border_color(theme.border.opacity(0.6))
                        .px_3()
                        .pt_2()
                        .pb_1()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Pull requests"))
                        .into_any_element(),
                );
            }
            header
        };
        let rows: Vec<AnyElement> = lines
            .iter()
            .map(|line| self.render_line(line, supports_watch, can_start_watch, now, cx))
            .collect();
        let mut summary = String::new();
        if !links.is_empty() {
            summary = t_with(
                "{openCount, plural, one {{openCount} open} other {{openCount} open}} · {linkCount, plural, one {{linkCount} linked} other {{linkCount} linked}}",
                &[("openCount", &localized(open_count)), ("linkCount", &localized(links.len()))],
            );
        }
        if let Some(synced) = latest_synced(&links) {
            summary.push_str(" · ");
            summary.push_str(&t_text("synced {1}", &[&ago(&synced, now)], None));
        }
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .id("linked-items-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(6.))
                    .children(header)
                    .children(rows),
            )
            .child(
                h_flex()
                    .flex_none()
                    .justify_between()
                    .border_t_1()
                    .border_color(theme.border.opacity(0.6))
                    .px_2()
                    .py(px(6.))
                    .tw_2xs()
                    .text_color(theme.muted_foreground)
                    .child(summary),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::lines;
    use serde_json::{Value, json};

    fn link(number: u64, head: &str, base: &str, updated: &str) -> Value {
        json!({"host": "github.com", "repository": "t3/app", "number": number, "url": format!("https://github.com/t3/app/pull/{number}"),
            "source": "agent", "linkedAt": "2026-01-01T00:00:00Z", "stack": null,
            "snapshot": {"state": "open", "title": format!("PR {number}"), "headBranch": head, "baseBranch": base, "isDraft": false, "updatedAt": updated, "syncedAt": updated}})
    }

    #[test]
    fn base_branch_chains_nest_and_the_newest_chain_leads() {
        let links = vec![
            link(1, "a", "main", "2026-01-02T00:00:00Z"),
            link(2, "b", "a", "2026-01-03T00:00:00Z"),
            link(3, "c", "main", "2026-01-05T00:00:00Z"),
        ];
        let lines = lines(&links);
        type Shape = (u64, usize, Option<(bool, usize)>);
        let shape: Vec<Shape> = lines
            .iter()
            .map(|l| (l.link["number"].as_u64().unwrap(), l.depth, l.stack))
            .collect();
        assert_eq!(
            shape,
            [(3, 0, None), (1, 0, Some((false, 2))), (2, 1, None)]
        );
    }
}
