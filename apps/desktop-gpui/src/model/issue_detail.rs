//! One issue as its detail panel reads it: `IssueDetail` and `IssueRef` from
//! `packages/contracts/src/issue.ts`, and `client-runtime/src/issuePresentation.ts`
//! (`issueEventSentence`, `issueWriteAccess`).

use super::change_request::{Actor, Reaction};
use super::issues::IssueState;
use super::pull_requests::Label;
use serde::Deserialize;
use serde_json::{Value, json};

/// `IssueRef` without the environment.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reference {
    pub project_id: String,
    pub tracker: String,
    pub host: Option<String>,
    pub scope: String,
    pub key: String,
}

impl Reference {
    pub fn cache_key(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}",
            self.project_id,
            self.tracker,
            self.host.as_deref().unwrap_or("").to_lowercase(),
            self.scope.to_lowercase(),
            self.key
        )
    }

    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "projectId": self.project_id,
            "tracker": self.tracker,
            "scope": self.scope,
            "key": self.key,
        });
        if let Some(host) = &self.host {
            value["host"] = json!(host);
        }
        value
    }

    pub fn with(&self, extra: Value) -> Value {
        let mut value = self.to_json();
        if let (Some(target), Value::Object(extra)) = (value.as_object_mut(), extra) {
            target.extend(extra);
        }
        value
    }

    /// The tab's title: `#123` for a git host's number, else the tracker's own key.
    pub fn title(&self) -> String {
        if !self.key.is_empty() && self.key.chars().all(|c| c.is_ascii_digit()) {
            format!("#{}", self.key)
        } else {
            self.key.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub id: String,
    #[serde(default)]
    pub author: Option<Actor>,
    #[serde(default)]
    pub body: String,
    pub created_at: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub reactions: Option<Vec<Reaction>>,
    #[serde(default)]
    pub internal: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventReference {
    pub repository: String,
    pub number: u64,
    pub kind: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub actor: Option<Actor>,
    pub created_at: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub reference: Option<EventReference>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkedPullRequest {
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    #[serde(default)]
    pub is_draft: bool,
    #[serde(default)]
    pub closes_issue: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    pub edit: bool,
    pub comment: bool,
    pub labels: bool,
    pub assignees: bool,
    pub reactions: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Permissions {
    pub set_state: bool,
    pub comment: bool,
    pub edit: bool,
    pub labels: bool,
    pub assignees: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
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
    pub created_at: String,
    #[serde(default)]
    pub closed_at: Option<String>,
    #[serde(default)]
    pub assignees: Vec<Actor>,
    #[serde(default)]
    pub labels: Vec<Label>,
    #[serde(default)]
    pub comment_count: u64,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub writable: bool,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub viewer_permissions: Permissions,
    #[serde(default)]
    pub states: Vec<IssueState>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub reactions: Option<Vec<Reaction>>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    #[serde(default)]
    pub comments_cursor: Option<String>,
    #[serde(default)]
    pub events: Vec<Event>,
    #[serde(default)]
    pub linked_pull_requests: Vec<LinkedPullRequest>,
}

impl Detail {
    pub fn parse(value: &Value) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }

    /// `issueWriteAccess(...).states`: where the viewer may move it.
    pub fn other_states(&self) -> Vec<IssueState> {
        if !self.writable || !self.viewer_permissions.set_state {
            return Vec::new();
        }
        self.states
            .iter()
            .filter(|state| state.name != self.state.name)
            .cloned()
            .collect()
    }

    pub fn can_comment(&self) -> bool {
        self.writable && self.capabilities.comment && self.viewer_permissions.comment
    }

    /// The comments and events in one stream, oldest first.
    pub fn timeline(&self, older: &[Comment]) -> Vec<TimelineItem> {
        let mut items: Vec<TimelineItem> = older
            .iter()
            .chain(&self.comments)
            .cloned()
            .map(TimelineItem::Comment)
            .chain(self.events.iter().cloned().map(TimelineItem::Event))
            .collect();
        items.sort_by_key(|item| super::timestamp_ms(Some(item.at())).unwrap_or(0));
        items
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TimelineItem {
    Comment(Comment),
    Event(Event),
}

impl TimelineItem {
    pub fn at(&self) -> &str {
        match self {
            TimelineItem::Comment(c) => &c.created_at,
            TimelineItem::Event(e) => &e.created_at,
        }
    }
}

/// `issueStatePresentation`'s key: open, completed, or stopped some other way.
pub fn state_key(state: &IssueState) -> &'static str {
    if state.category == "open" {
        "open"
    } else if state.close_reason.as_deref().is_some_and(|r| r != "completed") {
        "not-planned"
    } else {
        "completed"
    }
}

fn close_reason_label(reason: &str) -> String {
    let words = reason.replace(['-', '_'], " ");
    let words = words.trim();
    let mut chars = words.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

/// `issueEventSentence`.
pub fn event_sentence(event: &Event) -> String {
    let detail = event.detail.as_deref();
    match (event.kind.as_str(), detail) {
        ("closed", Some(reason)) => {
            format!("closed this as {}", close_reason_label(reason).to_lowercase())
        }
        ("closed", None) => "closed this".into(),
        ("reopened", _) => "reopened this".into(),
        ("labeled", Some(label)) => format!("added the {label} label"),
        ("labeled", None) => "added a label".into(),
        ("unlabeled", Some(label)) => format!("removed the {label} label"),
        ("unlabeled", None) => "removed a label".into(),
        ("assigned", Some(person)) => format!("assigned {person}"),
        ("assigned", None) => "assigned someone".into(),
        ("unassigned", Some(person)) => format!("unassigned {person}"),
        ("unassigned", None) => "unassigned someone".into(),
        ("renamed", Some(title)) => format!("renamed this to “{title}”"),
        ("renamed", None) => "renamed this".into(),
        ("referenced", Some(source)) => format!("referenced this from {source}"),
        ("referenced", None) => "referenced this".into(),
        (_, Some(state)) => format!("moved this to {state}"),
        _ => "changed the state".into(),
    }
}

/// `issueTrackerPresentation(...).providerName`.
pub fn provider_name(tracker: &str) -> String {
    match tracker {
        "linear" => "Linear".into(),
        "jira" => "Jira".into(),
        other => super::pull_requests::provider_name(other).to_owned(),
    }
}

/// A linked issue of a thread (`ThreadIssueLink`) as the reference its panel reads.
pub fn link_reference(link: &Value) -> Option<Reference> {
    let text = |key: &str| link.get(key).and_then(Value::as_str).map(str::to_owned);
    Some(Reference {
        project_id: text("projectId")?,
        tracker: text("tracker")?,
        host: text("host").map(|h| h.to_lowercase()),
        scope: text("scope")?,
        key: text("key")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(category: &str, name: &str, reason: Option<&str>) -> IssueState {
        IssueState {
            category: category.into(),
            name: name.into(),
            close_reason: reason.map(str::to_owned),
        }
    }

    #[test]
    fn states_and_sentences_read_as_the_web_does() {
        assert_eq!(state_key(&state("open", "Open", None)), "open");
        assert_eq!(state_key(&state("closed", "Done", Some("completed"))), "completed");
        assert_eq!(state_key(&state("closed", "Closed", Some("not_planned"))), "not-planned");
        let event = |kind: &str, detail: Option<&str>| Event {
            id: "e".into(),
            kind: kind.into(),
            actor: None,
            created_at: "2026-11-01T00:00:00Z".into(),
            detail: detail.map(str::to_owned),
            reference: None,
        };
        assert_eq!(event_sentence(&event("closed", Some("not_planned"))), "closed this as not planned");
        assert_eq!(event_sentence(&event("labeled", Some("bug"))), "added the bug label");
        assert_eq!(event_sentence(&event("state-changed", Some("In Review"))), "moved this to In Review");
    }

    #[test]
    fn detail_decodes_and_merges_comments_with_events() {
        let detail = Detail::parse(&json!({
            "tracker": "github", "host": "github.com", "scope": "o/r", "key": "12", "displayKey": "#12",
            "title": "Bug", "url": "https://github.com/o/r/issues/12", "author": null,
            "state": {"category": "open", "name": "Open"}, "createdAt": "2026-11-01T00:00:00Z",
            "updatedAt": "2026-11-02T00:00:00Z", "closedAt": null, "assignees": [], "labels": [],
            "commentCount": 1, "projectId": "p1", "projectTitle": "P", "writable": true,
            "capabilities": {"create": true, "edit": true, "comment": true, "labels": true, "assignees": true,
                "reactions": false, "templates": false, "linkedPullRequests": false, "events": true, "search": true},
            "viewerPermissions": {"setState": true, "comment": true, "edit": true, "labels": true, "assignees": true},
            "states": [{"category": "open", "name": "Open"}, {"category": "closed", "name": "Closed", "closeReason": "completed"}],
            "viewer": "ada", "body": "", "comments": [{"id": "c1", "author": null, "body": "hi", "createdAt": "2026-11-03T00:00:00Z", "url": null}],
            "commentsCursor": null, "events": [{"id": "e1", "kind": "labeled", "actor": null, "createdAt": "2026-11-02T00:00:00Z", "detail": "bug"}],
            "linkedPullRequests": []
        }))
        .unwrap();
        assert_eq!(detail.other_states().len(), 1);
        let items = detail.timeline(&[]);
        assert!(matches!(items[0], TimelineItem::Event(_)));
        assert!(matches!(items[1], TimelineItem::Comment(_)));
    }
}
