//! The command palette's items, groups and search (`apps/web/src/components/CommandPalette.tsx`,
//! `CommandPalette.logic.ts`, `CommandPaletteThreadActions.tsx`, `CommandPaletteThemeItems.tsx`
//! and `CommandPaletteProjectItems.tsx`), for the single local environment this client serves.

use super::palette_search::{
    self as search, Field, Hint, Match, Opens, Pick, PullRequest, Subject,
};
use super::shell::Project;
use super::keybindings::{self, Rule, WhenContext};
use super::snooze::Preset;
use super::{Section, Shell, ThreadShell, timestamp_ms};
use crate::i18n::{number, t, t_ctx, t_with};
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::prefs::ThemePreference;
use crate::theme::{Appearance, Card, Preview};
use gpui_kit::assets::IconName as Lucide;
use serde_json::Value;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

pub const RECENT_THREAD_LIMIT: usize = 12;
const MESSAGE_LIMIT: usize = 10;
const MESSAGE_PREFIX: f64 = 0.8;
const NEW_THREAD_IN: &str = "projects";
const NO_PROJECT: &str = "new-thread-in:no-project";
const ADD_PROJECT: &str = "action:add-project";
const HOSTED_APP_URL: &str = "https://app.t3.codes";

/// The keybinding command a row shows the shortcut of (`shortcutCommand`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    NewLocal,
    NewWithoutProject,
    Find,
    CopyReference,
    Pin,
    Settle,
    FilePicker,
    ProjectSearch,
    ThemeSelect,
    AppearanceCycle,
    ThemeEditor,
    Usage,
    FocusNext,
    FocusPrevious,
    /// `thread.jump.N`, 1-based as the row shows it.
    Jump(u8),
}

impl Shortcut {
    pub fn command(self) -> String {
        match self {
            Shortcut::NewLocal => "chat.newLocal",
            Shortcut::NewWithoutProject => "chat.newWithoutProject",
            Shortcut::Find => "chat.find",
            Shortcut::CopyReference => "thread.copyReference",
            Shortcut::Pin => "thread.pin",
            Shortcut::Settle => "thread.settle",
            Shortcut::FilePicker => "filePicker.toggle",
            Shortcut::ProjectSearch => "projectSearch.toggle",
            Shortcut::ThemeSelect => "theme.select",
            Shortcut::AppearanceCycle => "appearance.cycle",
            Shortcut::ThemeEditor => "themeEditor.toggle",
            Shortcut::Usage => "usage.open",
            Shortcut::FocusNext => "workspace.focusNext",
            Shortcut::FocusPrevious => "workspace.focusPrevious",
            Shortcut::Jump(n) => return format!("thread.jump.{n}"),
        }
        .to_owned()
    }

    /// `shortcutLabelForCommand(keybindings, item.shortcutCommand)`.
    pub fn label(self, rules: &[Rule], mac: bool) -> Option<String> {
        keybindings::label_for_command(rules, &self.command(), &WhenContext::new(mac))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
    None,
    Lucide(Lucide),
    Project(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Title {
    Plain(String),
    /// "New thread in **project**".
    NewThreadIn(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThreadLine {
    pub project: Option<String>,
    pub environment: String,
    pub branch: Option<String>,
    pub worktree: bool,
    pub driver: Option<String>,
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Description {
    Text(String),
    Thread(ThreadLine),
    Project {
        current: bool,
        location: String,
        root: String,
    },
    Hint(Hint),
    Message {
        user: bool,
        snippet: String,
        ranges: Vec<Range<usize>>,
    },
}

/// `resolveThreadStatusPill`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pill {
    Approval,
    Input,
    Guest,
    Working,
    Connecting,
    Waiting,
    Failed,
    Completed,
}

impl Pill {
    pub fn label(self) -> String {
        match self {
            Pill::Approval => t("Pending Approval"),
            Pill::Input => t("Awaiting Input"),
            Pill::Guest => t("Guest Request"),
            Pill::Working => t("Working"),
            Pill::Connecting => t("Connecting"),
            Pill::Waiting => t("Waiting"),
            Pill::Failed => t("Failed"),
            Pill::Completed => t("Completed"),
        }
    }

    fn of(thread: &ThreadShell) -> Option<Pill> {
        let request = thread
            .pending_runtime_request
            .as_ref()
            .map(|r| r.get("kind").and_then(Value::as_str) == Some("user_input"));
        let visited = timestamp_ms(thread.last_visited_at.as_deref());
        let failed_at = timestamp_ms(
            thread
                .latest_run_completed_at
                .as_deref()
                .or(thread.updated_at.as_deref()),
        );
        Some(match (request, thread.status.as_str()) {
            (Some(false), _) => Pill::Approval,
            (Some(true), _) => Pill::Input,
            _ if thread.pending_guest_message_count.unwrap_or(0) > 0 => Pill::Guest,
            (_, "running") if thread.blocked_on_thread_wait == Some(true) => Pill::Waiting,
            (_, "running" | "waiting") => Pill::Working,
            (_, "preparing" | "starting" | "queued") => Pill::Connecting,
            (_, "failed")
                if visited.is_none() || failed_at.zip(visited).is_none_or(|(f, v)| f > v) =>
            {
                Pill::Failed
            }
            _ if thread.is_unread() => Pill::Completed,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ThreadOp {
    Pin,
    Unpin,
    Settle,
    Unsettle,
    Snooze(String),
    Unsnooze,
    RegenerateTitle,
    MarkUnread,
    AutoSettle(bool),
    Archive,
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    NewThread(Option<String>),
    NewThreadWithoutProject,
    OpenThread(String),
    OpenProject(String),
    AddProject,
    Settings,
    Appearance(ThemePreference),
    /// `CommandPaletteThemeItems`' theme row: a single-appearance palette takes that half,
    /// anything else (T3 Code is `None`) becomes the whole theme.
    Theme {
        id: Option<String>,
        half: Option<Appearance>,
    },
    Copy {
        text: String,
        notice: Option<&'static str>,
    },
    Thread(String, ThreadOp),
    ProjectPin(String, bool),
    /// `navigate({ to: "/pull-requests" })`, `/issues`, `/usage`.
    PullRequests,
    Issues,
    Usage,
    /// `navigate({ to: "/workflows" })`.
    Workflows,
    /// `openThreadFind` on the shown thread.
    FindInThread,
    /// `toggleThemeEditorForTheme`.
    ThemeEditor,
    /// `openChildSearch("files" | "content")`: the file picker or the content search.
    FilePicker,
    ProjectSearch,
    /// A feature this client does not have yet; running it says so.
    Unavailable(&'static str),
}

#[derive(Clone, Debug)]
pub struct Submenu {
    pub icon: Lucide,
    pub groups: Vec<Group>,
}

#[derive(Clone, Debug)]
pub enum Target {
    Run(Action),
    Submenu(Submenu),
}

#[derive(Clone, Debug)]
pub struct ProjectPin {
    pub project_id: String,
    pub name: String,
    pub pinned: bool,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub value: String,
    pub title: Title,
    /// The title as plain text, which search reads.
    pub name: String,
    terms: Rc<Vec<Field>>,
    pub description: Option<Description>,
    pub icon: Icon,
    pub shortcut: Option<Shortcut>,
    pub disabled: bool,
    /// Listed last in its group, and it never decides where the group ranks.
    pub secondary: bool,
    pub status: Option<Pill>,
    /// Muted text at the end of the title line, such as "Current".
    pub trailing: Option<String>,
    /// A theme row's preview circles, after `trailing`.
    pub swatches: Vec<(Appearance, Preview)>,
    pub timestamp: Option<String>,
    pub pin: Option<ProjectPin>,
    pub subject: Option<Rc<Subject>>,
    pub target: Target,
}

impl Item {
    fn new(value: impl Into<String>, name: impl Into<String>, icon: Icon, target: Target) -> Self {
        let name = name.into();
        Self {
            value: value.into(),
            title: Title::Plain(name.clone()),
            terms: Rc::new(vec![Field::new(&name)]),
            name,
            description: None,
            icon,
            shortcut: None,
            disabled: false,
            secondary: false,
            status: None,
            trailing: None,
            swatches: Vec::new(),
            timestamp: None,
            pin: None,
            subject: None,
            target,
        }
    }

    fn action(value: &str, name: &str, icon: Lucide, action: Action) -> Self {
        Self::new(value, name, Icon::Lucide(icon), Target::Run(action))
    }

    fn submenu(value: &str, name: &str, icon: Lucide, label: &str, items: Vec<Item>) -> Self {
        Self::new(
            value,
            name,
            Icon::Lucide(icon),
            Target::Submenu(Submenu {
                icon,
                groups: vec![Group {
                    value: value.to_owned(),
                    label: label.to_owned(),
                    items: items.into_iter().map(Rc::new).collect(),
                }],
            }),
        )
    }

    /// The search keywords after the title; a first keyword equal to the title is the title.
    fn terms(mut self, terms: &[&str]) -> Self {
        let mut fields = vec![Field::new(&self.name)];
        let skip = usize::from(terms.first() == Some(&self.name.as_str()));
        fields.extend(terms[skip..].iter().map(|t| Field::new(t)));
        self.terms = Rc::new(fields);
        self
    }

    fn describe(mut self, text: impl Into<String>) -> Self {
        self.description = Some(Description::Text(text.into()));
        self
    }

    fn shortcut(mut self, shortcut: Shortcut) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn is_submenu(&self) -> bool {
        matches!(self.target, Target::Submenu(_))
    }

    fn score(&self, normalized: &str, now: f64, typos: bool) -> Option<Match> {
        let found = match &self.subject {
            Some(subject) => search::score_thread(normalized, subject, now, typos),
            None => search::score_terms(normalized, &self.terms, typos),
        }?;
        Some(if self.secondary {
            Match {
                group_quality: Some(0.),
                ..found
            }
        } else {
            found
        })
    }
}

#[derive(Clone, Debug)]
pub struct Group {
    pub value: String,
    pub label: String,
    pub items: Vec<Rc<Item>>,
}

fn group(value: &str, label: &str, items: Vec<Rc<Item>>) -> Group {
    Group {
        value: value.to_owned(),
        label: label.to_owned(),
        items,
    }
}

/// The one environment's server config, as the palette reads it.
#[derive(Clone, Debug, Default)]
pub struct Environment {
    pub id: String,
    pub loaded: bool,
    pub connected: bool,
    pub scratch_root: Option<String>,
    pub thread_find: bool,
    pub triage: bool,
    pub issues: bool,
    pub project_organization: bool,
    pub auto_settle_opt_out: bool,
    pub workflows: bool,
    pub new_projects_root: bool,
}

impl Environment {
    pub fn from_config(raw: &Value, connected: bool) -> Self {
        let capability = |name: &str| {
            raw.pointer(&format!("/environment/capabilities/{name}"))
                .and_then(Value::as_bool)
                == Some(true)
        };
        let text = |pointer: &str| {
            raw.pointer(pointer)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        Self {
            id: text("/environment/environmentId").unwrap_or_default(),
            loaded: !raw.is_null(),
            connected,
            scratch_root: text("/scratchWorkspaceRoot").filter(|_| connected),
            thread_find: raw.get("threadFind").and_then(Value::as_bool) == Some(true),
            triage: capability("triage"),
            issues: capability("issues"),
            project_organization: capability("projectOrganization"),
            auto_settle_opt_out: capability("threadAutoSettleOptOut"),
            workflows: raw
                .pointer("/settings/workflowsEnabled")
                .and_then(Value::as_bool)
                == Some(true),
            new_projects_root: connected && text("/newProjectsRoot").is_some(),
        }
    }
}

pub struct Input<'a> {
    pub shell: &'a Shell,
    pub environment: &'a Environment,
    /// Provider instance id to driver.
    pub drivers: &'a HashMap<String, String>,
    pub active_thread: Option<&'a str>,
    /// The project a draft on screen belongs to.
    pub draft_project: Option<&'a str>,
    pub appearance: &'a ThemePreference,
    /// The theme cards (`useThemeCards`) and the one painting now.
    pub themes: &'a [Card],
    pub current_theme: Option<&'a str>,
    pub snooze_presets: &'a [Preset],
    pub now: chrono::DateTime<chrono::Utc>,
}

/// Everything a palette session lists before a query narrows it.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub actions: Vec<Rc<Item>>,
    pub recent: Vec<Rc<Item>>,
    pub threads: Vec<Rc<Item>>,
    pub projects: Vec<Rc<Item>>,
    pub new_thread_in: Option<Submenu>,
}

fn local() -> String {
    t_ctx("Local", "machine location")
}

fn same_path(a: &str, b: &str) -> bool {
    let trim = |p: &str| p.trim_end_matches(['/', '\\']).to_owned();
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        trim(a).eq_ignore_ascii_case(&trim(b))
    } else {
        trim(a) == trim(b)
    }
}

/// `formatRelativeTimeLabel`.
pub fn relative_label(iso: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Some(at) = timestamp_ms(Some(iso)) else {
        return String::new();
    };
    let seconds = (now.timestamp_millis() - at).max(0) / 1000;
    let count = |n: i64| number(n);
    match seconds {
        0..60 => t("just now"),
        60..3600 => t_with("{count}m ago", &[("count", &count(seconds / 60))]),
        3600..86400 => t_with("{count}h ago", &[("count", &count(seconds / 3600))]),
        _ => t_with("{count}d ago", &[("count", &count(seconds / 86400))]),
    }
}

fn opens(thread: &ThreadShell) -> Option<Opens> {
    let opens = thread.opens.as_ref()?;
    Some(Opens {
        opened_at: opens.get("openedAt")?.as_f64()?,
        score: opens.get("score")?.as_f64()?,
        picks: opens
            .get("picks")
            .and_then(Value::as_array)
            .map(|picks| {
                picks
                    .iter()
                    .filter_map(|p| {
                        Some(Pick {
                            query: p.get("query")?.as_str()?.to_owned(),
                            at: p.get("at")?.as_f64()?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// `visibleThreadPullRequests`, newest first.
fn visible_pull_requests(thread: &ThreadShell) -> Vec<&Value> {
    let mut links: Vec<&Value> = thread
        .pull_requests
        .iter()
        .flatten()
        .filter(|link| link.get("source").and_then(Value::as_str) != Some("stack-dismissed"))
        .collect();
    let updated = |link: &Value| {
        timestamp_ms(
            link.pointer("/snapshot/updatedAt")
                .and_then(Value::as_str)
                .or_else(|| link.get("linkedAt").and_then(Value::as_str)),
        )
        .unwrap_or(0)
    };
    links.sort_by_key(|link| std::cmp::Reverse(updated(link)));
    links
}

/// `threadSearchPullRequests`: every pull request matches by number and link, the newest three
/// by title too.
fn search_pull_requests(thread: &ThreadShell) -> Vec<PullRequest> {
    let entry = |link: &Value, title: Option<String>| {
        let number = link.get("number").and_then(Value::as_u64)?;
        let repository = link.get("repository").and_then(Value::as_str).unwrap_or("");
        let url = link.get("url").and_then(Value::as_str).unwrap_or("");
        Some(PullRequest {
            number,
            title,
            references: vec![format!("{repository}#{number}"), url.to_owned()],
        })
    };
    let links = visible_pull_requests(thread);
    if !links.is_empty() {
        return links
            .into_iter()
            .enumerate()
            .filter_map(|(index, link)| {
                let title = (index < 3)
                    .then(|| link.pointer("/snapshot/title").and_then(Value::as_str))
                    .flatten()
                    .map(str::to_owned);
                entry(link, title)
            })
            .collect();
    }
    [&thread.branch_pull_request, &thread.linked_pull_request]
        .into_iter()
        .flatten()
        .filter_map(|link| entry(link, None))
        .collect()
}

/// `getThreadSortTimestamp(thread, "updated_at")`: what the user last wrote.
fn activity_at(thread: &ThreadShell) -> Option<f64> {
    timestamp_ms(
        thread
            .latest_user_authored_message_at
            .as_deref()
            .or(thread.latest_user_message_at.as_deref())
            .or(thread.created_at.as_deref())
            .or(thread.updated_at.as_deref()),
    )
    .map(|ms| ms as f64)
}

/// A thread the composer's `@` menu offers (`ComposerThreadItem`).
#[derive(Clone, Debug, PartialEq)]
pub struct MentionThread {
    pub id: String,
    /// The server's id for the environment that holds it.
    pub environment_id: String,
    pub title: String,
    pub description: String,
}

/// Where a candidate thread is, as the composer sees it: its environment's server id, and the
/// linked machine's name when it is not the composer's own environment.
pub struct MentionPlace {
    pub environment_id: String,
    pub machine: Option<String>,
}

/// The threads the `@` menu can offer, with their search subjects folded once
/// (`threadSearchSubject`'s cache), so a keystroke only scores them.
pub struct MentionCandidates(Vec<(MentionThread, Subject)>);

/// `matchComposerThreadItems`' candidates: threads on the composer's environment and on the
/// machines it links to (`place` says which, `None` for neither), without the composer's own
/// thread, subagents, workflow steps or other threads' side chats.
pub fn mention_candidates(
    shell: &Shell,
    current: Option<&str>,
    place: impl Fn(&ThreadShell) -> Option<MentionPlace>,
) -> MentionCandidates {
    // Closing an unused side chat deletes it, so only one with a message is offered.
    let own_side_chat = |thread: &ThreadShell, here: bool| {
        here && thread.lineage.side_chat == Some(true)
            && current.is_some()
            && thread.lineage.parent_thread_id.as_deref() == current
            && thread.latest_user_message_at.is_some()
    };
    let listed = |thread: &ThreadShell| thread.is_listed();
    MentionCandidates(
        shell
            .threads
            .iter()
            .filter_map(|thread| Some((thread, place(thread)?)))
            .filter(|(t, place)| {
                let here = place.machine.is_none();
                !(here && Some(t.id.as_str()) == current) && (listed(t) || own_side_chat(t, here))
            })
            .map(|(thread, place)| {
                let mut subject = Subject::new(
                    &thread.id,
                    &thread.title,
                    thread.branch.as_deref(),
                    None,
                    search_pull_requests(thread),
                );
                subject.activity_at = activity_at(thread);
                // `picks: false`: a pick would show up unexplained here.
                subject.opens = opens(thread).map(|opens| Opens {
                    picks: Vec::new(),
                    ..opens
                });
                let item = MentionThread {
                    id: thread.id.clone(),
                    title: thread.title.clone(),
                    description: match &place.machine {
                        _ if own_side_chat(thread, place.machine.is_none()) => t("Side chat"),
                        None => t_ctx("Thread", "noun, search result type"),
                        Some(machine) => t_with("Thread on {machine}", &[("machine", machine)]),
                    },
                    environment_id: place.environment_id,
                };
                (item, subject)
            })
            .collect(),
    )
}

/// `COMPOSER_THREAD_RESULT_LIMIT`.
const MENTION_THREAD_LIMIT: usize = 5;

impl MentionCandidates {
    /// The best five for `query`, ranked as the palette ranks threads. A bare `@` lists none.
    pub fn rank(&self, query: &str, now: f64) -> Vec<MentionThread> {
        let normalized = search::fold_query(query);
        if normalized.is_empty() {
            return Vec::new();
        }
        let items: Vec<&(MentionThread, Subject)> = self.0.iter().collect();
        search::rank_groups(vec![((), items)], |(_, subject), typos| {
            search::score_thread(&normalized, subject, now, typos)
        })
        .into_iter()
        .flat_map(|(_, items)| items)
        .take(MENTION_THREAD_LIMIT)
        .map(|((thread, _), _)| thread.clone())
        .collect()
    }
}

fn hosted_thread_link(environment_id: &str, thread_id: &str) -> String {
    let segment = |id: &str| {
        id.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    format!(
        "{HOSTED_APP_URL}/threads/{}/{}",
        segment(environment_id),
        segment(thread_id)
    )
}

/// `resolveThreadReferenceCopyTarget`: the thread's pull request link, else a link that
/// opens the thread from anywhere.
pub fn copy_reference(thread: &ThreadShell, environment_id: &str) -> Action {
    match pull_request_url(thread) {
        Some(text) => Action::Copy {
            text,
            notice: None,
        },
        None => Action::Copy {
            text: hosted_thread_link(environment_id, &thread.id),
            notice: None,
        },
    }
}

fn pull_request_url(thread: &ThreadShell) -> Option<String> {
    visible_pull_requests(thread)
        .first()
        .and_then(|link| link.get("url"))
        .or_else(|| {
            thread
                .linked_pull_request
                .as_ref()
                .and_then(|l| l.get("url"))
        })
        .or_else(|| {
            thread
                .branch_pull_request
                .as_ref()
                .and_then(|l| l.get("url"))
        })
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn reference_item(thread: &ThreadShell, environment_id: &str) -> Item {
    let action = copy_reference(thread, environment_id);
    let item = match pull_request_url(thread) {
        Some(url) => Item::action(
            "action:copy-thread-reference",
            &t("Copy PR link"),
            Lucide::Link,
            action,
        )
        .terms(&["copy", "pull request", "link", "reference"])
        .describe(url),
        None => Item::action(
            "action:copy-thread-reference",
            &t("Copy thread"),
            Lucide::Link,
            action,
        )
        .terms(&["copy", "thread", "thread id", "reference"])
        .describe(thread.title.clone()),
    };
    item.shortcut(Shortcut::CopyReference)
}

fn unavailable(feature: &'static str) -> Action {
    Action::Unavailable(feature)
}

fn thread_item(thread: &ThreadShell, input: &Input, projects: &HashMap<&str, &Project>) -> Item {
    let project = projects.get(thread.project_id.as_str());
    let project_title = project.map(|p| p.title.clone());
    let current = input.active_thread == Some(thread.id.as_str());
    let title = thread.display_title();
    let mut subject = Subject::new(
        &thread.id,
        title,
        thread.branch.as_deref(),
        project_title.as_deref(),
        search_pull_requests(thread),
    );
    subject.activity_at = activity_at(thread);
    subject.opens = opens(thread);
    let mut item = Item::new(
        format!("thread:{}", thread.id),
        title,
        Icon::Lucide(Lucide::MessageSquare),
        Target::Run(Action::OpenThread(thread.id.clone())),
    );
    item.description = Some(Description::Thread(ThreadLine {
        project: project_title,
        environment: local(),
        branch: thread.branch.clone().filter(|b| !b.trim().is_empty()),
        worktree: thread
            .worktree_path
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty()),
        driver: thread
            .provider_instance_id
            .as_deref()
            .and_then(|id| input.drivers.get(id))
            .cloned(),
        current,
    }));
    item.timestamp = thread
        .latest_user_message_at
        .as_deref()
        .or(thread.updated_at.as_deref())
        .or(thread.created_at.as_deref())
        .map(|at| relative_label(at, input.now));
    item.status = Pill::of(thread);
    item.secondary = current;
    item.subject = Some(Rc::new(subject));
    item
}

/// `buildSidebarProjectPickerEntries`: unarchived projects, the current one first, then the
/// pinned, then by their latest thread.
fn picker_projects<'a>(shell: &'a Shell, current: Option<&str>) -> Vec<&'a Project> {
    let mut latest: HashMap<&str, i64> = HashMap::new();
    for thread in &shell.threads {
        let at = timestamp_ms(thread.updated_at.as_deref()).unwrap_or(0);
        let entry = latest.entry(thread.project_id.as_str()).or_insert(at);
        *entry = (*entry).max(at);
    }
    let mut projects: Vec<&Project> = shell
        .projects
        .iter()
        .filter(|p| p.archived_at.is_none())
        .collect();
    projects.sort_by(|a, b| {
        let key = |p: &Project| {
            (
                Some(p.id.as_str()) != current,
                p.pinned_at.is_none(),
                p.pinned_at.clone(),
                std::cmp::Reverse(latest.get(p.id.as_str()).copied().unwrap_or(0)),
            )
        };
        key(a).cmp(&key(b)).then_with(|| a.title.cmp(&b.title))
    });
    projects
}

fn project_pin(project: &Project, environment: &Environment) -> Option<ProjectPin> {
    environment.project_organization.then(|| ProjectPin {
        project_id: project.id.clone(),
        name: project.title.clone(),
        pinned: project.pinned_at.is_some(),
    })
}

/// `newThreadNoProjectIndex`: after the pinned projects and the first unpinned one, or at
/// the scratch project's own place when it is pinned or current.
fn no_project_index(entries: &[(bool, bool, bool)]) -> usize {
    let projects = entries.iter().filter(|(scratch, ..)| !scratch).count();
    if let Some(at) = entries.iter().position(|(scratch, ..)| *scratch) {
        let (_, pinned, preferred) = entries[at];
        if pinned || preferred {
            return entries[..at]
                .iter()
                .filter(|(scratch, ..)| !scratch)
                .count();
        }
    }
    let pinned = entries
        .iter()
        .filter(|(scratch, pinned, _)| !scratch && *pinned)
        .count();
    (pinned + 1).min(projects)
}

/// `enumerateCommandPaletteItems`: Ctrl+1 to Ctrl+9 on the project rows as shown.
fn number_projects(items: &[Rc<Item>]) -> Vec<Rc<Item>> {
    let mut next = 0u8;
    items
        .iter()
        .map(|item| {
            if item.value == NO_PROJECT || item.value == ADD_PROJECT || item.is_submenu() {
                return item.clone();
            }
            next += 1;
            let shortcut = (next <= 9).then_some(Shortcut::Jump(next));
            if item.shortcut == shortcut {
                item.clone()
            } else {
                Rc::new(Item {
                    shortcut,
                    ..(**item).clone()
                })
            }
        })
        .collect()
}

fn snooze_items(thread_id: &str, presets: &[Preset], disabled: bool) -> Vec<Item> {
    let mut items: Vec<Item> = presets
        .iter()
        .map(|preset| {
            let item = Item::new(
                format!("thread-action:snooze:{}", preset.label),
                preset.label.clone(),
                Icon::None,
                Target::Run(Action::Thread(
                    thread_id.to_owned(),
                    ThreadOp::Snooze(preset.until.clone()),
                )),
            )
            .disabled(disabled);
            if preset.detail.is_empty() {
                item
            } else {
                item.describe(preset.detail.clone())
            }
        })
        .collect();
    items.push(
        Item::new(
            "thread-action:snooze:custom",
            t("Custom…"),
            Icon::None,
            Target::Run(unavailable("Custom snooze times are")),
        )
        .disabled(disabled),
    );
    items
}

/// `useCommandPaletteThreadActions`: the open thread's menu (`buildThreadActionMenuItems`)
/// without rename and project settings, which the palette has rows of its own for.
fn thread_actions(thread: &ThreadShell, project: Option<&Project>, input: &Input) -> Vec<Item> {
    let env = input.environment;
    let id = thread.id.as_str();
    let op = |op: ThreadOp| Action::Thread(id.to_owned(), op);
    let value = |suffix: &str| format!("thread-action:{suffix}");
    let now = input.now.timestamp_millis();
    let running = matches!(thread.status.as_str(), "preparing" | "starting" | "running");
    let mut items = Vec::new();
    if let Some(branch) = thread.branch.as_deref().filter(|b| !b.is_empty()) {
        items.push(Item::action(
            &value("new-thread-on-branch"),
            &t_with("New thread on {branch}", &[("branch", branch)]),
            Lucide::MessageSquarePlus,
            unavailable("New threads on a chosen branch are"),
        ));
    }
    if env.loaded {
        let pinned = thread.pinned_at.is_some();
        items.push(
            Item::action(
                &value(if pinned { "unpin" } else { "pin" }),
                &if pinned { t("Unpin thread") } else { t("Pin thread") },
                if pinned { Lucide::PinOff } else { Lucide::Pin },
                op(if pinned {
                    ThreadOp::Unpin
                } else {
                    ThreadOp::Pin
                }),
            )
            .shortcut(Shortcut::Pin),
        );
        let settled = thread.settled_override.as_deref() == Some("settled");
        items.push(
            Item::action(
                &value(if settled { "unsettle" } else { "settle" }),
                &if settled {
                    t("Un-settle thread")
                } else {
                    t("Settle thread")
                },
                Lucide::CircleCheck,
                op(if settled {
                    ThreadOp::Unsettle
                } else {
                    ThreadOp::Settle
                }),
            )
            .shortcut(Shortcut::Settle),
        );
        if thread.section(now) == Section::Snoozed {
            items.push(Item::action(
                &value("unsnooze"),
                &t("Wake thread"),
                Lucide::Clock,
                op(ThreadOp::Unsnooze),
            ));
        } else {
            let blocked = thread
                .pending_runtime_request
                .as_ref()
                .is_some_and(|r| r.get("kind").and_then(Value::as_str) != Some("user_input"))
                || thread.pending_guest_message_count.unwrap_or(0) > 0;
            items.push(
                Item::submenu(
                    &value("snooze"),
                    &t_ctx("Snooze", "verb, snooze the thread"),
                    Lucide::Clock,
                    &t_ctx("Snooze", "verb, snooze the thread"),
                    snooze_items(id, input.snooze_presets, blocked),
                )
                .disabled(blocked),
            );
        }
        let regenerating = thread
            .title_regeneration
            .as_ref()
            .is_some_and(|r| !r.is_null());
        items.push(
            Item::action(
                &value("regenerate-title"),
                &if regenerating {
                    t("Regenerating…")
                } else {
                    t("Regenerate title")
                },
                Lucide::RefreshCw,
                op(ThreadOp::RegenerateTitle),
            )
            .disabled(regenerating),
        );
    }
    if thread.latest_run_completed_at.is_some() && !running {
        items.push(Item::action(
            &value("mark-unread"),
            &t("Mark unread"),
            Lucide::MailOpen,
            op(ThreadOp::MarkUnread),
        ));
    }
    if env.auto_settle_opt_out {
        let enabled = thread.auto_settle_disabled_at.is_none();
        items.push(Item::submenu(
            &value("auto-settle"),
            &t("Auto-settle behavior"),
            Lucide::Timer,
            &t("Auto-settle behavior"),
            vec![
                Item::new(
                    value("auto-settle:enabled"),
                    t("Follow settings"),
                    Icon::None,
                    Target::Run(op(ThreadOp::AutoSettle(true))),
                ),
                Item::new(
                    value("auto-settle:disabled"),
                    t_ctx("Never", "auto-settle never"),
                    Icon::None,
                    Target::Run(op(ThreadOp::AutoSettle(false))),
                ),
            ]
            .into_iter()
            .zip([enabled, !enabled])
            .map(|(item, checked)| Item {
                trailing: checked.then(|| t_jsx("Current")),
                ..item
            })
            .collect(),
        ));
    }
    let path = thread
        .worktree_path
        .clone()
        .or_else(|| project.map(|p| p.workspace_root.clone()))
        .filter(|p| !p.is_empty());
    let mut copies = vec![Item::action(
        &value("copy-path"),
        &t_ctx("Path", "copy the file path"),
        Lucide::Folder,
        match path {
            Some(text) => Action::Copy { text, notice: None },
            None => unavailable("Copying a path for this thread is"),
        },
    )];
    if let Some(branch) = thread.branch.clone().filter(|b| !b.is_empty()) {
        copies.push(Item::action(
            &value("copy-branch"),
            &t_ctx("Branch", "copy the git branch name"),
            Lucide::GitBranch,
            Action::Copy {
                text: branch,
                notice: None,
            },
        ));
    }
    copies.push(Item::action(
        &value("copy-thread"),
        &t_ctx("Thread", "copy the thread contents"),
        Lucide::MessageSquare,
        Action::Copy {
            text: hosted_thread_link(&env.id, id),
            notice: None,
        },
    ));
    copies.push(Item::action(
        &value("copy-thread-id"),
        &t("Thread ID"),
        Lucide::Hash,
        Action::Copy {
            text: id.to_owned(),
            notice: None,
        },
    ));
    items.push(Item::submenu(
        &value("copy"),
        &t_ctx("Copy", "submenu of things to copy"),
        Lucide::Copy,
        &t_ctx("Copy", "submenu of things to copy"),
        copies,
    ));
    items.push(
        Item::action(
            &value("archive"),
            &t("Archive thread"),
            Lucide::Archive,
            op(ThreadOp::Archive),
        )
        .disabled(running),
    );
    items.push(Item::action(
        &value("delete"),
        &t_ctx("Delete", "verb, delete the thread"),
        Lucide::Trash,
        op(ThreadOp::Delete),
    ));
    items
}

/// `useCommandPaletteThemeItems`: the standard theme, the built-in and published palettes,
/// and the three appearances.
fn theme_items(input: &Input) -> [Item; 3] {
    let appearance = input.appearance;
    let themes = input
        .themes
        .iter()
        .map(|card| {
            let value = match &card.id {
                None => "theme:standard".to_owned(),
                Some(id) => format!("theme:palette:{id}"),
            };
            let half = match (&card.id, card.previews.as_slice()) {
                (Some(_), [(mode, _)]) => Some(*mode),
                _ => None,
            };
            let item = Item::action(
                &value,
                &card.label,
                Lucide::Palette,
                Action::Theme {
                    id: card.id.clone(),
                    half,
                },
            )
            .terms(&[&card.label, "theme", "appearance"]);
            Item {
                description: half.map(|mode| {
                    Description::Text(if mode == Appearance::Dark {
                        t("For dark mode")
                    } else {
                        t("For light mode")
                    })
                }),
                trailing: (card.id.as_deref() == input.current_theme)
                    .then(|| t_jsx_ctx("Current", "the theme or mode in use now")),
                swatches: card.previews.clone(),
                ..item
            }
        })
        .collect();
    let appearances = [
        (ThemePreference::System, "System", t("System"), Lucide::Monitor),
        (ThemePreference::Light, "Light", t("Light"), Lucide::Sun),
        (ThemePreference::Dark, "Dark", t("Dark"), Lucide::Moon),
    ]
    .into_iter()
    .map(|(mode, english, label, icon)| {
        let current = &mode == appearance;
        let item = Item::action(
            &format!("appearance:{}", english.to_lowercase()),
            &label,
            icon,
            Action::Appearance(mode),
        )
        .terms(&[&label, english, "appearance", "mode"]);
        Item {
            trailing: current.then(|| t_jsx_ctx("Current", "the theme or mode in use now")),
            ..item
        }
    })
    .collect();
    [
        Item::submenu(
            "action:change-theme",
            &t("Change theme"),
            Lucide::Palette,
            &t("Change theme"),
            themes,
        )
        .terms(&["change theme", "appearance", "colors", "palette"])
        .shortcut(Shortcut::ThemeSelect),
        Item::submenu(
            "action:change-appearance",
            &t("Change appearance"),
            Lucide::Monitor,
            &t("Change appearance"),
            appearances,
        )
        .terms(&[
            "change appearance",
            "light",
            "dark",
            "system",
            "mode",
            "toggle",
        ])
        .shortcut(Shortcut::AppearanceCycle),
        Item::action(
            "action:theme-editor",
            &t("Toggle theme editor"),
            Lucide::Palette,
            Action::ThemeEditor,
        )
        .terms(&["theme", "appearance", "colors", "palette", "customize"])
        .shortcut(Shortcut::ThemeEditor),
    ]
}

/// The palette's rows before a query: actions in the web's order, recent threads, and the
/// thread and project rows only a search lists.
pub fn build(input: &Input) -> Catalog {
    let shell = input.shell;
    let env = input.environment;
    let projects_by_id: HashMap<&str, &Project> =
        shell.projects.iter().map(|p| (p.id.as_str(), p)).collect();
    let active = input.active_thread.and_then(|id| shell.thread(id));
    let contextual_id = active
        .map(|t| t.project_id.as_str())
        .or(input.draft_project)
        .or_else(|| shell.default_project().map(|p| p.id.as_str()));
    let contextual = contextual_id.and_then(|id| projects_by_id.get(id).copied());
    let picker = picker_projects(shell, contextual_id);
    let is_scratch = |project: &Project| {
        env.scratch_root
            .as_deref()
            .is_some_and(|root| same_path(&project.workspace_root, root))
    };

    let mut new_thread_in: Vec<Rc<Item>> = picker
        .iter()
        .filter(|p| !is_scratch(p))
        .map(|project| {
            let mut item = Item::new(
                format!("new-thread-in:{}", project.id),
                project.title.clone(),
                Icon::Project(project.title.clone()),
                Target::Run(Action::NewThread(Some(project.id.clone()))),
            )
            .terms(&[&project.title, &project.workspace_root, &local()]);
            item.description = Some(Description::Project {
                current: Some(project.id.as_str()) == contextual_id,
                location: local(),
                root: project.workspace_root.clone(),
            });
            item.pin = project_pin(project, env);
            Rc::new(item)
        })
        .collect();
    if env.scratch_root.is_some() {
        let entries: Vec<(bool, bool, bool)> = picker
            .iter()
            .map(|p| {
                (
                    is_scratch(p),
                    p.pinned_at.is_some(),
                    Some(p.id.as_str()) == contextual_id,
                )
            })
            .collect();
        let at = no_project_index(&entries).min(new_thread_in.len());
        new_thread_in.insert(
            at,
            Rc::new(
                Item::action(
                    NO_PROJECT,
                    &t("No project"),
                    Lucide::MessageSquareDashed,
                    Action::NewThreadWithoutProject,
                )
                .terms(&["no project", "without project", "none"])
                .shortcut(Shortcut::NewWithoutProject),
            ),
        );
    }
    let add_project = Item::action(
        ADD_PROJECT,
        &t("Add project"),
        Lucide::FolderPlus,
        Action::AddProject,
    )
    .terms(&[
        "add project",
        "folder",
        "directory",
        "browse",
        "clone",
        "remote",
        "repository",
        "repo",
        "git",
        "github",
        "gitlab",
        "bitbucket",
        "azure",
        "devops",
        "url",
        "environment",
    ]);
    let new_thread_in = number_projects(&new_thread_in);
    let new_thread_in_view = Submenu {
        icon: Lucide::SquarePen,
        groups: vec![group(
            NEW_THREAD_IN,
            &t("Projects"),
            if new_thread_in.is_empty() {
                vec![Rc::new(add_project.clone())]
            } else {
                new_thread_in.clone()
            },
        )],
    };

    let mut actions: Vec<Item> = Vec::new();
    if !shell.projects.is_empty() {
        let title = picker
            .iter()
            .find(|p| Some(p.id.as_str()) == contextual_id)
            .or(contextual.as_ref())
            .map(|p| p.title.clone());
        if let Some(title) = title {
            let mut item = Item::action(
                "action:new-thread",
                &t_with("New thread in {project}", &[("project", &title)]),
                Lucide::SquarePen,
                Action::NewThread(contextual_id.map(str::to_owned)),
            )
            .terms(&["new thread", "chat", "create", "draft"])
            .shortcut(Shortcut::NewLocal);
            item.title = Title::NewThreadIn(title);
            actions.push(item);
        }
        actions.push(
            Item::new(
                "action:new-thread-in",
                t("New thread in..."),
                Icon::Lucide(Lucide::SquarePen),
                Target::Submenu(new_thread_in_view.clone()),
            )
            .terms(&["new thread", "project", "pick", "choose", "select"]),
        );
    }
    if env.scratch_root.is_some() {
        actions.push(
            Item::action(
                "action:new-thread-without-project",
                &t("New thread without a project"),
                Lucide::MessageSquareDashed,
                Action::NewThreadWithoutProject,
            )
            .terms(&[
                "new thread",
                "no project",
                "without project",
                "none",
                "chat",
            ])
            .shortcut(Shortcut::NewWithoutProject),
        );
    }
    if env.triage && env.connected {
        actions.push(
            Item::action(
                "action:triage",
                &t("Triage an issue"),
                Lucide::Bug,
                unavailable("Triage is"),
            )
            .terms(&[
                "triage", "bug", "issue", "report", "broken", "debug", "help", "support",
            ])
            .describe(t("An agent investigates a T3 Code problem and helps file an issue")),
        );
    }
    if let Some(thread) = active {
        if env.thread_find {
            actions.push(
                Item::action(
                    "find-current-thread",
                    &t("Find in current thread"),
                    Lucide::TextSearch,
                    Action::FindInThread,
                )
                .terms(&["find", "search", "messages", "plans"])
                .shortcut(Shortcut::Find),
            );
        }
        actions.push(reference_item(thread, &env.id));
        if env.loaded {
            actions.push(
                Item::action(
                    "action:link-pull-request",
                    &t("Link pull request to thread"),
                    Lucide::Link2,
                    unavailable("Linking pull requests is"),
                )
                .terms(&["link", "pull request", "pr", "attach", "stack"]),
            );
            let linked = !visible_pull_requests(thread).is_empty()
                || thread.issues.as_ref().is_some_and(|i| !i.is_empty());
            actions.push(
                Item::action(
                    "action:open-thread-pull-requests",
                    &t("Show linked items"),
                    Lucide::Link2,
                    unavailable("The linked items panel is"),
                )
                .terms(&["pull requests", "issues", "linked", "stack", "prs"])
                .disabled(!linked),
            );
        }
        actions.push(
            Item::action(
                "action:restart-agent-session",
                &t("Restart agent session"),
                Lucide::RotateCcw,
                unavailable("Restarting the agent session is"),
            )
            .terms(&[
                "restart", "reset", "reload", "agent", "session", "skills", "plugins", "mcp",
            ]),
        );
        let project = projects_by_id.get(thread.project_id.as_str()).copied();
        actions.extend(thread_actions(thread, project, input));
    }
    actions.push(
        Item::action(
            "action:open-file-picker",
            &t("Go to file"),
            Lucide::FileSearch,
            Action::FilePicker,
        )
        .terms(&[
            "go to file",
            "open file",
            "file picker",
            "find file",
            "quick open",
        ])
        .shortcut(Shortcut::FilePicker),
    );
    actions.push(
        Item::action(
            "action:search-project-contents",
            &t("Search project contents"),
            Lucide::TextSearch,
            Action::ProjectSearch,
        )
        .terms(&[
            "search project",
            "find in files",
            "grep",
            "content search",
            "text search",
        ])
        .shortcut(Shortcut::ProjectSearch),
    );
    if env.new_projects_root {
        actions.push(
            Item::action(
                "action:new-project",
                &t("New project"),
                Lucide::FolderGit2,
                unavailable("Creating a new project is"),
            )
            .terms(&[
                "new project",
                "create project",
                "empty",
                "repository",
                "repo",
                "git init",
            ]),
        );
    }
    actions.push(add_project);
    actions.extend(theme_items(input));
    if env.loaded {
        actions.push(
            Item::action(
                "action:pull-requests",
                &t("Open pull requests"),
                Lucide::GitPullRequestArrow,
                Action::PullRequests,
            )
            .terms(&[
                "pull requests",
                "prs",
                "pr",
                "github",
                "merge requests",
                "mrs",
                "mr",
                "gitlab",
                "review",
                "merge",
                "branch",
            ]),
        );
    }
    if env.issues {
        actions.push(
            Item::action(
                "action:issues",
                &t("Open issues"),
                Lucide::CircleDot,
                Action::Issues,
            )
            .terms(&["issues", "issue", "bugs", "tracker", "github", "triage"]),
        );
    }
    actions.push(
        Item::action(
            "action:use-in-another-app",
            &t("Use T3 Code in another app (MCP)"),
            Lucide::Plug,
            unavailable("Connecting another app is"),
        )
        .terms(&[
            "mcp",
            "connector",
            "another app",
            "poke",
            "claude",
            "chatgpt",
            "grok",
            "muse",
            "instinct",
            "openclaw",
            "hermes",
        ]),
    );
    // `useWorkflowEnvironmentIds().length > 0`: any connected server with workflows on.
    if env.workflows {
        actions.push(
            Item::action(
                "action:workflows",
                &t("Open workflows"),
                Lucide::Workflow,
                Action::Workflows,
            )
            .terms(&[
                "workflows",
                "workflow",
                "runs",
                "automation",
                "definitions",
                "schedule",
            ]),
        );
    }
    actions.push(
        Item::action(
            "action:usage",
            &t("Open usage"),
            Lucide::ChartNoAxesColumn,
            Action::Usage,
        )
        .terms(&[
            "usage",
            "use",
            "tokens",
            "cost",
            "spend",
            "limits",
            "stats",
            "analytics",
        ])
        .shortcut(Shortcut::Usage),
    );
    for (direction, title, shortcut) in [
        ("1", t("Focus Next Workspace Area"), Shortcut::FocusNext),
        (
            "-1",
            t("Focus Previous Workspace Area"),
            Shortcut::FocusPrevious,
        ),
    ] {
        actions.push(
            Item::action(
                &format!("action:workspace-focus:{direction}"),
                &title,
                Lucide::Monitor,
                unavailable("Workspace area focus is"),
            )
            .terms(&[&title, "accessibility", "navigation", "focus", "F6"])
            .shortcut(shortcut),
        );
    }
    actions.push(
        Item::action(
            "action:settings",
            &t("Open settings"),
            Lucide::Settings,
            Action::Settings,
        )
        .terms(&["settings", "preferences", "configuration", "keybindings"]),
    );
    if let Some(project) = contextual
        && env.project_organization
    {
        let pinned = project.pinned_at.is_some();
        actions.push(
            Item::action(
                "action:project-pin",
                &if pinned {
                    t("Unpin project")
                } else {
                    t("Pin project")
                },
                if pinned { Lucide::PinOff } else { Lucide::Pin },
                Action::ProjectPin(project.id.clone(), !pinned),
            )
            .terms(&["pin", "unpin", "project", "favorite"])
            .describe(project.title.clone()),
        );
    }
    if let Some(project) = contextual.or_else(|| picker.first().copied()) {
        actions.push(
            Item::action(
                "action:project-settings",
                &t("Project settings"),
                Lucide::Folder,
                unavailable("Project settings are"),
            )
            .terms(&[
                "project",
                "settings",
                "name",
                "icon",
                "scripts",
                "model",
                "workspace",
                "grouping",
                "checkout",
                "remove",
                "t3.json",
            ])
            .describe(project.title.clone()),
        );
    }

    let threads: Vec<Rc<Item>> = shell
        .threads
        .iter()
        .filter(|t| t.is_listed())
        .map(|t| Rc::new(thread_item(t, input, &projects_by_id)))
        .collect();
    let mut recent: Vec<Rc<Item>> = threads.iter().filter(|t| !t.secondary).cloned().collect();
    recent.sort_by(|a, b| {
        let used = |item: &Item| item.subject.as_ref().map_or(0., |s| s.recent_use());
        used(b).total_cmp(&used(a))
    });
    recent.truncate(RECENT_THREAD_LIMIT);

    let projects = picker
        .iter()
        .map(|project| {
            let mut item = Item::new(
                format!("project:{}", project.id),
                project.title.clone(),
                Icon::Project(project.title.clone()),
                Target::Run(Action::OpenProject(project.id.clone())),
            )
            .terms(&[
                &project.title,
                &project.title,
                &project.workspace_root,
                &project.title,
                &project.workspace_root,
                &local(),
            ]);
            item.description = Some(Description::Project {
                current: false,
                location: local(),
                root: project.workspace_root.clone(),
            });
            item.pin = project_pin(project, env);
            Rc::new(item)
        })
        .collect();

    Catalog {
        actions: actions.into_iter().map(Rc::new).collect(),
        recent,
        threads,
        projects,
        new_thread_in: Some(new_thread_in_view),
    }
}

impl Catalog {
    /// `buildRootGroups`.
    pub fn root_groups(&self) -> Vec<Group> {
        let mut groups = Vec::new();
        if !self.actions.is_empty() {
            groups.push(group("actions", &t("Actions"), self.actions.clone()));
        }
        if !self.recent.is_empty() {
            groups.push(group(
                "recent-threads",
                &t("Recent Threads"),

                self.recent.clone(),
            ));
        }
        groups
    }

    /// `buildNestedSearchItems`: each submenu option as one row, "New thread in t3code".
    fn nested_items(&self, normalized: &str) -> Vec<Rc<Item>> {
        let top: Vec<&str> = self.actions.iter().map(|i| i.name.as_str()).collect();
        self.actions
            .iter()
            .filter_map(|parent| match &parent.target {
                Target::Submenu(submenu) => Some((parent, submenu)),
                Target::Run(_) => None,
            })
            .flat_map(|(parent, submenu)| {
                let stem = parent
                    .name
                    .strip_suffix("...")
                    .or_else(|| parent.name.strip_suffix('…'))
                    .unwrap_or(&parent.name);
                let skip = search::fold_query(stem).starts_with(normalized);
                let prefix = if stem == parent.name {
                    format!("{stem}: ")
                } else {
                    format!("{} ", stem.trim_end())
                };
                let top = &top;
                submenu
                    .groups
                    .iter()
                    .flat_map(|g| g.items.iter())
                    .filter(move |child| !skip && !child.is_submenu())
                    .filter_map(move |child| {
                        let title = format!("{prefix}{}", child.name);
                        if top.contains(&title.as_str()) {
                            return None;
                        }
                        Some(Rc::new(Item {
                            title: Title::Plain(title.clone()),
                            terms: Rc::new(vec![Field::new(&title)]),
                            name: title,
                            ..(**child).clone()
                        }))
                    })
            })
            .collect()
    }
}

/// A server message match (`OrchestrationThreadSearchMatch`).
#[derive(Clone, Debug, PartialEq)]
pub struct MessageMatch {
    pub thread_id: String,
    pub user: bool,
    pub snippet: String,
    pub created_at: Option<String>,
    pub quality: f64,
    pub hits: u64,
}

impl MessageMatch {
    pub fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            thread_id: value.get("threadId")?.as_str()?.to_owned(),
            user: value.get("source").and_then(Value::as_str) == Some("user"),
            snippet: value
                .get("snippet")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            created_at: value
                .get("messageCreatedAt")
                .and_then(Value::as_str)
                .map(str::to_owned),
            quality: value.get("quality").and_then(Value::as_f64).unwrap_or(1.),
            hits: value.get("hits").and_then(Value::as_u64).unwrap_or(1),
        })
    }
}

/// `rankMessageMatches` with `withoutTitleMatches`: message rows for threads the title search
/// has not listed, word matches first.
pub fn message_items(
    catalog: &Catalog,
    matches: &[MessageMatch],
    query: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<Rc<Item>> {
    let normalized = search::fold_query(query);
    let now_ms = now.timestamp_millis() as f64;
    let by_id: HashMap<&str, &Rc<Item>> = catalog
        .threads
        .iter()
        .filter_map(|item| Some((item.subject.as_ref()?.id.as_str(), item)))
        .collect();
    let mut ranked: Vec<(&MessageMatch, &Rc<Item>, f64)> = matches
        .iter()
        .filter_map(|m| {
            let item = by_id.get(m.thread_id.as_str())?;
            let subject = item.subject.as_ref()?;
            if search::score_thread(&normalized, subject, now_ms, false).is_some() {
                return None;
            }
            let weight = 1. + (1. + m.hits as f64).log2();
            Some((m, *item, weight * search::usage_boost(subject, now_ms)))
        })
        .collect();
    ranked.sort_by(|(l, _, ls), (r, _, rs)| {
        (r.quality >= MESSAGE_PREFIX)
            .cmp(&(l.quality >= MESSAGE_PREFIX))
            .then(r.quality.total_cmp(&l.quality))
            .then(rs.total_cmp(ls))
            .then(r.created_at.cmp(&l.created_at))
    });
    let mut seen: Vec<&str> = Vec::new();
    ranked
        .into_iter()
        .filter(|(m, ..)| {
            let fresh = !seen.contains(&m.thread_id.as_str());
            seen.push(&m.thread_id);
            fresh
        })
        .take(MESSAGE_LIMIT)
        .map(|(m, item, _)| {
            Rc::new(Item {
                description: Some(Description::Message {
                    user: m.user,
                    snippet: m.snippet.clone(),
                    ranges: search::token_ranges(&m.snippet, query),
                }),
                timestamp: m
                    .created_at
                    .as_deref()
                    .map(|at| relative_label(at, now))
                    .or_else(|| item.timestamp.clone()),
                ..(**item).clone()
            })
        })
        .collect()
}

pub struct Search<'a> {
    pub catalog: &'a Catalog,
    /// The submenu on screen, if any.
    pub view: Option<&'a Submenu>,
    pub query: &'a str,
    pub messages: &'a [Rc<Item>],
    pub now: f64,
}

fn with_hint(item: &Rc<Item>, normalized: &str, typos: bool, found: &Match) -> Rc<Item> {
    match &item.subject {
        Some(subject) if !found.title_matched => {
            match search::thread_hint(normalized, subject, typos) {
                Some(hint) => Rc::new(Item {
                    description: Some(Description::Hint(hint)),
                    ..(**item).clone()
                }),
                None => item.clone(),
            }
        }
        _ => item.clone(),
    }
}

/// `filterCommandPaletteGroups`: equal match classes put commands before threads; a submenu
/// with no match falls back to the root search.
pub fn filter(input: &Search) -> Vec<Group> {
    let root = input.catalog.root_groups();
    let active = match input.view {
        Some(view) => view.groups.clone(),
        None => root.clone(),
    };
    let groups = filter_groups(input, &active, input.view.is_some());
    if input.view.is_some() && groups.is_empty() && !input.query.trim().is_empty() {
        return filter_groups(input, &root, false);
    }
    if input.view.is_some() {
        return groups.into_iter().map(renumber).collect();
    }
    groups
}

fn renumber(group: Group) -> Group {
    if group.value != NEW_THREAD_IN {
        return group;
    }
    Group {
        items: number_projects(&group.items),
        ..group
    }
}

fn filter_groups(input: &Search, active: &[Group], in_submenu: bool) -> Vec<Group> {
    let actions_only = input.query.starts_with('>');
    let query = if actions_only {
        &input.query[1..]
    } else {
        input.query
    };
    let normalized = search::fold_query(query);
    if normalized.is_empty() {
        return active
            .iter()
            .filter(|g| !actions_only || g.value == "actions")
            .cloned()
            .collect();
    }
    let mut searchable: Vec<Group> = active
        .iter()
        .filter(|g| {
            if actions_only {
                g.value == "actions"
            } else {
                in_submenu || g.value != "recent-threads"
            }
        })
        .cloned()
        .collect();
    let everything = !in_submenu && !actions_only;
    if everything {
        let nested = input.catalog.nested_items(&normalized);
        for (value, label, items) in [
            ("nested-search", t("Suggestions"), nested),
            ("threads-search", t("Threads"), input.catalog.threads.clone()),
            (
                "projects-search",
                t("Projects"),
                input.catalog.projects.clone(),
            ),
        ] {
            if !items.is_empty() {
                searchable.push(group(value, &label, items));
            }
        }
    }
    let ranked = search::rank_groups(
        searchable
            .into_iter()
            .map(|g| ((g.value, g.label), g.items))
            .collect(),
        |item, typos| item.score(&normalized, input.now, typos),
    );
    let typos = !ranked
        .iter()
        .flat_map(|(_, items)| items)
        .any(|(_, m)| m.strong);
    let threads_match = ranked
        .iter()
        .any(|((value, _), _)| value == "threads-search");
    let mut groups: Vec<Group> = ranked
        .into_iter()
        .map(|((value, label), mut items)| {
            let limit = if value == "threads-search" {
                search::THREAD_LIMIT
            } else if value == "nested-search" || (everything && threads_match) {
                search::SECONDARY_LIMIT
            } else {
                items.len()
            };
            items.sort_by_key(|(item, _)| item.secondary);
            let items = items
                .into_iter()
                .take(limit)
                .map(|(item, found)| with_hint(&item, &normalized, typos, &found))
                .collect();
            Group {
                value,
                label,
                items,
            }
        })
        .collect();
    if everything {
        let listed: Vec<&str> = groups
            .iter()
            .flat_map(|g| g.items.iter().map(|i| i.value.as_str()))
            .collect();
        let messages: Vec<Rc<Item>> = input
            .messages
            .iter()
            .filter(|i| !listed.contains(&i.value.as_str()))
            .cloned()
            .collect();
        if !messages.is_empty() {
            groups.push(group("threads-messages", &t("In messages"), messages));

        }
    }
    groups
}

#[derive(Clone, Debug)]
pub enum Row {
    Label {
        label: String,
        first: bool,
    },
    /// An item and, unless it is disabled, its place among the highlightable rows.
    Item(Rc<Item>, Option<usize>),
}

/// `buildCommandPaletteRows`.
pub fn rows(groups: &[Group]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut index = 0;
    for group in groups {
        if !group.label.is_empty() {
            rows.push(Row::Label {
                label: group.label.clone(),
                first: rows.is_empty(),
            });
        }
        for item in &group.items {
            let place = (!item.disabled).then(|| {
                index += 1;
                index - 1
            });
            rows.push(Row::Item(item.clone(), place));
        }
    }
    rows
}

/// The query a thread pick records, or none outside a search.
pub fn pick_query(query: &str) -> Option<String> {
    (!query.trim().is_empty() && !query.starts_with('>')).then(|| search::picked_query(query))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mentions_offer_threads_on_linked_machines_naming_the_machine_but_no_other_machines() {
        use crate::environment::EnvId;
        let mut shell = Shell::default();
        shell.apply(&json!({"kind": "snapshot", "snapshot": {
            "projects": [{"id": "p1", "title": "app", "workspaceRoot": "/w"}],
            "threads": [
                {"id": "here", "projectId": "p1", "title": "Deploy script", "status": "idle", "createdAt": "2026-10-01T00:00:00Z", "updatedAt": "2026-10-01T00:00:00Z"},
                {"id": "there", "projectId": "p1", "title": "Deploy script", "status": "idle", "createdAt": "2026-10-01T00:00:00Z", "updatedAt": "2026-10-01T00:00:00Z"},
                {"id": "unlinked", "projectId": "p1", "title": "Deploy notes", "status": "idle", "createdAt": "2026-10-01T00:00:00Z", "updatedAt": "2026-10-01T00:00:00Z"},
                {"id": "same", "projectId": "p1", "title": "Deploy script", "status": "idle", "createdAt": "2026-10-01T00:00:00Z", "updatedAt": "2026-10-01T00:00:00Z"},
            ],
        }}));
        for thread in &mut shell.threads {
            thread.environment_id = match thread.id.as_str() {
                "there" | "same" => EnvId::new("vps"),
                "unlinked" => EnvId::new("elsewhere"),
                _ => EnvId::primary(),
            };
        }
        let place = |thread: &ThreadShell| match thread.environment_id.as_str() {
            "vps" => Some(MentionPlace { environment_id: "env-vps".into(), machine: Some("Hetzner VPS".into()) }),
            "elsewhere" => None,
            _ => Some(MentionPlace { environment_id: "env-here".into(), machine: None }),
        };
        let now = 1_792_713_600_000.;
        let found: Vec<(String, String, String)> = mention_candidates(&shell, Some("same"), place)
            .rank("deploy", now)
            .into_iter()
            .map(|item| (item.environment_id, item.id, item.description))
            .collect();
        assert_eq!(
            found,
            [
                ("env-here".to_owned(), "here".to_owned(), "Thread".to_owned()),
                ("env-vps".to_owned(), "there".to_owned(), "Thread on Hetzner VPS".to_owned()),
                ("env-vps".to_owned(), "same".to_owned(), "Thread on Hetzner VPS".to_owned()),
            ]
        );
    }

    fn shell() -> Shell {
        let mut shell = Shell::default();
        shell.apply(&json!({"kind": "snapshot", "snapshot": {
            "projects": [
                {"id": "p1", "title": "replay-project", "workspaceRoot": "/work/replay", "updatedAt": "2026-11-30T05:00:00Z"},
                {"id": "scratch", "title": "Scratch", "workspaceRoot": "/home/me/.t3/scratch"},
            ],
            "threads": [
                {"id": "t1", "projectId": "p1", "title": "Replay command-output", "status": "idle", "branch": "master",
                 "createdAt": "2026-11-30T01:00:00Z", "updatedAt": "2026-11-30T01:00:00Z", "latestRunCompletedAt": "2026-11-30T01:00:00Z"},
                {"id": "t2", "projectId": "p1", "title": "Replay question", "status": "idle",
                 "pendingRuntimeRequest": {"kind": "user_input"},
                 "createdAt": "2026-11-30T02:00:00Z", "updatedAt": "2026-11-30T02:00:00Z"},
                {"id": "t3", "projectId": "p1", "title": "Replay showcase", "status": "running",
                 "createdAt": "2026-11-30T03:00:00Z", "updatedAt": "2026-11-30T03:00:00Z"},
            ],
        }}));
        shell
    }

    fn environment() -> Environment {
        Environment::from_config(
            &json!({
                "environment": {"environmentId": "env-1", "capabilities": {"triage": true}},
                "threadFind": true,
                "scratchWorkspaceRoot": "/home/me/.t3/scratch",
            }),
            true,
        )
    }

    fn catalog(active: Option<&str>) -> Catalog {
        let shell = shell();
        let environment = environment();
        let drivers = HashMap::new();
        build(&Input {
            shell: &shell,
            environment: &environment,
            drivers: &drivers,
            active_thread: active,
            draft_project: None,
            appearance: &ThemePreference::Light,
            themes: &[],
            current_theme: None,
            snooze_presets: &[],
            now: chrono::DateTime::parse_from_rfc3339("2026-11-30T05:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
        })
    }

    fn names(items: &[Rc<Item>]) -> Vec<&str> {
        items.iter().map(|i| i.name.as_str()).collect()
    }

    fn search(
        catalog: &Catalog,
        view: Option<&Submenu>,
        query: &str,
    ) -> Vec<(String, Vec<String>)> {
        filter(&Search {
            catalog,
            view,
            query,
            messages: &[],
            now: 1_796_000_000_000.,
        })
        .into_iter()
        .map(|g| (g.label, g.items.iter().map(|i| i.name.clone()).collect()))
        .collect()
    }

    #[test]
    fn root_actions_follow_the_web_order_on_a_thread() {
        let catalog = catalog(Some("t1"));
        let names = names(&catalog.actions);
        assert_eq!(
            names[..17],
            [
                "New thread in replay-project",
                "New thread in...",
                "New thread without a project",
                "Triage an issue",
                "Find in current thread",
                "Copy thread",
                "Link pull request to thread",
                "Show linked items",
                "Restart agent session",
                "New thread on master",
                "Pin thread",
                "Settle thread",
                "Snooze",
                "Regenerate title",
                "Mark unread",
                "Copy",
                "Archive thread",
            ]
        );
        assert!(names.ends_with(&["Open settings", "Project settings"]));
        let show_linked = catalog
            .actions
            .iter()
            .find(|i| i.name == "Show linked items")
            .unwrap();
        assert!(show_linked.disabled);
        let copy = catalog
            .actions
            .iter()
            .find(|i| i.name == "Copy thread")
            .unwrap();
        assert_eq!(
            copy.description,
            Some(Description::Text("Replay command-output".into()))
        );
        assert_eq!(
            copy.shortcut.unwrap().label(keybindings::defaults(), false).as_deref(),
            Some("Ctrl+Shift+C")
        );
    }

    #[test]
    fn recent_threads_leave_out_the_open_one() {
        let catalog = catalog(Some("t1"));
        assert_eq!(
            names(&catalog.recent),
            ["Replay showcase", "Replay question"]
        );
        let question = &catalog.recent[1];
        assert_eq!(question.status, Some(Pill::Input));
        assert_eq!(question.timestamp.as_deref(), Some("3h ago"));
        assert_eq!(catalog.recent[0].status, Some(Pill::Working));
    }

    #[test]
    fn new_thread_in_lists_projects_then_no_project_with_jump_keys() {
        let catalog = catalog(Some("t1"));
        let view = catalog.new_thread_in.as_ref().unwrap();
        let items = &view.groups[0].items;
        assert_eq!(names(items), ["replay-project", "No project"]);
        assert_eq!(items[0].shortcut, Some(Shortcut::Jump(1)));
        assert_eq!(items[1].shortcut, Some(Shortcut::NewWithoutProject));
        assert_eq!(
            items[0].description,
            Some(Description::Project {
                current: true,
                location: "Local".into(),
                root: "/work/replay".into()
            })
        );
    }

    #[test]
    fn searching_ranks_actions_threads_and_projects() {
        let catalog = catalog(Some("t1"));
        let groups = search(&catalog, None, "rep");
        let labels: Vec<&str> = groups.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["Actions", "Threads", "Projects"]);
        assert_eq!(groups[0].1, ["New thread in replay-project"]);
        // The open thread is listed last among the threads.
        assert_eq!(groups[1].1.last().unwrap(), "Replay command-output");
        assert_eq!(groups[2].1, ["replay-project"]);
    }

    #[test]
    fn theme_rows_list_every_card_and_mark_the_one_in_use() {
        use crate::theme::palette::standard_preview;
        let card = |id: Option<&str>, label: &str, modes: &[Appearance]| Card {
            id: id.map(str::to_owned),
            label: label.into(),
            previews: modes.iter().map(|m| (*m, standard_preview(*m))).collect(),
            custom: false,
        };
        let both = [Appearance::Light, Appearance::Dark];
        let themes = [
            card(None, "T3 Code", &both),
            card(Some("grove"), "Grove", &both),
            card(Some("dusk"), "Dusk", &[Appearance::Dark]),
        ];
        let (shell, environment, drivers) = (shell(), environment(), HashMap::new());
        let catalog = build(&Input {
            shell: &shell,
            environment: &environment,
            drivers: &drivers,
            active_thread: None,
            draft_project: None,
            appearance: &ThemePreference::Light,
            themes: &themes,
            current_theme: Some("grove"),
            snooze_presets: &[],
            now: chrono::Utc::now(),
        });
        let change = catalog
            .actions
            .iter()
            .find(|item| item.value == "action:change-theme")
            .unwrap();
        let Target::Submenu(submenu) = &change.target else {
            panic!("Change theme opens its rows");
        };
        let rows = &submenu.groups[0].items;
        let values: Vec<&str> = rows.iter().map(|r| r.value.as_str()).collect();
        assert_eq!(
            values,
            [
                "theme:standard",
                "theme:palette:grove",
                "theme:palette:dusk"
            ]
        );
        let current: Vec<_> = rows.iter().map(|r| r.trailing.as_deref()).collect();
        assert_eq!(current, [None, Some("Current"), None]);
        assert_eq!(rows[0].swatches.len(), 2);
        assert_eq!(
            rows[2].description,
            Some(Description::Text("For dark mode".into()))
        );
        assert!(matches!(
            &rows[2].target,
            Target::Run(Action::Theme { id: Some(id), half: Some(Appearance::Dark) }) if id == "dusk"
        ));
        assert!(matches!(
            &rows[0].target,
            Target::Run(Action::Theme {
                id: None,
                half: None
            })
        ));
    }

    #[test]
    fn actions_filter_and_nested_suggestions() {
        let catalog = catalog(Some("t1"));
        let only_actions = search(&catalog, None, ">settle");
        assert_eq!(
            only_actions,
            [("Actions".to_owned(), vec!["Settle thread".to_owned()])]
        );
        let groups = search(&catalog, None, "dark");
        assert!(groups.iter().any(|(label, items)| label == "Suggestions"
            && items == &["Change appearance: Dark".to_owned()]));
        assert!(search(&catalog, None, "zzzqqq").is_empty());
    }

    #[test]
    fn a_submenu_search_falls_back_to_the_root() {
        let catalog = catalog(Some("t1"));
        let view = catalog.new_thread_in.clone().unwrap();
        assert_eq!(
            search(&catalog, Some(&view), "no"),
            [("Projects".to_owned(), vec!["No project".to_owned()])]
        );
        let fallback = search(&catalog, Some(&view), "settings");
        assert_eq!(fallback[0].0, "Actions");
    }

    #[test]
    fn rows_number_only_enabled_items() {
        let catalog = catalog(Some("t1"));
        let rows = rows(&catalog.root_groups());
        let Row::Label { first, .. } = &rows[0] else {
            panic!()
        };
        assert!(first);
        let disabled = rows.iter().find_map(|r| match r {
            Row::Item(item, place) if item.name == "Show linked items" => Some(*place),
            _ => None,
        });
        assert_eq!(disabled, Some(None));
    }

    #[test]
    fn shortcuts_read_like_the_web() {
        let label = |shortcut: Shortcut, mac: bool| shortcut.label(keybindings::defaults(), mac);
        assert_eq!(label(Shortcut::NewLocal, false).as_deref(), Some("Ctrl+Shift+N"));
        assert_eq!(label(Shortcut::NewWithoutProject, false).as_deref(), Some("Ctrl+Alt+N"));
        assert_eq!(label(Shortcut::FocusPrevious, false).as_deref(), Some("Ctrl+Shift+F6"));
        assert_eq!(label(Shortcut::AppearanceCycle, true).as_deref(), Some("⌥⇧⌘A"));
        assert_eq!(label(Shortcut::Jump(1), false).as_deref(), Some("Ctrl+1"));
        assert_eq!(Shortcut::Jump(4).command(), "thread.jump.4");
        let custom = keybindings::merge_with_defaults(&keybindings::compile(&[keybindings::RuleInput {
            key: "f9".into(),
            command: "chat.newLocal".into(),
            when: None,
        }]));
        assert_eq!(Shortcut::NewLocal.label(&custom, false).as_deref(), Some("F9"));
    }

    #[test]
    fn message_rows_skip_threads_the_titles_already_match() {
        let catalog = catalog(None);
        let matches = [
            MessageMatch {
                thread_id: "t2".into(),
                user: true,
                snippet: "run the output command again".into(),
                created_at: Some("2026-11-30T04:00:00Z".into()),
                quality: 1.,
                hits: 2,
            },
            MessageMatch {
                thread_id: "t1".into(),
                user: false,
                snippet: "the output command printed".into(),
                created_at: None,
                quality: 1.,
                hits: 1,
            },
        ];
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-30T05:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let items = message_items(&catalog, &matches, "command", now);
        assert_eq!(names(&items), ["Replay question"]);
        assert_eq!(items[0].timestamp.as_deref(), Some("1h ago"));
        let Some(Description::Message { ranges, .. }) = &items[0].description else {
            panic!()
        };
        assert_eq!(
            ranges.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(),
            [(15, 22)]
        );
    }

    #[test]
    fn hosted_links_escape_ids() {
        assert_eq!(
            hosted_thread_link("env.1", "t 1"),
            "https://app.t3.codes/threads/env%2E1/t%201"
        );
    }
}
