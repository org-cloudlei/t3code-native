//! Server workflow runs as the clients read them: `packages/client-runtime/src/workflows.ts`,
//! the live list's merge (`applyWorkflowRunsUpdate` in `packages/contracts/src/workflow.ts`),
//! and the page's own rules (`components/workflows/workflowPane.logic.ts`,
//! `WorkflowDefinitionEditor.logic.ts`, `routes/_chat.workflows.tsx`).

use crate::i18n::{t, t_ctx, t_with};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Running,
    Waiting,
    Paused,
    Completed,
    Stopped,
    /// Ended by the workflow as not its to do. Lists leave these out unless asked.
    Skipped,
    Cancelled,
    #[serde(other)]
    Unknown,
}

/// A step's kind, and `Run` for the beat an invoked run stands in for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Step,
    Wait,
    Agent,
    Ask,
    Sleep,
    Queue,
    Run,
    #[serde(other)]
    Other,
}

impl Kind {
    /// A sleep, a wait or a queue is under way without working.
    pub fn idles(self) -> bool {
        matches!(self, Kind::Sleep | Kind::Wait | Kind::Queue)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepStatus {
    Running,
    Completed,
    Failed,
    #[serde(other)]
    Other,
}

/// `WorkflowRunSubject`: the one thing a run is about.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subject {
    pub kind: String,
    pub key: String,
    #[serde(default)]
    pub address: Value,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub run_id: String,
    pub workflow: String,
    #[serde(default)]
    pub title: String,
    pub status: RunStatus,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub result: Value,
    #[serde(default)]
    pub pauses: u32,
    #[serde(default)]
    pub retired: bool,
    #[serde(default)]
    pub resumes_at: Option<String>,
    #[serde(default)]
    pub parent_run_id: Option<String>,
    #[serde(default)]
    pub parent_step: Option<String>,
    #[serde(default)]
    pub subject: Option<Subject>,
    pub started_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub ended_at: Option<String>,
}

impl Run {
    pub fn ended(&self) -> bool {
        self.ended_at.is_some()
    }
}

/// The thread an agent step ran in; `environment_id` is the linked environment, `None` for the
/// run's own.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTarget {
    pub thread_id: String,
    #[serde(default)]
    pub environment_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub name: String,
    pub kind: Kind,
    pub status: StepStatus,
    #[serde(default = "one")]
    pub attempts: u32,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub environment_id: Option<String>,
    #[serde(default)]
    pub result: Value,
    #[serde(default)]
    pub said: Option<String>,
    #[serde(default)]
    pub ahead: Option<u32>,
    pub started_at: String,
    #[serde(default)]
    pub ended_at: Option<String>,
}

fn one() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub run_id: String,
    pub name: String,
    #[serde(default)]
    pub request: Value,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub asked_at: String,
    #[serde(default)]
    pub thread: Option<ThreadTarget>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Asks {
    pub kind: String,
    pub label: String,
}

/// `WorkflowSummary`: a workflow the server has registered, and what starts it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Summary {
    pub name: String,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub asks: Option<Vec<Asks>>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct DefinitionState {
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub problem: Option<String>,
}

/// `WorkflowRunsSnapshot`: recent runs, newest first, and the questions still open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub workflows: Vec<Summary>,
    pub runs: Vec<Run>,
    pub questions: Vec<Question>,
    pub definition: Option<DefinitionState>,
}

fn list<T: for<'de> Deserialize<'de>>(value: &Value, key: &str) -> Vec<T> {
    super::decode_list(value.get(key))
}

impl Snapshot {
    pub fn parse(value: &Value) -> Self {
        Self {
            workflows: list(value, "workflows"),
            runs: list(value, "runs"),
            questions: list(value, "questions"),
            definition: super::decode(value.get("definition")),
        }
    }
}

/// `applyWorkflowRunsUpdate`: the list once a `workflows.subscribe` frame is applied, in the
/// order the server lists runs (newest first) and questions (oldest first).
pub fn apply_update(snapshot: Option<&Snapshot>, update: &Value) -> Snapshot {
    if update.get("_tag").is_none() {
        return Snapshot::parse(update);
    }
    let base = snapshot.cloned().unwrap_or_default();
    let removed: Vec<String> = list(update, "removed");
    let closed: Vec<(String, String)> = update
        .get("closed")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some((
                entry.get("runId")?.as_str()?.to_owned(),
                entry.get("name")?.as_str()?.to_owned(),
            ))
        })
        .collect();
    let mut runs = merged(base.runs, list(update, "runs"), &removed, |run: &Run| {
        run.run_id.clone()
    });
    // Stable sorts, so entries of the same moment keep the order they were sent in.
    runs.sort_by(|left, right| right.started_at.cmp(&left.started_at));
    let question_key = |question: &Question| format!("{}\u{0}{}", question.run_id, question.name);
    let gone: Vec<String> = closed
        .iter()
        .map(|(run, name)| format!("{run}\u{0}{name}"))
        .collect();
    let mut questions = merged(
        base.questions,
        list(update, "questions"),
        &gone,
        question_key,
    );
    questions.sort_by(|left, right| left.asked_at.cmp(&right.asked_at));
    Snapshot {
        runs,
        questions,
        ..base
    }
}

/// `held` with `changed` put in place of their earlier versions and `gone` left out; changes new
/// to the list come first.
fn merged<A>(held: Vec<A>, changed: Vec<A>, gone: &[String], key: impl Fn(&A) -> String) -> Vec<A> {
    let mut order: Vec<String> = Vec::new();
    let mut fresh: HashMap<String, A> = HashMap::new();
    for entry in changed {
        let id = key(&entry);
        if fresh.insert(id.clone(), entry).is_none() {
            order.push(id);
        }
    }
    let gone: HashSet<&str> = gone.iter().map(String::as_str).collect();
    let mut kept = Vec::new();
    for entry in held {
        let id = key(&entry);
        if gone.contains(id.as_str()) {
            continue;
        }
        kept.push(fresh.remove(&id).unwrap_or(entry));
    }
    let mut out: Vec<A> = order
        .into_iter()
        .filter_map(|id| fresh.remove(&id))
        .collect();
    out.extend(kept);
    out
}

/// What a run's detail is read again on: the run's last change once it has ended; one under way
/// on any change of the list, since steps do not move a run's `updatedAt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefreshKey {
    List(u64),
    Updated(String),
}

pub fn run_refresh_key(snapshot: &Snapshot, revision: u64, run_id: &str) -> RefreshKey {
    match snapshot.runs.iter().find(|run| run.run_id == run_id) {
        Some(run) if run.ended() => RefreshKey::Updated(run.updated_at.clone()),
        _ => RefreshKey::List(revision),
    }
}

/// `WorkflowRunReference`: something a run touched.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reference {
    pub kind: String,
    pub key: String,
    #[serde(default)]
    pub address: Value,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: Option<String>,
    /// Absent on a run's subject, which says nothing of where it stands.
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub steps: Vec<String>,
    /// A run's subject, which says nothing of where it stands.
    #[serde(skip)]
    pub subject: bool,
}

impl Reference {
    pub fn of_subject(subject: &Subject) -> Self {
        Self {
            kind: subject.kind.clone(),
            key: subject.key.clone(),
            address: subject.address.clone(),
            title: subject.title.clone(),
            url: subject.url.clone(),
            state: None,
            steps: Vec::new(),
            subject: true,
        }
    }
}

/// `WorkflowRunDetail`: one run with its steps, in the order they started, and what it touched.
#[derive(Clone, Debug, PartialEq)]
pub struct Detail {
    pub run: Option<Run>,
    pub steps: Vec<Step>,
    pub references: Vec<Reference>,
}

impl Detail {
    pub fn parse(value: &Value) -> Self {
        Self {
            run: super::decode(value.get("run")),
            steps: list(value, "steps"),
            references: list(value, "references"),
        }
    }

    pub fn is_final(&self) -> bool {
        self.run.as_ref().is_some_and(Run::ended)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Problem {
    pub message: String,
    #[serde(default)]
    pub line: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DefinitionFile {
    pub name: String,
    #[serde(default)]
    pub source: String,
    /// Each as `name@version`.
    #[serde(default)]
    pub workflows: Vec<String>,
    #[serde(default)]
    pub problems: Vec<Problem>,
}

/// `WorkflowDefinitionFiles`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DefinitionFiles {
    pub directory: String,
    pub single: bool,
    pub files: Vec<DefinitionFile>,
    pub problems: Vec<Problem>,
    pub revision: u64,
}

impl DefinitionFiles {
    pub fn parse(value: &Value) -> Self {
        Self {
            directory: value
                .get("directory")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            single: value.get("single").and_then(Value::as_bool) == Some(true),
            files: list(value, "files"),
            problems: list(value, "problems"),
            revision: value.get("revision").and_then(Value::as_u64).unwrap_or(0),
        }
    }
}

/// `WorkflowDefinitionChangeResult`.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeResult {
    pub changed: bool,
    pub problems: Vec<Problem>,
}

impl ChangeResult {
    pub fn parse(value: &Value) -> Self {
        Self {
            changed: value.get("changed").and_then(Value::as_bool) == Some(true),
            problems: list(value, "problems"),
        }
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn is_web_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: String,
    /// What picking it does.
    pub description: Option<String>,
    /// The server refuses it without a reason.
    pub require_reason: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuestionLink {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuestionView {
    pub title: String,
    pub choices: Vec<Choice>,
    pub body: Option<String>,
    pub links: Vec<QuestionLink>,
}

/// `readWorkflowQuestion`: what a question shows. A part missing or of another shape is left out.
pub fn read_question(question: &Question) -> QuestionView {
    let request = &question.request;
    let field = |key: &str| request.as_object().and_then(|o| o.get(key));
    let details = field("choiceDetails").and_then(Value::as_array);
    let detail_of = |value: &str| {
        details.and_then(|all| {
            all.iter()
                .find(|d| d.get("value").and_then(Value::as_str) == Some(value))
        })
    };
    QuestionView {
        title: text(field("title")).unwrap_or_else(|| question.name.clone()),
        choices: field("choices")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|value| {
                let detail = detail_of(value);
                Choice {
                    value: value.to_owned(),
                    description: text(detail.and_then(|d| d.get("description"))),
                    require_reason: detail.and_then(|d| d.get("requireReason"))
                        == Some(&Value::Bool(true)),
                }
            })
            .collect(),
        body: text(
            field("data")
                .and_then(|d| d.as_object())
                .and_then(|d| d.get("body")),
        ),
        links: field("links")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|link| {
                let label = text(link.get("label"))?;
                let url = link.get("url")?.as_str()?;
                is_web_url(url).then(|| QuestionLink {
                    label,
                    url: url.to_owned(),
                })
            })
            .collect(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub run: Run,
    /// The runs it invoked, in the order they started.
    pub children: Vec<Node>,
    /// Questions open on this run.
    pub questions: Vec<Question>,
}

/// One workflow and the runs of it that nobody has to act on.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub name: String,
    /// What starts it, in words. `None` for a workflow the server no longer has registered.
    pub triggers: Option<Vec<String>>,
    pub active: Vec<Node>,
    pub finished: Vec<Node>,
    /// It has runs, and every one was invoked by a run of another workflow.
    pub invoked_only: bool,
    /// It has never run here, as far as the list goes back.
    pub never_ran: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Groups {
    /// Runs a person has to act on: a question open or paused, itself or below it.
    pub needs_you: Vec<Node>,
    /// Every workflow there is, busiest first, each with its other runs.
    pub workflows: Vec<Section>,
}

fn needs_person(node: &Node) -> bool {
    !node.questions.is_empty()
        || node.run.status == RunStatus::Paused
        || node.children.iter().any(needs_person)
}

/// `listedWorkflowRuns`: the runs a list shows, without those a workflow skipped as not its to
/// do unless asked for; a skipped run another invoked stays, as a step of that one.
pub fn listed_runs(runs: &[Run], show_skipped: bool) -> (Vec<Run>, usize) {
    let hidden = |run: &Run| run.status == RunStatus::Skipped && run.parent_run_id.is_none();
    let skipped = runs.iter().filter(|run| hidden(run)).count();
    let shown = runs
        .iter()
        .filter(|run| show_skipped || !hidden(run))
        .cloned()
        .collect();
    (shown, skipped)
}

/// `localeCompare` for names: case folded first.
fn name_order(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_lowercase()
        .cmp(&right.to_lowercase())
        .then_with(|| left.cmp(right))
}

/// `groupWorkflowRuns`: what waits on a person first, then each workflow with its runs. A run
/// another invoked sits under that one; a workflow that has not run yet is still listed. `runs`
/// is newest first and that order is kept.
pub fn group_runs(workflows: &[Summary], runs: &[Run], questions: &[Question]) -> Groups {
    let listed: HashSet<&str> = runs.iter().map(|run| run.run_id.as_str()).collect();
    let mut children_of: HashMap<&str, Vec<&Run>> = HashMap::new();
    let mut roots: Vec<&Run> = Vec::new();
    for run in runs {
        match run.parent_run_id.as_deref() {
            Some(parent) if listed.contains(parent) => {
                children_of.entry(parent).or_default().push(run)
            }
            _ => roots.push(run),
        }
    }
    fn node(run: &Run, children_of: &HashMap<&str, Vec<&Run>>, questions: &[Question]) -> Node {
        let mut children: Vec<&Run> = children_of
            .get(run.run_id.as_str())
            .cloned()
            .unwrap_or_default();
        children.sort_by(|left, right| left.started_at.cmp(&right.started_at));
        Node {
            run: run.clone(),
            questions: questions
                .iter()
                .filter(|q| q.run_id == run.run_id)
                .cloned()
                .collect(),
            children: children
                .into_iter()
                .map(|child| node(child, children_of, questions))
                .collect(),
        }
    }
    let mut needs_you = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut sections: HashMap<String, (Vec<Node>, Vec<Node>)> = HashMap::new();
    for root in &roots {
        let made = node(root, &children_of, questions);
        if needs_person(&made) {
            needs_you.push(made);
            continue;
        }
        if !sections.contains_key(&made.run.workflow) {
            names.push(made.run.workflow.clone());
        }
        let section = sections.entry(made.run.workflow.clone()).or_default();
        if made.run.ended() {
            section.1.push(made);
        } else {
            section.0.push(made);
        }
    }
    let registered: HashMap<&str, &Summary> =
        workflows.iter().map(|w| (w.name.as_str(), w)).collect();
    let has_runs: HashSet<&str> = runs.iter().map(|run| run.workflow.as_str()).collect();
    let has_root_runs: HashSet<&str> = roots.iter().map(|run| run.workflow.as_str()).collect();
    for name in workflows
        .iter()
        .map(|w| &w.name)
        .chain(runs.iter().map(|r| &r.workflow))
    {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    let rank = |name: &str| match sections.get(name) {
        Some((active, _)) if !active.is_empty() => 0,
        Some((_, finished)) if !finished.is_empty() => 1,
        _ => 2,
    };
    names.sort_by(|left, right| {
        rank(left)
            .cmp(&rank(right))
            .then_with(|| name_order(left, right))
    });
    let workflows = names
        .into_iter()
        .map(|name| {
            let (active, finished) = sections.remove(&name).unwrap_or_default();
            Section {
                triggers: registered.get(name.as_str()).map(|w| w.triggers.clone()),
                invoked_only: has_runs.contains(name.as_str())
                    && !has_root_runs.contains(name.as_str()),
                never_ran: !has_runs.contains(name.as_str()),
                active,
                finished,
                name,
            }
        })
        .collect();
    Groups {
        needs_you,
        workflows,
    }
}

/// Every run of these, parents before the runs they invoked.
pub fn flatten<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Vec<&'a Node> {
    let mut out = Vec::new();
    fn walk<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
        out.push(node);
        for child in &node.children {
            walk(child, out);
        }
    }
    for node in nodes {
        walk(node, &mut out);
    }
    out
}

/// `allWorkflowRunNodes`: every run in the list, in the order it is listed.
pub fn all_nodes(groups: &Groups) -> Vec<&Node> {
    flatten(
        groups.needs_you.iter().chain(
            groups
                .workflows
                .iter()
                .flat_map(|section| section.active.iter().chain(section.finished.iter())),
        ),
    )
}

/// `defaultWorkflowRunId`: the first run that waits on a person, else one under way, else the
/// one that changed last.
pub fn default_run_id(groups: &Groups) -> Option<String> {
    if let Some(waiting) = flatten(&groups.needs_you)
        .into_iter()
        .find(|node| !node.questions.is_empty() || node.run.status == RunStatus::Paused)
    {
        return Some(waiting.run.run_id.clone());
    }
    if let Some(section) = groups.workflows.iter().find(|s| !s.active.is_empty()) {
        return section.active.first().map(|n| n.run.run_id.clone());
    }
    let mut finished: Vec<&Node> = groups
        .workflows
        .iter()
        .flat_map(|s| s.finished.iter())
        .collect();
    finished.sort_by(|left, right| right.run.updated_at.cmp(&left.run.updated_at));
    finished.first().map(|n| n.run.run_id.clone())
}

/// `workflowTriggerLine`: what starts a workflow, in words.
pub fn trigger_line(section: &Section) -> String {
    match &section.triggers {
        None => t("No longer registered on this server"),
        Some(_) if section.invoked_only => t("Runs as part of other workflows"),
        Some(triggers) if triggers.is_empty() => t("Started by hand"),
        Some(triggers) => t_with("Starts on {triggers}", &[("triggers", &triggers.join(", "))]),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListTab {
    NeedsYou,
    Running,
    All,
}

impl ListTab {
    pub const ALL: [ListTab; 3] = [ListTab::NeedsYou, ListTab::Running, ListTab::All];

    pub fn label(self) -> String {
        match self {
            ListTab::NeedsYou => t_ctx("Needs you", "tab: workflow runs that wait on the user"),
            ListTab::Running => t_ctx("Running", "tab: workflow runs under way"),
            ListTab::All => t_ctx("All", "tab: every workflow run"),
        }
    }

    /// What its list says with nothing in it.
    pub fn nothing(self) -> String {
        match self {
            ListTab::NeedsYou => t("Nothing waits on you."),
            ListTab::Running => t("Nothing is running."),
            ListTab::All => t("No runs yet."),
        }
    }
}

/// `workflowRunLists`: whole pieces of work, newest change first.
pub struct Lists<'a> {
    pub needs_you: Vec<&'a Node>,
    pub running: Vec<&'a Node>,
    pub all: Vec<&'a Node>,
}

impl<'a> Lists<'a> {
    pub fn get(&self, tab: ListTab) -> &[&'a Node] {
        match tab {
            ListTab::NeedsYou => &self.needs_you,
            ListTab::Running => &self.running,
            ListTab::All => &self.all,
        }
    }
}

fn by_change(mut nodes: Vec<&Node>) -> Vec<&Node> {
    nodes.sort_by(|left, right| right.run.updated_at.cmp(&left.run.updated_at));
    nodes
}

pub fn run_lists(groups: &Groups) -> Lists<'_> {
    let needs_you = by_change(groups.needs_you.iter().collect());
    let running = by_change(
        groups
            .workflows
            .iter()
            .flat_map(|s| s.active.iter())
            .collect(),
    );
    let finished = by_change(
        groups
            .workflows
            .iter()
            .flat_map(|s| s.finished.iter())
            .collect(),
    );
    let all = needs_you
        .iter()
        .chain(running.iter())
        .chain(finished.iter())
        .copied()
        .collect();
    Lists {
        needs_you,
        running,
        all,
    }
}

/// Whether a run is of this workflow or invoked one, so a workflow that only runs inside others
/// is found.
pub fn run_involves(node: &Node, workflow: &str) -> bool {
    node.run.workflow == workflow
        || node
            .children
            .iter()
            .any(|child| run_involves(child, workflow))
}

/// The filter value for the questions listed as Other: asked with no kind, or with one their
/// workflow does not declare.
pub const OTHER_KIND: &str = "";

#[derive(Clone, Debug, PartialEq)]
pub struct QuestionKind {
    pub kind: String,
    /// What its workflow calls it. `None` for Other, which the caller words.
    pub label: Option<String>,
    pub count: usize,
}

fn listed_kind<'a>(workflows: &[Summary], node: &Node, question: &'a Question) -> &'a str {
    let declared = workflows
        .iter()
        .find(|w| w.name == node.run.workflow)
        .and_then(|w| w.asks.as_ref());
    match &question.kind {
        Some(kind) if declared.is_some_and(|asks| asks.iter().any(|a| &a.kind == kind)) => kind,
        _ => OTHER_KIND,
    }
}

/// `workflowRunAskingKind`: the first run among these, or the runs they invoked, that itself asks
/// a question listed under `kind`.
pub fn run_asking_kind<'a>(
    workflows: &[Summary],
    nodes: &[&'a Node],
    kind: &str,
) -> Option<&'a Node> {
    flatten(nodes.iter().copied()).into_iter().find(|node| {
        node.questions
            .iter()
            .any(|question| listed_kind(workflows, node, question) == kind)
    })
}

pub fn run_asks_kind(workflows: &[Summary], node: &Node, kind: &str) -> bool {
    run_asking_kind(workflows, &[node], kind).is_some()
}

/// `workflowQuestionKinds`: the declared kinds of the open questions in declared order, then
/// Other. `picked` stays listed at zero; empty when no question is of a declared kind and none is
/// picked.
pub fn question_kinds(
    sources: &[(&[Summary], &[&Node])],
    picked: Option<&str>,
) -> Vec<QuestionKind> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    let mut labels: Vec<(String, String)> = Vec::new();
    let bump = |counts: &mut Vec<(String, usize)>, kind: &str, by: usize| match counts
        .iter_mut()
        .find(|(k, _)| k == kind)
    {
        Some((_, count)) => *count += by,
        None => counts.push((kind.to_owned(), by)),
    };
    for (workflows, nodes) in sources {
        for node in flatten(nodes.iter().copied()) {
            for question in &node.questions {
                bump(&mut counts, listed_kind(workflows, node, question), 1);
            }
        }
        for workflow in workflows.iter() {
            for asks in workflow.asks.iter().flatten() {
                if !labels.iter().any(|(k, _)| *k == asks.kind) {
                    labels.push((asks.kind.clone(), asks.label.clone()));
                }
            }
        }
    }
    if let Some(picked) = picked {
        bump(&mut counts, picked, 0);
    }
    let other = counts
        .iter()
        .position(|(k, _)| k == OTHER_KIND)
        .map(|at| counts.remove(at).1);
    if counts.is_empty() && picked.is_none() {
        return Vec::new();
    }
    let mut order: Vec<String> = labels.iter().map(|(k, _)| k.clone()).collect();
    for (kind, _) in &counts {
        if !order.contains(kind) {
            order.push(kind.clone());
        }
    }
    let mut out: Vec<QuestionKind> = order
        .into_iter()
        .filter_map(|kind| {
            let count = counts.iter().find(|(k, _)| *k == kind)?.1;
            let label = labels
                .iter()
                .find(|(k, _)| *k == kind)
                .map(|(_, l)| l.clone())
                .unwrap_or_else(|| kind.clone());
            Some(QuestionKind {
                kind,
                label: Some(label),
                count,
            })
        })
        .collect();
    if let Some(count) = other {
        out.push(QuestionKind {
            kind: OTHER_KIND.into(),
            label: None,
            count,
        });
    }
    out
}

/// `defaultWorkflowListTab`: what waits on a person, else what is under way, else everything.
pub fn default_list_tab(groups: &Groups) -> ListTab {
    if !groups.needs_you.is_empty() {
        return ListTab::NeedsYou;
    }
    if groups.workflows.iter().any(|s| !s.active.is_empty()) {
        ListTab::Running
    } else {
        ListTab::All
    }
}

const CHIP_TONES: u32 = 5;

/// `workflowChip`: two letters and one of a few colours, the same every time.
pub fn chip(name: &str) -> (String, usize) {
    let parts: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    let letters: String = if parts.len() > 1 {
        parts[0]
            .chars()
            .take(1)
            .chain(parts[1].chars().take(1))
            .collect()
    } else {
        parts
            .first()
            .copied()
            .unwrap_or(name)
            .chars()
            .take(2)
            .collect()
    };
    let mut hash: u32 = 0;
    for c in name.chars() {
        hash = (hash * 31 + c as u32) % 9973;
    }
    (letters.to_uppercase(), (hash % CHIP_TONES) as usize)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Input,
    Failed,
    Working,
    Quiet,
    Done,
}

/// `workflowRunState`: a run's state as the one word the thread list would use for it.
pub fn run_state(node: &Node) -> (String, Tone) {
    let input = || (t_ctx("Needs you", "workflow run status: it waits on a person"), Tone::Input);
    let word = |word: &str| t_ctx(word, "workflow run status");
    if !node.questions.is_empty() {
        return input();
    }
    match node.run.status {
        RunStatus::Paused => (word("Paused"), Tone::Failed),
        RunStatus::Running => (word("Working"), Tone::Working),
        RunStatus::Waiting => {
            let detail = node.run.detail.as_deref().unwrap_or("");
            if detail.starts_with("agent ") {
                (word("Working"), Tone::Working)
            } else if detail.starts_with("sleep ") {
                (word("Sleeping"), Tone::Quiet)
            } else if detail.starts_with("queue ") {
                (t_ctx("Queued", "workflow run status: it waits for a free place"), Tone::Quiet)
            } else if node.children.iter().any(needs_person) {
                // Something below it holds it up; say that, not that it idles.
                input()
            } else {
                (word("Waiting"), Tone::Quiet)
            }
        }
        RunStatus::Completed => (word("Done"), Tone::Done),
        RunStatus::Stopped => (word("Stopped"), Tone::Quiet),
        RunStatus::Skipped => (word("Skipped"), Tone::Quiet),
        RunStatus::Cancelled => (word("Cancelled"), Tone::Quiet),
        RunStatus::Unknown => (word("Waiting"), Tone::Quiet),
    }
}

fn first_line(text: &str) -> String {
    text.trim()
        .split('\n')
        .next()
        .unwrap_or("")
        .trim()
        .to_owned()
}

/// `workflowRunNow`: what a run is at right now, as the line under its title.
pub fn run_now(node: &Node) -> String {
    let run = &node.run;
    let detail = run.detail.as_deref().map(str::trim).unwrap_or("");
    if let Some(asked) = node.questions.first() {
        let more = node.questions.len() - 1;
        let question = read_question(asked).title;
        return if more > 0 {
            t_with(
                "Asks: {question} and {more} more",
                &[("question", &question), ("more", &crate::i18n::number(more))],
            )
        } else {
            t_with("Asks: {question}", &[("question", &question)])
        };
    }
    let below = flatten(&node.children);
    let holding = below
        .iter()
        .find(|child| !child.questions.is_empty() || child.run.status == RunStatus::Paused);
    match run.status {
        RunStatus::Paused if detail.is_empty() => t("A step failed"),
        RunStatus::Paused => first_line(detail),
        RunStatus::Running => t("Running its own steps"),
        RunStatus::Waiting | RunStatus::Unknown => {
            if let Some(holding) = holding {
                return format!("{}: {}", holding.run.title, run_now(holding));
            }
            if let Some(step) = detail.strip_prefix("agent ") {
                return t_with("{step} is working", &[("step", step)]);
            }
            if let Some(step) = detail.strip_prefix("sleep ") {
                return t_with("Sleeping at {step}", &[("step", step)]);
            }
            if let Some(pool) = detail.strip_prefix("queue ") {
                return t_with("Queued for {pool}", &[("pool", pool)]);
            }
            let open: Vec<&&Node> = below.iter().filter(|child| !child.run.ended()).collect();
            if !open.is_empty() {
                return if open.len() == 1 {
                    t_with("Runs {run}", &[("run", &open[0].run.title)])
                } else {
                    t_with("{count} runs under way", &[("count", &crate::i18n::number(open.len()))])
                };
            }
            if detail.is_empty() {
                t_ctx("Waiting", "what a workflow run is doing now")
            } else {
                t_with("Waiting for {step}", &[("step", detail)])
            }
        }
        RunStatus::Completed => match result_lines(&run.result).into_iter().next() {
            None => t_ctx("Finished", "what a workflow run is doing now"),
            Some(line) => first_line(&match line.label {
                None => line.value,
                Some(label) => format!("{label}: {}", line.value),
            }),
        },
        RunStatus::Stopped | RunStatus::Skipped | RunStatus::Cancelled => {
            if detail.is_empty() {
                t("Ended early")
            } else {
                first_line(detail)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub label: Option<String>,
    pub value: String,
}

fn stringify(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// `workflowResultLines`: a result as lines a person can read: a sentence, or an object's fields.
pub fn result_lines(result: &Value) -> Vec<Line> {
    match result {
        Value::Null => Vec::new(),
        Value::String(text) => vec![Line {
            label: None,
            value: text.clone(),
        }],
        Value::Bool(_) | Value::Number(_) => vec![Line {
            label: None,
            value: result.to_string(),
        }],
        Value::Array(_) => vec![Line {
            label: None,
            value: stringify(result),
        }],
        Value::Object(fields) => fields
            .iter()
            .map(|(label, value)| Line {
                label: Some(label.clone()),
                value: match value {
                    Value::String(text) => text.clone(),
                    other => stringify(other),
                },
            })
            .collect(),
    }
}

// A step this short is bookkeeping between the parts of a run that take time.
const QUICK_STEP_MS: i64 = 1_000;

/// A step that took time or involved someone, as the run's story tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Beat {
    pub kind: Kind,
    pub name: String,
    pub status: StepStatus,
    pub attempts: u32,
    /// A failure's reason, or when a sleep wakes.
    pub detail: Option<String>,
    pub result: Value,
    pub said: Option<String>,
    pub ahead: Option<u32>,
    pub start_ms: i64,
    /// When it ended, or now while it is under way.
    pub end_ms: i64,
    pub thread: Option<ThreadTarget>,
    /// The run this step invoked and waited for.
    pub child_run: Option<Run>,
    /// Another beat was under way at the same time.
    pub parallel: bool,
}

impl Beat {
    pub fn running(&self) -> bool {
        self.status == StepStatus::Running
    }

    /// When it stops overlapping what starts after it: one still under way never does.
    fn open_end(&self) -> i64 {
        if self.running() {
            i64::MAX
        } else {
            self.end_ms
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuickSteps {
    pub steps: Vec<Step>,
    pub start_ms: i64,
    pub end_ms: i64,
}

impl QuickSteps {
    /// `quick:<first step>`, the row's key.
    pub fn key(&self) -> String {
        format!(
            "quick:{}",
            self.steps.first().map(|s| s.name.as_str()).unwrap_or("")
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum TimelineRow {
    Beat(Beat),
    Quick(QuickSteps),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    pub rows: Vec<TimelineRow>,
    pub start_ms: i64,
    pub end_ms: i64,
}

pub fn ms(iso: &str) -> Option<i64> {
    super::timestamp_ms(Some(iso))
}

/// `buildWorkflowTimeline`: what took time or involved someone is a beat, and the quick steps
/// between two beats fold into one row. An invoked run takes the place of the two steps that
/// started and awaited it.
pub fn build_timeline(run: &Run, steps: &[Step], children: &[&Run], now_ms: i64) -> Timeline {
    let child_by_step: HashMap<&str, &Run> = children
        .iter()
        .filter(|child| child.parent_run_id.as_deref() == Some(run.run_id.as_str()))
        .filter_map(|child| Some((child.parent_step.as_deref()?, *child)))
        .collect();
    let start_ms = ms(&run.started_at).unwrap_or(0);
    // A caller's clock can be a minute old. Now is never before anything the run has done.
    let now_ms = steps
        .iter()
        .filter_map(|step| ms(step.ended_at.as_deref().unwrap_or(&step.started_at)))
        .fold(now_ms.max(start_ms), i64::max);
    let end_ms = run.ended_at.as_deref().and_then(ms).unwrap_or(now_ms);
    let mut rows = Vec::new();
    let mut quick: Vec<Step> = Vec::new();
    let flush = |quick: &mut Vec<Step>, rows: &mut Vec<TimelineRow>| {
        if quick.is_empty() {
            return;
        }
        let first = ms(&quick[0].started_at).unwrap_or(0);
        let last = quick.last().unwrap();
        let end = ms(last.ended_at.as_deref().unwrap_or(&last.started_at)).unwrap_or(first);
        rows.push(TimelineRow::Quick(QuickSteps {
            steps: std::mem::take(quick),
            start_ms: first,
            end_ms: end,
        }));
    };
    for step in steps {
        // The step that started an invoked run is told by the wait that follows it.
        if step.kind == Kind::Step
            && let Some(base) = step.name.strip_suffix("/start")
            && child_by_step.contains_key(base)
        {
            continue;
        }
        let step_start = ms(&step.started_at).unwrap_or(start_ms);
        let step_end = match &step.ended_at {
            None => now_ms,
            Some(at) => ms(at).unwrap_or(step_start),
        };
        let child_run = (step.kind == Kind::Wait)
            .then(|| child_by_step.get(step.name.as_str()).map(|r| (*r).clone()))
            .flatten();
        // A place given at once is bookkeeping too; a wait for one is a beat.
        let is_beat = !matches!(step.kind, Kind::Step | Kind::Queue)
            || step.status != StepStatus::Completed
            || step.attempts > 1
            || step_end - step_start >= QUICK_STEP_MS;
        if !is_beat {
            quick.push(step.clone());
            continue;
        }
        flush(&mut quick, &mut rows);
        rows.push(TimelineRow::Beat(Beat {
            kind: if child_run.is_some() {
                Kind::Run
            } else {
                step.kind
            },
            name: step.name.clone(),
            status: step.status,
            attempts: step.attempts,
            detail: step.detail.clone(),
            result: step.result.clone(),
            said: step.said.clone(),
            ahead: step.ahead,
            start_ms: step_start,
            end_ms: step_start.max(step_end),
            thread: step.thread_id.clone().map(|thread_id| ThreadTarget {
                thread_id,
                environment_id: step.environment_id.clone(),
            }),
            child_run,
            parallel: false,
        }));
    }
    flush(&mut quick, &mut rows);
    let beats: Vec<(usize, i64, i64)> = rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| match row {
            TimelineRow::Beat(beat) => Some((index, beat.start_ms, beat.open_end())),
            TimelineRow::Quick(_) => None,
        })
        .collect();
    let max_end = rows
        .iter()
        .filter_map(|row| match row {
            TimelineRow::Beat(beat) => Some(beat.end_ms),
            TimelineRow::Quick(_) => None,
        })
        .fold(end_ms.max(start_ms + 1), i64::max);
    for (index, row) in rows.iter_mut().enumerate() {
        if let TimelineRow::Beat(beat) = row {
            let (start, end) = (beat.start_ms, beat.open_end());
            beat.parallel = beats.iter().any(|(other, other_start, other_end)| {
                *other != index && start < *other_end && *other_start < end
            });
        }
    }
    Timeline {
        rows,
        start_ms,
        end_ms: max_end,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub choice: String,
    pub reason: Option<String>,
    /// The client, tool or agent thread that answered, by name.
    pub answered_by: Option<String>,
    /// The client session that answered.
    pub answered_by_session: Option<String>,
    pub answered_at: Option<String>,
}

/// `workflowAnswer`: what a person answered, when a step's result is such an answer.
pub fn answer(result: &Value) -> Option<Answer> {
    let fields = result.as_object()?;
    let choice = fields.get("choice")?.as_str()?;
    Some(Answer {
        choice: choice.to_owned(),
        reason: text(fields.get("reason")),
        answered_by: text(fields.get("answeredBy")),
        answered_by_session: text(fields.get("answeredBySession")),
        answered_at: text(fields.get("answeredAt")),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Withdrawal {
    pub by: String,
    pub reason: Option<String>,
}

/// `workflowWithdrawal`: who withdrew a question unanswered, and why.
pub fn withdrawal(result: &Value) -> Option<Withdrawal> {
    let withdrawn = result.as_object()?.get("withdrawn")?.as_object()?;
    let by = withdrawn.get("by")?.as_str()?;
    Some(Withdrawal {
        by: by.to_owned(),
        reason: text(withdrawn.get("reason")),
    })
}

/// `isOwnWorkflowAnswer`: decided by session, never by name.
pub fn is_own_answer(answer: &Answer, session_id: Option<&str>) -> bool {
    answer.answered_by_session.is_some() && answer.answered_by_session.as_deref() == session_id
}

/// The timeline as it is read: beats that overlapped become one row.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum FeedRow {
    Beat(Beat),
    Quick(QuickSteps),
    Together(Vec<Beat>),
}

/// `buildWorkflowFeed`.
pub fn build_feed(timeline: Timeline) -> Vec<FeedRow> {
    let mut rows = Vec::new();
    let mut together: Vec<Beat> = Vec::new();
    let mut until = 0;
    let flush = |together: &mut Vec<Beat>, rows: &mut Vec<FeedRow>| match together.len() {
        0 => {}
        1 => rows.push(FeedRow::Beat(together.pop().unwrap())),
        _ => rows.push(FeedRow::Together(std::mem::take(together))),
    };
    for row in timeline.rows {
        match row {
            TimelineRow::Quick(quick) => {
                flush(&mut together, &mut rows);
                rows.push(FeedRow::Quick(quick));
            }
            TimelineRow::Beat(beat) => {
                if !together.is_empty() && beat.parallel && beat.start_ms < until {
                    until = until.max(beat.open_end());
                    together.push(beat);
                    continue;
                }
                flush(&mut together, &mut rows);
                until = beat.open_end();
                together.push(beat);
            }
        }
    }
    flush(&mut together, &mut rows);
    rows
}

/// Every beat of a feed, in order.
pub fn beats_of(rows: &[FeedRow]) -> Vec<&Beat> {
    rows.iter()
        .flat_map(|row| match row {
            FeedRow::Beat(beat) => vec![beat],
            FeedRow::Together(beats) => beats.iter().collect(),
            FeedRow::Quick(_) => Vec::new(),
        })
        .collect()
}

/// `workflowPausedBeat`: the last step that failed, unless the run went on after it (then the
/// workflow caught that failure). `None` when the run is not paused at a step.
pub fn paused_beat(rows: &[FeedRow], status: RunStatus) -> Option<&Beat> {
    if status != RunStatus::Paused {
        return None;
    }
    let failed = beats_of(rows)
        .into_iter()
        .rfind(|beat| beat.status == StepStatus::Failed)?;
    let after = |start: i64| start >= failed.end_ms;
    let went_on = rows.iter().any(|row| match row {
        FeedRow::Together(beats) => beats
            .iter()
            .any(|beat| !std::ptr::eq(beat, failed) && after(beat.start_ms)),
        FeedRow::Beat(beat) => !std::ptr::eq(beat, failed) && after(beat.start_ms),
        FeedRow::Quick(quick) => after(quick.start_ms),
    });
    (!went_on).then_some(failed)
}

/// `workflowFlowFocus`: what waits on a person, then where it failed, then how it ended, then
/// what is under way. Keys are `step:<name>`, `question:<name>`, `pause` and `end`.
pub fn flow_focus(
    rows: &[FeedRow],
    status: RunStatus,
    ended: bool,
    questions: &[&str],
) -> Option<String> {
    let beats = beats_of(rows);
    if let Some(asked) = questions.first() {
        return Some(
            match beats.iter().find(|beat| {
                beat.kind == Kind::Ask && beat.running() && questions.contains(&beat.name.as_str())
            }) {
                Some(at) => format!("step:{}", at.name),
                None => format!("question:{asked}"),
            },
        );
    }
    if status == RunStatus::Paused {
        return Some(match paused_beat(rows, status) {
            Some(failed) => format!("step:{}", failed.name),
            None => "pause".into(),
        });
    }
    if ended {
        return Some("end".into());
    }
    beats
        .iter()
        .rfind(|beat| beat.running())
        .or(beats.last())
        .map(|beat| format!("step:{}", beat.name))
}

const FACT_LENGTH: usize = 48;
const FACTS_SHOWN: usize = 6;
// A string this long is the agent talking, not a fact about its work.
const PROSE_LENGTH: usize = 80;

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// A camelCase or snake_case key as lower-case words.
fn words(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    let mut spaced = String::new();
    for (index, &c) in chars.iter().enumerate() {
        if index > 0 && c.is_ascii_uppercase() {
            let before = chars[index - 1];
            if before.is_ascii_lowercase() || before.is_ascii_digit() {
                spaced.push(' ');
            }
        }
        spaced.push(c);
    }
    let mut out = String::new();
    let mut in_run = false;
    for c in spaced.chars() {
        if c == '_' || c == '-' {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            in_run = false;
            out.push(c);
        }
    }
    out.to_lowercase()
}

fn fact_value(value: &Value) -> Option<String> {
    match value {
        Value::Bool(yes) => Some(if *yes { "yes" } else { "no" }.into()),
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty() && utf16_len(text) <= FACT_LENGTH && !text.contains('\n'))
                .then(|| text.to_owned())
        }
        Value::Array(items) if !items.is_empty() && items.len() <= 4 => {
            let parts: Option<Vec<String>> = items.iter().map(fact_value).collect();
            let joined = parts?.join(", ");
            (utf16_len(&joined) <= FACT_LENGTH).then_some(joined)
        }
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

/// `workflowAgentSummary`: an agent step's words, and the short facts of its result. With no
/// closing words kept, the longest prose in the result stands in for them.
pub fn agent_summary(result: &Value, said: Option<&str>) -> (Option<String>, Vec<Fact>) {
    let kept = said.map(str::trim).unwrap_or("");
    match result {
        Value::String(text) => {
            let said = if !kept.is_empty() {
                Some(kept.to_owned())
            } else if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_owned())
            };
            (said, Vec::new())
        }
        Value::Object(fields) => {
            let prose = if kept.is_empty() {
                let mut candidates: Vec<&str> = fields
                    .values()
                    .filter_map(Value::as_str)
                    .filter(|s| utf16_len(s.trim()) >= PROSE_LENGTH)
                    .collect();
                candidates.sort_by_key(|s| std::cmp::Reverse(utf16_len(s)));
                candidates.first().map(|s| s.trim().to_owned())
            } else {
                None
            };
            let facts = fields
                .iter()
                .filter_map(|(key, value)| {
                    Some(Fact {
                        label: words(key),
                        value: fact_value(value)?,
                    })
                })
                .take(FACTS_SHOWN)
                .collect();
            (
                if kept.is_empty() {
                    prose
                } else {
                    Some(kept.to_owned())
                },
                facts,
            )
        }
        _ => ((!kept.is_empty()).then(|| kept.to_owned()), Vec::new()),
    }
}

/// `workflowSaidStart`: the start of what an agent said, cut where a paragraph ends. `None` when
/// all of it fits. Lengths are UTF-16 units, as the web counts them.
pub fn said_start(said: &str, limit: usize) -> Option<String> {
    if utf16_len(said) <= limit {
        return None;
    }
    let paragraphs = split_paragraphs(said);
    let mut kept = paragraphs[0].to_owned();
    for paragraph in &paragraphs[1..] {
        if utf16_len(&kept) + utf16_len(paragraph) + 2 > limit {
            break;
        }
        kept = format!("{kept}\n\n{paragraph}");
    }
    // One paragraph that runs on is cut at a word; text with no space before the limit is cut
    // at the limit, never inside a surrogate pair.
    let units: Vec<u16> = kept.encode_utf16().collect();
    if units.len() > limit * 2 {
        let space = units[..=limit.min(units.len() - 1)]
            .iter()
            .rposition(|&u| u == b' ' as u16);
        let before = units[limit - 1];
        let high_surrogate_last = (0xd800..=0xdbff).contains(&before);
        let end = match space {
            Some(at) if at > 0 => at,
            _ if high_surrogate_last => limit - 1,
            _ => limit,
        };
        kept = format!("{}…", String::from_utf16_lossy(&units[..end]));
    }
    (kept != said).then_some(kept)
}

/// `said.split(/\n{2,}/)`.
fn split_paragraphs(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = text.as_bytes();
    let (mut start, mut index) = (0, 0);
    while index < bytes.len() {
        if bytes[index] == b'\n' && bytes.get(index + 1) == Some(&b'\n') {
            parts.push(&text[start..index]);
            while index < bytes.len() && bytes[index] == b'\n' {
                index += 1;
            }
            start = index;
        } else {
            index += 1;
        }
    }
    parts.push(&text[start..]);
    parts
}

/// `IssueRef`, as a run's issue reference addresses it.
#[derive(Clone, Debug, PartialEq)]
pub struct IssueRef {
    pub project_id: String,
    pub tracker: String,
    pub host: Option<String>,
    pub scope: String,
    pub key: String,
}

/// `PullRequestRef`.
#[derive(Clone, Debug, PartialEq)]
pub struct PullRequestRef {
    pub project_id: String,
    pub host: Option<String>,
    pub repository: String,
    pub number: u64,
}

pub const KIND_ISSUE: &str = "issue";
pub const KIND_PULL_REQUEST: &str = "pullRequest";
pub const KIND_THREAD: &str = "thread";

fn trimmed(value: &Value, key: &str) -> Option<String> {
    let text = value.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn optional_trimmed(value: &Value, key: &str) -> Result<Option<String>, ()> {
    match value.get(key) {
        None => Ok(None),
        Some(_) => trimmed(value, key).map(Some).ok_or(()),
    }
}

/// `workflowReferenceIssue`: a reference's issue, when its address reads as one.
pub fn reference_issue(kind: &str, address: &Value) -> Option<IssueRef> {
    if kind != KIND_ISSUE || !address.is_object() {
        return None;
    }
    let tracker = trimmed(address, "tracker")?;
    let pattern = tracker.len() <= 64
        && tracker.starts_with(|c: char| c.is_ascii_lowercase())
        && tracker
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !pattern {
        return None;
    }
    Some(IssueRef {
        project_id: trimmed(address, "projectId")?,
        tracker,
        host: optional_trimmed(address, "host").ok()?,
        scope: trimmed(address, "scope")?,
        key: trimmed(address, "key")?,
    })
}

/// `workflowReferencePullRequest`.
pub fn reference_pull_request(kind: &str, address: &Value) -> Option<PullRequestRef> {
    if kind != KIND_PULL_REQUEST || !address.is_object() {
        return None;
    }
    let number = address.get("number")?.as_u64().filter(|n| *n > 0)?;
    Some(PullRequestRef {
        project_id: trimmed(address, "projectId")?,
        host: optional_trimmed(address, "host").ok()?,
        repository: trimmed(address, "repository")?,
        number,
    })
}

/// `workflowReferenceThreadId`: a thread subject's thread, in the run's own environment.
pub fn reference_thread_id(kind: &str, address: &Value) -> Option<String> {
    (kind == KIND_THREAD)
        .then(|| {
            address
                .get("threadId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .flatten()
}

/// `workflowReferenceLabel`: `#412` for an issue or pull request on a git host, a tracker's own
/// key such as `ENG-12`, else the title, or the host of its web address.
pub fn reference_label(reference: &Reference) -> String {
    if let Some(pull_request) = reference_pull_request(&reference.kind, &reference.address) {
        return format!("#{}", pull_request.number);
    }
    if let Some(issue) = reference_issue(&reference.kind, &reference.address) {
        return if issue.key.chars().all(|c| c.is_ascii_digit()) {
            format!("#{}", issue.key)
        } else {
            issue.key
        };
    }
    if !reference.title.is_empty() {
        return reference.title.clone();
    }
    reference
        .url
        .as_deref()
        .and_then(|url| url::Url::parse(url).ok())
        .and_then(|url| {
            let host = url.host_str()?.to_owned();
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            })
        })
        .unwrap_or_else(|| reference.kind.clone())
}

/// `workflowStepReferences`: the references a step touched, in the order the run first did.
pub fn step_references<'a>(references: &'a [Reference], step: &str) -> Vec<&'a Reference> {
    references
        .iter()
        .filter(|reference| reference.steps.iter().any(|s| s == step))
        .collect()
}

/// `toFixed(1)`: the nearest tenth, a tie going up.
fn to_fixed_1(value: f64) -> String {
    let scaled = value * 10.;
    if scaled - scaled.floor() == 0.5 {
        return format!("{:.1}", (scaled.floor() + 1.) / 10.);
    }
    format!("{value:.1}")
}

/// `formatDuration` (`packages/shared/src/orchestrationTimingCopy.ts`).
pub fn format_duration(ms: i64) -> String {
    let n = crate::i18n::number;
    if ms < 0 {
        return t_with("{ms}ms", &[("ms", "0")]);
    }
    if ms < 1_000 {
        return t_with("{ms}ms", &[("ms", &n(ms.max(1)))]);
    }
    if ms < 10_000 {
        let tenths = (ms as f64 / 100.).round() / 10.;
        return t_with("{seconds}s", &[("seconds", &crate::i18n::number(tenths))]);
    }
    let total = (ms as f64 / 1_000.).round() as i64;
    if total < 60 {
        return t_with("{seconds}s", &[("seconds", &n(total))]);
    }
    let (hours, minutes, seconds) = (total / 3_600, (total % 3_600) / 60, total % 60);
    if hours == 0 {
        return t_with("{minutes}m {seconds}s", &[("minutes", &n(minutes)), ("seconds", &n(seconds))]);
    }
    if minutes > 0 {
        return t_with(
            "{hours}h {minutes}m {seconds}s",
            &[("hours", &n(hours)), ("minutes", &n(minutes)), ("seconds", &n(seconds))],
        );
    }
    if seconds > 0 {
        t_with("{hours}h {seconds}s", &[("hours", &n(hours)), ("seconds", &n(seconds))])
    } else {
        t_with("{hours}h", &[("hours", &n(hours))])
    }
}

/// `workflowStepTime`: one shape down a column: 0.3s, 9.7s, 12s, then minutes.
pub fn step_time(ms: i64) -> String {
    if ms < 9_950 && ms % 1000 != 0 {
        return t_with("{seconds}s", &[("seconds", &to_fixed_1(ms.max(100) as f64 / 1000.))]);
    }
    let seconds = (ms as f64 / 1000.).round() as i64;
    if seconds < 60 {
        return t_with("{seconds}s", &[("seconds", &crate::i18n::number(seconds))]);
    }
    format_duration(ms)
}

/// `{count, selectordinal, …} try`.
pub fn nth_try(count: u32) -> String {
    t_with(
        "{count, selectordinal, one {{count}st try} two {{count}nd try} few {{count}rd try} other {{count}th try}}",
        &[("count", &crate::i18n::number(count))],
    )
}

/// `formatModelSlugName` (`packages/shared/src/model.ts`).
pub fn model_slug_name(slug: &str) -> String {
    let separator = slug.rfind('/').map_or(0, |at| at + 1);
    let (prefix, name) = slug.split_at(separator);
    let lower = name.to_ascii_lowercase();
    let digit_after = |head: &str| {
        lower
            .strip_prefix(head)
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    };
    if digit_after("gpt-") {
        let mut out = format!("GPT{}", &name[3..]);
        let mut chars: Vec<char> = out.chars().collect();
        for index in 1..chars.len() {
            if chars[index - 1] == '-' && chars[index].is_ascii_lowercase() {
                chars[index] = chars[index].to_ascii_uppercase();
            }
        }
        out = chars.into_iter().collect();
        return format!("{prefix}{out}");
    }
    let known = [
        "claude-opus-",
        "claude-sonnet-",
        "claude-haiku-",
        "claude-fable-",
        "gemini-",
        "grok-",
        "composer-",
    ];
    if !known.iter().any(|head| digit_after(head)) {
        return slug.to_owned();
    }
    // `claude-<family>-<major>-<minor>` reads as `<major>.<minor>`.
    let mut name = name.to_owned();
    if lower.starts_with("claude-") {
        let parts: Vec<&str> = name.split('-').collect();
        if parts.len() >= 4 {
            let minor = parts[3];
            let digits: String = minor.chars().take_while(|c| c.is_ascii_digit()).collect();
            let tail = &minor[digits.len()..];
            if !parts[2].is_empty()
                && parts[2].chars().all(|c| c.is_ascii_digit())
                && (1..=2).contains(&digits.len())
                && (tail.is_empty() || tail.starts_with('['))
            {
                let joined = format!("{}-{}-{}.{}", parts[0], parts[1], parts[2], minor);
                let rest = parts[4..].join("-");
                name = if rest.is_empty() {
                    joined
                } else {
                    format!("{joined}-{rest}")
                };
            }
        }
    }
    let titled: Vec<String> = name
        .split('-')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect();
    format!("{prefix}{}", titled.join(" "))
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric()
        || c == '_'
        || c == '/'
        || matches!(c as u32, 0x0300..=0x036f | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x20d0..=0x20ff | 0xfe20..=0xfe2f)
}

/// The markdown link scanner `workflowOneLine` strips links with
/// (`markdownLinkDestinationScanner` in `packages/shared/src/markdownLinks.ts`).
struct Scanner<'a> {
    s: &'a [char],
}

#[derive(Clone, Copy)]
struct Destination {
    end: usize,
}

impl Scanner<'_> {
    fn at(&self, index: usize) -> Option<char> {
        self.s.get(index).copied()
    }

    /// Past spaces, tabs and line breaks, stopping at a blank line.
    fn whitespace_end(&self, start: usize) -> usize {
        let mut index = start;
        while let Some(c) = self.at(index) {
            if !matches!(c, ' ' | '\t' | '\r' | '\n') {
                return index;
            }
            if c == '\n' {
                let mut next = index + 1;
                while matches!(self.at(next), Some(' ' | '\t' | '\r')) {
                    next += 1;
                }
                if self.at(next) == Some('\n') {
                    return index;
                }
            }
            index += 1;
        }
        self.s.len()
    }

    /// The first of `stops` from `start`, skipping `\` + one of `escaped`, or a blank line when
    /// `blank_line`.
    fn find(&self, start: usize, stops: &[char], escaped: &[char], blank_line: bool) -> usize {
        let mut index = start;
        while let Some(c) = self.at(index) {
            if c == '\\' && self.at(index + 1).is_some_and(|n| escaped.contains(&n)) {
                index += 2;
                continue;
            }
            if stops.contains(&c) {
                return index;
            }
            if blank_line && c == '\n' {
                let mut next = index + 1;
                while matches!(self.at(next), Some(' ' | '\t' | '\r')) {
                    next += 1;
                }
                if self.at(next) == Some('\n') {
                    return index;
                }
            }
            index += 1;
        }
        self.s.len()
    }

    fn tail(&self, start: usize) -> Option<usize> {
        let end = self.whitespace_end(start);
        let quote = self.at(end);
        if quote == Some(')') {
            return Some(end + 1);
        }
        let quote = quote?;
        if end == start || !matches!(quote, '"' | '\'' | '(') {
            return None;
        }
        let quote_end = match quote {
            '"' => self.find(end + 1, &['"'], &['\\', '"'], true),
            '\'' => self.find(end + 1, &['\''], &['\\', '\''], true),
            _ => self.find(end + 1, &['(', ')'], &['\\', '(', ')'], true),
        };
        if self.at(quote_end) != Some(if quote == '(' { ')' } else { quote }) {
            return None;
        }
        let close = self.whitespace_end(quote_end + 1);
        (self.at(close) == Some(')')).then_some(close + 1)
    }

    fn bare_end(&self, start: usize) -> Option<usize> {
        let mut depth = 0;
        let mut index = start;
        loop {
            while let Some(c) = self.at(index) {
                if matches!(c as u32, 0x01..=0x20 | 0x7f) || matches!(c, '(' | ')' | '\\') {
                    break;
                }
                index += 1;
            }
            match self.at(index) {
                Some('\\') => {
                    index += if self
                        .at(index + 1)
                        .is_some_and(|n| matches!(n, '(' | ')' | '\\'))
                    {
                        2
                    } else {
                        1
                    };
                }
                Some('(') => {
                    if depth == 32 {
                        return None;
                    }
                    depth += 1;
                    index += 1;
                }
                Some(')') if depth > 0 => {
                    depth -= 1;
                    index += 1;
                }
                _ => return (depth == 0).then_some(index),
            }
        }
    }

    fn destination(&self, start: usize) -> Option<Destination> {
        if self.at(start) != Some('(') {
            return None;
        }
        let href_start = self.whitespace_end(start + 1);
        if self.at(href_start) == Some('<') {
            let href_end = self.find(
                href_start + 1,
                &['<', '>', '\r', '\n'],
                &['\\', '<', '>'],
                false,
            );
            if href_end > href_start + 1
                && self.at(href_end) == Some('>')
                && let Some(end) = self.tail(href_end + 1)
            {
                return Some(Destination { end });
            }
        }
        let href_end = self.bare_end(href_start)?;
        Some(Destination {
            end: self.tail(href_end)?,
        })
    }
}

/// The bracket tokens `stripMarkdownLinks` reads: `\!`, `\\`, `\[`, `\]`, `![`, `[` and `]`.
fn bracket_tokens(s: &[char], from: usize) -> Option<(usize, usize)> {
    let mut index = from;
    while index < s.len() {
        match s[index] {
            '\\' if s
                .get(index + 1)
                .is_some_and(|n| matches!(n, '!' | '\\' | '[' | ']')) =>
            {
                return Some((index, 2));
            }
            '!' if s.get(index + 1) == Some(&'[') => return Some((index, 2)),
            '[' | ']' => return Some((index, 1)),
            _ => index += 1,
        }
    }
    None
}

/// `stripMarkdownLinks`: links and images read as their labels.
fn strip_markdown_links(s: &[char]) -> Vec<char> {
    let scanner = Scanner { s };
    struct Opener {
        index: usize,
        image: bool,
        generation: usize,
    }
    let mut openers: Vec<Opener> = Vec::new();
    let mut matched: HashSet<usize> = HashSet::new();
    let mut ends: HashMap<usize, usize> = HashMap::new();
    let mut generation = 0;
    let mut from = 0;
    while let Some((index, len)) = bracket_tokens(s, from) {
        from = index + len;
        let token = &s[index..index + len];
        if token.last() == Some(&'[') && token[0] != '\\' {
            openers.push(Opener {
                index,
                image: token[0] == '!',
                generation,
            });
            continue;
        }
        if token != [']'] {
            continue;
        }
        let Some(opener) = openers.pop() else {
            continue;
        };
        if !opener.image && opener.generation != generation {
            continue;
        }
        let Some(destination) = scanner.destination(index + 1) else {
            continue;
        };
        // A link deactivates all earlier link openers, even across image boundaries.
        if !opener.image {
            generation += 1;
        }
        matched.insert(opener.index);
        ends.insert(index, destination.end);
        from = destination.end;
    }
    if matched.is_empty() {
        return s.to_vec();
    }
    let mut out = Vec::new();
    let mut cursor = 0;
    let mut depth = 0i32;
    let mut from = 0;
    while let Some((index, len)) = bracket_tokens(s, from) {
        from = index + len;
        if matched.contains(&index) {
            out.extend_from_slice(&s[cursor..index]);
            cursor = from;
            depth += 1;
        } else if let Some(&end) = ends.get(&index) {
            out.extend_from_slice(&s[cursor..index]);
            cursor = end;
            from = end;
            depth -= 1;
        } else if depth > 0 && s[index] == '\\' {
            out.extend_from_slice(&s[cursor..index]);
            out.push(s[index + 1]);
            cursor = from;
        }
    }
    out.extend_from_slice(&s[cursor..]);
    out
}

/// One global `replace` of `(delim)(\S(?:.*?\S)?)\1` with `$2`, trying the delimiters in order and
/// the inner lengths as the regex backtracks (2, 3, … then 1). `bounded` adds the underscore
/// rule's look-around: no word character, `_` or `/` on either side.
fn unwrap_emphasis(s: &[char], delims: &[&[char]], bounded: bool) -> Vec<char> {
    let mut out = Vec::new();
    let mut index = 0;
    'scan: while index < s.len() {
        if bounded && index > 0 && is_word_char(s[index - 1]) {
            out.push(s[index]);
            index += 1;
            continue;
        }
        for delim in delims {
            let d = delim.len();
            if !s[index..].starts_with(delim) {
                continue;
            }
            let inner = index + d;
            if s.get(inner).is_none_or(|c| c.is_whitespace()) {
                continue;
            }
            let closes = |len: usize| {
                let end = inner + len;
                if s[end - 1].is_whitespace() || !s[end..].starts_with(delim) {
                    return false;
                }
                !bounded || s.get(end + d).is_none_or(|c| !is_word_char(*c))
            };
            let longest = s.len().saturating_sub(inner + d);
            let lengths = (2..=longest).chain(std::iter::once(1));
            for len in lengths {
                if len > longest {
                    continue;
                }
                if closes(len) {
                    out.extend_from_slice(&s[inner..inner + len]);
                    index = inner + len + d;
                    continue 'scan;
                }
            }
        }
        out.push(s[index]);
        index += 1;
    }
    out
}

/// `(`+)(.+?)\1(?!`)` replaced by a placeholder for its code, as the regex backtracks.
fn hold_code(s: &[char], code: &mut Vec<Vec<char>>) -> Vec<char> {
    let mut out = Vec::new();
    let mut index = 0;
    'scan: while index < s.len() {
        if s[index] != '`' {
            out.push(s[index]);
            index += 1;
            continue;
        }
        let run = s[index..].iter().take_while(|c| **c == '`').count();
        for ticks in (1..=run).rev() {
            let inner = index + ticks;
            for close in inner + 1..=s.len().saturating_sub(ticks) {
                if s[close..close + ticks].iter().all(|c| *c == '`')
                    && s.get(close + ticks) != Some(&'`')
                {
                    code.push(s[inner..close].to_vec());
                    out.push('\0');
                    out.extend((code.len() - 1).to_string().chars());
                    out.push('\0');
                    index = close + ticks;
                    continue 'scan;
                }
            }
        }
        out.push('`');
        index += 1;
    }
    out
}

fn restore_code(s: &[char], code: &[Vec<char>]) -> Vec<char> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < s.len() {
        if s[index] == '\0' {
            let digits = s[index + 1..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if digits > 0 && s.get(index + 1 + digits) == Some(&'\0') {
                let at: String = s[index + 1..index + 1 + digits].iter().collect();
                if let Some(held) = at.parse::<usize>().ok().and_then(|at| code.get(at)) {
                    out.extend_from_slice(held);
                    index += digits + 2;
                    continue;
                }
            }
        }
        out.push(s[index]);
        index += 1;
    }
    out
}

/// `^(?: {0,3}>[ \t]?)+`: the quote marks a line opens with, and how deep they go.
fn quote_prefix(line: &str) -> (usize, usize) {
    let bytes = line.as_bytes();
    let (mut end, mut depth, mut index) = (0, 0, 0);
    loop {
        let mut at = index;
        while at < bytes.len() && at - index < 3 && bytes[at] == b' ' {
            at += 1;
        }
        if bytes.get(at) != Some(&b'>') {
            return (end, depth);
        }
        at += 1;
        if matches!(bytes.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
        depth += 1;
        end = at;
        index = at;
    }
}

/// `^ {0,3}(`{3,}|~{3,})([^\n]*)$`: a fence's marker and what follows it.
fn fence_marker(content: &str) -> Option<(&str, &str)> {
    let spaces = content.bytes().take(3).take_while(|b| *b == b' ').count();
    let rest = &content[spaces..];
    let mark = rest.bytes().next().filter(|b| *b == b'`' || *b == b'~')?;
    let count = rest.bytes().take_while(|b| *b == mark).count();
    (count >= 3).then(|| rest.split_at(count))
}

fn is_heading(content: &str) -> bool {
    let spaces = content.bytes().take(3).take_while(|b| *b == b' ').count();
    let rest = &content[spaces..];
    let hashes = rest.bytes().take_while(|b| *b == b'#').count();
    (1..=6).contains(&hashes) && matches!(rest.as_bytes().get(hashes), None | Some(b' ' | b'\t'))
}

fn is_indented_code(content: &str) -> bool {
    if content.starts_with("    ") {
        return true;
    }
    let spaces = content.bytes().take(3).take_while(|b| *b == b' ').count();
    content.as_bytes().get(spaces) == Some(&b'\t')
}

/// `workflowOneLine`: the first prose sentence of a reply as one line of plain text. Headings,
/// tables and fenced code are skipped; indented text is a fallback. List marks, code, emphasis
/// and links read as words.
pub fn one_line(text: &str) -> String {
    let lines: Vec<&str> = text
        .split("\r\n")
        .flat_map(|l| l.split(['\r', '\n']))
        .collect();
    let mut fence: Option<String> = None;
    let mut fence_depth = 0;
    let mut indented: Option<&str> = None;
    let mut found: Option<&str> = None;
    for candidate in lines {
        let (quote_end, depth) = quote_prefix(candidate);
        let content = &candidate[quote_end..];
        let marker = fence_marker(content);
        if depth < fence_depth {
            fence = None;
        }
        if let Some(open) = &fence {
            let closes = marker.is_some_and(|(mark, rest)| {
                depth == fence_depth
                    && mark.starts_with(open.as_str())
                    && rest.chars().all(|c| c == ' ' || c == '\t')
            });
            if closes {
                fence = None;
            }
            continue;
        }
        if let Some((mark, rest)) = marker
            && !(mark.starts_with('`') && rest.contains('`'))
        {
            fence = Some(mark.to_owned());
            fence_depth = depth;
            continue;
        }
        if content.chars().all(char::is_whitespace)
            || is_heading(content)
            || candidate.trim_start_matches([' ', '\t']).starts_with('|')
        {
            continue;
        }
        if !is_indented_code(content) {
            found = Some(candidate);
            break;
        }
        indented.get_or_insert(candidate);
    }
    let line = found.or(indented).map(str::trim).unwrap_or("");
    let mut chars: &str = line;
    // `^(?:>\s*)+`
    while let Some(rest) = chars.strip_prefix('>') {
        chars = rest.trim_start();
    }
    // `^([-*]|\d+\.)\s+`
    let digits = chars.bytes().take_while(u8::is_ascii_digit).count();
    let mark = if chars.starts_with(['-', '*']) {
        1
    } else if digits > 0 && chars.as_bytes().get(digits) == Some(&b'.') {
        digits + 1
    } else {
        0
    };
    if mark > 0 && chars[mark..].starts_with(char::is_whitespace) {
        chars = chars[mark..].trim_start();
    }
    let chars: Vec<char> = chars.chars().collect();
    let mut code = Vec::new();
    let held = hold_code(&chars, &mut code);
    let linked = strip_markdown_links(&held);
    let plain = unwrap_emphasis(&linked, &[&['_', '_'], &['_']], true);
    let plain = unwrap_emphasis(&plain, &[&['*', '*'], &['*']], false);
    let plain = restore_code(&plain, &code);
    let end = (0..plain.len()).find(|&at| {
        matches!(plain[at], '.' | '!' | '?') && plain.get(at + 1).is_none_or(|c| c.is_whitespace())
    });
    match end {
        Some(at) => plain[..=at].iter().collect(),
        None => plain.iter().collect(),
    }
}

/// What is open beside a run: an agent's transcript, or one of the run's references.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PaneTab {
    /// An agent's thread, and the linked environment it is in when not the run's own.
    Thread {
        thread: String,
        env: Option<String>,
    },
    Reference {
        kind: String,
        key: String,
    },
}

/// The tabs beside a run and which one shows (the last when `tab` names none).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PaneState {
    pub tabs: Vec<PaneTab>,
    pub tab: Option<usize>,
}

// A link is typed into an address bar: what it holds is capped like the rest of the address.
const MOST_TABS: usize = 12;

impl PaneState {
    pub fn is_open(&self) -> bool {
        !self.tabs.is_empty()
    }

    /// `activeWorkflowPaneIndex`: the tab that shows, `None` with nothing open.
    pub fn active_index(&self) -> Option<usize> {
        let count = self.tabs.len();
        match self.tab {
            Some(tab) if tab < count => Some(tab),
            _ => count.checked_sub(1),
        }
    }

    pub fn active(&self) -> Option<&PaneTab> {
        self.tabs.get(self.active_index()?)
    }

    fn of(tabs: Vec<PaneTab>, active: usize) -> Self {
        if tabs.is_empty() {
            return Self::default();
        }
        let tab = (active != tabs.len() - 1).then_some(active);
        Self { tabs, tab }
    }

    /// `openWorkflowPaneTab`: shows `tab`, opening it after the others when it is not open.
    pub fn open(&self, tab: PaneTab) -> Self {
        if let Some(at) = self.tabs.iter().position(|open| *open == tab) {
            return Self::of(self.tabs.clone(), at);
        }
        let mut next = self.tabs.clone();
        next.push(tab);
        let skip = next.len().saturating_sub(MOST_TABS);
        let next: Vec<PaneTab> = next.into_iter().skip(skip).collect();
        let last = next.len() - 1;
        Self::of(next, last)
    }

    /// `closeWorkflowPaneTab`: the one beside it shows if it was showing.
    pub fn close(&self, index: usize) -> Self {
        if index >= self.tabs.len() {
            return self.clone();
        }
        let active = self.active_index().unwrap_or(0);
        let mut rest = self.tabs.clone();
        rest.remove(index);
        let shown = if active > index {
            active - 1
        } else {
            active.min(rest.len().saturating_sub(1))
        };
        Self::of(rest, shown)
    }

    /// `toggleWorkflowPaneTab`: asking for the tab that shows closes it.
    pub fn toggle(&self, tab: PaneTab) -> Self {
        match (self.active(), self.active_index()) {
            (Some(active), Some(index)) if *active == tab => self.close(index),
            _ => self.open(tab),
        }
    }
}

/// The page's address (`WorkflowsSearch`): the environment, the run, what is open beside it,
/// and the definition files (all of them, or `file` in the editor).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Search {
    pub env: Option<String>,
    pub run: Option<String>,
    pub pane: PaneState,
    pub definitions: bool,
    pub file: Option<String>,
}

impl Search {
    /// `/workflows?env=..&run=..`, its values checked as the route's `validateSearch` does.
    pub fn of_run(env: Option<&str>, run: &str) -> Self {
        Self {
            env: env.and_then(slice_param),
            run: slice_param(run),
            ..Self::default()
        }
    }

    pub fn editing(&self) -> bool {
        self.definitions || self.file.is_some()
    }

    /// The route holds a `Copy` page, so each search the app visits is kept once, for good.
    pub fn intern(self) -> &'static Search {
        thread_local! {
            static SEEN: std::cell::RefCell<Vec<&'static Search>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        SEEN.with(|seen| {
            let mut seen = seen.borrow_mut();
            if let Some(held) = seen.iter().find(|held| ***held == self) {
                return *held;
            }
            let held: &'static Search = Box::leak(Box::new(self));
            seen.push(held);
            held
        })
    }
}

/// `sliceParam`: at most 200 UTF-16 units, never splitting a surrogate pair; blank is none.
pub fn slice_param(value: &str) -> Option<String> {
    let units: Vec<u16> = value.encode_utf16().collect();
    let mut end = units.len().min(200);
    if end == 200 && units.len() > 200 && (0xd800..=0xdbff).contains(&units[199]) {
        end = 199;
    }
    let sliced = String::from_utf16_lossy(&units[..end]);
    (!sliced.trim().is_empty()).then_some(sliced)
}

/// `diskChange`: what a new version of the file on disk means for an editor holding `baseline`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskChange {
    Follow,
    Stale,
    Settle,
    Ignore,
}

pub fn disk_change(source: &str, baseline: &str, dirty: bool, saving: Option<&str>) -> DiskChange {
    if let Some(saving) = saving {
        return if source == saving {
            DiskChange::Ignore
        } else {
            DiskChange::Stale
        };
    }
    match (source == baseline, dirty) {
        (true, true) => DiskChange::Settle,
        (true, false) => DiskChange::Ignore,
        (false, true) => DiskChange::Stale,
        (false, false) => DiskChange::Follow,
    }
}

/// One change on disk the person has not settled; each change is its own, even with the same
/// text, so it carries the moment it was seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaleChange {
    pub source: String,
    pub seen: u64,
}

/// `staleAfterSave`: the change the person saved over is settled, any later one stays.
pub fn stale_after_save(
    now: Option<StaleChange>,
    overwrote: Option<&StaleChange>,
) -> Option<StaleChange> {
    if now.as_ref() == overwrote { None } else { now }
}

#[cfg(test)]
mod tests;
