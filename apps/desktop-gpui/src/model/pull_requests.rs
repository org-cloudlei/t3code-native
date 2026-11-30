//! The pull requests page's data and list logic, for the one environment this client serves:
//! the list slice of `packages/contracts/src/pullRequest.ts`, `client-runtime/src/pullRequestQuery.ts`
//! and the web's `components/pullRequest/pullRequestList.logic.ts`, `pullRequestListGroups.logic.ts`
//! and `pullRequestListPreferences.ts`.

use super::{decode_list, timestamp_ms};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

/// One page from the host and no more: providers probe one row past the page, and GitHub serves
/// a hundred per request, so 99 costs one round trip.
pub const PAGE_SIZE: u64 = 99;
pub const MAX_PAGE_SIZE: u64 = 500;
const TEXT_MAX: usize = 200;
const LABELS_MAX: usize = 10;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    pub login: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Label {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct StackMembership {
    pub number: u64,
    pub position: u64,
    pub size: u64,
}

/// `PullRequestListEntry`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    #[serde(default)]
    pub stack: Option<StackMembership>,
    pub provider: String,
    pub host: String,
    pub project_id: String,
    #[serde(default)]
    pub project_title: String,
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub author: Option<Actor>,
    #[serde(default)]
    pub head_branch: String,
    #[serde(default)]
    pub base_branch: String,
    pub state: String,
    #[serde(default)]
    pub is_draft: bool,
    #[serde(default)]
    pub mergeability: String,
    /// Zero until `pullRequests.listStats` answers; GitHub listings omit counts.
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub viewer_review_requested: bool,
    #[serde(default)]
    pub labels: Vec<Label>,
    #[serde(default)]
    pub review_decision: Option<String>,
    #[serde(default)]
    pub checks_state: Option<String>,
    #[serde(default)]
    pub visibility: Option<String>,
}

impl Entry {
    /// `pullRequestEntryKey` without the environment, which is always this one.
    pub fn key(&self) -> String {
        format!("{}:{}#{}", self.host, self.repository, self.number)
    }

    fn author_login(&self) -> &str {
        self.author.as_ref().map_or("", |a| a.login.as_str())
    }
}

/// `PullRequestProviderSummary`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostSummary {
    pub host: String,
    pub kind: String,
    #[serde(default)]
    pub searches_on_host: bool,
    #[serde(default)]
    pub actions: Option<Vec<String>>,
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectError {
    pub project_id: String,
    #[serde(default)]
    pub project_title: String,
    pub message: String,
}

/// `PullRequestListResult`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListResult {
    pub viewers: HashMap<String, String>,
    pub providers: Vec<HostSummary>,
    pub entries: Vec<Entry>,
    pub errors: Vec<ProjectError>,
    pub truncated: bool,
    pub next_cursors: Map<String, Value>,
}

impl ListResult {
    pub fn parse(value: &Value) -> Self {
        let mut entries: Vec<Entry> = decode_list(value.get("entries"));
        entries.sort_by(compare_recency);
        Self {
            viewers: value
                .get("viewers")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default(),
            providers: decode_list(value.get("providers")),
            entries,
            errors: decode_list(value.get("errors")),
            truncated: value.get("truncated").and_then(Value::as_bool) == Some(true),
            next_cursors: value
                .get("nextCursors")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
        }
    }

    pub fn viewer(&self, host: &str) -> Option<String> {
        normalize(self.viewers.get(host).map(String::as_str))
    }
}

fn normalize(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim().to_lowercase();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn bounded(value: &str) -> String {
    value.chars().take(TEXT_MAX).collect()
}

/// `PullRequestListPreferences`, as the page's URL search and `t3.pullRequests.preferences`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListPrefs {
    pub involvement: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
}

impl Default for ListPrefs {
    fn default() -> Self {
        Self {
            involvement: "all".into(),
            state: "open".into(),
            project_id: None,
            host: None,
            q: None,
            draft: None,
            review: None,
            checks: None,
            author: None,
            labels: None,
            sort: None,
        }
    }
}

fn one_of(value: Option<&String>, allowed: &[&str]) -> Option<String> {
    value.filter(|v| allowed.contains(&v.as_str())).cloned()
}

impl ListPrefs {
    /// `pullRequestListPreferences`: what a view and the stored scope keep, with defaults dropped.
    pub fn normalized(&self) -> Self {
        let text = |value: &Option<String>| {
            value
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(bounded)
        };
        Self {
            involvement: one_of(Some(&self.involvement), &["all", "reviewing", "authored"])
                .unwrap_or_else(|| "all".into()),
            state: one_of(Some(&self.state), &["all", "open", "closed", "merged"])
                .unwrap_or_else(|| "open".into()),
            project_id: self.project_id.clone().filter(|v| !v.is_empty()),
            host: text(&self.host),
            q: text(&self.q),
            draft: one_of(self.draft.as_ref(), &["only", "hide"]),
            review: one_of(
                self.review.as_ref(),
                &["approved", "changes-requested", "review-required", "none"],
            ),
            checks: one_of(self.checks.as_ref(), &["passing", "failing"]),
            author: text(&self.author),
            labels: self
                .labels
                .as_ref()
                .filter(|labels| !labels.is_empty())
                .map(|labels| labels.iter().take(LABELS_MAX).map(|l| bounded(l)).collect()),
            sort: one_of(
                self.sort.as_ref(),
                &["blocked", "updated", "newest", "oldest", "largest", "smallest"],
            ),
        }
    }

    pub fn sort(&self) -> &str {
        self.sort.as_deref().unwrap_or("ready")
    }

    /// `pullRequestViewMatches`: label order does not tell views apart.
    pub fn same_view(&self, other: &Self) -> bool {
        let key = |prefs: &Self| {
            let mut prefs = prefs.normalized();
            if let Some(labels) = prefs.labels.as_mut() {
                labels.sort();
            }
            prefs
        };
        key(self) == key(other)
    }

    /// The menu's filters (`usePullRequestQueryFilters`' `menuFilters`).
    pub fn menu_filters(&self) -> Filters {
        Filters {
            draft: self.draft.clone(),
            review: self.review.clone(),
            checks: self.checks.clone(),
            author: self.author.clone(),
            labels: self
                .labels
                .as_ref()
                .map(|labels| labels.iter().map(|l| vec![l.clone()]).collect()),
            excluded_labels: None,
        }
    }

    pub fn query(&self) -> &str {
        self.q.as_deref().unwrap_or("").trim()
    }
}

/// `PullRequestListFilters`. `None` is an absent key, so a typed qualifier can override the
/// menu's value key by key as the web's object spread does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filters {
    pub draft: Option<String>,
    pub review: Option<String>,
    pub checks: Option<String>,
    pub labels: Option<Vec<Vec<String>>>,
    pub excluded_labels: Option<Vec<String>>,
    pub author: Option<String>,
}

impl Filters {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `{ ...self, ...over }`.
    pub fn overlaid(&self, over: &Filters) -> Filters {
        Filters {
            draft: over.draft.clone().or_else(|| self.draft.clone()),
            review: over.review.clone().or_else(|| self.review.clone()),
            checks: over.checks.clone().or_else(|| self.checks.clone()),
            labels: over.labels.clone().or_else(|| self.labels.clone()),
            excluded_labels: over
                .excluded_labels
                .clone()
                .or_else(|| self.excluded_labels.clone()),
            author: over.author.clone().or_else(|| self.author.clone()),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                out.insert(key.into(), value);
            }
        };
        put("draft", self.draft.clone().map(Value::from));
        put("review", self.review.clone().map(Value::from));
        put("checks", self.checks.clone().map(Value::from));
        put("labels", self.labels.as_ref().map(|l| json!(l)));
        put("excludedLabels", self.excluded_labels.as_ref().map(|l| json!(l)));
        put("author", self.author.clone().map(Value::from));
        Value::Object(out)
    }

    /// How many menu filters are on, for the Filters button's count.
    pub fn label_names(&self) -> Vec<String> {
        self.labels.iter().flatten().flatten().cloned().collect()
    }
}

/// One token of a query with its byte span (`QUERY_TOKEN`: runs of non-space characters and
/// closed quotes; a quote with no partner belongs to no token).
fn tokens(raw: &str) -> Vec<(usize, usize)> {
    let bytes = raw.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    let mut start: Option<usize> = None;
    while i < bytes.len() {
        let c = raw[i..].chars().next().unwrap_or(' ');
        let len = c.len_utf8();
        if c == '"' {
            if let Some(close) = raw[i + 1..].find('"') {
                start.get_or_insert(i);
                i += close + 2;
                continue;
            }
            if let Some(s) = start.take() {
                spans.push((s, i));
            }
            i += len;
            continue;
        }
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                spans.push((s, i));
            }
        } else {
            start.get_or_insert(i);
        }
        i += len;
    }
    if let Some(s) = start {
        spans.push((s, raw.len()));
    }
    spans
}

fn qualifier_value(raw: &str) -> String {
    raw.replace('"', "").trim().to_owned()
}

/// `splitQualifierList`: commas outside quotes separate names.
fn split_list(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in raw.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                current.push(c);
            }
            ',' if !quoted => parts.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    parts.push(current);
    parts
        .iter()
        .map(|p| qualifier_value(p))
        .filter(|p| !p.is_empty())
        .collect()
}

fn bounded_names(names: Vec<String>) -> Vec<String> {
    names
        .into_iter()
        .take(LABELS_MAX)
        .map(|n| bounded(&n).trim().to_owned())
        .filter(|n| !n.is_empty())
        .collect()
}

fn review_value(key: &str) -> Option<&'static str> {
    Some(match key {
        "approved" => "approved",
        "changes_requested" | "changes-requested" => "changes-requested",
        "required" | "review-required" => "review-required",
        "none" => "none",
        _ => return None,
    })
}

fn checks_value(key: &str) -> Option<&'static str> {
    Some(match key {
        "success" | "passing" => "passing",
        "failure" | "failing" => "failing",
        _ => return None,
    })
}

/// `parsePullRequestQuery`: the free text and the qualifiers (`label:`, `author:`, `draft:`,
/// `review:`, `checks:`/`status:`; any other `name:value` reads as a scoped label).
pub fn parse_query(raw: &str) -> (String, Filters) {
    let mut text: Vec<&str> = Vec::new();
    let mut labels: Vec<Vec<String>> = Vec::new();
    let mut excluded: Vec<String> = Vec::new();
    // `Err` once two different logins are named: the contract carries one.
    let mut author: Option<Result<String, ()>> = None;
    let mut filters = Filters::default();
    for (start, end) in tokens(raw) {
        let token = &raw[start..end];
        let qualifier = split_qualifier(token);
        let (negated, key, rest) = match &qualifier {
            Some((negated, key, rest)) => (*negated, key.to_lowercase(), *rest),
            None => (false, String::new(), ""),
        };
        let value = qualifier_value(rest);
        let key = if value.is_empty() { String::new() } else { key };
        match key.as_str() {
            "" => {}
            "label" => {
                let names = bounded_names(split_list(rest));
                if !names.is_empty() {
                    if negated {
                        excluded.extend(names);
                    } else {
                        labels.push(names);
                    }
                    continue;
                }
            }
            "author" if !negated => {
                let login: String = bounded(&value).trim().to_owned();
                let key = |l: &str| {
                    let lower = l.to_lowercase();
                    if lower == "@me" { "me".to_owned() } else { lower }
                };
                author = Some(match author {
                    None => Ok(login),
                    Some(Ok(held)) if key(&held) == key(&login) => Ok(held),
                    _ => Err(()),
                });
                continue;
            }
            "author" => {}
            "draft" => {
                let lower = value.to_lowercase();
                if lower == "true" || lower == "false" {
                    filters.draft =
                        Some(if (lower == "true") != negated { "only" } else { "hide" }.into());
                    continue;
                }
            }
            "review" => {
                if let Some(decision) = review_value(&value.to_lowercase()).filter(|_| !negated) {
                    filters.review = Some(decision.into());
                    continue;
                }
            }
            "status" | "checks" => {
                if let Some(state) = checks_value(&value.to_lowercase()).filter(|_| !negated) {
                    filters.checks = Some(state.into());
                    continue;
                }
            }
            // GitHub's own search qualifiers: the list sets scope and order itself.
            "is" | "archived" | "state" | "repo" | "org" | "user" | "sort" => continue,
            _ => {
                if !negated && key == "type" && value.to_lowercase() == "pr" {
                    continue;
                }
                if !value.starts_with('/') {
                    let (name, rest) = qualifier.map(|(_, k, r)| (k, r)).unwrap_or(("", ""));
                    let namespace = format!("{name}:");
                    let names: Vec<String> = split_list(&format!("{namespace}{rest}"))
                        .into_iter()
                        .enumerate()
                        .map(|(index, n)| {
                            if index == 0 || n.contains(':') {
                                n
                            } else {
                                format!("{namespace}{n}")
                            }
                        })
                        .enumerate()
                        .filter(|(index, n)| *index > 0 || *n != namespace)
                        .map(|(_, n)| n)
                        .collect();
                    let names = bounded_names(names);
                    if !names.is_empty() {
                        if negated {
                            excluded.extend(names);
                        } else {
                            labels.push(names);
                        }
                        continue;
                    }
                }
            }
        }
        text.push(token);
    }
    if !labels.is_empty() {
        labels.truncate(LABELS_MAX);
        filters.labels = Some(labels);
    }
    if !excluded.is_empty() {
        excluded.truncate(LABELS_MAX);
        filters.excluded_labels = Some(excluded);
    }
    if let Some(Ok(login)) = author {
        filters.author = Some(login);
    }
    (bounded(&text.join(" ")).trim().to_owned(), filters)
}

/// `/^(-?)([A-Za-z][A-Za-z0-9_-]*):(.*)$/`.
fn split_qualifier(token: &str) -> Option<(bool, &str, &str)> {
    let (negated, body) = match token.strip_prefix('-') {
        Some(body) => (true, body),
        None => (false, token),
    };
    let colon = body.find(':')?;
    let key = &body[..colon];
    let mut chars = key.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic()
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some((negated, key, &body[colon + 1..]))
}

/// `pullRequestMenuFilters`: a typed `draft:`/`review:`/`checks:` shows in the menu in place of
/// its own value.
pub fn menu_view(typed: &Filters, menu: &Filters) -> Filters {
    Filters {
        draft: typed.draft.clone().or_else(|| menu.draft.clone()),
        review: typed.review.clone().or_else(|| menu.review.clone()),
        checks: typed.checks.clone().or_else(|| menu.checks.clone()),
        ..menu.clone()
    }
}

/// `applyPullRequestFilterChange`: picking another menu value takes the matching typed qualifier
/// out of the query, where it would keep outranking the menu.
pub fn apply_filter_change(query: &str, menu: &Filters, next: &Filters) -> (String, Filters) {
    let (_, typed) = parse_query(query);
    let changed = |key: &str| match key {
        "draft" => next.draft != typed.draft.clone().or_else(|| menu.draft.clone()),
        "review" => next.review != typed.review.clone().or_else(|| menu.review.clone()),
        _ => next.checks != typed.checks.clone().or_else(|| menu.checks.clone()),
    };
    let present = |filters: &Filters, key: &str| match key {
        "draft" => filters.draft.is_some(),
        "review" => filters.review.is_some(),
        _ => filters.checks.is_some(),
    };
    let replaced: Vec<&str> = ["draft", "review", "checks"]
        .into_iter()
        .filter(|key| present(&typed, key) && changed(key))
        .collect();
    let query = if replaced.is_empty() {
        query.to_owned()
    } else {
        let mut rest = query.to_owned();
        for (start, end) in tokens(query).into_iter().rev() {
            let (_, filters) = parse_query(&query[start..end]);
            if replaced.iter().any(|key| present(&filters, key)) {
                let tail = rest[end..].trim_start().to_owned();
                rest = format!("{}{}", &rest[..start], tail);
            }
        }
        rest.trim().to_owned()
    };
    let filters = Filters {
        draft: if changed("draft") { next.draft.clone() } else { menu.draft.clone() },
        review: if changed("review") { next.review.clone() } else { menu.review.clone() },
        checks: if changed("checks") { next.checks.clone() } else { menu.checks.clone() },
        ..next.clone()
    };
    (query, filters)
}

/// `pullRequests.list`'s input for this page's scope.
pub fn list_input(prefs: &ListPrefs, text: &str, filters: &Filters, limit: u64) -> Value {
    let mut input = json!({
        "state": prefs.state,
        "involvement": prefs.involvement,
        "limit": limit,
    });
    if let Some(project) = &prefs.project_id {
        input["projectId"] = json!(project);
    }
    if let Some(host) = &prefs.host {
        input["host"] = json!(host);
    }
    if !filters.is_empty() {
        input["filters"] = filters.to_json();
    }
    if !text.is_empty() {
        input["query"] = json!(text);
    }
    input
}

pub fn compare_recency(left: &Entry, right: &Entry) -> std::cmp::Ordering {
    let l = timestamp_ms(Some(&left.updated_at));
    let r = timestamp_ms(Some(&right.updated_at));
    match (l, r) {
        (Some(l), Some(r)) => r.cmp(&l),
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// `matchesPullRequestQuery`.
pub fn matches_query(entry: &Entry, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    needle.is_empty()
        || format!(
            "#{} {} {} {} {}",
            entry.number,
            entry.title,
            entry.repository,
            entry.head_branch,
            entry.author_login()
        )
        .to_lowercase()
        .contains(&needle)
}

/// `resolvePullRequestAuthorFilter`: `me` and `@me` name the viewer.
fn resolve_author(author: &str, viewer: Option<&str>) -> String {
    let trimmed = author.trim();
    let me = trimmed.eq_ignore_ascii_case("me") || trimmed.eq_ignore_ascii_case("@me");
    match viewer.filter(|v| me && !v.trim().is_empty()) {
        Some(viewer) => viewer.to_owned(),
        None => trimmed.to_owned(),
    }
}

/// `matchesPullRequestFilters`.
pub fn matches_filters(entry: &Entry, filters: &Filters, viewer: Option<&str>) -> bool {
    let labels: Vec<String> = entry
        .labels
        .iter()
        .map(|l| l.name.trim().to_lowercase())
        .collect();
    let holds = |label: &str| labels.contains(&label.trim().to_lowercase());
    filters
        .draft
        .as_deref()
        .is_none_or(|d| entry.is_draft == (d == "only"))
        && filters.review.as_deref().is_none_or(|r| {
            if r == "none" {
                entry.review_decision.is_none()
            } else {
                entry.review_decision.as_deref() == Some(r)
            }
        })
        && filters
            .checks
            .as_deref()
            .is_none_or(|c| entry.checks_state.as_deref().is_none_or(|s| s == c))
        && filters
            .labels
            .as_ref()
            .is_none_or(|groups| groups.iter().all(|g| g.iter().any(|l| holds(l))))
        && filters
            .excluded_labels
            .as_ref()
            .is_none_or(|ex| !ex.iter().any(|l| holds(l)))
        && filters.author.as_deref().is_none_or(|a| {
            entry.author_login().to_lowercase() == resolve_author(a, viewer).to_lowercase()
        })
}

fn authored_by_viewer(entry: &Entry, viewer: Option<&str>) -> bool {
    viewer.is_some_and(|v| normalize(Some(entry.author_login())).as_deref() == Some(v))
}

/// `filterPullRequestsByInvolvement`.
pub fn filter_by_involvement(entries: Vec<Entry>, result: &ListResult, involvement: &str) -> Vec<Entry> {
    match involvement {
        "reviewing" => entries
            .into_iter()
            .filter(|e| e.viewer_review_requested)
            .collect(),
        "authored" => entries
            .into_iter()
            .filter(|e| authored_by_viewer(e, result.viewer(&e.host).as_deref()))
            .collect(),
        _ => entries,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupKey {
    Authored,
    ReviewRequested,
    Others,
}

impl GroupKey {
    pub fn label(self) -> &'static str {
        match self {
            Self::Authored => "Authored",
            Self::ReviewRequested => "Review requested",
            Self::Others => "Others",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub key: GroupKey,
    /// Empty when the list shows one involvement, which needs no header.
    pub label: &'static str,
    pub entries: Vec<Entry>,
}

/// `groupPullRequestsByInvolvement`.
pub fn group_by_involvement(entries: Vec<Entry>, result: &ListResult) -> Vec<Group> {
    let mut buckets: [(GroupKey, Vec<Entry>); 3] = [
        (GroupKey::Authored, Vec::new()),
        (GroupKey::ReviewRequested, Vec::new()),
        (GroupKey::Others, Vec::new()),
    ];
    for entry in entries {
        let index = if authored_by_viewer(&entry, result.viewer(&entry.host).as_deref()) {
            0
        } else if entry.viewer_review_requested {
            1
        } else {
            2
        };
        buckets[index].1.push(entry);
    }
    buckets
        .into_iter()
        .filter(|(_, entries)| !entries.is_empty())
        .map(|(key, entries)| Group {
            key,
            label: key.label(),
            entries,
        })
        .collect()
}

/// `scorePullRequestMatch`.
pub fn score_match(entry: &Entry, query: &str) -> i32 {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return 0;
    }
    if entry.number.to_string() == needle.trim_start_matches('#') {
        return 100;
    }
    let title = entry.title.to_lowercase();
    let terms: Vec<&str> = needle.split_whitespace().collect();
    if title == needle {
        90
    } else if title.contains(&needle) {
        80
    } else if terms.len() > 1 && terms.iter().all(|t| title.contains(t)) {
        70
    } else if entry.head_branch.to_lowercase().contains(&needle) {
        60
    } else if entry.author_login().to_lowercase().contains(&needle) {
        50
    } else if entry.repository.to_lowercase().contains(&needle) {
        40
    } else if terms.iter().any(|t| title.contains(t)) {
        30
    } else {
        10
    }
}

/// `rankPullRequestMatches`.
pub fn rank_matches(mut entries: Vec<Entry>, query: &str) -> Vec<Entry> {
    if query.trim().is_empty() {
        return entries;
    }
    entries.sort_by(|l, r| {
        score_match(r, query)
            .cmp(&score_match(l, query))
            .then_with(|| compare_recency(l, r))
    });
    entries
}

/// `pullRequestGroups` for one environment: the rows narrowed to the reader's involvement,
/// filters and text, in the groups the list shows. `answered_locally` is false while typed text
/// has not been sent yet, so hosts that search are narrowed here meanwhile.
pub fn groups(
    result: &ListResult,
    involvement: &str,
    local: &Filters,
    text: &str,
    answered_locally: bool,
) -> Vec<Group> {
    let searching: HashSet<&str> = result
        .providers
        .iter()
        .filter(|p| p.searches_on_host)
        .map(|p| p.host.as_str())
        .collect();
    let narrowed: Vec<Entry> = filter_by_involvement(result.entries.clone(), result, involvement)
        .into_iter()
        .filter(|e| local.is_empty() || matches_filters(e, local, result.viewer(&e.host).as_deref()))
        .collect();
    let entries = if text.is_empty() {
        let mut entries = narrowed;
        entries.sort_by(compare_recency);
        entries
    } else {
        narrowed
            .into_iter()
            .filter(|e| {
                (answered_locally && searching.contains(e.host.as_str())) || matches_query(e, text)
            })
            .collect()
    };
    if involvement != "all" {
        return vec![Group {
            key: GroupKey::Others,
            label: "",
            entries,
        }];
    }
    group_by_involvement(entries, result)
}

fn tier_ready(entry: &Entry) -> u8 {
    if entry.mergeability == "conflicting" {
        4
    } else if entry.state != "open" {
        3
    } else if entry.is_draft {
        2
    } else if entry.checks_state.as_deref() == Some("passing")
        && entry.review_decision.as_deref() == Some("approved")
    {
        0
    } else if entry.checks_state.as_deref() == Some("passing") {
        1
    } else {
        2
    }
}

fn tier_blocked_on_author(entry: &Entry) -> u8 {
    if entry.state != "open" {
        6
    } else if entry.mergeability == "conflicting" {
        0
    } else if entry.review_decision.as_deref() == Some("changes-requested") {
        1
    } else if entry.checks_state.as_deref() == Some("failing") {
        2
    } else if entry.is_draft {
        3
    } else if entry.checks_state.as_deref() == Some("passing")
        && entry.review_decision.as_deref() == Some("approved")
    {
        5
    } else {
        4
    }
}

fn size(entry: &Entry) -> i64 {
    (entry.additions + entry.deletions) as i64
}

fn measured(entry: &Entry) -> bool {
    size(entry) > 0
}

fn activity(entry: &Entry) -> i64 {
    timestamp_ms(Some(&entry.updated_at))
        .or_else(|| timestamp_ms(Some(&entry.created_at)))
        .unwrap_or(0)
}

/// `sortPullRequestGroups`.
pub fn sort_groups(groups: Vec<Group>, sort: &str, text: &str, involvement: &str) -> Vec<Group> {
    let searching = !text.trim().is_empty();
    groups
        .into_iter()
        .map(|mut group| {
            match sort {
                "ready" if !searching => group.entries.sort_by(|l, r| {
                    tier_ready(l)
                        .cmp(&tier_ready(r))
                        .then_with(|| measured(r).cmp(&measured(l)))
                        .then_with(|| size(l).cmp(&size(r)))
                        .then_with(|| compare_recency(l, r))
                }),
                "blocked" if !searching => {
                    let role = match group.key {
                        GroupKey::Others => involvement,
                        GroupKey::Authored => "authored",
                        GroupKey::ReviewRequested => "reviewing",
                    };
                    match role {
                        "authored" => group.entries.sort_by(|l, r| {
                            tier_blocked_on_author(l)
                                .cmp(&tier_blocked_on_author(r))
                                .then_with(|| compare_recency(l, r))
                        }),
                        "reviewing" => group.entries.sort_by(|l, r| {
                            (l.state != "open")
                                .cmp(&(r.state != "open"))
                                .then_with(|| compare_recency(l, r))
                        }),
                        _ => {}
                    }
                }
                "newest" | "oldest" => group.entries.sort_by(|l, r| {
                    let (lc, rc) = (
                        timestamp_ms(Some(&l.created_at)),
                        timestamp_ms(Some(&r.created_at)),
                    );
                    let dated = lc.unwrap_or(0).cmp(&rc.unwrap_or(0));
                    rc.is_some()
                        .cmp(&lc.is_some())
                        .then(if sort == "newest" { dated.reverse() } else { dated })
                        .then_with(|| activity(r).cmp(&activity(l)))
                }),
                "largest" | "smallest" => group.entries.sort_by(|l, r| {
                    let sized = size(l).cmp(&size(r));
                    measured(r)
                        .cmp(&measured(l))
                        .then(if sort == "largest" { sized.reverse() } else { sized })
                        .then_with(|| activity(r).cmp(&activity(l)))
                }),
                _ => {}
            }
            group
        })
        .collect()
}

/// `pullRequestLabelColor`: a six-digit hex, or nothing.
pub fn label_color(color: Option<&str>) -> Option<u32> {
    let hex = color?.trim().trim_start_matches('#');
    (hex.len() == 6)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuthorFacet {
    pub actor: Actor,
    pub count: usize,
    pub merged: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LabelFacet {
    pub name: String,
    pub color: Option<String>,
    pub count: usize,
}

/// `collectPullRequestListFacets`: the authors and labels the loaded rows carry.
pub fn facets(entries: &[Entry], state: &str) -> (Vec<AuthorFacet>, Vec<LabelFacet>) {
    let mut authors: Vec<(String, AuthorFacet)> = Vec::new();
    let mut labels: Vec<(String, LabelFacet)> = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        if !seen.insert(entry.key()) {
            continue;
        }
        let in_state = state == "all" || entry.state == state;
        if let Some(author) = &entry.author
            && let Some(key) = normalize(Some(&author.login))
        {
            match authors.iter_mut().find(|(k, _)| *k == key) {
                Some((_, facet)) => {
                    facet.count += usize::from(in_state);
                    facet.merged += usize::from(entry.state == "merged");
                }
                None => authors.push((
                    key,
                    AuthorFacet {
                        actor: author.clone(),
                        count: usize::from(in_state),
                        merged: usize::from(entry.state == "merged"),
                    },
                )),
            }
        }
        if !in_state {
            continue;
        }
        for label in &entry.labels {
            let Some(key) = normalize(Some(&label.name)) else {
                continue;
            };
            match labels.iter_mut().find(|(k, _)| *k == key) {
                Some((_, facet)) => facet.count += 1,
                None => labels.push((
                    key,
                    LabelFacet {
                        name: label.name.clone(),
                        color: label.color.clone(),
                        count: 1,
                    },
                )),
            }
        }
    }
    let mut authors: Vec<AuthorFacet> = authors
        .into_iter()
        .map(|(_, f)| f)
        .filter(|f| f.count > 0)
        .collect();
    authors.sort_by(|l, r| {
        r.merged
            .cmp(&l.merged)
            .then(r.count.cmp(&l.count))
            .then_with(|| l.actor.login.cmp(&r.actor.login))
    });
    let mut labels: Vec<LabelFacet> = labels.into_iter().map(|(_, f)| f).collect();
    labels.sort_by(|l, r| r.count.cmp(&l.count).then_with(|| l.name.cmp(&r.name)));
    (authors, labels)
}

/// The refs `pullRequests.listStats` still has to size (rows the listing sent without counts).
pub fn stats_refs(entries: &[Entry], known: &HashMap<String, (u64, u64)>) -> Vec<Value> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .filter(|e| e.additions == 0 && e.deletions == 0 && !known.contains_key(&e.key()))
        .filter(|e| seen.insert(e.key()))
        .take(500)
        .map(|e| {
            json!({
                "projectId": e.project_id,
                "host": e.host,
                "repository": e.repository,
                "number": e.number,
            })
        })
        .collect()
}

/// `pullRequests.listStats`' answer keyed like `Entry::key`. A stat without a host (older
/// servers) applies to every host's row of that repository and number.
pub fn parse_stats(value: &Value) -> Vec<(Option<String>, String, u64, u64, u64)> {
    value
        .get("stats")
        .and_then(Value::as_array)
        .map(|stats| {
            stats
                .iter()
                .filter_map(|s| {
                    Some((
                        s.get("host").and_then(Value::as_str).map(str::to_owned),
                        s.get("repository")?.as_str()?.to_owned(),
                        s.get("number")?.as_u64()?,
                        s.get("additions")?.as_u64()?,
                        s.get("deletions")?.as_u64()?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `withDiffStat`.
pub fn with_stats(entry: &mut Entry, known: &HashMap<String, (u64, u64)>) {
    if entry.additions == 0
        && entry.deletions == 0
        && let Some((additions, deletions)) = known
            .get(&entry.key())
            .or_else(|| known.get(&format!("*:{}#{}", entry.repository, entry.number)))
    {
        entry.additions = *additions;
        entry.deletions = *deletions;
    }
}

/// `getSourceControlPresentationForKind(...).providerName`.
pub fn provider_name(kind: &str) -> &str {
    match kind {
        "github" => "GitHub",
        "gitlab" => "GitLab",
        "bitbucket" => "Bitbucket",
        "azure-devops" => "Azure DevOps",
        "forgejo" => "Forgejo",
        "gitcafe" => "GitCafe",
        _ => kind,
    }
}

/// `pullRequestHostLabel`: hosts of one kind are told apart by their name.
pub fn host_label(hosts: &[HostSummary], host: &HostSummary) -> String {
    if hosts.iter().filter(|h| h.kind == host.kind).count() > 1 {
        host.host.clone()
    } else {
        provider_name(&host.kind).to_owned()
    }
}

/// What "Nothing matches" quotes: at most 48 characters.
pub fn shown_query(query: &str) -> String {
    if query.chars().count() > 48 {
        format!("{}…", query.chars().take(48).collect::<String>().trim_end())
    } else {
        query.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(number: u64, title: &str, author: &str, updated: &str) -> Entry {
        serde_json::from_value(json!({
            "provider": "github", "host": "github.com", "projectId": "p", "projectTitle": "P",
            "repository": "o/r", "number": number, "title": title, "url": format!("u{number}"),
            "author": {"login": author, "name": null, "avatarUrl": null},
            "headBranch": "feat", "baseBranch": "main", "state": "open", "isDraft": false,
            "mergeability": "mergeable", "additions": 0, "deletions": 0,
            "createdAt": updated, "updatedAt": updated, "viewerReviewRequested": false,
            "labels": [],
        }))
        .unwrap()
    }

    #[test]
    fn query_qualifiers_split_from_text() {
        let (text, filters) =
            parse_query("fix crash label:bug,\"good first\" -label:wip author:@me draft:false review:approved is:open");
        assert_eq!(text, "fix crash");
        assert_eq!(
            filters.labels,
            Some(vec![vec!["bug".to_owned(), "good first".to_owned()]])
        );
        assert_eq!(filters.excluded_labels, Some(vec!["wip".to_owned()]));
        assert_eq!(filters.author.as_deref(), Some("@me"));
        assert_eq!(filters.draft.as_deref(), Some("hide"));
        assert_eq!(filters.review.as_deref(), Some("approved"));
        let (_, scoped) = parse_query("area:ui");
        assert_eq!(scoped.labels, Some(vec![vec!["area:ui".to_owned()]]));
        let (_, two) = parse_query("author:a author:b");
        assert_eq!(two.author, None);
    }

    #[test]
    fn a_menu_pick_replaces_the_typed_qualifier() {
        let menu = Filters::default();
        let next = Filters {
            draft: Some("only".into()),
            ..Filters::default()
        };
        let (query, filters) = apply_filter_change("draft:false bug", &menu, &next);
        assert_eq!(query, "bug");
        assert_eq!(filters.draft.as_deref(), Some("only"));
    }

    #[test]
    fn groups_put_the_viewers_pull_requests_first() {
        let mut result = ListResult {
            entries: vec![
                entry(1, "Theirs", "bob", "2026-01-02T00:00:00Z"),
                entry(2, "Mine", "Alice", "2026-01-01T00:00:00Z"),
            ],
            ..Default::default()
        };
        result.viewers.insert("github.com".into(), "alice".into());
        let groups = groups(&result, "all", &Filters::default(), "", true);
        assert_eq!(groups[0].key, GroupKey::Authored);
        assert_eq!(groups[0].entries[0].number, 2);
        assert_eq!(groups[1].key, GroupKey::Others);
        let authored = super::groups(&result, "authored", &Filters::default(), "", true);
        assert_eq!(authored.len(), 1);
        assert_eq!(authored[0].label, "");
        assert_eq!(authored[0].entries.len(), 1);
    }

    #[test]
    fn readiness_puts_approved_and_passing_first() {
        let mut ready = entry(1, "a", "x", "2026-01-01T00:00:00Z");
        ready.checks_state = Some("passing".into());
        ready.review_decision = Some("approved".into());
        let mut conflicting = entry(2, "b", "x", "2026-01-03T00:00:00Z");
        conflicting.mergeability = "conflicting".into();
        let plain = entry(3, "c", "x", "2026-01-02T00:00:00Z");
        let group = Group {
            key: GroupKey::Others,
            label: "",
            entries: vec![conflicting, plain, ready],
        };
        let sorted = sort_groups(vec![group], "ready", "", "all");
        let order: Vec<u64> = sorted[0].entries.iter().map(|e| e.number).collect();
        assert_eq!(order, [1, 3, 2]);
    }

    #[test]
    fn number_matches_rank_first() {
        let rows = vec![
            entry(7, "Add seven", "x", "2026-01-02T00:00:00Z"),
            entry(42, "Other", "x", "2026-01-01T00:00:00Z"),
        ];
        let ranked = rank_matches(rows, "#42");
        assert_eq!(ranked[0].number, 42);
    }

    #[test]
    fn prefs_drop_defaults_and_bad_values() {
        let prefs = ListPrefs {
            sort: Some("ready".into()),
            q: Some(String::new()),
            review: Some("bogus".into()),
            labels: Some(vec![]),
            ..ListPrefs::default()
        };
        assert_eq!(prefs.normalized(), ListPrefs::default());
        assert_eq!(label_color(Some("#A1b2C3")), Some(0xa1b2c3));
        assert_eq!(label_color(Some("abc")), None);
    }
}
