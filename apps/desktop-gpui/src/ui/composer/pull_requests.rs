//! `#` mentions: the pull requests `useComposerMenuItems.ts` offers, matched as
//! `packages/shared/src/composerPullRequestMatches.ts` does, and the chip a pick attaches
//! (`buildPullRequestReferenceContext`).

use super::ComposerView;
use super::search::{Trigger, TriggerKind};
use crate::model::change_request::{parse_change_request_url, state_key};
use crate::model::pr_review::{ReviewContext, Subject, pull_request_context};
use crate::model::pull_requests::{self as list, Entry, ListResult};
use crate::model::{ThreadShell, str_field, timestamp_ms};
use crate::state::Route;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// `COMPOSER_PULL_REQUEST_LIST_LIMIT` and `COMPOSER_PULL_REQUEST_RESULT_LIMIT`.
const LIST_LIMIT: u64 = 99;
const RESULT_LIMIT: usize = 12;
/// `useDebouncedValue(…, 180)` on the typed query.
const DEBOUNCE: Duration = Duration::from_millis(180);
/// `Atom.setIdleTTL(5 * 60_000)` on the list and detail reads.
const IDLE_TTL: Duration = Duration::from_secs(5 * 60);

/// `ComposerPullRequestMatch` with the metadata a pick carries.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub project_id: String,
    pub host: String,
    pub repository: String,
    pub number: u64,
    pub url: String,
    pub title: String,
    pub head_branch: String,
    pub base_branch: String,
    pub state: String,
    pub is_draft: bool,
    pub updated_at: String,
    pub provider: String,
}

impl Candidate {
    fn of_entry(entry: &Entry) -> Self {
        Self {
            project_id: entry.project_id.clone(),
            host: entry.host.clone(),
            repository: entry.repository.clone(),
            number: entry.number,
            url: entry.url.clone(),
            title: entry.title.clone(),
            head_branch: entry.head_branch.clone(),
            base_branch: entry.base_branch.clone(),
            state: entry.state.clone(),
            is_draft: entry.is_draft,
            updated_at: entry.updated_at.clone(),
            provider: entry.provider.clone(),
        }
    }

    /// A `pullRequests.detail` answer, keyed by its URL's host alone: the URL's repository
    /// path would not match the project's selector.
    fn of_detail(value: &Value) -> Option<Self> {
        let url = str_field(value, "url")?.to_owned();
        let host = parse_change_request_url(&url)
            .map(|link| link.host)
            .or_else(|| url::Url::parse(&url).ok()?.host_str().map(str::to_lowercase))
            .unwrap_or_else(|| "unknown".into());
        let text = |key| str_field(value, key).unwrap_or_default().to_owned();
        Some(Self {
            project_id: text("projectId"),
            host,
            repository: text("repository"),
            number: value.get("number").and_then(Value::as_u64)?,
            title: text("title"),
            head_branch: text("headBranch"),
            base_branch: text("baseBranch"),
            state: text("state"),
            is_draft: value.get("isDraft").and_then(Value::as_bool) == Some(true),
            updated_at: text("updatedAt"),
            provider: text("provider"),
            url,
        })
    }

    /// `threadPullRequestKeyOf`.
    pub fn key(&self) -> String {
        format!(
            "{}/{}#{}",
            self.host.trim().to_lowercase(),
            self.repository.trim().to_lowercase(),
            self.number
        )
    }

    /// `resolvePullRequestState`'s key: `open`, `draft`, `merged` or `closed`.
    pub fn state_key(&self) -> &'static str {
        state_key(&self.state, self.is_draft)
    }

    /// The menu row's description: the title, after the repository when it is another one.
    pub fn description(&self, repository: &str) -> String {
        if same_repository(&self.repository, repository) {
            self.title.clone()
        } else {
            format!("{} · {}", self.repository, self.title)
        }
    }

    /// `buildPullRequestReferenceContext`: the plain pull request chip a pick attaches.
    pub fn reference_context(&self) -> ReviewContext {
        let provider = if self.provider.is_empty() {
            parse_change_request_url(&self.url).map_or("github", |link| link.provider)
        } else {
            &self.provider
        };
        let subject = Subject {
            number: self.number,
            title: self.title.clone(),
            url: self.url.clone(),
            head_branch: self.head_branch.clone(),
            base_branch: self.base_branch.clone(),
            state: self.state.clone(),
            is_draft: self.is_draft,
            provider: provider.to_owned(),
        };
        ReviewContext {
            id: format!("pr-reference:{}", self.url),
            ..pull_request_context(&subject)
        }
    }

    fn updated_ms(&self) -> i64 {
        timestamp_ms(Some(&self.updated_at)).unwrap_or(0)
    }
}

fn same_repository(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// `composerPullRequestsFromLinks`: the thread's visible links that have synced a snapshot.
pub fn from_links(thread: &ThreadShell) -> Vec<Candidate> {
    thread
        .pull_requests
        .iter()
        .flatten()
        .filter(|link| str_field(link, "source") != Some("stack-dismissed"))
        .filter_map(|link| {
            let snapshot = link.get("snapshot").filter(|s| s.is_object())?;
            let text = |value: &Value, key| str_field(value, key).unwrap_or_default().to_owned();
            let url = text(link, "url");
            Some(Candidate {
                project_id: thread.project_id.clone(),
                host: text(link, "host"),
                repository: text(link, "repository"),
                number: link.get("number").and_then(Value::as_u64)?,
                title: text(snapshot, "title"),
                head_branch: text(snapshot, "headBranch"),
                base_branch: text(snapshot, "baseBranch"),
                state: text(snapshot, "state"),
                is_draft: snapshot.get("isDraft").and_then(Value::as_bool) == Some(true),
                updated_at: str_field(snapshot, "updatedAt")
                    .or_else(|| str_field(link, "linkedAt"))
                    .unwrap_or_default()
                    .to_owned(),
                provider: parse_change_request_url(&url)
                    .map(|l| l.provider.to_owned())
                    .unwrap_or_default(),
                url,
            })
        })
        .collect()
}

/// `filterComposerPullRequestMatches`: a numeric (or empty) query, the exact number first,
/// then the thread's links, then the newest.
pub fn filter_matches(
    entries: &[Candidate],
    linked: &[Candidate],
    project_id: &str,
    repository: &str,
    query: &str,
    limit: usize,
) -> Vec<Candidate> {
    // Numerically, so a zero-padded "0042" still finds #42.
    let number = (!query.is_empty() && query.chars().all(|c| c.is_ascii_digit()))
        .then(|| query.parse::<u64>().ok())
        .flatten();
    let exact = |c: &Candidate| Some(c.number) == number;
    let matches = |c: &Candidate| exact(c) || c.number.to_string().contains(query);
    let linked: Vec<&Candidate> = linked.iter().filter(|c| matches(c)).collect();
    let linked_keys: HashSet<String> = linked.iter().map(|c| c.key()).collect();
    let mut seen = HashSet::new();
    let mut unique: Vec<Candidate> = entries
        .iter()
        .filter(|c| {
            c.project_id == project_id && same_repository(&c.repository, repository) && matches(c)
        })
        .chain(linked)
        .filter(|c| seen.insert(c.key()))
        .cloned()
        .collect();
    unique.sort_by(|left, right| {
        exact(right)
            .cmp(&exact(left))
            .then_with(|| linked_keys.contains(&right.key()).cmp(&linked_keys.contains(&left.key())))
            .then_with(|| right.updated_ms().cmp(&left.updated_ms()))
    });
    unique.truncate(limit);
    unique
}

/// `withLinkedComposerPullRequestsFirst`: the thread's links that match a text query, ahead of
/// the searched ones.
pub fn linked_first(
    matches: Vec<Candidate>,
    linked: &[Candidate],
    query: &str,
    limit: usize,
) -> Vec<Candidate> {
    let by_key: HashMap<String, &Candidate> = matches.iter().map(|c| (c.key(), c)).collect();
    let words: Vec<String> = crate::ui::text::nfc(query).to_lowercase().split_whitespace().map(str::to_owned).collect();
    let first: Vec<Candidate> = linked
        .iter()
        .filter_map(|c| {
            if let Some(found) = by_key.get(&c.key()) {
                return Some((*found).clone());
            }
            let text = crate::ui::text::nfc(&format!("#{} {} {} {}", c.number, c.title, c.repository, c.head_branch))
                .to_lowercase();
            words.iter().all(|w| text.contains(w)).then(|| c.clone())
        })
        .collect();
    let first_keys: HashSet<String> = first.iter().map(Candidate::key).collect();
    first
        .into_iter()
        .chain(matches.into_iter().filter(|c| !first_keys.contains(&c.key())))
        .take(limit)
        .collect()
}

/// The text-query branch: the project's searched rows, narrowed here unless the host searched
/// them itself, ranked (`rankPullRequestMatches`).
fn searched(result: &ListResult, project_id: &str, repository: &str, query: &str) -> Vec<Candidate> {
    let rows: Vec<Entry> = result
        .entries
        .iter()
        .filter(|entry| {
            entry.project_id == project_id
                && same_repository(&entry.repository, repository)
                && (result
                    .providers
                    .iter()
                    .any(|p| p.host == entry.host && p.searches_on_host)
                    || list::matches_query(entry, query))
        })
        .cloned()
        .collect();
    list::rank_matches(rows, query)
        .iter()
        .map(Candidate::of_entry)
        .collect()
}

/// `sourceControlClients.repositorySelector`: how the project's host names its repository.
pub fn repository_selector(identity: &Value) -> Option<String> {
    let text = |key| str_field(identity, key).map(str::trim).filter(|s| !s.is_empty());
    let display = text("displayName");
    let owner_name = text("owner").zip(text("name")).map(|(o, n)| format!("{o}/{n}"));
    match text("provider") {
        Some("azure-devops") => {
            let segments = display.unwrap_or_default();
            let name = text("name").or_else(|| segments.split('/').rfind(|s| *s != "_git").filter(|s| !s.is_empty()))?;
            Some(percent_decode(name).unwrap_or_else(|| name.to_owned()))
        }
        Some("gitcafe") => {
            let path = display.map(str::to_owned).or(owner_name)?;
            let decoded: Option<Vec<String>> = path.split('/').map(percent_decode).collect();
            let decoded = decoded.filter(|s| !s.iter().any(|seg| seg.contains(char::is_whitespace) || seg.contains('/')))?;
            let joined = decoded.join("/");
            let joined = joined.strip_suffix(".git").unwrap_or(&joined);
            (!joined.is_empty()).then(|| joined.to_owned())
        }
        _ => display.map(str::to_owned).or(owner_name),
    }
}

/// `decodeURIComponent`; `None` for a malformed escape.
fn percent_decode(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = segment.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

enum Answer<T> {
    Pending { _task: Task<()> },
    Done { value: T, used: Instant },
}

impl<T> Answer<T> {
    fn done(&mut self) -> Option<&T> {
        match self {
            Answer::Done { value, used } => {
                *used = Instant::now();
                Some(value)
            }
            Answer::Pending { .. } => None,
        }
    }

    fn fresh(&self) -> bool {
        match self {
            Answer::Done { used, .. } => used.elapsed() < IDLE_TTL,
            Answer::Pending { .. } => true,
        }
    }
}

/// The reads `#` runs: `pullRequests.list` by project and settled text, `pullRequests.detail`
/// for a settled number the list lacks, and the query as of its debounce.
/// A list read by project and settled text, and a detail read by project, repository and number.
type ListKey = (String, Option<String>);
type DetailKey = (String, String, u64);

#[derive(Default)]
pub(super) struct Lookup {
    lists: HashMap<ListKey, Answer<Result<ListResult, ()>>>,
    details: HashMap<DetailKey, Answer<Option<Candidate>>>,
    settled: Option<String>,
    debounce: Option<(String, Task<()>)>,
}

/// What the `#` menu shows.
pub(super) struct Shown {
    pub items: Vec<(Candidate, String)>,
    pub loading: bool,
    pub empty: String,
}

impl ComposerView {
    /// The composer's project and its repository selector (`pullRequestProjectId` and
    /// `pullRequestRepository`).
    fn pull_request_scope(&self, cx: &App) -> (Option<String>, Option<String>) {
        let shell = &self.stores.shell.read(cx).shell;
        let project_id = match self.route(cx) {
            Route::Thread(id) => shell.thread(&id).map(|t| t.project_id.clone()),
            _ => self.draft_project(cx),
        };
        let repository = project_id
            .as_deref()
            .and_then(|id| shell.project(id))
            .and_then(|p| p.repository_identity.as_ref())
            .and_then(repository_selector);
        (project_id, repository)
    }

    /// `useComposerMenuItems` for `#`, scheduling the reads the query needs.
    pub(super) fn pull_request_items(&mut self, trigger: &Trigger, cx: &mut Context<Self>) -> Shown {
        let query = trigger.query.clone();
        let (project_id, repository) = self.pull_request_scope(cx);
        let (Some(project_id), Some(repository)) = (project_id, repository) else {
            return Shown {
                items: Vec::new(),
                loading: false,
                empty: crate::i18n::t("Pull requests are not available for this project."),
            };
        };
        let numeric = query.chars().all(|c| c.is_ascii_digit());
        let settled = query.is_empty() || self.pull_requests.settled.as_deref() == Some(&query);
        if !settled
            && self
                .pull_requests
                .debounce
                .as_ref()
                .is_none_or(|(waiting, _)| *waiting != query)
        {
            let waiting = query.clone();
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DEBOUNCE).await;
                let _ = this.update(cx, |this, cx| {
                    this.pull_requests.settled = this.pull_requests.debounce.take().map(|(q, _)| q);
                    this.refresh_menu(cx);
                });
            });
            self.pull_requests.debounce = Some((waiting, task));
        }
        let list_key = (project_id.clone(), (!numeric && settled).then(|| query.clone()));
        let wants_list = numeric || settled;
        if wants_list {
            self.ensure_list(&list_key, cx);
        }
        let linked: Vec<Candidate> = match self.route(cx) {
            Route::Thread(id) => self
                .stores
                .shell
                .read(cx)
                .shell
                .thread(&id)
                .map(from_links)
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let lookup = &mut self.pull_requests;
        let list = lookup.lists.get_mut(&list_key).filter(|_| wants_list);
        let list_pending = list.as_ref().is_some_and(|a| matches!(a, Answer::Pending { .. }));
        let list_result = list.and_then(Answer::done).cloned();
        let entries = list_result.as_ref().and_then(|r| r.as_ref().ok());
        let number = (numeric && settled && !query.is_empty())
            .then(|| query.parse::<u64>().ok().filter(|n| *n > 0))
            .flatten();
        let recent_has = number.is_some_and(|n| {
            entries.is_some_and(|r| {
                r.entries.iter().any(|e| {
                    e.project_id == project_id && same_repository(&e.repository, &repository) && e.number == n
                })
            })
        });
        let detail_key = number.filter(|_| !recent_has).map(|n| (project_id.clone(), repository.clone(), n));
        if let Some(key) = &detail_key {
            self.ensure_detail(key, cx);
        }
        let lookup = &mut self.pull_requests;
        let detail = detail_key.as_ref().and_then(|k| lookup.details.get_mut(k));
        let detail_pending = detail.as_ref().is_some_and(|a| matches!(a, Answer::Pending { .. }));
        let exact = detail.and_then(Answer::done).cloned().flatten();
        let matches = if numeric {
            let mut all: Vec<Candidate> = exact.into_iter().collect();
            all.extend(entries.iter().flat_map(|r| r.entries.iter().map(Candidate::of_entry)));
            filter_matches(&all, &linked, &project_id, &repository, &query, RESULT_LIMIT)
        } else {
            let found = entries
                .map(|r| searched(r, &project_id, &repository, &query))
                .unwrap_or_default();
            linked_first(found, &linked, &query, RESULT_LIMIT)
        };
        let failed = list_result.as_ref().is_some_and(|r| match r {
            Err(()) => true,
            Ok(result) => result.errors.iter().any(|e| e.project_id == project_id),
        });
        let empty = if failed {
            crate::i18n::t("Pull requests could not be read for this project.")
        } else if !query.is_empty() {
            crate::i18n::t_with("No pull request matches {query}.", &[("query", &query)])
        } else {
            crate::i18n::t("No pull requests found in this repository.")
        };
        Shown {
            items: matches
                .into_iter()
                .map(|c| {
                    let description = c.description(&repository);
                    (c, description)
                })
                .collect(),
            loading: list_pending || detail_pending || !settled,
            empty,
        }
    }

    fn ensure_list(&mut self, key: &ListKey, cx: &mut Context<Self>) {
        if self.pull_requests.lists.get(key).is_some_and(Answer::fresh) {
            return;
        }
        let mut input = json!({"state": "all", "projectId": key.0, "limit": LIST_LIMIT});
        if let Some(query) = &key.1 {
            input["query"] = json!(query.chars().take(200).collect::<String>());
        }
        let reply = self.stores.client.call_with_reply("pullRequests.list", input);
        let owned = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let value = match result {
                    Ok(Ok(value)) => Ok(ListResult::parse(&value)),
                    _ => Err(()),
                };
                this.pull_requests.lists.insert(owned, Answer::Done { value, used: Instant::now() });
                this.refresh_menu(cx);
            });
        });
        self.pull_requests.lists.insert(key.clone(), Answer::Pending { _task: task });
    }

    fn ensure_detail(&mut self, key: &DetailKey, cx: &mut Context<Self>) {
        if self.pull_requests.details.get(key).is_some_and(Answer::fresh) {
            return;
        }
        let input = json!({"projectId": key.0, "repository": key.1, "number": key.2});
        let reply = self.stores.client.call_with_reply("pullRequests.detail", input);
        let owned = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                let value = match result {
                    Ok(Ok(value)) => Candidate::of_detail(&value),
                    _ => None,
                };
                this.pull_requests.details.insert(owned, Answer::Done { value, used: Instant::now() });
                this.refresh_menu(cx);
            });
        });
        self.pull_requests.details.insert(key.clone(), Answer::Pending { _task: task });
    }

    /// A `#` pick: the chip's reference in place of the trigger, and its record in the draft.
    pub(super) fn insert_pull_request(
        &mut self,
        trigger: &Trigger,
        candidate: &Candidate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if trigger.kind != TriggerKind::PullRequest {
            return;
        }
        let context = candidate.reference_context();
        let record = context.record();
        let replacement = format!("{} ", context.reference());
        let text = self.input.read(cx).value().to_string();
        let end = super::search::replacement_end(&text, trigger.end, &replacement);
        let records = self.thread_contexts.entry(self.route_key.clone()).or_default();
        match records.iter_mut().find(|r| r.get("contextId") == record.get("contextId")) {
            Some(existing) => *existing = record,
            None => records.push(record),
        }
        self.replace_range(trigger.start, end, &replacement, window, cx);
    }

    /// Forgets the debounce when the `#` menu closes; answers stay for their idle time.
    pub(super) fn close_pull_requests(&mut self) {
        self.pull_requests.debounce = None;
        self.pull_requests.settled = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{Candidate, filter_matches, from_links, linked_first, repository_selector};
    use crate::model::ThreadShell;
    use serde_json::{Value, json};

    fn entry(number: u64, updated_at: &str) -> Candidate {
        Candidate {
            project_id: "p1".into(),
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number,
            url: format!("https://github.com/owner/repo/pull/{number}"),
            title: format!("PR {number}"),
            head_branch: "feature".into(),
            base_branch: "main".into(),
            state: "open".into(),
            is_draft: false,
            updated_at: updated_at.into(),
            provider: "github".into(),
        }
    }

    fn numbers(found: &[Candidate]) -> Vec<u64> {
        found.iter().map(|c| c.number).collect()
    }

    fn link(repository: &str, number: u64, host: &str, title: &str) -> Value {
        let url = if host == "gitlab.com" {
            format!("https://gitlab.com/{repository}/-/merge_requests/{number}")
        } else {
            format!("https://github.com/{repository}/pull/{number}")
        };
        json!({
            "host": host, "repository": repository, "number": number, "url": url,
            "source": "agent", "linkedAt": "2026-01-01T00:00:00.000Z",
            "snapshot": {
                "state": "open", "title": title, "headBranch": "feature", "baseBranch": "main",
                "isDraft": false, "updatedAt": "2026-01-02T00:00:00.000Z",
                "syncedAt": "2026-01-02T00:00:00.000Z"
            },
            "stack": null
        })
    }

    fn linked(links: Vec<Value>) -> Vec<Candidate> {
        let thread: ThreadShell = serde_json::from_value(json!({
            "id": "t1", "projectId": "p1", "title": "T", "status": "idle",
            "updatedAt": "2026-01-01T00:00:00Z", "pullRequests": links
        }))
        .unwrap();
        from_links(&thread)
    }

    #[test]
    fn ranks_the_exact_number_above_newer_substring_matches() {
        let entries = [entry(1234, "2026-01-03"), entry(123, "2026-01-01"), entry(1230, "2026-01-02")];
        let found = filter_matches(&entries, &[], "p1", "owner/repo", "123", 10);
        assert_eq!(numbers(&found), [123, 1234, 1230]);
    }

    #[test]
    fn orders_by_instant_across_utc_offsets() {
        let entries = [entry(401, "2026-10-25T02:50:00+02:00"), entry(499, "2026-10-25T02:10:00+01:00")];
        let found = filter_matches(&entries, &[], "p1", "owner/repo", "4", 1);
        assert_eq!(numbers(&found), [499]);
    }

    #[test]
    fn a_zero_padded_query_finds_its_exact_pull_request() {
        let entries = [entry(10042, "2026-01-03"), entry(42, "2026-01-01"), entry(420, "2026-01-04")];
        let found = filter_matches(&entries, &[], "p1", "owner/repo", "0042", 10);
        assert_eq!(numbers(&found), [42, 10042]);
    }

    #[test]
    fn a_linked_pull_request_from_another_repository_comes_first() {
        let mut other = entry(4, "2026-01-04");
        other.repository = "owner/other".into();
        let entries = [entry(4, "2026-01-03"), other];
        let links = linked(vec![link("owner/repo-b", 4, "github.com", "b")]);
        let found = filter_matches(&entries, &links, "p1", "owner/repo", "4", 10);
        let names: Vec<String> = found.iter().map(|c| format!("{}#{}", c.repository, c.number)).collect();
        assert_eq!(names, ["owner/repo-b#4", "owner/repo#4"]);
        let links = linked(vec![link("owner/repo-b", 42, "github.com", "b")]);
        let found = filter_matches(&[entry(42, "2026-01-03")], &links, "p1", "owner/repo", "0042", 10);
        let names: Vec<String> = found.iter().map(|c| format!("{}#{}", c.repository, c.number)).collect();
        assert_eq!(names, ["owner/repo-b#42", "owner/repo#42"]);
    }

    #[test]
    fn same_number_on_two_hosts_stays_two_rows() {
        let links = linked(vec![
            link("wireshark/wireshark", 1, "github.com", "a"),
            link("wireshark/wireshark", 1, "gitlab.com", "b"),
        ]);
        let found = filter_matches(&[], &links, "p1", "wireshark/wireshark", "1", 10);
        let urls: Vec<&str> = found.iter().map(|c| c.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://github.com/wireshark/wireshark/pull/1",
                "https://gitlab.com/wireshark/wireshark/-/merge_requests/1"
            ]
        );
        assert_eq!(found[1].provider, "gitlab");
    }

    #[test]
    fn a_listed_pull_request_the_thread_links_shows_once() {
        let links = linked(vec![link("Owner/Repo", 4, "github.com", "linked")]);
        let found = filter_matches(&[entry(4, "2026-01-03")], &links, "p1", "owner/repo", "", 10);
        assert_eq!(found, [entry(4, "2026-01-03")]);
    }

    #[test]
    fn linked_pull_requests_lead_a_text_search_before_and_after_it_returns() {
        let links = linked(vec![
            link("owner/repo", 7, "github.com", "Fix login"),
            link("owner/repo", 8, "github.com", "owner/repo 8"),
            link("owner/repo", 8, "gitlab.com", "Fix CI"),
        ]);
        assert_eq!(numbers(&linked_first(Vec::new(), &links, "fix", 10)), [7, 8]);
        let searched = linked_first(
            vec![entry(9, "2026-01-05"), entry(8, "2026-01-03")],
            &links,
            "fix",
            10,
        );
        assert_eq!(searched, [links[0].clone(), entry(8, "2026-01-03"), links[2].clone(), entry(9, "2026-01-05")]);
    }

    #[test]
    fn stack_dismissed_and_unsynced_links_are_not_offered() {
        let mut dismissed = link("owner/repo", 5, "github.com", "gone");
        dismissed["source"] = json!("stack-dismissed");
        let mut unsynced = link("owner/repo", 6, "github.com", "later");
        unsynced["snapshot"] = Value::Null;
        assert!(linked(vec![dismissed, unsynced]).is_empty());
    }

    #[test]
    fn a_pick_attaches_the_plain_pull_request_chip() {
        let context = entry(42, "2026-01-01").reference_context();
        assert_eq!(context.id, "pr-reference:https://github.com/owner/repo/pull/42");
        assert_eq!(context.label(), "#42");
        let record = context.record();
        assert_eq!(record["kind"], "review-comment");
        assert_eq!(record["pullRequest"]["number"], 42);
        assert_eq!(record["filePath"], "PR #42");
        assert!(context.reference().starts_with("[#42](t3-context://v1/review-comment/"));
        assert!(context.text.starts_with("The pull request is #42, titled `PR 42`"));
    }

    #[test]
    fn details_key_by_their_url_host() {
        let detail = json!({
            "provider": "gitlab", "projectId": "p1", "repository": "group/repo", "number": 3,
            "title": "T", "url": "https://gitlab.example.com/group/repo/-/merge_requests/3",
            "state": "merged", "isDraft": false, "headBranch": "a", "baseBranch": "b",
            "updatedAt": "2026-01-01T00:00:00Z"
        });
        let found = Candidate::of_detail(&detail).unwrap();
        assert_eq!(found.key(), "gitlab.example.com/group/repo#3");
        assert_eq!(found.state_key(), "merged");
    }

    #[test]
    fn repository_selectors_follow_the_host() {
        assert_eq!(repository_selector(&json!({"displayName": "o/r"})).as_deref(), Some("o/r"));
        assert_eq!(repository_selector(&json!({"owner": "o", "name": "r"})).as_deref(), Some("o/r"));
        assert_eq!(repository_selector(&json!({})), None);
        let azure = json!({"provider": "azure-devops", "displayName": "org/proj/_git/My%20Repo"});
        assert_eq!(repository_selector(&azure).as_deref(), Some("My Repo"));
        let cafe = json!({"provider": "gitcafe", "displayName": "team/app.git"});
        assert_eq!(repository_selector(&cafe).as_deref(), Some("team/app"));
    }
}
