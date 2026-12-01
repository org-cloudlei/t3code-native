//! The terminal drawer's per-thread state (`apps/web/src/terminalUiStateStore.ts`), terminal
//! labels (`packages/shared/src/terminalLabels*.ts`), the `subscribeTerminalMetadata` feed, and
//! each attached PTY as a vt100 screen.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `DEFAULT_THREAD_TERMINAL_ID`.
pub const DEFAULT_TERMINAL_ID: &str = "term-1";
pub const DEFAULT_DRAWER_HEIGHT: f32 = 280.;
pub const MIN_DRAWER_HEIGHT: f32 = 180.;
const MAX_DRAWER_HEIGHT_RATIO: f32 = 0.75;
pub const MAX_TERMINALS_PER_GROUP: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    /// Side by side.
    Horizontal,
    /// Stacked.
    Vertical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalGroup {
    pub id: String,
    pub terminal_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vertical: bool,
}

impl TerminalGroup {
    fn new(id: String, terminal_id: &str) -> Self {
        Self {
            id,
            terminal_ids: vec![terminal_id.to_owned()],
            vertical: false,
        }
    }

    fn contains(&self, terminal_id: &str) -> bool {
        self.terminal_ids.iter().any(|id| id == terminal_id)
    }

    pub fn split(&self) -> Split {
        if self.vertical {
            Split::Vertical
        } else {
            Split::Horizontal
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DrawerState {
    pub open: bool,
    pub height: f32,
    pub terminal_ids: Vec<String>,
    pub active_terminal_id: String,
    pub groups: Vec<TerminalGroup>,
    pub active_group_id: String,
}

impl Default for DrawerState {
    fn default() -> Self {
        Self {
            open: false,
            height: DEFAULT_DRAWER_HEIGHT,
            terminal_ids: Vec::new(),
            active_terminal_id: String::new(),
            groups: Vec::new(),
            active_group_id: String::new(),
        }
    }
}

fn normalize_ids<'a>(ids: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim();
        if !id.is_empty() && !out.iter().any(|seen| seen == id) {
            out.push(id.to_owned());
        }
    }
    out
}

fn unique_group_id(base: &str, groups: &[TerminalGroup]) -> String {
    let taken = |id: &str| groups.iter().any(|group| group.id == id);
    if !taken(base) {
        return base.to_owned();
    }
    (2..)
        .map(|index| format!("{base}-{index}"))
        .find(|id| !taken(id))
        .unwrap_or_default()
}

fn group_id_for(terminal_id: &str) -> String {
    format!("group-{terminal_id}")
}

impl DrawerState {
    pub fn normalize(&mut self) {
        self.terminal_ids = normalize_ids(&self.terminal_ids);
        if !self.terminal_ids.contains(&self.active_terminal_id) {
            self.active_terminal_id = self.terminal_ids.first().cloned().unwrap_or_default();
        }
        let mut groups: Vec<TerminalGroup> = Vec::new();
        let mut assigned: Vec<&String> = Vec::new();
        for group in &self.groups {
            let ids: Vec<String> = normalize_ids(&group.terminal_ids)
                .into_iter()
                .filter(|id| self.terminal_ids.contains(id) && !assigned.contains(&id))
                .collect();
            let Some(first) = ids.first() else { continue };
            for id in &ids {
                if let Some(known) = self.terminal_ids.iter().find(|known| *known == id) {
                    assigned.push(known);
                }
            }
            let base = match group.id.trim() {
                "" => group_id_for(first),
                id => id.to_owned(),
            };
            groups.push(TerminalGroup {
                id: unique_group_id(&base, &groups),
                terminal_ids: ids,
                vertical: group.vertical,
            });
        }
        for id in &self.terminal_ids {
            if !assigned.contains(&id) {
                let group_id = unique_group_id(&group_id_for(id), &groups);
                groups.push(TerminalGroup::new(group_id, id));
            }
        }
        self.groups = groups;
        if !self.groups.iter().any(|g| g.id == self.active_group_id) {
            self.active_group_id = self
                .groups
                .iter()
                .find(|g| g.contains(&self.active_terminal_id))
                .or(self.groups.first())
                .map(|g| g.id.clone())
                .unwrap_or_default();
        }
        if !(self.height.is_finite() && self.height > 0.) {
            self.height = DEFAULT_DRAWER_HEIGHT;
        }
    }

    pub fn is_default(&self) -> bool {
        let mut normalized = self.clone();
        normalized.normalize();
        normalized == Self::default()
    }

    /// `upsertTerminalIntoGroups`: a new group, or a split of the active one.
    fn place(&mut self, terminal_id: &str, split: Option<Split>) {
        self.normalize();
        let terminal_id = terminal_id.trim();
        if terminal_id.is_empty() {
            return;
        }
        let split = if self.terminal_ids.is_empty() {
            None
        } else {
            split
        };
        let is_new = !self.terminal_ids.iter().any(|id| id == terminal_id);
        let mut terminal_ids = self.terminal_ids.clone();
        if is_new {
            terminal_ids.push(terminal_id.to_owned());
        }
        let mut groups = self.groups.clone();
        if let Some(index) = groups.iter().position(|g| g.contains(terminal_id)) {
            groups[index].terminal_ids.retain(|id| id != terminal_id);
            if groups[index].terminal_ids.is_empty() {
                groups.remove(index);
            }
        }
        let active_group_id = match split {
            None => {
                let id = unique_group_id(&group_id_for(terminal_id), &groups);
                groups.push(TerminalGroup::new(id.clone(), terminal_id));
                id
            }
            Some(split) => {
                let found = groups
                    .iter()
                    .position(|g| g.id == self.active_group_id)
                    .or_else(|| {
                        groups
                            .iter()
                            .position(|g| g.contains(&self.active_terminal_id))
                    });
                let index = found.unwrap_or_else(|| {
                    let id = unique_group_id(&group_id_for(&self.active_terminal_id), &groups);
                    groups.push(TerminalGroup::new(id, &self.active_terminal_id));
                    groups.len() - 1
                });
                let destination = &mut groups[index];
                if !destination.contains(terminal_id) {
                    if is_new && destination.terminal_ids.len() >= MAX_TERMINALS_PER_GROUP {
                        return;
                    }
                    match destination
                        .terminal_ids
                        .iter()
                        .position(|id| *id == self.active_terminal_id)
                    {
                        Some(anchor) => destination
                            .terminal_ids
                            .insert(anchor + 1, terminal_id.to_owned()),
                        None => destination.terminal_ids.push(terminal_id.to_owned()),
                    }
                }
                destination.vertical = split == Split::Vertical;
                destination.id.clone()
            }
        };
        self.open = true;
        self.terminal_ids = terminal_ids;
        self.active_terminal_id = terminal_id.to_owned();
        self.groups = groups;
        self.active_group_id = active_group_id;
        self.normalize();
    }

    pub fn new_terminal(&mut self, terminal_id: &str) {
        self.place(terminal_id, None);
    }

    pub fn split(&mut self, terminal_id: &str, split: Split) {
        self.place(terminal_id, Some(split));
    }

    /// `ensureTerminal(…, { open: true })`: adds the terminal if missing and makes it active.
    pub fn ensure(&mut self, terminal_id: &str) {
        if !self.terminal_ids.iter().any(|id| id == terminal_id) {
            self.new_terminal(terminal_id);
        }
        self.set_active(terminal_id);
        self.set_open(true);
    }

    pub fn set_open(&mut self, open: bool) {
        self.normalize();
        if open && self.terminal_ids.is_empty() {
            self.new_terminal(DEFAULT_TERMINAL_ID);
        } else {
            self.open = open;
        }
    }

    pub fn set_height(&mut self, height: f32) {
        self.normalize();
        if height.is_finite() && height > 0. {
            self.height = height;
        }
    }

    pub fn set_active(&mut self, terminal_id: &str) {
        self.normalize();
        if !self.terminal_ids.iter().any(|id| id == terminal_id) {
            return;
        }
        if let Some(group) = self.groups.iter().find(|g| g.contains(terminal_id)) {
            self.active_group_id = group.id.clone();
        }
        self.active_terminal_id = terminal_id.to_owned();
    }

    /// `closeThreadTerminal`: the next one in the group takes over, and closing the last
    /// terminal resets the drawer.
    pub fn close(&mut self, terminal_id: &str) {
        self.normalize();
        let Some(closed_index) = self.terminal_ids.iter().position(|id| id == terminal_id) else {
            return;
        };
        let remaining: Vec<String> = self
            .terminal_ids
            .iter()
            .filter(|id| *id != terminal_id)
            .cloned()
            .collect();
        if remaining.is_empty() {
            *self = Self::default();
            return;
        }
        let siblings: Vec<String> = self
            .groups
            .iter()
            .find(|g| g.contains(terminal_id))
            .map(|g| g.terminal_ids.clone())
            .unwrap_or_default();
        let next_active = if self.active_terminal_id == terminal_id {
            let index = siblings
                .iter()
                .position(|id| id == terminal_id)
                .unwrap_or(0);
            siblings
                .get(index + 1)
                .or_else(|| index.checked_sub(1).and_then(|i| siblings.get(i)))
                .or_else(|| remaining.get(closed_index.min(remaining.len() - 1)))
                .cloned()
                .unwrap_or_default()
        } else {
            self.active_terminal_id.clone()
        };
        let mut groups = self.groups.clone();
        for group in &mut groups {
            group.terminal_ids.retain(|id| id != terminal_id);
        }
        groups.retain(|g| !g.terminal_ids.is_empty());
        self.active_group_id = groups
            .iter()
            .find(|g| g.contains(&next_active))
            .or(groups.first())
            .map(|g| g.id.clone())
            .unwrap_or_else(|| group_id_for(&next_active));
        self.terminal_ids = remaining;
        self.active_terminal_id = next_active;
        self.groups = groups;
        self.normalize();
    }

    /// `reconcileThreadTerminalSessionIds`: server terminals this drawer has not seen join it,
    /// and ones the server listed before but dropped leave it.
    pub fn reconcile(&mut self, server_ids: &[String], previous_server_ids: &[String]) {
        self.normalize();
        let active = self.active_terminal_id.clone();
        let added: Vec<String> = server_ids
            .iter()
            .filter(|id| !self.terminal_ids.contains(id))
            .cloned()
            .collect();
        if !added.is_empty() {
            self.terminal_ids.extend(added);
            self.normalize();
        }
        for id in previous_server_ids {
            if *id != active && !server_ids.contains(id) {
                self.close(id);
            }
        }
        if !server_ids.contains(&active) && previous_server_ids.contains(&active) {
            self.close(&active);
        }
    }

    fn active_group_index(&self) -> Option<usize> {
        self.groups
            .iter()
            .position(|g| g.id == self.active_group_id)
            .or_else(|| {
                self.groups
                    .iter()
                    .position(|g| g.contains(&self.active_terminal_id))
            })
            .or((!self.groups.is_empty()).then_some(0))
    }

    pub fn active_group(&self) -> Option<&TerminalGroup> {
        self.active_group_index().map(|index| &self.groups[index])
    }

    /// The panes the drawer shows: the active group's terminals, and how they split.
    pub fn visible(&self) -> (&[String], Split) {
        match self.active_group() {
            Some(group) => (&group.terminal_ids, group.split()),
            None => (&[], Split::Horizontal),
        }
    }

    pub fn split_limit_reached(&self) -> bool {
        self.visible().0.len() >= MAX_TERMINALS_PER_GROUP
    }

    /// Groups in terminal order, as the drawer's sidebar lists them.
    pub fn ordered_groups(&self) -> Vec<&TerminalGroup> {
        let rank = |group: &TerminalGroup| {
            group
                .terminal_ids
                .iter()
                .filter_map(|id| self.terminal_ids.iter().position(|t| t == id))
                .min()
                .unwrap_or(usize::MAX)
        };
        let mut groups: Vec<&TerminalGroup> = self.groups.iter().collect();
        groups.sort_by_key(|group| rank(group));
        groups
    }

    pub fn show_group_headers(&self) -> bool {
        self.groups.len() > 1 || self.groups.iter().any(|g| g.terminal_ids.len() > 1)
    }

    /// `cycleThreadTerminal` for the drawer: the terminal before or after the active one.
    pub fn cycle(&self, forward: bool) -> Option<String> {
        if !self.open {
            return None;
        }
        let order: Vec<&String> = self
            .ordered_groups()
            .into_iter()
            .flat_map(|g| g.terminal_ids.iter())
            .collect();
        let index = order
            .iter()
            .position(|id| **id == self.active_terminal_id)?;
        let len = order.len();
        let next = if forward {
            (index + 1) % len
        } else {
            (index + len - 1) % len
        };
        Some(order[next].clone())
    }
}

/// `resolveTerminalDrawerMaxHeight`: three quarters of the window, and never so tall that the
/// composer overlay would ride into the header.
pub fn max_drawer_height(viewport: f32, header: f32, composer: f32) -> f32 {
    let window_cap = MIN_DRAWER_HEIGHT.max((viewport * MAX_DRAWER_HEIGHT_RATIO).floor());
    window_cap.min((viewport - header - composer).max(0.))
}

/// `clampDrawerHeight`.
pub fn clamp_drawer_height(height: f32, max: f32) -> f32 {
    let height = if height.is_finite() {
        height
    } else {
        DEFAULT_DRAWER_HEIGHT
    };
    height.round().max(MIN_DRAWER_HEIGHT).min(max)
}

fn is_uuid(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(part, len)| part.len() == len && part.chars().all(|c| c.is_ascii_hexdigit()))
}

/// `terminalNumber`: the `N` of `term-N` / `terminal-N`, optionally followed by `-<uuid>`.
pub fn terminal_number(terminal_id: &str) -> Option<&str> {
    let lower = terminal_id.to_ascii_lowercase();
    let prefix = ["terminal-", "term-"]
        .into_iter()
        .find(|prefix| lower.starts_with(prefix))?;
    let rest = &terminal_id[prefix.len()..];
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if digits == 0 {
        return None;
    }
    let tail = &rest[digits..];
    (tail.is_empty() || tail.strip_prefix('-').is_some_and(is_uuid)).then(|| &rest[..digits])
}

pub fn terminal_label(terminal_id: &str) -> String {
    match terminal_number(terminal_id) {
        Some(number) => crate::i18n::t_with("Terminal {number}", &[("number", number)]),
        None => terminal_id.to_owned(),
    }
}

/// `resolveTerminalSessionLabel`: the running process name, else the terminal's own label.
pub fn session_label(terminal_id: &str, summary: Option<&TerminalSummary>) -> String {
    let label = summary.map(|s| s.label.trim()).unwrap_or_default();
    let idle_default =
        !summary.is_some_and(|s| s.has_running_subprocess) && label == terminal_label(terminal_id);
    if label.is_empty() || idle_default {
        terminal_label(terminal_id)
    } else {
        label.to_owned()
    }
}

/// `nextTerminalId`: the lowest `term-N` no known terminal uses.
pub fn next_terminal_id<'a>(existing: impl IntoIterator<Item = &'a str>) -> String {
    let used: Vec<&str> = existing.into_iter().filter_map(terminal_number).collect();
    let next = (1..)
        .find(|n: &usize| !used.contains(&n.to_string().as_str()))
        .unwrap_or(1);
    format!("term-{next}")
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSummary {
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: String,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub has_running_subprocess: bool,
    #[serde(default)]
    pub label: String,
}

/// `subscribeTerminalMetadata`, accumulated like `applyTerminalMetadataStreamEvent`.
#[derive(Default)]
pub struct TerminalMetadata {
    pub terminals: Vec<TerminalSummary>,
    /// Changes with every server snapshot (its `managerId` when sent).
    pub snapshot_id: String,
    pub loaded: bool,
    pub revision: u64,
}

impl TerminalMetadata {
    pub fn apply(&mut self, event: &Value) {
        match event.get("type").and_then(Value::as_str) {
            Some("snapshot") => {
                self.terminals = super::decode_list(event.get("terminals"));
                self.snapshot_id = event
                    .get("managerId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("snapshot-{}", self.revision + 1));
                self.loaded = true;
            }
            Some("upsert") => {
                let Some(terminal) = super::decode::<TerminalSummary>(event.get("terminal")) else {
                    return;
                };
                self.terminals.retain(|t| {
                    t.thread_id != terminal.thread_id || t.terminal_id != terminal.terminal_id
                });
                self.terminals.push(terminal);
            }
            Some("remove") => {
                let thread = super::str_field(event, "threadId").unwrap_or_default();
                let terminal = super::str_field(event, "terminalId").unwrap_or_default();
                self.terminals
                    .retain(|t| t.thread_id != thread || t.terminal_id != terminal);
            }
            _ => return,
        }
        self.revision += 1;
    }

    pub fn for_thread<'a>(
        &'a self,
        thread_id: &'a str,
    ) -> impl Iterator<Item = &'a TerminalSummary> {
        self.terminals
            .iter()
            .filter(move |t| t.thread_id == thread_id)
    }

    pub fn summary(&self, thread_id: &str, terminal_id: &str) -> Option<&TerminalSummary> {
        self.terminals
            .iter()
            .find(|t| t.thread_id == thread_id && t.terminal_id == terminal_id)
    }
}

pub const TERMINAL_SCROLLBACK: usize = 5_000;
/// `DEFAULT_MAX_TERMINAL_BUFFER_BYTES`: the history an attach asks for, and the log kept.
pub const MAX_HISTORY_BYTES: usize = 512 * 1024;
/// Logs up to this size replay on every grid change; larger ones once the grid settles.
const MAX_IMMEDIATE_REFLOW_BYTES: usize = 64 * 1024;

/// A server PTY mirrored into a VT parser (`TerminalAttachStreamEvent`). vt100 truncates on
/// resize where Ghostty reflows, so the session keeps what the PTY wrote and replays it.
pub struct TerminalSession {
    pub parser: vt100::Parser,
    pub status: String,
    pub revision: u64,
    /// The PTY grid the server shares among viewers (`cols` / `rows` on snapshots and activity).
    pub shared_grid: Option<(u16, u16)>,
    /// The grid this client last sent with `terminal.resize`; a new PTY has heard none.
    pub reported_grid: Option<(u16, u16)>,
    /// Set when the shell exits or closes, until the drawer closes the terminal.
    pub ended: Option<&'static str>,
    /// Answers to the app's queries, for `terminal.write` with `reply`.
    pub replies: Vec<String>,
    log: Vec<u8>,
    sized: bool,
    stale: bool,
}

impl Default for TerminalSession {
    fn default() -> Self {
        Self {
            parser: vt100::Parser::new(24, 80, TERMINAL_SCROLLBACK),
            status: "starting".into(),
            revision: 0,
            shared_grid: None,
            reported_grid: None,
            ended: None,
            replies: Vec::new(),
            log: Vec::new(),
            sized: false,
            stale: false,
        }
    }
}

fn grid_of(value: &Value) -> Option<(u16, u16)> {
    let field = |key| {
        value
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
    };
    Some((field("rows")?, field("cols")?))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Query {
    CursorPosition,
    Status,
    PrimaryAttributes,
    SecondaryAttributes,
}

/// The first query in `bytes`, with the offset just past it.
fn next_query(bytes: &[u8]) -> Option<(usize, Query)> {
    const QUERIES: [(&[u8], Query); 6] = [
        (b"\x1b[6n", Query::CursorPosition),
        (b"\x1b[5n", Query::Status),
        (b"\x1b[c", Query::PrimaryAttributes),
        (b"\x1b[0c", Query::PrimaryAttributes),
        (b"\x1b[>c", Query::SecondaryAttributes),
        (b"\x1b[>0c", Query::SecondaryAttributes),
    ];
    let mut at = 0;
    while let Some(offset) = bytes[at..].iter().position(|b| *b == 0x1b) {
        let rest = &bytes[at + offset..];
        if let Some((sequence, query)) = QUERIES.iter().find(|(q, _)| rest.starts_with(q)) {
            return Some((at + offset + sequence.len(), *query));
        }
        at += offset + 1;
    }
    None
}

impl TerminalSession {
    fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        self.log.extend_from_slice(bytes);
        // Trimming at twice the cap keeps the copy amortized under fast output.
        if self.log.len() > 2 * MAX_HISTORY_BYTES {
            let cut = self.log.len() - MAX_HISTORY_BYTES;
            let line = self.log[cut..]
                .iter()
                .position(|b| *b == b'\n')
                .map_or(cut, |i| cut + i + 1);
            self.log.drain(..line);
        }
    }

    /// Feeds live output, answering the queries Ghostty answers and vt100 ignores: cursor
    /// position, status and device attributes. Each answer reflects the state at its query.
    fn feed_answering(&mut self, bytes: &[u8]) {
        let mut start = 0;
        while let Some((end, query)) = next_query(&bytes[start..]) {
            self.feed(&bytes[start..start + end]);
            start += end;
            let reply = match query {
                Query::CursorPosition => {
                    let (row, col) = self.parser.screen().cursor_position();
                    format!("\x1b[{};{}R", row + 1, col + 1)
                }
                Query::Status => "\x1b[0n".to_owned(),
                Query::PrimaryAttributes => "\x1b[?62;22c".to_owned(),
                Query::SecondaryAttributes => "\x1b[>1;10;0c".to_owned(),
            };
            self.replies.push(reply);
        }
        self.feed(&bytes[start..]);
    }

    fn reset(&mut self) {
        let (rows, cols) = self.parser.screen().size();
        self.parser = vt100::Parser::new(rows, cols, TERMINAL_SCROLLBACK);
        self.log.clear();
        self.stale = false;
    }

    /// `writeSystemMessage`.
    pub fn system_message(&mut self, message: &str) {
        self.feed(format!("\r\n[terminal] {message}\r\n").as_bytes());
        self.revision += 1;
    }

    pub fn apply(&mut self, item: &Value) {
        match item.get("type").and_then(Value::as_str) {
            Some("snapshot" | "restarted" | "started") => {
                self.reset();
                self.reported_grid = None;
                self.ended = None;
                let snapshot = item.get("snapshot").unwrap_or(&Value::Null);
                if let Some(history) = snapshot.get("history").and_then(Value::as_str) {
                    self.feed(history.as_bytes());
                }
                self.shared_grid = grid_of(snapshot);
                if let Some(error) = snapshot.get("error").and_then(Value::as_str) {
                    self.system_message(error);
                }
                if let Some(status) = snapshot.get("status").and_then(Value::as_str) {
                    self.status = status.to_owned();
                    if status == "exited" {
                        self.ended = Some("Process exited");
                    }
                }
            }
            Some("output") => {
                if let Some(data) = item.get("data").and_then(Value::as_str) {
                    self.feed_answering(data.as_bytes());
                }
            }
            Some("cleared") => {
                self.reset();
                if let Some(pending) = item.get("pendingControlSequence").and_then(Value::as_str) {
                    self.feed(pending.as_bytes());
                }
            }
            Some("exited") => {
                self.status = "exited".into();
                self.ended = Some("Process exited");
            }
            Some("closed") => {
                self.status = "closed".into();
                self.ended = Some("Terminal closed");
            }
            Some("error") => {
                self.status = "error".into();
                if let Some(message) = item.get("message").and_then(Value::as_str) {
                    self.system_message(message);
                }
            }
            Some("activity") => {
                if let Some(grid) = grid_of(item) {
                    self.shared_grid = Some(grid);
                }
            }
            _ => return,
        }
        self.revision += 1;
    }

    fn replay(&mut self, rows: u16, cols: u16) {
        self.parser = vt100::Parser::new(rows, cols, TERMINAL_SCROLLBACK);
        self.parser.process(&self.log);
        self.stale = false;
        self.revision += 1;
    }

    /// Sizes the parser to the grid a pane shows. The first sizing and small logs replay at
    /// once; a large log only truncates until `reflow` once the grid settles.
    pub fn fit(&mut self, rows: u16, cols: u16) {
        if self.parser.screen().size() == (rows, cols) {
            return;
        }
        if !self.sized || self.log.len() <= MAX_IMMEDIATE_REFLOW_BYTES {
            self.sized = true;
            self.replay(rows, cols);
        } else {
            self.parser.set_size(rows, cols);
            self.stale = true;
        }
    }

    pub fn is_stale(&self) -> bool {
        self.stale
    }

    pub fn reflow(&mut self) {
        if self.stale {
            let (rows, cols) = self.parser.screen().size();
            self.replay(rows, cols);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ids(state: &DrawerState) -> Vec<&str> {
        state.terminal_ids.iter().map(String::as_str).collect()
    }

    fn opened() -> DrawerState {
        let mut state = DrawerState::default();
        state.set_open(true);
        state
    }

    #[test]
    fn opening_an_empty_drawer_starts_term_1() {
        let state = opened();
        assert!(state.open);
        assert_eq!(ids(&state), ["term-1"]);
        assert_eq!(state.active_terminal_id, "term-1");
        assert_eq!(state.active_group_id, "group-term-1");
        assert_eq!(
            state.visible(),
            (&["term-1".to_owned()][..], Split::Horizontal)
        );
    }

    #[test]
    fn splits_join_the_active_group_after_the_active_terminal() {
        let mut state = opened();
        state.split("term-2", Split::Horizontal);
        state.set_active("term-1");
        state.split("term-3", Split::Vertical);
        let (visible, split) = state.visible();
        assert_eq!(visible, ["term-1", "term-3", "term-2"]);
        assert_eq!(split, Split::Vertical);
        assert_eq!(state.active_terminal_id, "term-3");
        assert!(state.show_group_headers());
    }

    #[test]
    fn a_full_group_refuses_another_split() {
        let mut state = opened();
        for id in ["term-2", "term-3", "term-4"] {
            state.split(id, Split::Horizontal);
        }
        assert!(state.split_limit_reached());
        let before = state.clone();
        state.split("term-5", Split::Horizontal);
        assert_eq!(state, before);
    }

    #[test]
    fn new_terminals_get_their_own_group() {
        let mut state = opened();
        state.new_terminal("term-2");
        assert_eq!(state.groups.len(), 2);
        assert_eq!(state.visible().0, ["term-2"]);
        assert_eq!(state.cycle(true).as_deref(), Some("term-1"));
        assert_eq!(state.cycle(false).as_deref(), Some("term-1"));
    }

    #[test]
    fn closing_hands_off_within_the_group_then_resets() {
        let mut state = opened();
        state.split("term-2", Split::Horizontal);
        state.close("term-2");
        assert_eq!(state.active_terminal_id, "term-1");
        assert_eq!(state.groups.len(), 1);
        state.set_height(400.);
        state.close("term-1");
        assert_eq!(state, DrawerState::default());
        assert!(state.is_default());
    }

    #[test]
    fn reconcile_adds_server_terminals_and_drops_vanished_ones() {
        let mut state = opened();
        let server = vec!["term-1".to_owned(), "term-2".to_owned()];
        state.reconcile(&server, &[]);
        assert_eq!(ids(&state), ["term-1", "term-2"]);
        state.reconcile(&["term-1".to_owned()], &server);
        assert_eq!(ids(&state), ["term-1"]);
    }

    #[test]
    fn drawer_state_round_trips_through_prefs_json() {
        let mut state = opened();
        state.split("term-2", Split::Vertical);
        let value = serde_json::to_value(&state).unwrap();
        assert_eq!(value["groups"][0]["vertical"], true);
        let back: DrawerState = serde_json::from_value(value).unwrap();
        assert_eq!(back, state);
        let partial: DrawerState = serde_json::from_value(json!({"open": true})).unwrap();
        assert_eq!(partial.height, DEFAULT_DRAWER_HEIGHT);
    }

    #[test]
    fn drawer_height_clamps_like_the_web() {
        assert_eq!(max_drawer_height(780., 52., 120.), 585.);
        assert_eq!(max_drawer_height(400., 52., 200.), 148.);
        assert_eq!(clamp_drawer_height(100., 585.), MIN_DRAWER_HEIGHT);
        assert_eq!(clamp_drawer_height(280.4, 585.), 280.);
        assert_eq!(clamp_drawer_height(900., 585.), 585.);
        assert_eq!(clamp_drawer_height(280., 148.), 148.);
    }

    #[test]
    fn labels_follow_terminal_numbers() {
        assert_eq!(terminal_label("term-3"), "Terminal 3");
        assert_eq!(
            terminal_label("term-2-0b6c1f2e-1234-4abc-8def-0123456789ab"),
            "Terminal 2"
        );
        assert_eq!(terminal_label("setup"), "setup");
        assert_eq!(terminal_label("term-x"), "term-x");
        assert_eq!(next_terminal_id(["term-1", "term-3"]), "term-2");
        assert_eq!(next_terminal_id([]), "term-1");
        let idle = TerminalSummary {
            thread_id: "t".into(),
            terminal_id: "term-1".into(),
            cwd: "/".into(),
            worktree_path: None,
            status: "running".into(),
            has_running_subprocess: false,
            label: "Terminal 1".into(),
        };
        assert_eq!(session_label("term-1", Some(&idle)), "Terminal 1");
        let busy = TerminalSummary {
            has_running_subprocess: true,
            label: "vim".into(),
            ..idle
        };
        assert_eq!(session_label("term-1", Some(&busy)), "vim");
    }

    #[test]
    fn metadata_accumulates_snapshot_upsert_and_remove() {
        let mut metadata = TerminalMetadata::default();
        let summary = |id: &str, label: &str| {
            json!({"threadId": "t", "terminalId": id, "cwd": "/w", "worktreePath": null,
                "status": "running", "pid": 1, "exitCode": null, "exitSignal": null,
                "hasRunningSubprocess": false, "label": label, "updatedAt": "now"})
        };
        metadata.apply(&json!({"type": "snapshot", "terminals": [summary("term-1", "bash")], "managerId": "m1"}));
        metadata.apply(&json!({"type": "upsert", "terminal": summary("term-2", "bash")}));
        metadata.apply(&json!({"type": "upsert", "terminal": summary("term-1", "vim")}));
        assert_eq!(metadata.snapshot_id, "m1");
        let ids: Vec<&str> = metadata
            .for_thread("t")
            .map(|t| t.terminal_id.as_str())
            .collect();
        assert_eq!(ids, ["term-2", "term-1"]);
        assert_eq!(metadata.summary("t", "term-1").unwrap().label, "vim");
        metadata.apply(&json!({"type": "remove", "threadId": "t", "terminalId": "term-2"}));
        assert_eq!(metadata.for_thread("t").count(), 1);
    }

    fn screen_text(session: &TerminalSession) -> String {
        session.parser.screen().contents()
    }

    #[test]
    fn sessions_replay_their_log_at_the_grid_a_pane_measures() {
        let mut session = TerminalSession::default();
        let long = "x".repeat(100);
        session.apply(&json!({"type": "snapshot", "snapshot": {
            "history": format!("{long}\r\n$ "), "status": "running", "cols": 120, "rows": 30}}));
        assert_eq!(session.shared_grid, Some((30, 120)));
        assert!(screen_text(&session).starts_with(&"x".repeat(80)));
        session.fit(10, 120);
        assert_eq!(screen_text(&session).lines().next(), Some(long.as_str()));
        session.apply(&json!({"type": "output", "data": "ls\r\n"}));
        session.fit(10, 50);
        assert_eq!(session.parser.screen().size(), (10, 50));
        assert!(screen_text(&session).contains("$ ls"));
        assert!(!session.is_stale());
    }

    #[test]
    fn sessions_note_exits_and_system_messages() {
        let mut session = TerminalSession::default();
        session.apply(&json!({"type": "snapshot", "snapshot": {
            "history": "", "status": "running", "error": "no shell"}}));
        assert!(screen_text(&session).contains("[terminal] no shell"));
        assert_eq!(session.ended, None);
        session.apply(&json!({"type": "exited", "exitCode": 0, "exitSignal": null}));
        assert_eq!(session.ended, Some("Process exited"));
        session.apply(&json!({"type": "cleared"}));
        assert_eq!(screen_text(&session), "");
    }

    #[test]
    fn queries_are_answered_with_the_state_at_the_query() {
        let mut session = TerminalSession::default();
        session.apply(&json!({"type": "output", "data": "ab\x1b[6n\r\nc\x1b[c\x1b[>c"}));
        assert_eq!(
            session.replies,
            ["\x1b[1;3R", "\x1b[?62;22c", "\x1b[>1;10;0c"]
        );
        assert_eq!(screen_text(&session), "ab\nc");
        session.replies.clear();
        session.apply(
            &json!({"type": "snapshot", "snapshot": {"history": "\x1b[6n", "status": "running"}}),
        );
        assert!(session.replies.is_empty());
    }
}
