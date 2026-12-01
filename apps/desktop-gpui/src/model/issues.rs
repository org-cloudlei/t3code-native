//! The issues page's data and list logic, for the one environment this client serves: the list
//! slice of `packages/contracts/src/issue.ts`, `client-runtime/src/issueList.ts`
//! (`groupIssues`, `issueTrackerKey`) and the web's `components/issue/issueListPreferences.ts`.

use super::decode_list;
use super::pull_requests::{Actor, Label};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

pub const PAGE_SIZE: u64 = 50;
const TEXT_MAX: usize = 200;
const LABELS_MAX: usize = 20;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueState {
    pub category: String,
    pub name: String,
    #[serde(default)]
    pub close_reason: Option<String>,
}

/// `IssueListEntry`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub tracker: String,
    pub host: String,
    pub scope: String,
    pub key: String,
    pub display_key: String,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub author: Option<Actor>,
    pub state: IssueState,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub assignees: Vec<Actor>,
    #[serde(default)]
    pub labels: Vec<Label>,
    #[serde(default)]
    pub comment_count: u64,
    pub project_id: String,
    #[serde(default)]
    pub project_title: String,
}

impl Entry {
    fn tracker_key(&self) -> String {
        format!("{} {}", self.tracker, self.host.to_lowercase())
    }
}

/// `IssueTrackerSummary`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tracker {
    pub tracker: String,
    pub host: String,
    #[serde(default)]
    pub project_count: u64,
    #[serde(default)]
    pub capabilities: Option<Value>,
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub detail: Option<String>,
}

impl Tracker {
    /// `issueTrackerKey`.
    pub fn key(&self) -> String {
        format!("{} {}", self.tracker, self.host.to_lowercase())
    }

    fn can(&self, capability: &str) -> bool {
        self.capabilities
            .as_ref()
            .and_then(|c| c.get(capability))
            .and_then(Value::as_bool)
            == Some(true)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectError {
    pub project_id: String,
    #[serde(default)]
    pub project_title: String,
    pub message: String,
}

/// `IssueListResult` with any "Load more" pages laid over it (`HeldIssuePage`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub trackers: Vec<Tracker>,
    pub entries: Vec<Entry>,
    pub errors: Vec<ProjectError>,
    pub next_cursors: Map<String, Value>,
    /// The scopes the listing covers, for the filter pickers (`IssueScopeRef`).
    pub scopes: Option<Vec<Value>>,
    pub more_failure: Option<String>,
}

impl Page {
    pub fn parse(value: &Value) -> Self {
        Self {
            trackers: decode_list(value.get("trackers")),
            entries: decode_list(value.get("entries")),
            errors: decode_list(value.get("errors")),
            next_cursors: value
                .get("nextCursors")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            scopes: value.get("scopes").and_then(Value::as_array).cloned(),
            more_failure: None,
        }
    }

    /// `issueCursorsForHost`.
    pub fn cursors_for_host(&self, host: &str) -> Map<String, Value> {
        self.next_cursors
            .iter()
            .filter(|(key, _)| key.starts_with(&format!("{host} ")))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// `continueIssuePage`: the next slice of the asked scopes, laid over the rows held.
    pub fn continued(&self, next: Result<&Value, String>, asked: &Map<String, Value>) -> Self {
        let next = match next {
            Ok(value) => Page::parse(value),
            Err(failure) => {
                return Self {
                    more_failure: Some(failure),
                    ..self.clone()
                };
            }
        };
        let mut entries = self.entries.clone();
        let held: HashSet<String> = entries.iter().map(|e| e.url.clone()).collect();
        entries.extend(next.entries.into_iter().filter(|e| !held.contains(&e.url)));
        let mut errors = self.errors.clone();
        errors.extend(next.errors);
        let mut cursors: Map<String, Value> = self
            .next_cursors
            .iter()
            .filter(|(key, _)| !asked.contains_key(*key))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        cursors.extend(next.next_cursors);
        Self {
            trackers: self.trackers.clone(),
            entries,
            errors,
            next_cursors: cursors,
            scopes: self.scopes.clone(),
            more_failure: None,
        }
    }
}

/// `IssueListPreferences`: `who`, `status`, `label`, `order` rather than the pull request page's
/// key names, as the web spells them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListPrefs {
    pub who: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_projects: Option<Vec<(String, String)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
}

impl Default for ListPrefs {
    fn default() -> Self {
        Self {
            who: "all".into(),
            status: "open".into(),
            hide_projects: None,
            host: None,
            q: None,
            label: None,
            assignee: None,
            order: None,
        }
    }
}

fn bounded(value: &str) -> String {
    value.chars().take(TEXT_MAX).collect()
}

impl ListPrefs {
    /// `issueListPreferences`.
    pub fn normalized(&self) -> Self {
        let text = |v: &Option<String>| v.as_deref().filter(|v| !v.is_empty()).map(bounded);
        Self {
            who: if ["all", "assigned", "authored", "mentioned"].contains(&self.who.as_str()) {
                self.who.clone()
            } else {
                "all".into()
            },
            status: if ["all", "open", "closed"].contains(&self.status.as_str()) {
                self.status.clone()
            } else {
                "open".into()
            },
            hide_projects: self.hide_projects.clone().filter(|h| !h.is_empty()),
            host: text(&self.host),
            q: text(&self.q),
            label: self
                .label
                .as_ref()
                .filter(|l| !l.is_empty())
                .map(|l| l.iter().take(LABELS_MAX).map(|n| bounded(n)).collect()),
            assignee: text(&self.assignee),
            order: self.order.clone().filter(|o| o == "created"),
        }
    }

    /// `issueViewMatches`.
    pub fn same_view(&self, other: &Self) -> bool {
        let key = |prefs: &Self| {
            let mut prefs = prefs.normalized();
            if let Some(labels) = prefs.label.as_mut() {
                labels.sort();
            }
            if let Some(hidden) = prefs.hide_projects.as_mut() {
                hidden.sort();
            }
            prefs
        };
        key(self) == key(other)
    }

    pub fn hidden(&self, project_id: &str) -> bool {
        self.hide_projects
            .iter()
            .flatten()
            .any(|(_, id)| id == project_id)
    }

    /// `issues.list`'s input; `query` is the debounced text.
    pub fn list_input(&self, query: &str, hidden: &[String]) -> Value {
        let mut input = json!({
            "state": self.status,
            "involvement": self.who,
            "limit": PAGE_SIZE,
        });
        if let Some(host) = &self.host {
            input["host"] = json!(host);
        }
        if !query.is_empty() {
            input["query"] = json!(query);
        }
        if let Some(labels) = self.label.as_ref().filter(|l| !l.is_empty()) {
            input["labels"] = json!(labels);
        }
        if let Some(assignee) = &self.assignee {
            input["assignee"] = json!(assignee);
        }
        if let Some(order) = &self.order {
            input["sort"] = json!(order);
        }
        if !hidden.is_empty() {
            input["excludeProjectIds"] = json!(hidden);
        }
        input
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub tracker: Tracker,
    pub rows: Vec<Entry>,
    pub errors: Vec<ProjectError>,
    /// Whether this tracker's scopes carry on past the rows shown.
    pub more: bool,
}

fn parse_time(iso: &str) -> i64 {
    super::timestamp_ms(Some(iso)).unwrap_or(0)
}

/// `groupIssues`: rows per tracker account, so a tracker that cannot be read says so where its
/// rows would be. A tracker that cannot search is narrowed here instead.
pub fn group(page: &Page, query: &str, sort: &str, hidden: &dyn Fn(&str) -> bool, chosen_host: Option<&str>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let chosen = chosen_host.map(str::to_lowercase);
    for tracker in &page.trackers {
        if chosen.as_deref().is_some_and(|h| tracker.host.to_lowercase() != h) {
            continue;
        }
        let key = tracker.key();
        let more = page
            .next_cursors
            .keys()
            .any(|c| c.starts_with(&format!("{} ", tracker.host)));
        match groups.iter_mut().find(|g| g.tracker.key() == key) {
            Some(group) => {
                if !group.tracker.configured && tracker.configured {
                    group.tracker = tracker.clone();
                }
                group.more |= more;
            }
            None => groups.push(Group {
                tracker: tracker.clone(),
                rows: Vec::new(),
                errors: Vec::new(),
                more,
            }),
        }
    }
    let needle = query.to_lowercase();
    let mut listed = HashSet::new();
    for entry in &page.entries {
        if hidden(&entry.project_id) {
            continue;
        }
        let key = entry.tracker_key();
        let Some(group) = groups.iter_mut().find(|g| g.tracker.key() == key) else {
            continue;
        };
        if !needle.is_empty()
            && !group.tracker.can("search")
            && !entry.title.to_lowercase().contains(&needle)
            && !entry.display_key.to_lowercase().contains(&needle)
        {
            continue;
        }
        if !listed.insert(entry.url.clone()) {
            continue;
        }
        group.rows.push(entry.clone());
    }
    for error in &page.errors {
        if hidden(&error.project_id) {
            continue;
        }
        if let Some(group) = groups.first_mut() {
            group.errors.push(error.clone());
        }
    }
    for group in &mut groups {
        group.rows.sort_by(|l, r| {
            let date = |e: &Entry| {
                parse_time(if sort == "created" {
                    &e.created_at
                } else {
                    &e.updated_at
                })
            };
            date(r).cmp(&date(l))
        });
    }
    groups.sort_by_key(|g| g.tracker.key());
    groups
}

/// `issueTrackerPresentation`'s provider name: a git host's tracker is named after the host,
/// a standalone tracker after its kind.
pub fn tracker_name(tracker: &str) -> &str {
    match tracker {
        "linear" => "Linear",
        "jira" => "Jira",
        other => super::pull_requests::provider_name(other),
    }
}

/// `hostOptionsFor`: one choice per host, the readable tracker kept where a host has several.
/// `issueTrackerDetailText`: the server's fixed sentence in the active language; any other
/// tracker's own English stays as it came.
pub fn tracker_detail_text(detail: &str) -> String {
    const KNOWN: [&str; 1] = ["Issues cannot be browsed for this host yet."];
    if KNOWN.contains(&detail) {
        crate::i18n::t(detail)
    } else {
        detail.to_owned()
    }
}

pub fn host_options(trackers: &[Tracker], chosen: Option<&str>) -> Vec<(String, String, Option<String>, String)> {
    let mut ordered = trackers.to_vec();
    ordered.sort_by_key(|t| t.key());
    let mut hosts: Vec<Tracker> = Vec::new();
    for tracker in ordered {
        match hosts.iter_mut().find(|h| h.host == tracker.host) {
            Some(held) if !held.configured && tracker.configured => *held = tracker,
            Some(_) => {}
            None => hosts.push(tracker),
        }
    }
    let mut options = vec![("".to_owned(), crate::i18n::t_ctx("All", "issue filter"), None, String::new())];
    if let Some(chosen) = chosen.filter(|c| !hosts.iter().any(|h| h.host == *c)) {
        options.push((chosen.to_owned(), chosen.to_owned(), None, String::new()));
    }
    let many = hosts.len() > 1;
    for tracker in &hosts {
        let name = tracker_name(&tracker.tracker);
        let label = if many && name == tracker.host {
            tracker.host.clone()
        } else {
            format!("{name} ({})", tracker.host)
        };
        let unavailable = (!tracker.configured).then(|| {
            tracker
                .detail
                .as_deref()
                .map_or_else(|| crate::i18n::t("Unavailable"), tracker_detail_text)
        });
        options.push((tracker.host.clone(), label, unavailable, tracker.tracker.clone()));
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Page {
        Page::parse(&json!({
            "viewers": {},
            "trackers": [
                {"tracker": "github", "host": "github.com", "projectCount": 2,
                 "capabilities": {"search": true}, "configured": true, "detail": null},
                {"tracker": "linear", "host": "linear.app", "projectCount": 1,
                 "capabilities": null, "configured": false, "detail": "Sign in to Linear"},
            ],
            "entries": [
                {"tracker": "github", "host": "github.com", "scope": "o/r", "key": "1",
                 "displayKey": "#1", "title": "Old", "url": "u1", "author": null,
                 "state": {"category": "open", "name": "Open"},
                 "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z",
                 "closedAt": null, "assignees": [], "labels": [], "commentCount": 0,
                 "projectId": "p1", "projectTitle": "P1"},
                {"tracker": "github", "host": "github.com", "scope": "o/r", "key": "2",
                 "displayKey": "#2", "title": "New", "url": "u2", "author": null,
                 "state": {"category": "open", "name": "Open"},
                 "createdAt": "2026-01-02T00:00:00Z", "updatedAt": "2026-01-02T00:00:00Z",
                 "closedAt": null, "assignees": [], "labels": [], "commentCount": 3,
                 "projectId": "p2", "projectTitle": "P2"},
            ],
            "errors": [],
            "nextCursors": {"github.com o/r": "c1"},
        }))
    }

    #[test]
    fn issues_group_by_tracker_newest_first() {
        let groups = group(&page(), "", "updated", &|_| false, None);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].tracker.tracker, "github");
        assert_eq!(groups[0].rows[0].key, "2");
        assert!(groups[0].more);
        assert!(!groups[1].tracker.configured);
        let hidden = group(&page(), "", "updated", &|p| p == "p2", Some("github.com"));
        assert_eq!(hidden.len(), 1);
        assert_eq!(hidden[0].rows.len(), 1);
    }

    #[test]
    fn load_more_lays_the_next_slice_over_the_rows() {
        let held = page();
        let asked = held.cursors_for_host("github.com");
        assert_eq!(asked.len(), 1);
        let next = json!({"trackers": [], "entries": [], "errors": [], "nextCursors": {}});
        let more = held.continued(Ok(&next), &asked);
        assert!(more.next_cursors.is_empty());
        assert_eq!(more.entries.len(), 2);
        let failed = held.continued(Err("boom".into()), &asked);
        assert_eq!(failed.more_failure.as_deref(), Some("boom"));
    }

    #[test]
    fn host_choices_name_the_tracker() {
        let options = host_options(&page().trackers, None);
        assert_eq!(options[0].1, "All");
        assert_eq!(options[1].1, "GitHub (github.com)");
        assert_eq!(options[2].2.as_deref(), Some("Sign in to Linear"));
    }
}
