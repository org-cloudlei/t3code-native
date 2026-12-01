//! Settings → Keybindings' rows (`apps/web/src/components/settings/KeybindingsSettings.logic.ts`):
//! one row per binding with its source, default, conflicts and labels, the groups, search,
//! command labels, `when` expressions as text, and recording a pressed shortcut.

use super::keybindings::{
    self as keys, Rule, Shortcut, When, WhenContext, conflict_key, defaults, format_label,
    parse_shortcut, parse_when, shortcut_for_context,
};
use crate::i18n::{t, t_ctx, t_with};
use gpui_kit::Keystroke;
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Default,
    Custom,
    Project,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Default => "Default",
            Source::Custom => "Custom",
            Source::Project => "Project",
        }
    }

    /// `KEYBINDING_SOURCE_LABELS`: the badge a non-default row shows, in the active language.
    pub fn title(self) -> Option<String> {
        match self {
            Source::Default => None,
            Source::Custom => Some(t_ctx("Custom", "keybinding source badge")),
            Source::Project => Some(t_ctx("Project", "keybinding source badge")),
        }
    }
}

/// `KeybindingRow`.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub command: String,
    pub key: String,
    pub when: String,
    pub source: Source,
    pub is_unassigned: bool,
    pub default_key: Option<String>,
    pub default_when: String,
    pub rule: Rule,
    pub conflicts: Vec<String>,
    pub preview_labels: Vec<String>,
}

/// `shortcutToKeybindingParts`.
pub fn shortcut_parts(shortcut: &Shortcut) -> Vec<String> {
    let mut parts = Vec::new();
    for (on, name) in [
        (shortcut.modifier, "mod"),
        (shortcut.meta, "meta"),
        (shortcut.ctrl, "ctrl"),
        (shortcut.alt, "alt"),
        (shortcut.shift, "shift"),
    ] {
        if on {
            parts.push(name.to_owned());
        }
    }
    parts.push(match shortcut.key.as_str() {
        " " => "space".to_owned(),
        "escape" => "esc".to_owned(),
        key => key.to_owned(),
    });
    parts
}

/// `shortcutToKeybindingInput`: `mod+shift+k`.
pub fn shortcut_input(shortcut: &Shortcut) -> String {
    shortcut_parts(shortcut).join("+")
}

/// `whenAstToExpression`.
pub fn when_expression(node: Option<&When>) -> String {
    let Some(node) = node else {
        return String::new();
    };
    let wrap = |node: &When| match node {
        When::Id(_) | When::Not(_) => when_expression(Some(node)),
        _ => format!("({})", when_expression(Some(node))),
    };
    match node {
        When::Id(name) => name.clone(),
        When::Not(node) => format!("!{}", wrap(node)),
        When::And(l, r) => format!("{} && {}", wrap(l), wrap(r)),
        When::Or(l, r) => format!("{} || {}", wrap(l), wrap(r)),
    }
}

/// `parseWhenExpressionDraft`: `Ok(None)` for an empty draft.
pub fn parse_when_draft(expression: &str) -> Result<Option<When>, &'static str> {
    let trimmed = expression.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    parse_when(trimmed)
        .map(Some)
        .ok_or("Use variables with !, &&, ||, and parentheses.")
}

const CORE_WHEN_VARIABLES: [&str; 8] = [
    "terminalFocus",
    "terminalOpen",
    "previewOpen",
    "composerEmpty",
    "isWeb",
    "isDesktop",
    "true",
    "false",
];

fn collect_identifiers(node: Option<&When>, into: &mut Vec<String>) {
    match node {
        None => {}
        Some(When::Id(name)) => {
            if !into.contains(name) {
                into.push(name.clone());
            }
        }
        Some(When::Not(node)) => collect_identifiers(Some(node), into),
        Some(When::And(l, r) | When::Or(l, r)) => {
            collect_identifiers(Some(l), into);
            collect_identifiers(Some(r), into);
        }
    }
}

/// `DEFAULT_WHEN_VARIABLES`: the core names, then every name a default binding reads.
fn known_variables() -> Vec<String> {
    let mut names: Vec<String> = CORE_WHEN_VARIABLES
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    for rule in defaults() {
        collect_identifiers(rule.when.as_ref(), &mut names);
    }
    names
}

/// `DEFAULT_WHEN_VARIABLE`: what a new condition starts as.
pub fn default_variable() -> String {
    known_variables()
        .into_iter()
        .find(|name| name != "true" && name != "false")
        .unwrap_or_else(|| "terminalFocus".into())
}

pub fn is_known_variable(name: &str) -> bool {
    known_variables().iter().any(|known| known == name)
}

/// `unknownWhenVariables`.
pub fn unknown_variables(node: Option<&When>) -> Vec<String> {
    let mut names = Vec::new();
    collect_identifiers(node, &mut names);
    let mut unknown: Vec<String> = names
        .into_iter()
        .filter(|n| !is_known_variable(n))
        .collect();
    unknown.sort();
    unknown
}

/// `buildWhenVariableOptions`: the core names in their order, then the rest alphabetically.
pub fn variable_options() -> Vec<String> {
    let mut names = known_variables();
    let rank = |name: &str| CORE_WHEN_VARIABLES.iter().position(|c| *c == name);
    names.sort_by(|a, b| match (rank(a), rank(b)) {
        (None, None) => collate(a, b),
        (a, b) => a.unwrap_or(usize::MAX).cmp(&b.unwrap_or(usize::MAX)),
    });
    names
}

/// A stand-in for `localeCompare` on the ASCII names and keys these lists hold: case folds,
/// and punctuation sorts before digits, digits before letters.
fn collate(a: &str, b: &str) -> Ordering {
    let class = |c: char| {
        if c.is_ascii_alphabetic() {
            2
        } else if c.is_ascii_digit() {
            1
        } else {
            0
        }
    };
    let fold = |s: &str| -> Vec<(u8, char)> {
        s.chars()
            .map(|c| (class(c), c.to_ascii_lowercase()))
            .collect()
    };
    fold(a).cmp(&fold(b)).then_with(|| b.cmp(a))
}

/// `usageCommandOrder`: Usage's commands keep the page's order.
const USAGE_ORDER: [&str; 8] = [
    "usage.open",
    "usage.cost",
    "usage.tokens",
    "usage.limits",
    "usage.period.day",
    "usage.period.week",
    "usage.period.month",
    "usage.period.quarter",
];

fn compare_commands(left: &str, right: &str, key: impl Fn(&str) -> String) -> Ordering {
    let rank = |command: &str| USAGE_ORDER.iter().position(|c| *c == command);
    match (rank(left), rank(right)) {
        (Some(l), Some(r)) => l.cmp(&r),
        (l, r) => collate(
            &key(if l.is_some() { "usage.cost" } else { left }),
            &key(if r.is_some() { "usage.cost" } else { right }),
        ),
    }
}

fn source_for(rule: &Rule) -> Source {
    if rule.command.starts_with("script.") {
        return Source::Project;
    }
    let key = shortcut_input(&rule.shortcut);
    let when = when_expression(rule.when.as_ref());
    let is_default = defaults().iter().any(|entry| {
        entry.command == rule.command
            && shortcut_input(&entry.shortcut) == key
            && when_expression(entry.when.as_ref()) == when
    });
    if is_default {
        Source::Default
    } else {
        Source::Custom
    }
}

/// `defaultBindingForBinding`: the built-in binding a row stands in for.
fn default_for(rule: &Rule, rules: &[Rule]) -> Option<&'static Rule> {
    let key = shortcut_input(&rule.shortcut);
    let when = when_expression(rule.when.as_ref());
    let is_bound = |entry: &Rule| {
        rules.iter().any(|other| {
            let other_when = when_expression(other.when.as_ref());
            other.command == entry.command
                && shortcut_input(&other.shortcut) == shortcut_input(&entry.shortcut)
                && (other_when == when_expression(entry.when.as_ref()) || other_when == "false")
        })
    };
    // An edited row does not record which default it replaced; a default the command still
    // has, or that is unassigned, cannot be it.
    let find_default = |matches: &dyn Fn(&Rule) -> bool| {
        defaults()
            .iter()
            .find(|entry| matches(entry) && !is_bound(entry))
            .or_else(|| defaults().iter().find(|entry| matches(entry)))
    };
    defaults()
        .iter()
        .find(|entry| {
            entry.command == rule.command
                && shortcut_input(&entry.shortcut) == key
                && when_expression(entry.when.as_ref()) == when
        })
        .or_else(|| {
            (when == "false").then(|| {
                defaults().iter().find(|entry| {
                    entry.command == rule.command && shortcut_input(&entry.shortcut) == key
                })
            })?
        })
        .or_else(|| {
            find_default(&|entry| {
                entry.command == rule.command && when_expression(entry.when.as_ref()) == when
            })
        })
        .or_else(|| find_default(&|entry| entry.command == rule.command))
}

fn row_id(command: &str, key: &str, when: &str) -> String {
    format!("{command}\u{0}{key}\u{0}{when}")
}

fn conflicts_with_when(left: &str, right: &str) -> bool {
    if left == "false" || right == "false" {
        return false;
    }
    // An empty condition and "true" are both always active.
    let always = |when: &str| when.is_empty() || when == "true";
    always(left) || always(right) || left == right
}

/// `keybindingConflictLabels`: the other commands a draft's chord collides with.
pub fn conflict_labels(
    rows: &[Row],
    row_id: &str,
    key: &str,
    when: &str,
    mac: bool,
) -> Vec<String> {
    if key.trim().is_empty() {
        return Vec::new();
    }
    let Some(shortcut) = parse_shortcut(key) else {
        return Vec::new();
    };
    // Compare resolved chords so mod+k and ctrl+k collide where mod is Ctrl.
    let chord = conflict_key(&shortcut, mac);
    let mut labels: Vec<String> = rows
        .iter()
        .filter(|candidate| {
            candidate.id != row_id
                && conflict_key(&candidate.rule.shortcut, mac) == chord
                && conflicts_with_when(&candidate.when, when)
        })
        .map(|candidate| command_label(&candidate.command))
        .collect();
    labels.sort();
    labels.dedup();
    labels
}

/// `buildKeybindingRows`.
pub fn build_rows(rules: &[Rule], mac: bool, send_shortcut: &str) -> Vec<Row> {
    // Multiline sending can use either shortcut; settings have no active composer prompt.
    let modes: &[bool] = match send_shortcut {
        "mod-enter-multiline" => &[false, true],
        "mod-enter" => &[true],
        _ => &[false],
    };
    let mut preview: Vec<Vec<String>> = vec![Vec::new(); rules.len()];
    for &requires in modes {
        let context = WhenContext::new(mac).set("composerRequiresModifier", requires);
        let mut later: Vec<String> = Vec::new();
        for (index, rule) in rules.iter().enumerate().rev() {
            let when = when_expression(rule.when.as_ref());
            if when == "false" {
                continue;
            }
            let shortcut = shortcut_for_context(rule, &context);
            let chord = conflict_key(&shortcut, mac);
            let condition = format!("{chord}:{}", if when == "true" { "" } else { &when });
            // Distinct conditions may still apply in other focus contexts.
            if !later.contains(&format!("{chord}:")) && !later.contains(&condition) {
                let label = format_label(&shortcut, mac);
                if !preview[index].contains(&label) {
                    preview[index].push(label);
                }
            }
            later.push(condition);
        }
    }
    let mut rows: Vec<Row> = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        let default = default_for(rule, rules);
        let key = shortcut_input(&rule.shortcut);
        let when = when_expression(rule.when.as_ref());
        let id = row_id(&rule.command, &key, &when);
        let row = Row {
            id: id.clone(),
            command: rule.command.clone(),
            is_unassigned: when == "false"
                && default.is_some_and(|d| key == shortcut_input(&d.shortcut)),
            default_key: default.map(|d| shortcut_input(&d.shortcut)),
            default_when: when_expression(default.and_then(|d| d.when.as_ref())),
            source: source_for(rule),
            key,
            when,
            rule: rule.clone(),
            conflicts: Vec::new(),
            preview_labels: preview[index].clone(),
        };
        // A `Map` keyed by id: a duplicate replaces the first in its place.
        match rows.iter_mut().find(|r| r.id == id) {
            Some(existing) => *existing = row,
            None => rows.push(row),
        }
    }
    let conflicts: Vec<Vec<String>> = rows
        .iter()
        .map(|row| conflict_labels(&rows, &row.id, &row.key, &row.when, mac))
        .collect();
    for (row, conflicts) in rows.iter_mut().zip(conflicts) {
        row.conflicts = conflicts;
    }
    rows.sort_by(|l, r| {
        compare_commands(&l.command, &r.command, str::to_owned)
            .then_with(|| collate(&l.key, &r.key))
    });
    rows
}

/// `filterKeybindingRows`: command, label, key as stored and as shown, condition or source.
pub fn filter_rows(rows: &[Row], query: &str, mac: bool) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return rows.to_vec();
    }
    rows.iter()
        .filter(|row| {
            row.command.to_lowercase().contains(&query)
                || command_label(&row.command).to_lowercase().contains(&query)
                || row.key.to_lowercase().contains(&query)
                // The row shows the platform label ("Ctrl+K"), not the stored "mod+k".
                || format_label(&row.rule.shortcut, mac).to_lowercase().contains(&query)
                || row.when.to_lowercase().contains(&query)
                || row.source.label().to_lowercase().contains(&query)
                || row.source.title().is_some_and(|title| title.to_lowercase().contains(&query))

        })
        .cloned()
        .collect()
}

/// `KEYBINDING_GROUPS` as (id, title, command prefixes).
const GROUPS: &[(&str, &str, &[&str])] = &[
    (
        "navigation",
        "Navigation",
        &[
            "navigation",
            "sidebar",
            "rightPanel",
            "commandPalette",
            "filePicker",
            "projectSearch",
            "editor",
        ],
    ),
    ("threads", "Threads", &["thread", "chat", "pullRequest"]),
    ("composer", "Composer", &["composer", "modelPicker"]),
    ("terminal", "Terminal", &["terminal"]),
    ("preview", "Preview & diff", &["preview", "diff"]),
    (
        "appearance",
        "Appearance",
        &["theme", "appearance", "themeEditor"],
    ),
    ("scripts", "Project scripts", &["script"]),
];

/// `groupKeybindingRows`: (id, title, rows) in the groups' order, empty groups left out.
pub fn group_rows(rows: &[Row]) -> Vec<(&'static str, &'static str, Vec<Row>)> {
    let group_of = |command: &str| {
        let prefix = command.split('.').next().unwrap_or_default();
        GROUPS
            .iter()
            .position(|(_, _, prefixes)| prefixes.contains(&prefix))
            .unwrap_or(GROUPS.len())
    };
    (0..=GROUPS.len())
        .filter_map(|index| {
            let members: Vec<Row> = rows
                .iter()
                .filter(|row| group_of(&row.command) == index)
                .cloned()
                .collect();
            let (id, title) = GROUPS
                .get(index)
                .map_or(("other", "Other"), |(id, title, _)| (*id, *title));
            (!members.is_empty()).then_some((id, title, members))
        })
        .collect()
}

/// `buildKeybindingCommandOptions`: every built-in command and any the list adds.
pub fn command_options(rules: &[Rule]) -> Vec<String> {
    let mut commands: Vec<String> = keys::STATIC_COMMANDS
        .iter()
        .map(|c| (*c).to_owned())
        .collect();
    for rule in rules {
        if !commands.contains(&rule.command) {
            commands.push(rule.command.clone());
        }
    }
    commands.sort_by(|l, r| compare_commands(l, r, command_label));
    commands
}

fn title_case_segment(segment: &str) -> String {
    let mut spaced = String::new();
    let mut previous: Option<char> = None;
    for c in segment.chars() {
        if c.is_ascii_uppercase()
            && previous.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
        {
            spaced.push(' ');
        }
        spaced.push(c);
        previous = Some(c);
    }
    spaced
        .split(|c: char| c == '-' || c == '_' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `commandLabel`.
pub fn command_label(command: &str) -> String {
    let label = match command {
        "workspace.focusNext" => t("Focus Next Workspace Area"),
        "workspace.focusPrevious" => t("Focus Previous Workspace Area"),
        "composer.sendAlternate" => t("Composer: Opposite Queue or Steer Action"),
        "composer.sendBackground" => t("Composer: Start in Background"),
        "composer.sendAndNewThread" => t("Composer: Send and Start New Thread"),
        "composer.dictation" => t("Composer: Start or Finish Dictation"),
        "thread.steerQueuedMessage" => t("Queue: Send First Queued Message"),
        "thread.editQueuedMessage" => t("Queue: Edit Last Queued Message"),
        "thread.copyReference" => t("Pull Request: Copy Link or Thread"),
        "sidebar.toggle" => t("Sidebar: Toggle"),
        "navigation.back" => t("Navigation: Back"),
        "navigation.forward" => t("Navigation: Forward"),
        "terminal.toggle" => t("Terminal: Toggle"),
        "terminal.split" => t("Terminal: Split"),
        "terminal.splitVertical" => t("Terminal: Split Vertical"),
        "terminal.new" => t("Terminal: New"),
        "terminal.close" => t("Terminal: Close"),
        "terminal.previous" => t("Terminal: Previous"),
        "terminal.next" => t("Terminal: Next"),
        "rightPanel.toggle" => t("Right Panel: Toggle"),
        "rightPanel.new" => t("Right Panel: New"),
        "threadPanel.toggle" => t("Thread Panel: Toggle"),
        "rightPanel.toggleMaximized" => t("Right Panel: Toggle Maximized"),
        "rightPanel.close" => t("Right Panel: Close"),
        "pullRequest.copyNumber" => t("Pull Request: Copy Number"),
        "diff.toggle" => t("Diff: Toggle"),
        "preview.toggle" => t("Preview: Toggle"),
        "preview.refresh" => t("Preview: Refresh"),
        "preview.zoomIn" => t("Preview: Zoom In"),
        "preview.zoomOut" => t("Preview: Zoom Out"),
        "preview.resetZoom" => t("Preview: Reset Zoom"),
        "commandPalette.toggle" => t("Command Palette: Toggle"),
        "filePicker.toggle" => t("File Picker: Toggle"),
        "projectSearch.toggle" => t("Project Search: Toggle"),
        "usage.open" => t("Usage: Toggle"),
        "theme.select" => t("Theme: Select"),
        "appearance.cycle" => t("Appearance: Cycle"),
        "themeEditor.toggle" => t("Theme Editor: Toggle"),
        "composer.stash" => t("Composer: Stash"),
        "composer.host" => t("Composer: Host"),
        "composer.cycleHost" => t("Composer: Cycle Host"),
        "composer.effort" => t("Composer: Effort"),
        "composer.increaseEffort" => t("Composer: Increase Effort"),
        "composer.decreaseEffort" => t("Composer: Decrease Effort"),
        "composer.mode" => t("Composer: Mode"),
        "composer.workspace" => t("Composer: Workspace"),
        "composer.previousWorktree" => t("Composer: Previous Worktree"),
        "composer.branch" => t("Composer: Branch"),
        "chat.new" => t("Chat: New"),
        "chat.newLocal" => t("Chat: New Local"),
        "chat.newWithoutProject" => t("Chat: New Without Project"),
        "chat.find" => t("Chat: Find"),
        "editor.openFavorite" => t("Editor: Open Favorite"),
        "modelPicker.toggle" => t("Model Picker: Toggle"),
        "modelPicker.previousProvider" => t("Model Picker: Previous Provider"),
        "modelPicker.nextProvider" => t("Model Picker: Next Provider"),
        "thread.stop" => t("Thread: Stop"),
        "thread.previous" => t("Thread: Previous"),
        "thread.next" => t("Thread: Next"),
        "thread.settle" => t("Thread: Settle"),
        "thread.pin" => t("Thread: Pin"),
        "thread.regenerateTitle" => t("Thread: Regenerate Title"),
        "thread.undo" => t("Thread: Undo"),
        "usage.cost" => t("Usage: Cost"),
        "usage.tokens" => t("Usage: Tokens"),
        "usage.limits" => t("Usage: Limits"),
        "usage.period.day" => t("Usage: Period: Past 24h"),
        "usage.period.week" => t("Usage: Period: 7 days"),
        "usage.period.month" => t("Usage: Period: 30 days"),
        "usage.period.quarter" => t("Usage: Period: 90 days"),
        "view.reopenClosed" => t("Reopen Closed Tab"),
        "preview.focusUrl" => t("Preview: Focus URL"),
        "preview.find" => t("Preview: Find on Page"),
        _ => String::new(),
    };
    if !label.is_empty() {
        return label;
    }
    if let Some(n) = command.strip_prefix("thread.jump.") {
        return t_with("Thread: Jump: {n}", &[("n", n)]);
    }
    if let Some(n) = command.strip_prefix("modelPicker.jump.") {
        return t_with("Model Picker: Jump: {n}", &[("n", n)]);
    }
    if let Some(id) = command
        .strip_prefix("script.")
        .and_then(|c| c.strip_suffix(".run"))
    {
        return t_with("Run Script: {name}", &[("name", &title_case_segment(id))]);
    }
    command
        .split('.')
        .map(title_case_segment)
        .collect::<Vec<_>>()
        .join(": ")
}

/// `whenNodeRemoveLabel`.
pub fn remove_label(node: &When, depth: usize) -> &'static str {
    if depth == 0 {
        return "Clear all conditions";
    }
    match node {
        When::Id(_) => "Remove condition",
        When::Not(inner) if matches!(**inner, When::Id(_)) => "Remove condition",
        _ => "Remove group and its conditions",
    }
}

/// `BooleanOperator`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    And,
    Or,
}

/// `flattenWhenChildren`: a chain of one operator as its operands.
pub fn group_children(node: &When) -> Option<(Op, Vec<When>)> {
    fn flatten(node: &When, op: Op, into: &mut Vec<When>) {
        match (node, op) {
            (When::And(l, r), Op::And) | (When::Or(l, r), Op::Or) => {
                flatten(l, op, into);
                flatten(r, op, into);
            }
            _ => into.push(node.clone()),
        }
    }
    let op = match node {
        When::And(..) => Op::And,
        When::Or(..) => Op::Or,
        _ => return None,
    };
    let mut children = Vec::new();
    flatten(node, op, &mut children);
    Some((op, children))
}

/// `buildWhenExpressionGroup`: operands joined left to right.
pub fn build_group(children: Vec<When>, op: Op) -> Option<When> {
    let mut children = children.into_iter();
    let first = children.next()?;
    Some(children.fold(first, |left, right| match op {
        Op::And => When::And(Box::new(left), Box::new(right)),
        Op::Or => When::Or(Box::new(left), Box::new(right)),
    }))
}

/// `conditionParts`: `name` or `!name`.
pub fn condition_parts(node: &When) -> Option<(String, bool)> {
    match node {
        When::Id(name) => Some((name.clone(), false)),
        When::Not(inner) => match &**inner {
            When::Id(name) => Some((name.clone(), true)),
            _ => None,
        },
        _ => None,
    }
}

/// `setConditionIdentifier`.
pub fn set_condition_name(node: &When, name: &str) -> When {
    match condition_parts(node) {
        Some((_, negated)) => {
            let id = When::Id(name.to_owned());
            if negated { When::Not(Box::new(id)) } else { id }
        }
        None => node.clone(),
    }
}

/// `setConditionNegated`.
pub fn set_condition_negated(node: &When, negated: bool) -> When {
    match condition_parts(node) {
        Some((name, _)) => {
            let id = When::Id(name);
            if negated { When::Not(Box::new(id)) } else { id }
        }
        None if negated => When::Not(Box::new(node.clone())),
        None => node.clone(),
    }
}

/// `defaultWhenCondition`.
pub fn default_condition() -> When {
    When::Id(default_variable())
}

/// `defaultWhenGroup`: `a && !a` (or `||`), for the user to change.
pub fn default_group(op: Op) -> When {
    let pair = vec![
        default_condition(),
        When::Not(Box::new(default_condition())),
    ];
    build_group(pair, op).unwrap_or_else(default_condition)
}

/// Rewrites the node at `path` (indexes into each group's operands, `0` into a negated
/// group); `f` returning `None` removes it, as a group's remove buttons do. A group left
/// without operands becomes the default condition; removing the root clears the clause.
pub fn edit_at(root: &When, path: &[usize], f: &dyn Fn(&When) -> Option<When>) -> Option<When> {
    let Some((&index, rest)) = path.split_first() else {
        return f(root);
    };
    if let Some((op, mut children)) = group_children(root) {
        let child = children.get(index)?.clone();
        match edit_at(&child, rest, f) {
            Some(next) => children[index] = next,
            None => {
                children.remove(index);
            }
        }
        return Some(build_group(children, op).unwrap_or_else(default_condition));
    }
    match root {
        When::Not(inner) if condition_parts(root).is_none() => {
            let next = edit_at(inner, rest, f).unwrap_or_else(default_condition);
            Some(When::Not(Box::new(next)))
        }
        _ => Some(root.clone()),
    }
}

/// `addCondition` / `addGroup` inside a group: the new operand goes last; a nested group
/// takes the other operator.
pub fn add_to_group(node: &When, group: bool) -> When {
    let Some((op, mut children)) = group_children(node) else {
        return node.clone();
    };
    children.push(if group {
        default_group(if op == Op::And { Op::Or } else { Op::And })
    } else {
        default_condition()
    });
    build_group(children, op).unwrap_or_else(default_condition)
}

/// `addRootCondition` / `addRootGroup`.
pub fn add_to_root(value: Option<&When>, group: bool) -> When {
    let added = if group {
        default_group(Op::Or)
    } else {
        default_condition()
    };
    match value {
        None => added,
        Some(value) => When::And(Box::new(value.clone()), Box::new(added)),
    }
}

/// `keybindingFromKeyboardEvent` with `layoutCharacter`: a pressed chord as `mod+shift+k`, or
/// `None` while only modifiers are down. GPUI reports a US shifted glyph ("{") without Shift;
/// it is recorded at its physical key, as the web's `recordedLayoutShortcutKey` does.
pub fn recorded_keybinding(keystroke: &Keystroke, mac: bool) -> Option<String> {
    let modifiers = keystroke.modifiers;
    let mut shift = modifiers.shift;
    let key = keystroke.key.as_str();
    let token = match key {
        "shift" | "control" | "alt" | "platform" | "function" => return None,
        "space" => "space".to_owned(),
        "escape" => "esc".to_owned(),
        "up" => "arrowup".to_owned(),
        "down" => "arrowdown".to_owned(),
        "left" => "arrowleft".to_owned(),
        "right" => "arrowright".to_owned(),
        "enter" | "tab" | "backspace" | "delete" | "home" | "end" | "pageup" | "pagedown" => {
            key.to_owned()
        }
        _ if key.len() <= 3
            && key.starts_with('f')
            && key.len() > 1
            && key[1..].chars().all(|c| c.is_ascii_digit()) =>
        {
            key.to_owned()
        }
        _ if key.chars().count() == 1 => {
            let c = key.chars().next()?;
            match keys::US_SHIFTED.iter().find(|(shifted, _)| *shifted == c) {
                Some((_, unshifted)) => {
                    shift = true;
                    unshifted.to_string()
                }
                None => c.to_lowercase().collect(),
            }
        }
        _ => return None,
    };
    let mut parts: Vec<&str> = Vec::new();
    if mac {
        if modifiers.platform {
            parts.push("mod");
        }
        if modifiers.control {
            parts.push("ctrl");
        }
    } else {
        if modifiers.control {
            parts.push("mod");
        }
        if modifiers.platform {
            parts.push("meta");
        }
    }
    if modifiers.alt {
        parts.push("alt");
    }
    if shift {
        parts.push("shift");
    }
    parts.push(&token);
    Some(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::keybindings::{RuleInput, compile, merge_with_defaults, resolve};
    use gpui_kit::OperatingSystem;

    fn rules(list: &[(&str, &str, Option<&str>)]) -> Vec<Rule> {
        compile(
            &list
                .iter()
                .map(|(key, command, when)| RuleInput {
                    key: (*key).into(),
                    command: (*command).into(),
                    when: when.map(Into::into),
                })
                .collect::<Vec<_>>(),
        )
    }

    fn commands(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.command.as_str()).collect()
    }

    #[test]
    fn finds_a_shortcut_by_the_label_its_row_shows() {
        let rows = build_rows(
            &rules(&[
                ("mod+k", "commandPalette.toggle", None),
                ("mod+shift+o", "chat.new", None),
            ]),
            false,
            "enter",
        );
        assert_eq!(
            commands(&filter_rows(&rows, "Ctrl+K", false)),
            ["commandPalette.toggle"]
        );
        assert_eq!(
            commands(&filter_rows(&rows, "ctrl+shift+o", false)),
            ["chat.new"]
        );
        assert_eq!(commands(&filter_rows(&rows, "custom", false)).len(), 2);
    }

    #[test]
    fn lists_back_and_forward_under_navigation() {
        let rows = build_rows(
            &rules(&[
                ("mod+[", "navigation.back", None),
                ("mod+]", "navigation.forward", None),
            ]),
            true,
            "enter",
        );
        let groups = group_rows(&rows);
        assert_eq!(
            groups.iter().map(|g| g.0).collect::<Vec<_>>(),
            ["navigation"]
        );
        let other = group_rows(&build_rows(
            &rules(&[("f9", "workspace.focusNext", None)]),
            true,
            "enter",
        ));
        assert_eq!(other[0].1, "Other");
    }

    #[test]
    fn keeps_row_identities_when_a_saved_binding_moves_to_the_end() {
        let bindings = rules(&[
            ("mod+n", "chat.new", None),
            ("mod+j", "terminal.toggle", None),
            ("mod+k", "terminal.toggle", Some("terminalFocus")),
        ]);
        let before = build_rows(&bindings, false, "enter");
        let mut moved = bindings[1..].to_vec();
        moved.extend(rules(&[("mod+shift+n", "chat.new", None)]));
        let after = build_rows(&moved, false, "enter");
        let ids = |rows: &[Row], command: &str| -> Vec<String> {
            rows.iter()
                .filter(|r| r.command == command)
                .map(|r| r.id.clone())
                .collect()
        };
        assert_eq!(
            ids(&after, "terminal.toggle"),
            ids(&before, "terminal.toggle")
        );
        assert_ne!(ids(&after, "chat.new"), ids(&before, "chat.new"));
    }

    #[test]
    fn resets_an_edited_shortcut_to_the_default_its_command_lost() {
        let rows = build_rows(
            &merge_with_defaults(&rules(&[
                ("mod+n", "chat.new", Some("!terminalFocus")),
                ("f8", "chat.new", Some("!terminalFocus")),
            ])),
            false,
            "enter",
        );
        let chat: Vec<(String, Option<String>)> = rows
            .iter()
            .filter(|r| r.command == "chat.new")
            .map(|r| (r.key.clone(), r.default_key.clone()))
            .collect();
        assert_eq!(
            chat,
            [
                ("f8".to_owned(), Some("mod+shift+o".to_owned())),
                ("mod+n".to_owned(), Some("mod+n".to_owned()))
            ]
        );
        let unassigned = build_rows(
            &merge_with_defaults(&rules(&[
                ("mod+n", "chat.new", Some("!terminalFocus")),
                ("mod+shift+o", "chat.new", Some("false")),
                ("f8", "chat.new", Some("!terminalFocus")),
            ])),
            false,
            "enter",
        );
        let f8 = unassigned.iter().find(|r| r.key == "f8").unwrap();
        assert_eq!(f8.default_key.as_deref(), Some("mod+n"));
        let off = unassigned.iter().find(|r| r.key == "mod+shift+o").unwrap();
        assert!(off.is_unassigned);
        assert_eq!(off.default_when, "!terminalFocus");
    }

    #[test]
    fn every_built_in_command_has_a_label() {
        for command in keys::STATIC_COMMANDS {
            let label = command_label(command);
            assert!(
                label.contains(':') || label.contains(' '),
                "{command}: {label}"
            );
        }
        assert_eq!(command_label("script.setup-db.run"), "Run Script: Setup Db");
        assert_eq!(command_label("thread.jump.4"), "Thread: Jump: 4");
    }

    #[test]
    fn duplicates_share_a_row_but_commands_shortcuts_and_conditions_do_not() {
        let bindings = rules(&[
            ("mod+esc", "terminal.toggle", Some("terminalFocus")),
            ("mod+escape", "terminal.toggle", Some("(terminalFocus)")),
            ("mod+esc", "terminal.toggle", Some("!terminalFocus")),
            ("mod+j", "terminal.toggle", Some("terminalFocus")),
            ("mod+esc", "chat.new", Some("terminalFocus")),
        ]);
        let rows = build_rows(&bindings, false, "enter");
        let shown: Vec<(&str, &str, &str)> = rows
            .iter()
            .map(|r| (r.command.as_str(), r.key.as_str(), r.when.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("chat.new", "mod+esc", "terminalFocus"),
                ("terminal.toggle", "mod+esc", "terminalFocus"),
                ("terminal.toggle", "mod+esc", "!terminalFocus"),
                ("terminal.toggle", "mod+j", "terminalFocus"),
            ]
        );
        assert_eq!(rows[0].conflicts, ["Terminal: Toggle"]);
        let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
        let fewer: Vec<String> = build_rows(&bindings[1..], false, "enter")
            .iter()
            .map(|r| r.id.clone())
            .collect();
        assert_eq!(fewer, ids);
    }

    #[test]
    fn previews_only_chords_no_later_binding_shadows() {
        let bindings = rules(&[
            ("mod+b", "sidebar.toggle", None),
            ("meta+b", "terminal.toggle", Some("true")),
            ("mod+n", "chat.new", Some("terminalFocus")),
            ("mod+n", "terminal.new", Some("(terminalFocus)")),
            ("mod+j", "chat.new", None),
            ("mod+j", "terminal.toggle", Some("terminalFocus")),
            ("mod+k", "chat.new", Some("!terminalFocus")),
            ("mod+k", "terminal.toggle", Some("terminalFocus")),
            ("mod+l", "chat.new", Some("terminalFocus")),
            ("mod+l", "terminal.toggle", None),
        ]);
        let rows = build_rows(&bindings, true, "enter");
        let hidden: Vec<&Rule> = rows
            .iter()
            .filter(|r| r.preview_labels.is_empty())
            .map(|r| &r.rule)
            .collect();
        assert_eq!(hidden, [&bindings[8], &bindings[2], &bindings[0]]);
        let windows = build_rows(&bindings, false, "enter");
        assert!(
            !windows
                .iter()
                .find(|r| r.command == "sidebar.toggle")
                .unwrap()
                .preview_labels
                .is_empty()
        );
        let send = rules(&[
            ("mod+enter", "composer.sendAlternate", None),
            ("mod+enter", "chat.new", None),
        ]);
        for (mode, hidden) in [
            ("enter", true),
            ("mod-enter", false),
            ("mod-enter-multiline", false),
        ] {
            let rows = build_rows(&send, true, mode);
            let row = rows
                .iter()
                .find(|r| r.command == "composer.sendAlternate")
                .unwrap();
            assert_eq!(row.preview_labels.is_empty(), hidden, "{mode}");
        }
        for command in ["composer.sendAlternate", "composer.sendBackground"] {
            let binding = rules(&[("mod+enter", command, None)]);
            let labels = |mode: &str| build_rows(&binding, false, mode)[0].preview_labels.clone();
            assert_eq!(labels("enter"), ["Ctrl+Enter"]);
            assert_eq!(labels("mod-enter"), ["Ctrl+Shift+Enter"]);
            assert_eq!(
                labels("mod-enter-multiline"),
                ["Ctrl+Enter", "Ctrl+Shift+Enter"]
            );
        }
    }

    #[test]
    fn reports_conflicts_that_share_an_active_condition() {
        let bindings = rules(&[
            ("mod+n", "chat.new", Some("!terminalFocus")),
            ("mod+n", "chat.newLocal", Some("!terminalFocus")),
        ]);
        let rows = build_rows(&bindings, false, "enter");
        assert_eq!(rows[0].conflicts, ["Chat: New Local"]);
        assert_eq!(
            conflict_labels(&rows, &rows[0].id, "mod+n", "", false),
            ["Chat: New Local"]
        );
        let disabled = build_rows(
            &[
                bindings[0].clone(),
                Rule {
                    when: Some(When::Id("false".into())),
                    ..bindings[1].clone()
                },
            ],
            false,
            "enter",
        );
        assert!(
            disabled
                .iter()
                .find(|r| r.when == "false")
                .unwrap()
                .preview_labels
                .is_empty()
        );
        assert!(disabled.iter().all(|r| r.conflicts.is_empty()));
        let truthy = build_rows(
            &rules(&[
                ("mod+k", "chat.new", Some("true")),
                ("mod+k", "chat.newLocal", Some("terminalFocus")),
            ]),
            false,
            "enter",
        );
        assert_eq!(truthy[0].conflicts, ["Chat: New Local"]);
        assert_eq!(truthy[1].conflicts, ["Chat: New"]);
        let apart = build_rows(
            &rules(&[
                ("mod+k", "chat.new", Some("!terminalFocus")),
                ("ctrl+k", "chat.newLocal", Some("terminalFocus")),
            ]),
            false,
            "enter",
        );
        assert!(apart.iter().all(|r| r.conflicts.is_empty()));
    }

    #[test]
    fn resolves_mod_per_platform_when_reporting_conflicts() {
        let bindings = rules(&[
            ("mod+k", "chat.new", None),
            ("ctrl+k", "chat.newLocal", None),
            ("meta+k", "thread.copyReference", None),
        ]);
        for (mac, ctrl, meta) in [
            (false, vec!["Chat: New"], vec![]),
            (true, vec![], vec!["Chat: New"]),
        ] {
            let rows = build_rows(&bindings, mac, "enter");
            let conflicts = |key: &str| {
                rows.iter()
                    .find(|r| r.key == key)
                    .unwrap()
                    .conflicts
                    .clone()
            };
            assert_eq!(conflicts("ctrl+k"), ctrl);
            assert_eq!(conflicts("meta+k"), meta);
            let mut expected = vec!["Chat: New Local".to_owned()];
            expected.extend(ctrl.iter().map(|s| (*s).to_owned()));
            expected.sort();
            assert_eq!(conflict_labels(&rows, "new", "ctrl+k", "", mac), expected);
        }
    }

    #[test]
    fn serializes_shortcuts_and_conditions() {
        assert_eq!(
            shortcut_input(&parse_shortcut("mod+alt+space").unwrap()),
            "mod+alt+space"
        );
        assert_eq!(
            shortcut_parts(&parse_shortcut("mod++").unwrap()),
            ["mod", "+"]
        );
        assert_eq!(
            shortcut_parts(&parse_shortcut("mod+shift++").unwrap()),
            ["mod", "shift", "+"]
        );
        assert_eq!(
            when_expression(parse_when("editorFocus && !terminalFocus").as_ref()),
            "editorFocus && !terminalFocus"
        );
        assert_eq!(
            when_expression(parse_when("a && (b || !(c && d))").as_ref()),
            "a && (b || !(c && d))"
        );
        assert_eq!(
            parse_when_draft("editorFocus &&"),
            Err("Use variables with !, &&, ||, and parentheses.")
        );
        assert_eq!(parse_when_draft("  "), Ok(None));
        for (expression, name) in [
            ("previewOpen && !previewFocus", "previewOpen"),
            (
                "composerFocus && turnRunning && composerEmpty",
                "composerEmpty",
            ),
        ] {
            let draft = parse_when_draft(expression).unwrap();
            assert!(unknown_variables(draft.as_ref()).is_empty());
            assert!(variable_options().iter().any(|v| v == name));
        }
        assert_eq!(
            unknown_variables(parse_when("zeta && alpha && terminalFocus").as_ref()),
            ["alpha", "zeta"]
        );
        assert_eq!(
            &variable_options()[..3],
            ["terminalFocus", "terminalOpen", "previewOpen"]
        );
        assert_eq!(default_variable(), "terminalFocus");
    }

    #[test]
    fn lists_usage_commands_in_the_pages_order() {
        let options = command_options(defaults());
        let usage: Vec<&str> = options
            .iter()
            .map(String::as_str)
            .filter(|c| c.starts_with("usage."))
            .collect();
        assert_eq!(usage, USAGE_ORDER);
        assert_eq!(options.len(), keys::STATIC_COMMANDS.len());
        assert_eq!(options[0], "appearance.cycle");
    }

    #[test]
    fn edits_conditions_and_groups_like_the_builder() {
        let parse = |s: &str| parse_when(s).unwrap();
        let text = |w: Option<When>| when_expression(w.as_ref());
        let root = parse("a && b && (c || d)");
        assert_eq!(group_children(&root).unwrap().1.len(), 3);
        // Flip the second operand, rename inside the nested group, remove the first. Chains
        // print nested, as `whenAstToExpression` writes them.
        let negated = edit_at(&root, &[1], &|n| Some(set_condition_negated(n, true)));
        assert_eq!(text(negated.clone()), "(a && !b) && (c || d)");
        let renamed = edit_at(&negated.unwrap(), &[2, 0], &|n| {
            Some(set_condition_name(n, "x"))
        });
        assert_eq!(text(renamed.clone()), "(a && !b) && (x || d)");
        assert_eq!(
            text(edit_at(&renamed.unwrap(), &[0], &|_| None)),
            "!b && (x || d)"
        );
        // A group left with one operand is that operand; removing the root clears.
        assert_eq!(text(edit_at(&parse("a || b"), &[0], &|_| None)), "b");
        assert_eq!(edit_at(&parse("a"), &[], &|_| None), None);
        // A negated group keeps its operand; un-negating replaces it with the operand.
        let not_group = parse("!(a || b)");
        assert_eq!(
            text(edit_at(&not_group, &[0, 1], &|_| Some(When::Id(
                "z".into()
            )))),
            "!(a || z)"
        );
        assert_eq!(
            text(Some(add_to_group(&parse("a && b"), true))),
            "(a && b) && (terminalFocus || !terminalFocus)"
        );
        assert_eq!(
            text(Some(add_to_group(&parse("a || b"), false))),
            "(a || b) || terminalFocus"
        );
        assert_eq!(text(Some(add_to_root(None, false))), "terminalFocus");
        assert_eq!(
            text(Some(add_to_root(Some(&parse("a")), true))),
            "a && (terminalFocus || !terminalFocus)"
        );
        assert_eq!(
            text(build_group(
                vec![parse("a"), parse("b"), parse("c")],
                Op::Or
            )),
            "(a || b) || c"
        );
        assert_eq!(remove_label(&parse("a"), 1), "Remove condition");
        assert_eq!(remove_label(&parse("!a"), 2), "Remove condition");
        assert_eq!(
            remove_label(&parse("a || b"), 1),
            "Remove group and its conditions"
        );
        assert_eq!(remove_label(&parse("a"), 0), "Clear all conditions");
    }

    fn typed(source: &str) -> Keystroke {
        Keystroke::parse_with_os(source, OperatingSystem::Linux).unwrap()
    }

    #[test]
    fn records_chords_by_platform_and_physical_key() {
        assert_eq!(
            recorded_keybinding(&typed("cmd-shift-k"), true).as_deref(),
            Some("mod+shift+k")
        );
        assert_eq!(
            recorded_keybinding(&typed("ctrl-shift-k"), false).as_deref(),
            Some("mod+shift+k")
        );
        assert_eq!(
            recorded_keybinding(&typed("ctrl-k"), true).as_deref(),
            Some("ctrl+k")
        );
        assert_eq!(
            recorded_keybinding(&typed("cmd-k"), false).as_deref(),
            Some("meta+k")
        );
        assert_eq!(recorded_keybinding(&typed("shift"), false), None);
        assert_eq!(
            recorded_keybinding(&typed("ctrl-{"), false).as_deref(),
            Some("mod+shift+[")
        );
        assert_eq!(
            recorded_keybinding(&typed("ctrl-@"), false).as_deref(),
            Some("mod+shift+2")
        );
        assert_eq!(
            recorded_keybinding(&typed("alt-up"), true).as_deref(),
            Some("alt+arrowup")
        );
        assert_eq!(
            recorded_keybinding(&typed("ctrl-space"), false).as_deref(),
            Some("mod+space")
        );
        assert_eq!(
            recorded_keybinding(&typed("shift-f6"), false).as_deref(),
            Some("shift+f6")
        );
        assert_eq!(recorded_keybinding(&typed("insert"), false), None);
        // What is recorded triggers again.
        for source in ["ctrl-{", "ctrl-@", "ctrl-shift-k", "alt-up"] {
            let recorded = recorded_keybinding(&typed(source), false).unwrap();
            let bound = rules(&[(&recorded, "chat.new", None)]);
            assert_eq!(
                resolve(&typed(source), &bound, &WhenContext::new(false)),
                Some("chat.new")
            );
        }
    }
}
