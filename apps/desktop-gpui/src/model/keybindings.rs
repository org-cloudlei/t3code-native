//! Keybindings: `packages/shared/src/keybindings.ts` (defaults, parsing, merging), the resolver
//! and labels of `apps/web/src/keybindings.ts`, the wire shape of `ResolvedKeybindingRule`
//! (`packages/contracts/src/keybindings.ts`), and their translation into GPUI keymaps.
//!
//! GPUI ranks a binding by the depth of the deepest key context its predicate matches, the web
//! by its place in the list alone. Every identifier here becomes `!!name`, which GPUI evaluates
//! against the whole context stack and always at full depth, so the list order decides, as on
//! the web, and identifiers set on different elements combine as the web's flat context does.

use gpui_kit::{
    KeyBindingContextPredicate, KeybindingKeystroke, Keystroke, Modifiers, OperatingSystem,
};
use serde_json::Value;
use std::sync::LazyLock;

pub const MAX_KEYBINDINGS_COUNT: usize = 256;
const MAX_WHEN_EXPRESSION_DEPTH: usize = 64;
const MAX_KEYBINDING_VALUE_LENGTH: usize = 64;
const MAX_SCRIPT_ID_LENGTH: usize = 24;

pub const THREAD_JUMP_COMMANDS: [&str; 9] = [
    "thread.jump.1",
    "thread.jump.2",
    "thread.jump.3",
    "thread.jump.4",
    "thread.jump.5",
    "thread.jump.6",
    "thread.jump.7",
    "thread.jump.8",
    "thread.jump.9",
];

pub const MODEL_PICKER_JUMP_COMMANDS: [&str; 9] = [
    "modelPicker.jump.1",
    "modelPicker.jump.2",
    "modelPicker.jump.3",
    "modelPicker.jump.4",
    "modelPicker.jump.5",
    "modelPicker.jump.6",
    "modelPicker.jump.7",
    "modelPicker.jump.8",
    "modelPicker.jump.9",
];

/// `STATIC_KEYBINDING_COMMANDS`, in the contract's order.
pub const STATIC_COMMANDS: &[&str] = &[
    "workspace.focusNext",
    "workspace.focusPrevious",
    "sidebar.toggle",
    "navigation.back",
    "navigation.forward",
    "terminal.toggle",
    "terminal.split",
    "terminal.splitVertical",
    "terminal.new",
    "terminal.close",
    "terminal.previous",
    "terminal.next",
    "rightPanel.toggle",
    "rightPanel.new",
    "threadPanel.toggle",
    "rightPanel.toggleMaximized",
    "rightPanel.close",
    "view.reopenClosed",
    "pullRequest.copyNumber",
    "diff.toggle",
    "preview.toggle",
    "preview.refresh",
    "preview.focusUrl",
    "preview.zoomIn",
    "preview.zoomOut",
    "preview.resetZoom",
    "preview.find",
    "commandPalette.toggle",
    "filePicker.toggle",
    "projectSearch.toggle",
    "usage.open",
    "theme.select",
    "appearance.cycle",
    "themeEditor.toggle",
    "composer.stash",
    "composer.sendAlternate",
    "composer.sendBackground",
    "composer.sendAndNewThread",
    "composer.dictation",
    "composer.host",
    "composer.cycleHost",
    "composer.effort",
    "composer.increaseEffort",
    "composer.decreaseEffort",
    "composer.mode",
    "composer.workspace",
    "composer.previousWorktree",
    "composer.branch",
    "chat.new",
    "chat.newLocal",
    "chat.newWithoutProject",
    "chat.find",
    "editor.openFavorite",
    "usage.cost",
    "usage.tokens",
    "usage.limits",
    "usage.period.day",
    "usage.period.week",
    "usage.period.month",
    "usage.period.quarter",
    "modelPicker.toggle",
    "modelPicker.previousProvider",
    "modelPicker.nextProvider",
    "modelPicker.jump.1",
    "modelPicker.jump.2",
    "modelPicker.jump.3",
    "modelPicker.jump.4",
    "modelPicker.jump.5",
    "modelPicker.jump.6",
    "modelPicker.jump.7",
    "modelPicker.jump.8",
    "modelPicker.jump.9",
    "thread.stop",
    "thread.steerQueuedMessage",
    "thread.editQueuedMessage",
    "thread.previous",
    "thread.next",
    "thread.copyReference",
    "thread.settle",
    "thread.pin",
    "thread.regenerateTitle",
    "thread.undo",
    "thread.jump.1",
    "thread.jump.2",
    "thread.jump.3",
    "thread.jump.4",
    "thread.jump.5",
    "thread.jump.6",
    "thread.jump.7",
    "thread.jump.8",
    "thread.jump.9",
];

/// `SCRIPT_RUN_COMMAND_PATTERN`: `script.<id>.run`.
pub fn script_id(command: &str) -> Option<&str> {
    let id = command.strip_prefix("script.")?.strip_suffix(".run")?;
    let mut chars = id.chars();
    let first = chars.next()?;
    let valid = id.len() <= MAX_SCRIPT_ID_LENGTH
        && (first.is_ascii_lowercase() || first.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    valid.then_some(id)
}

/// `KeybindingCommand`: a static command or a project script's run command.
pub fn is_command(command: &str) -> bool {
    STATIC_COMMANDS.contains(&command) || script_id(command).is_some()
}

/// `DEFAULT_KEYBINDINGS` as (key, command, when); the jump commands follow from the tables.
const DEFAULT_HEAD: &[(&str, &str, Option<&str>)] = &[
    ("mod+b", "sidebar.toggle", None),
    ("f6", "workspace.focusNext", None),
    ("shift+f6", "workspace.focusPrevious", None),
    ("mod+f6", "workspace.focusNext", None),
    ("mod+shift+f6", "workspace.focusPrevious", None),
    ("mod+[", "navigation.back", Some("!terminalFocus")),
    ("mod+]", "navigation.forward", Some("!terminalFocus")),
    ("mod+j", "terminal.toggle", None),
    ("mod+alt+b", "rightPanel.toggle", None),
    ("mod+alt+e", "rightPanel.toggleMaximized", None),
    ("mod+shift+b", "threadPanel.toggle", Some("!terminalFocus")),
    (
        "mod+t",
        "rightPanel.new",
        Some("rightPanelOpen && !terminalFocus"),
    ),
    ("mod+d", "terminal.split", Some("terminalFocus")),
    (
        "mod+shift+d",
        "terminal.splitVertical",
        Some("terminalFocus"),
    ),
    ("mod+shift+d", "composer.dictation", Some("!terminalFocus")),
    ("mod+n", "terminal.new", Some("terminalFocus")),
    ("mod+w", "terminal.close", Some("terminalFocus")),
    (
        "ctrl+alt+[",
        "terminal.previous",
        Some("terminalFocus && !isMac"),
    ),
    (
        "ctrl+alt+]",
        "terminal.next",
        Some("terminalFocus && !isMac"),
    ),
    ("mod+w", "rightPanel.close", Some("!terminalFocus")),
    ("mod+shift+t", "view.reopenClosed", None),
    ("mod+d", "diff.toggle", Some("!terminalFocus")),
    ("mod+shift+j", "preview.toggle", None),
    ("mod+r", "preview.refresh", Some("previewFocus")),
    ("mod+l", "preview.focusUrl", Some("previewFocus")),
    ("mod+=", "preview.zoomIn", Some("previewFocus")),
    ("mod++", "preview.zoomIn", Some("previewFocus")),
    ("mod+-", "preview.zoomOut", Some("previewFocus")),
    ("mod+0", "preview.resetZoom", Some("previewFocus")),
    ("mod+f", "preview.find", Some("previewFocus")),
    ("mod+k", "commandPalette.toggle", Some("!terminalFocus")),
    ("mod+p", "filePicker.toggle", Some("!terminalFocus")),
    (
        "mod+shift+f",
        "projectSearch.toggle",
        Some("!terminalFocus"),
    ),
    ("mod+u", "usage.open", Some("!terminalFocus")),
    ("mod+alt+a", "theme.select", Some("!terminalFocus")),
    (
        "mod+alt+shift+a",
        "appearance.cycle",
        Some("!terminalFocus"),
    ),
    ("mod+alt+shift+t", "themeEditor.toggle", None),
    ("mod+s", "composer.stash", Some("!terminalFocus")),
    (
        "mod+shift+enter",
        "thread.steerQueuedMessage",
        Some("!terminalFocus"),
    ),
    (
        "alt+arrowup",
        "thread.editQueuedMessage",
        Some("composerFocus"),
    ),
    (
        "mod+enter",
        "composer.sendAlternate",
        Some("composerFocus && turnRunning"),
    ),
    (
        "mod+enter",
        "composer.sendBackground",
        Some("composerFocus && draftThreadRoute"),
    ),
    (
        "mod+alt+enter",
        "composer.sendBackground",
        Some("composerFocus && draftThreadRoute"),
    ),
    (
        "mod+alt+enter",
        "composer.sendAndNewThread",
        Some("composerFocus && !draftThreadRoute"),
    ),
    ("mod+n", "chat.new", Some("!terminalFocus")),
    ("mod+shift+o", "chat.new", Some("!terminalFocus")),
    ("mod+shift+n", "chat.newLocal", Some("!terminalFocus")),
    (
        "mod+alt+n",
        "chat.newWithoutProject",
        Some("!terminalFocus"),
    ),
    (
        "mod+f",
        "chat.find",
        Some("!terminalFocus && !previewFocus"),
    ),
    ("mod+shift+m", "modelPicker.toggle", Some("!terminalFocus")),
    ("mod+shift+h", "composer.host", Some("!terminalFocus")),
    ("mod+shift+e", "composer.effort", Some("!terminalFocus")),
    ("mod+shift+a", "composer.mode", Some("!terminalFocus")),
    ("mod+shift+x", "composer.workspace", Some("!terminalFocus")),
    ("mod+shift+g", "composer.branch", Some("!terminalFocus")),
    (
        "mod+shift+l",
        "composer.previousWorktree",
        Some("!terminalFocus"),
    ),
    (
        "mod+shift+k",
        "pullRequest.copyNumber",
        Some("!terminalFocus"),
    ),
    (
        "mod+shift+arrowup",
        "modelPicker.previousProvider",
        Some("modelPickerOpen"),
    ),
    (
        "mod+shift+arrowdown",
        "modelPicker.nextProvider",
        Some("modelPickerOpen"),
    ),
    ("mod+o", "editor.openFavorite", None),
    ("mod+shift+[", "thread.previous", None),
    ("mod+shift+]", "thread.next", None),
    (
        "cmd+shift+[",
        "terminal.previous",
        Some("terminalFocus && isMac"),
    ),
    (
        "cmd+shift+]",
        "terminal.next",
        Some("terminalFocus && isMac"),
    ),
    (
        "mod+shift+c",
        "thread.copyReference",
        Some("!terminalFocus"),
    ),
    ("mod+shift+s", "thread.settle", Some("!terminalFocus")),
    ("mod+shift+p", "thread.pin", Some("!terminalFocus")),
    (
        "mod+z",
        "thread.undo",
        Some("!terminalFocus && !editableFocus"),
    ),
];

const DEFAULT_TAIL: &[(&str, &str, Option<&str>)] = &[
    ("c", "usage.cost", Some("usagePageOpen")),
    ("t", "usage.tokens", Some("usagePageOpen")),
    ("l", "usage.limits", Some("usagePageOpen")),
    ("mod+shift+1", "usage.period.day", Some("usagePageOpen")),
    ("mod+shift+2", "usage.period.week", Some("usagePageOpen")),
    ("mod+shift+3", "usage.period.month", Some("usagePageOpen")),
    ("mod+shift+4", "usage.period.quarter", Some("usagePageOpen")),
];

/// `KeybindingRule`: what `keybindings.json` and the upsert RPC carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleInput {
    pub key: String,
    pub command: String,
    pub when: Option<String>,
}

/// `DEFAULT_KEYBINDINGS`.
pub fn default_inputs() -> Vec<RuleInput> {
    let jumps = |commands: [&'static str; 9], when: &'static str| {
        commands
            .into_iter()
            .enumerate()
            .map(move |(index, command)| RuleInput {
                key: format!("mod+{}", index + 1),
                command: command.to_owned(),
                when: Some(when.to_owned()),
            })
    };
    let rule = |&(key, command, when): &(&str, &str, Option<&str>)| RuleInput {
        key: key.to_owned(),
        command: command.to_owned(),
        when: when.map(str::to_owned),
    };
    DEFAULT_HEAD
        .iter()
        .map(rule)
        .chain(jumps(THREAD_JUMP_COMMANDS, "!modelPickerOpen && isDesktop"))
        .chain(jumps(
            MODEL_PICKER_JUMP_COMMANDS,
            "modelPickerOpen && isDesktop",
        ))
        .chain(DEFAULT_TAIL.iter().map(rule))
        .collect()
}

/// `KeybindingShortcut`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub key: String,
    pub meta: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// `mod`: Cmd on macOS, Ctrl elsewhere.
    pub modifier: bool,
}

/// `KeybindingWhenNode`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    Id(String),
    Not(Box<When>),
    And(Box<When>, Box<When>),
    Or(Box<When>, Box<When>),
}

/// `ResolvedKeybindingRule`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub command: String,
    pub shortcut: Shortcut,
    pub when: Option<When>,
}

fn normalize_key_token(token: &str) -> String {
    match token {
        "space" => " ".to_owned(),
        "esc" => "escape".to_owned(),
        other => other.to_owned(),
    }
}

/// `parseKeybindingShortcut`.
pub fn parse_shortcut(value: &str) -> Option<Shortcut> {
    let lowered = value.to_lowercase();
    let mut tokens: Vec<String> = lowered.split('+').map(|t| t.trim().to_owned()).collect();
    let mut trailing_empty = 0;
    while tokens.last().is_some_and(String::is_empty) {
        trailing_empty += 1;
        tokens.pop();
    }
    if trailing_empty == 2 {
        tokens.push("+".to_owned());
    } else if trailing_empty != 0 {
        return None;
    }
    if tokens.is_empty() || tokens.iter().any(String::is_empty) {
        return None;
    }
    let mut shortcut = Shortcut::default();
    let mut key: Option<String> = None;
    for token in &tokens {
        match token.as_str() {
            "cmd" | "meta" => shortcut.meta = true,
            "ctrl" | "control" => shortcut.ctrl = true,
            "shift" => shortcut.shift = true,
            "alt" | "option" => shortcut.alt = true,
            "mod" => shortcut.modifier = true,
            other => {
                if key.is_some() {
                    return None;
                }
                key = Some(normalize_key_token(other));
            }
        }
    }
    shortcut.key = key?;
    Some(shortcut)
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Id(String),
    Not,
    And,
    Or,
    Open,
    Close,
}

fn tokenize_when(expression: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut rest = expression;
    while let Some(current) = rest.chars().next() {
        if current.is_whitespace() {
            rest = &rest[current.len_utf8()..];
            continue;
        }
        let (token, len) = if rest.starts_with("&&") {
            (Token::And, 2)
        } else if rest.starts_with("||") {
            (Token::Or, 2)
        } else {
            match current {
                '!' => (Token::Not, 1),
                '(' => (Token::Open, 1),
                ')' => (Token::Close, 1),
                c if c.is_ascii_alphabetic() || c == '_' => {
                    let len = rest
                        .find(|c: char| {
                            !(c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
                        })
                        .unwrap_or(rest.len());
                    (Token::Id(rest[..len].to_owned()), len)
                }
                _ => return None,
            }
        };
        tokens.push(token);
        rest = &rest[len..];
    }
    Some(tokens)
}

struct WhenParser {
    tokens: Vec<Token>,
    index: usize,
}

impl WhenParser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.index)
    }

    fn primary(&mut self, depth: usize) -> Option<When> {
        if depth > MAX_WHEN_EXPRESSION_DEPTH {
            return None;
        }
        match self.peek()?.clone() {
            Token::Id(name) => {
                self.index += 1;
                Some(When::Id(name))
            }
            Token::Open => {
                self.index += 1;
                let node = self.or(depth + 1)?;
                if self.peek() != Some(&Token::Close) {
                    return None;
                }
                self.index += 1;
                Some(node)
            }
            _ => None,
        }
    }

    fn unary(&mut self, depth: usize) -> Option<When> {
        let mut nots = 0;
        while self.peek() == Some(&Token::Not) {
            self.index += 1;
            nots += 1;
            if nots > MAX_WHEN_EXPRESSION_DEPTH {
                return None;
            }
        }
        let mut node = self.primary(depth)?;
        for _ in 0..nots {
            node = When::Not(Box::new(node));
        }
        Some(node)
    }

    fn and(&mut self, depth: usize) -> Option<When> {
        let mut left = self.unary(depth)?;
        while self.peek() == Some(&Token::And) {
            self.index += 1;
            let right = self.unary(depth)?;
            left = When::And(Box::new(left), Box::new(right));
        }
        Some(left)
    }

    fn or(&mut self, depth: usize) -> Option<When> {
        let mut left = self.and(depth)?;
        while self.peek() == Some(&Token::Or) {
            self.index += 1;
            let right = self.and(depth)?;
            left = When::Or(Box::new(left), Box::new(right));
        }
        Some(left)
    }
}

/// `parseKeybindingWhenExpression`.
pub fn parse_when(expression: &str) -> Option<When> {
    let tokens = tokenize_when(expression)?;
    if tokens.is_empty() {
        return None;
    }
    let mut parser = WhenParser { tokens, index: 0 };
    let ast = parser.or(0)?;
    (parser.index == parser.tokens.len()).then_some(ast)
}

/// `compileResolvedKeybindingRule`.
pub fn compile_rule(input: &RuleInput) -> Option<Rule> {
    let shortcut = parse_shortcut(&input.key)?;
    let when = match &input.when {
        Some(when) => Some(parse_when(when)?),
        None => None,
    };
    Some(Rule {
        command: input.command.clone(),
        shortcut,
        when,
    })
}

/// `compileResolvedKeybindingsConfig`.
pub fn compile(inputs: &[RuleInput]) -> Vec<Rule> {
    let compiled: Vec<Rule> = inputs.iter().filter_map(compile_rule).collect();
    let start = compiled.len().saturating_sub(MAX_KEYBINDINGS_COUNT);
    compiled[start..].to_vec()
}

/// `DEFAULT_RESOLVED_KEYBINDINGS`.
pub fn defaults() -> &'static [Rule] {
    static DEFAULTS: LazyLock<Vec<Rule>> = LazyLock::new(|| compile(&default_inputs()));
    &DEFAULTS
}

/// `mergeWithDefaultKeybindings`: a command the list names drops all of its defaults.
pub fn merge_with_defaults(custom: &[Rule]) -> Vec<Rule> {
    if custom.is_empty() {
        return defaults().to_vec();
    }
    let merged: Vec<Rule> = defaults()
        .iter()
        .filter(|rule| !custom.iter().any(|c| c.command == rule.command))
        .chain(custom)
        .cloned()
        .collect();
    let start = merged.len().saturating_sub(MAX_KEYBINDINGS_COUNT);
    merged[start..].to_vec()
}

impl Shortcut {
    fn from_json(value: &Value) -> Option<Self> {
        let key = value.get("key")?.as_str()?;
        if key.is_empty() || key.chars().count() > MAX_KEYBINDING_VALUE_LENGTH {
            return None;
        }
        let flag = |name: &str| value.get(name).and_then(Value::as_bool);
        Some(Self {
            key: key.to_owned(),
            meta: flag("metaKey")?,
            ctrl: flag("ctrlKey")?,
            shift: flag("shiftKey")?,
            alt: flag("altKey")?,
            modifier: flag("modKey")?,
        })
    }
}

impl When {
    fn from_json(value: &Value, depth: usize) -> Option<Self> {
        if depth > MAX_WHEN_EXPRESSION_DEPTH * 4 {
            return None;
        }
        let child = |name: &str| Some(Box::new(Self::from_json(value.get(name)?, depth + 1)?));
        Some(match value.get("type")?.as_str()? {
            "identifier" => {
                let name = value.get("name")?.as_str()?;
                if name.is_empty() {
                    return None;
                }
                When::Id(name.to_owned())
            }
            "not" => When::Not(child("node")?),
            "and" => When::And(child("left")?, child("right")?),
            "or" => When::Or(child("left")?, child("right")?),
            _ => return None,
        })
    }
}

/// One `ResolvedKeybindingRule`; `None` for what this build cannot decode.
pub fn rule_from_json(value: &Value) -> Option<Rule> {
    let command = value.get("command")?.as_str()?;
    if !is_command(command) {
        return None;
    }
    let when = match value.get("whenAst") {
        None | Some(Value::Null) => None,
        Some(when) => Some(When::from_json(when, 0)?),
    };
    Some(Rule {
        command: command.to_owned(),
        shortcut: Shortcut::from_json(value.get("shortcut")?)?,
        when,
    })
}

/// `ResolvedKeybindingsConfig` (a `ForwardCompatibleArray`): undecodable rules drop out.
pub fn rules_from_json(value: &Value) -> Vec<Rule> {
    let rules: Vec<Rule> = value
        .as_array()
        .map(|items| items.iter().filter_map(rule_from_json).collect())
        .unwrap_or_default();
    let start = rules.len().saturating_sub(MAX_KEYBINDINGS_COUNT);
    rules[start..].to_vec()
}

/// The flags a `when` clause reads (`ShortcutMatchContext`). Unset names are false.
#[derive(Clone, Debug)]
pub struct WhenContext {
    mac: bool,
    flags: Vec<(String, bool)>,
}

impl WhenContext {
    /// `resolveContext`'s defaults for the desktop app.
    pub fn new(mac: bool) -> Self {
        Self {
            mac,
            flags: vec![
                ("terminalFocus".into(), false),
                ("terminalOpen".into(), false),
                ("previewFocus".into(), false),
                ("previewOpen".into(), false),
                ("isWeb".into(), false),
                ("isDesktop".into(), true),
                ("editableFocus".into(), false),
                ("isMac".into(), mac),
            ],
        }
    }

    pub fn set(mut self, name: &str, value: bool) -> Self {
        match self.flags.iter_mut().find(|(flag, _)| flag == name) {
            Some(flag) => flag.1 = value,
            None => self.flags.push((name.to_owned(), value)),
        }
        self
    }

    pub fn get(&self, name: &str) -> bool {
        self.flags
            .iter()
            .find(|(flag, _)| flag == name)
            .is_some_and(|(_, value)| *value)
    }
}

/// `evaluateWhenNode`.
pub fn evaluate(node: &When, context: &WhenContext) -> bool {
    match node {
        When::Id(name) if name == "true" => true,
        When::Id(name) if name == "false" => false,
        When::Id(name) => context.get(name),
        When::Not(node) => !evaluate(node, context),
        When::And(left, right) => evaluate(left, context) && evaluate(right, context),
        When::Or(left, right) => evaluate(left, context) || evaluate(right, context),
    }
}

fn matches_when(when: Option<&When>, context: &WhenContext) -> bool {
    when.is_none_or(|when| evaluate(when, context))
}

/// `shortcutConflictKey`: the chord as the platform types it.
pub fn conflict_key(shortcut: &Shortcut, mac: bool) -> String {
    let meta = shortcut.meta || (shortcut.modifier && mac);
    let ctrl = shortcut.ctrl || (shortcut.modifier && !mac);
    [
        shortcut.key.as_str(),
        if meta { "meta" } else { "" },
        if ctrl { "ctrl" } else { "" },
        if shortcut.shift { "shift" } else { "" },
        if shortcut.alt { "alt" } else { "" },
    ]
    .join("|")
}

/// The send-alternate chords Shift takes over when the send preference wants a modifier.
fn takes_composer_shift(rule: &Rule) -> bool {
    let shortcut = &rule.shortcut;
    matches!(
        rule.command.as_str(),
        "composer.sendAlternate" | "composer.sendBackground"
    ) && shortcut.key == "enter"
        && shortcut.modifier
        && !shortcut.meta
        && !shortcut.ctrl
        && !shortcut.alt
        && !shortcut.shift
}

/// `shortcutForContext`: a saved Mod+Enter follows the send preference.
pub fn shortcut_for_context(rule: &Rule, context: &WhenContext) -> Shortcut {
    if context.get("composerRequiresModifier") && takes_composer_shift(rule) {
        return Shortcut {
            shift: true,
            ..rule.shortcut.clone()
        };
    }
    rule.shortcut.clone()
}

/// `effectiveShortcutsForCommand`: the command's chords no later binding takes.
pub fn effective_shortcuts(rules: &[Rule], command: &str, context: &WhenContext) -> Vec<Shortcut> {
    let mac = context.mac;
    let requires = context.get("composerRequiresModifier");
    // `shortcutConflictKey` without its string: labels are read on every render.
    let mut claimed: Vec<(&str, [bool; 4])> = Vec::new();
    let mut effective = Vec::new();
    for rule in rules.iter().rev() {
        if !matches_when(rule.when.as_ref(), context) {
            continue;
        }
        let s = &rule.shortcut;
        let shift = s.shift || (requires && takes_composer_shift(rule));
        let chord = (
            s.key.as_str(),
            [
                s.meta || (s.modifier && mac),
                s.ctrl || (s.modifier && !mac),
                shift,
                s.alt,
            ],
        );
        if claimed.contains(&chord) {
            continue;
        }
        claimed.push(chord);
        if rule.command == command {
            effective.push(shortcut_for_context(rule, context));
        }
    }
    effective
}

/// `findEffectiveShortcutForCommand`.
pub fn effective_shortcut(
    rules: &[Rule],
    command: &str,
    context: &WhenContext,
) -> Option<Shortcut> {
    effective_shortcuts(rules, command, context)
        .into_iter()
        .next()
}

/// `formatShortcutKeyLabel`.
pub fn key_label(key: &str) -> String {
    match key {
        " " => "Space".into(),
        "escape" => "Esc".into(),
        "arrowup" => "Up".into(),
        "arrowdown" => "Down".into(),
        "arrowleft" => "Left".into(),
        "arrowright" => "Right".into(),
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        _ if key.chars().count() == 1 => key.to_uppercase(),
        _ => {
            let mut chars = key.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

/// `formatShortcutKeyParts`: the chips a `KbdGroup` shows.
pub fn key_parts(shortcut: &Shortcut, mac: bool) -> Vec<String> {
    let mut parts = Vec::new();
    if shortcut.ctrl || (shortcut.modifier && !mac) {
        parts.push(if mac { "\u{2303}" } else { "Ctrl" }.to_owned());
    }
    if shortcut.alt {
        parts.push(if mac { "\u{2325}" } else { "Alt" }.to_owned());
    }
    if shortcut.shift {
        parts.push(if mac { "\u{21e7}" } else { "Shift" }.to_owned());
    }
    if shortcut.meta || (shortcut.modifier && mac) {
        parts.push(if mac { "\u{2318}" } else { "Meta" }.to_owned());
    }
    parts.push(key_label(&shortcut.key));
    parts
}

/// `formatShortcutLabel`: `Ctrl+Shift+K`, or `⇧⌘K` on macOS.
pub fn format_label(shortcut: &Shortcut, mac: bool) -> String {
    key_parts(shortcut, mac).join(if mac { "" } else { "+" })
}

/// `shortcutLabelForCommand`.
pub fn label_for_command(rules: &[Rule], command: &str, context: &WhenContext) -> Option<String> {
    effective_shortcut(rules, command, context).map(|s| format_label(&s, context.mac))
}

/// `matchesKeybindingShortcutModifiers`.
#[allow(dead_code)] // The sidebar's thread jump hints.
pub fn matches_modifiers(modifiers: &Modifiers, shortcut: &Shortcut, mac: bool) -> bool {
    let meta = shortcut.meta || (shortcut.modifier && mac);
    let ctrl = shortcut.ctrl || (shortcut.modifier && !mac);
    modifiers.platform == meta
        && modifiers.control == ctrl
        && modifiers.shift == shortcut.shift
        && modifiers.alt == shortcut.alt
}

/// `shouldShowThreadJumpHintsForModifiers`: held modifiers that begin a thread jump chord.
#[allow(dead_code)] // The sidebar's thread jump hints.
pub fn shows_thread_jump_hints(
    modifiers: &Modifiers,
    rules: &[Rule],
    context: &WhenContext,
) -> bool {
    // Holding a modifier is routine in a shell (Ctrl+C, Ctrl+R), so don't flash hints over it.
    if context.get("terminalFocus") {
        return false;
    }
    THREAD_JUMP_COMMANDS.iter().any(|command| {
        effective_shortcut(rules, command, context)
            .is_some_and(|shortcut| matches_modifiers(modifiers, &shortcut, context.mac))
    })
}

/// `US_SHIFTED_TO_UNSHIFTED_KEYS`.
pub const US_SHIFTED: &[(char, char)] = &[
    ('!', '1'),
    ('@', '2'),
    ('#', '3'),
    ('$', '4'),
    ('%', '5'),
    ('^', '6'),
    ('&', '7'),
    ('*', '8'),
    ('(', '9'),
    (')', '0'),
    ('~', '`'),
    ('_', '-'),
    ('+', '='),
    ('{', '['),
    ('}', ']'),
    ('|', '\\'),
    (':', ';'),
    ('"', '\''),
    ('<', ','),
    ('>', '.'),
    ('?', '/'),
];

fn shifted_glyph(key: &str) -> Option<char> {
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    US_SHIFTED
        .iter()
        .find(|(_, unshifted)| *unshifted == c)
        .map(|(shifted, _)| *shifted)
}

/// The web key name as GPUI spells it, or `None` for keys GPUI never reports.
fn gpui_key(key: &str) -> Option<String> {
    Some(match key {
        " " => "space".into(),
        "arrowup" => "up".into(),
        "arrowdown" => "down".into(),
        "arrowleft" => "left".into(),
        "arrowright" => "right".into(),
        "" => return None,
        // GPUI reads `-` between modifiers, so only a key on its own may contain one.
        other if other.chars().count() > 1 && other.contains('-') => return None,
        other => other.to_lowercase(),
    })
}

/// The GPUI keystrokes a shortcut types: `ctrl-shift-[`, and on layouts that report the
/// shifted glyph instead (GPUI on Linux and macOS: `ctrl-{`), that one too.
pub fn gpui_keystrokes(shortcut: &Shortcut, mac: bool) -> Vec<String> {
    let Some(key) = gpui_key(&shortcut.key) else {
        return Vec::new();
    };
    let prefix = |shift: bool| {
        let mut prefix = String::new();
        if shortcut.ctrl || (shortcut.modifier && !mac) {
            prefix.push_str("ctrl-");
        }
        if shortcut.alt {
            prefix.push_str("alt-");
        }
        if shift {
            prefix.push_str("shift-");
        }
        if shortcut.meta || (shortcut.modifier && mac) {
            prefix.push_str("cmd-");
        }
        prefix
    };
    let mut keystrokes = vec![format!("{}{key}", prefix(shortcut.shift))];
    if shortcut.shift
        && let Some(glyph) = shifted_glyph(&key)
    {
        keystrokes.push(format!("{}{glyph}", prefix(false)));
    }
    keystrokes
}

fn os(mac: bool) -> OperatingSystem {
    if mac {
        OperatingSystem::Mac
    } else if cfg!(target_os = "windows") {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Linux
    }
}

/// `matchesKeybindingShortcut`, for keys the keymap does not see (forwarded from a web page,
/// or read by an interceptor): the same keystrokes the keymap binds.
pub fn matches_keystroke(typed: &Keystroke, shortcut: &Shortcut, mac: bool) -> bool {
    gpui_keystrokes(shortcut, mac).iter().any(|source| {
        Keystroke::parse_with_os(source, os(mac))
            .is_ok_and(|target| typed.should_match(&KeybindingKeystroke::from_keystroke(target)))
    })
}

/// `resolveShortcutCommand`: the last binding whose condition holds and whose chord matches.
pub fn resolve<'a>(typed: &Keystroke, rules: &'a [Rule], context: &WhenContext) -> Option<&'a str> {
    rules
        .iter()
        .rev()
        .filter(|rule| matches_when(rule.when.as_ref(), context))
        .find(|rule| matches_keystroke(typed, &shortcut_for_context(rule, context), context.mac))
        .map(|rule| rule.command.as_str())
}

/// The key context of a field that records a shortcut.
pub const CAPTURE: &str = "keybindingCapture";

/// When a rule's binding applies, as a GPUI context predicate.
#[derive(Clone, Debug, PartialEq)]
pub enum Gate {
    Always,
    Never,
    When(KeyBindingContextPredicate),
}

/// The GPUI context identifiers a web identifier reads. `editableFocus` also takes GPUI's own
/// text fields (`Input`), which cannot carry the web's name.
fn gpui_identifiers(name: &str) -> &[&str] {
    match name {
        "editableFocus" => &["editableFocus", "Input"],
        _ => &[],
    }
}

/// `!!name`: the identifier anywhere in the context stack, at full depth.
fn anywhere(name: &str) -> KeyBindingContextPredicate {
    use KeyBindingContextPredicate as P;
    P::Not(Box::new(P::Not(Box::new(P::Identifier(
        name.to_owned().into(),
    )))))
}

fn gate_identifier(name: &str, mac: bool) -> Gate {
    use KeyBindingContextPredicate as P;
    let constant = |on: bool| if on { Gate::Always } else { Gate::Never };
    match name {
        "true" => return Gate::Always,
        "false" => return Gate::Never,
        "isMac" => return constant(mac),
        "isDesktop" => return Gate::Always,
        "isWeb" => return Gate::Never,
        _ => {}
    }
    let names = gpui_identifiers(name);
    let predicate = names.iter().skip(1).fold(
        anywhere(names.first().copied().unwrap_or(name)),
        |left, name| P::Or(Box::new(left), Box::new(anywhere(name))),
    );
    Gate::When(predicate)
}

fn not_gate(gate: Gate) -> Gate {
    match gate {
        Gate::Always => Gate::Never,
        Gate::Never => Gate::Always,
        Gate::When(p) => Gate::When(KeyBindingContextPredicate::Not(Box::new(p))),
    }
}

fn and_gate(left: Gate, right: Gate) -> Gate {
    match (left, right) {
        (Gate::Never, _) | (_, Gate::Never) => Gate::Never,
        (Gate::Always, other) | (other, Gate::Always) => other,
        (Gate::When(l), Gate::When(r)) => {
            Gate::When(KeyBindingContextPredicate::And(Box::new(l), Box::new(r)))
        }
    }
}

fn or_gate(left: Gate, right: Gate) -> Gate {
    match (left, right) {
        (Gate::Always, _) | (_, Gate::Always) => Gate::Always,
        (Gate::Never, other) | (other, Gate::Never) => other,
        (Gate::When(l), Gate::When(r)) => {
            Gate::When(KeyBindingContextPredicate::Or(Box::new(l), Box::new(r)))
        }
    }
}

/// A `when` clause as a GPUI predicate; platform constants fold away.
pub fn gate(when: Option<&When>, mac: bool) -> Gate {
    match when {
        None => Gate::Always,
        Some(When::Id(name)) => gate_identifier(name, mac),
        Some(When::Not(node)) => not_gate(gate(Some(node), mac)),
        Some(When::And(l, r)) => and_gate(gate(Some(l), mac), gate(Some(r), mac)),
        Some(When::Or(l, r)) => or_gate(gate(Some(l), mac), gate(Some(r), mac)),
    }
}

/// One GPUI binding for a rule: a keystroke, the rule's command and when it applies.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub keystroke: String,
    pub command: String,
    pub gate: Gate,
}

/// The rules as GPUI bindings, in the rules' order so later ones win as on the web. A Mod+Enter
/// send-alternate rule binds Mod+Enter, or Mod+Shift+Enter while `composerRequiresModifier`.
pub fn gpui_bindings(rules: &[Rule], mac: bool) -> Vec<Binding> {
    let mut bindings = Vec::new();
    for rule in rules {
        let base = gate(rule.when.as_ref(), mac);
        let variants: Vec<(Shortcut, Gate)> = if takes_composer_shift(rule) {
            let requires = gate(Some(&When::Id("composerRequiresModifier".into())), mac);
            vec![
                (
                    rule.shortcut.clone(),
                    and_gate(base.clone(), not_gate(requires.clone())),
                ),
                (
                    Shortcut {
                        shift: true,
                        ..rule.shortcut.clone()
                    },
                    and_gate(base, requires),
                ),
            ]
        } else {
            vec![(rule.shortcut.clone(), base)]
        };
        for (shortcut, gate) in variants {
            // `isSidebarToggleShortcut`: a focused terminal owns Ctrl chords, such as tmux's
            // Ctrl+B prefix; Cmd never reaches it.
            let gate = if rule.command == "sidebar.toggle"
                && (shortcut.ctrl || (shortcut.modifier && !mac))
            {
                and_gate(gate, not_gate(gate_identifier("terminalFocus", mac)))
            } else {
                gate
            };
            if gate == Gate::Never {
                continue;
            }
            // `[data-keybinding-capture]`: a field recording a shortcut takes every chord.
            let gate = and_gate(gate, not_gate(gate_identifier(CAPTURE, mac)));
            for keystroke in gpui_keystrokes(&shortcut, mac) {
                bindings.push(Binding {
                    keystroke,
                    command: rule.command.clone(),
                    gate: gate.clone(),
                });
            }
        }
    }
    bindings
}

/// `threadJumpIndexFromCommand`.
pub fn thread_jump_index(command: &str) -> Option<usize> {
    THREAD_JUMP_COMMANDS.iter().position(|c| *c == command)
}

/// `modelPickerJumpIndexFromCommand`.
pub fn model_picker_jump_index(command: &str) -> Option<usize> {
    MODEL_PICKER_JUMP_COMMANDS
        .iter()
        .position(|c| *c == command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::KeyContext;
    use serde_json::json;

    fn input(key: &str, command: &str, when: Option<&str>) -> RuleInput {
        RuleInput {
            key: key.into(),
            command: command.into(),
            when: when.map(Into::into),
        }
    }

    fn rules(list: &[(&str, &str, Option<&str>)]) -> Vec<Rule> {
        compile(
            &list
                .iter()
                .map(|(key, command, when)| input(key, command, *when))
                .collect::<Vec<_>>(),
        )
    }

    fn key(source: &str) -> Keystroke {
        Keystroke::parse_with_os(source, OperatingSystem::Linux).unwrap()
    }

    fn mac() -> WhenContext {
        WhenContext::new(true)
    }

    fn linux() -> WhenContext {
        WhenContext::new(false)
    }

    #[test]
    fn parses_shortcuts_like_the_shared_parser() {
        let mod_j = parse_shortcut("mod+j").unwrap();
        assert_eq!(
            mod_j,
            Shortcut {
                key: "j".into(),
                modifier: true,
                ..Shortcut::default()
            }
        );
        let plus = parse_shortcut("mod++").unwrap();
        assert_eq!(plus.key, "+");
        assert!(plus.modifier);
        assert_eq!(parse_shortcut("+").unwrap().key, "+");
        assert_eq!(parse_shortcut("mod+shift++").unwrap().key, "+");
        assert_eq!(parse_shortcut("Ctrl + Space").unwrap().key, " ");
        assert_eq!(parse_shortcut("esc").unwrap().key, "escape");
        assert_eq!(
            parse_shortcut("cmd+option+k").unwrap(),
            Shortcut {
                key: "k".into(),
                meta: true,
                alt: true,
                ..Shortcut::default()
            }
        );
        assert!(parse_shortcut("mod+").is_none());
        assert!(parse_shortcut("mod").is_none());
        assert!(parse_shortcut("a+b").is_none());
        assert!(parse_shortcut("mod++a").is_none());
        assert!(parse_shortcut("").is_none());
    }

    #[test]
    fn parses_when_expressions_with_precedence_and_depth_limits() {
        let id = |name: &str| Box::new(When::Id(name.into()));
        assert_eq!(
            parse_when("editorFocus && (!terminalFocus || modelPickerOpen)"),
            Some(When::And(
                id("editorFocus"),
                Box::new(When::Or(
                    Box::new(When::Not(id("terminalFocus"))),
                    id("modelPickerOpen")
                ))
            ))
        );
        assert_eq!(
            parse_when("a || b && c"),
            Some(When::Or(id("a"), Box::new(When::And(id("b"), id("c")))))
        );
        assert_eq!(
            parse_when("!(terminalFocus || modelPickerOpen)"),
            Some(When::Not(Box::new(When::Or(
                id("terminalFocus"),
                id("modelPickerOpen")
            ))))
        );
        assert_eq!(
            parse_when("script.my-thing_1"),
            Some(When::Id("script.my-thing_1".into()))
        );
        assert!(parse_when("editorFocus &&").is_none());
        assert!(parse_when("(a").is_none());
        assert!(parse_when("a b").is_none());
        assert!(parse_when("").is_none());
        assert!(parse_when("a & b").is_none());
        assert!(parse_when(&format!("{}a{}", "(".repeat(64), ")".repeat(64))).is_some());
        assert!(parse_when(&format!("{}a{}", "(".repeat(65), ")".repeat(65))).is_none());
        assert!(parse_when(&format!("{}a", "!".repeat(65))).is_none());
    }

    #[test]
    fn defaults_cover_every_command_table_and_jump() {
        let defaults = defaults();
        assert_eq!(defaults.len(), DEFAULT_HEAD.len() + 18 + DEFAULT_TAIL.len());
        assert!(defaults.iter().all(|rule| is_command(&rule.command)));
        let jump = defaults
            .iter()
            .find(|r| r.command == "thread.jump.3")
            .unwrap();
        assert_eq!(jump.shortcut.key, "3");
        assert_eq!(jump.when, parse_when("!modelPickerOpen && isDesktop"));
        assert!(is_command("script.setup-1.run"));
        assert!(!is_command("script.Setup.run"));
        assert!(!is_command("someFuture.toggle"));
    }

    #[test]
    fn drops_rules_this_build_cannot_decode() {
        let shortcut = json!({"key": "p", "metaKey": false, "ctrlKey": false, "shiftKey": false, "altKey": false, "modKey": true});
        let parsed = rules_from_json(&json!([
            {"command": "terminal.toggle", "shortcut": shortcut},
            {"command": "someFuture.toggle", "shortcut": shortcut},
            "garbage",
            null,
            {"command": "filePicker.toggle", "shortcut": shortcut, "whenAst": {"type": "not", "node": {"type": "identifier", "name": "terminalFocus"}}},
        ]));
        assert_eq!(
            parsed
                .iter()
                .map(|r| r.command.as_str())
                .collect::<Vec<_>>(),
            ["terminal.toggle", "filePicker.toggle"]
        );
        assert_eq!(parsed[1].when, parse_when("!terminalFocus"));
        assert_eq!(parsed[0].shortcut, parse_shortcut("mod+p").unwrap());
    }

    #[test]
    fn merging_replaces_every_default_of_a_named_command() {
        let custom = rules(&[("mod+alt+shift+b", "threadPanel.toggle", None)]);
        let merged = merge_with_defaults(&custom);
        let panel: Vec<&Rule> = merged
            .iter()
            .filter(|r| r.command == "threadPanel.toggle")
            .collect();
        assert_eq!(panel.len(), 1);
        assert_eq!(merged.last().unwrap().command, "threadPanel.toggle");
        let chat_new = rules(&[("f8", "chat.new", None)]);
        let merged = merge_with_defaults(&chat_new);
        assert_eq!(merged.iter().filter(|r| r.command == "chat.new").count(), 1);
        assert_eq!(merge_with_defaults(&[]), defaults());
    }

    #[test]
    fn unset_and_inherited_names_are_false() {
        for (when, expected) in [
            ("constructor", None),
            ("!constructor", Some("terminal.toggle")),
        ] {
            let bindings = rules(&[("mod+j", "terminal.toggle", Some(when))]);
            assert_eq!(resolve(&key("ctrl-j"), &bindings, &linux()), expected);
        }
        let always = rules(&[("mod+j", "terminal.toggle", Some("true"))]);
        assert_eq!(
            resolve(&key("ctrl-j"), &always, &linux()),
            Some("terminal.toggle")
        );
    }

    #[test]
    fn settle_and_undo_leave_terminals_and_text_fields_alone() {
        let terminal = linux().set("terminalFocus", true);
        assert_eq!(resolve(&key("ctrl-shift-s"), defaults(), &terminal), None);
        assert_eq!(
            resolve(
                &key("ctrl-z"),
                defaults(),
                &linux().set("editableFocus", true)
            ),
            None
        );
        assert_eq!(resolve(&key("ctrl-z"), defaults(), &terminal), None);
        assert_eq!(
            resolve(&key("ctrl-z"), defaults(), &linux()),
            Some("thread.undo")
        );
    }

    #[test]
    fn later_rules_win_whatever_their_conditions() {
        let focused_later = rules(&[
            ("mod+n", "chat.new", None),
            ("mod+n", "terminal.new", Some("terminalFocus")),
        ]);
        let terminal = mac().set("terminalFocus", true);
        assert_eq!(
            resolve(&key("cmd-n"), &focused_later, &terminal),
            Some("terminal.new")
        );
        assert_eq!(
            resolve(&key("cmd-n"), &focused_later, &mac()),
            Some("chat.new")
        );
        let global_later = rules(&[
            ("mod+n", "terminal.new", Some("terminalFocus")),
            ("mod+n", "chat.new", None),
        ]);
        let terminal = linux().set("terminalFocus", true);
        assert_eq!(
            resolve(&key("ctrl-n"), &global_later, &terminal),
            Some("chat.new")
        );
    }

    #[test]
    fn routes_close_and_cycling_by_terminal_focus() {
        let terminal = mac().set("terminalFocus", true);
        assert_eq!(
            resolve(&key("cmd-w"), defaults(), &terminal),
            Some("terminal.close")
        );
        assert_eq!(
            resolve(&key("cmd-w"), defaults(), &mac()),
            Some("rightPanel.close")
        );
        assert_eq!(
            resolve(&key("ctrl-alt-e"), defaults(), &linux()),
            Some("rightPanel.toggleMaximized")
        );
        assert_eq!(
            resolve(&key("cmd-["), defaults(), &mac()),
            Some("navigation.back")
        );
        assert_eq!(
            resolve(&key("ctrl-]"), defaults(), &linux()),
            Some("navigation.forward")
        );
        // macOS and Linux report Cmd+Shift+[ as the shifted glyph.
        for typed in ["cmd-shift-[", "cmd-{"] {
            assert_eq!(
                resolve(&key(typed), defaults(), &terminal),
                Some("terminal.previous")
            );
            assert_eq!(
                resolve(&key(typed), defaults(), &mac()),
                Some("thread.previous")
            );
        }
        assert_eq!(
            resolve(&key("cmd-}"), defaults(), &terminal),
            Some("terminal.next")
        );
        let linux_terminal = linux().set("terminalFocus", true);
        assert_eq!(
            resolve(&key("ctrl-alt-["), defaults(), &linux_terminal),
            Some("terminal.previous")
        );
        assert_eq!(resolve(&key("ctrl-["), defaults(), &linux_terminal), None);
        assert_eq!(
            resolve(&key("ctrl-{"), defaults(), &linux()),
            Some("thread.previous")
        );
        assert_eq!(
            resolve(&key("ctrl-shift-d"), defaults(), &linux()),
            Some("composer.dictation")
        );
        assert_eq!(
            resolve(&key("ctrl-shift-d"), defaults(), &linux_terminal),
            Some("terminal.splitVertical")
        );
    }

    #[test]
    fn jumps_split_between_threads_and_the_open_model_picker() {
        assert_eq!(
            resolve(&key("cmd-1"), defaults(), &mac()),
            Some("thread.jump.1")
        );
        assert_eq!(
            resolve(&key("cmd-1"), defaults(), &mac().set("isDesktop", false)),
            None
        );
        let picker = mac().set("modelPickerOpen", true);
        assert_eq!(
            resolve(&key("cmd-3"), defaults(), &picker),
            Some("modelPicker.jump.3")
        );
        let usage = linux().set("usagePageOpen", true);
        assert_eq!(
            resolve(&key("ctrl-2"), defaults(), &usage),
            Some("thread.jump.2")
        );
        assert!(label_for_command(defaults(), "thread.jump.2", &usage).is_some());
    }

    #[test]
    fn usage_periods_match_shifted_digits_only_on_usage() {
        let usage = linux().set("usagePageOpen", true);
        assert_eq!(
            resolve(&key("ctrl-!"), defaults(), &usage),
            Some("usage.period.day")
        );
        assert_eq!(
            resolve(&key("ctrl-shift-1"), defaults(), &usage),
            Some("usage.period.day")
        );
        assert_eq!(resolve(&key("ctrl-!"), defaults(), &linux()), None);
        assert_eq!(resolve(&key("c"), defaults(), &usage), Some("usage.cost"));
    }

    #[test]
    fn the_send_preference_moves_alternate_send_to_shift() {
        for mac_platform in [true, false] {
            let modifier = if mac_platform { "cmd" } else { "ctrl" };
            let shifted = key(&format!("{modifier}-shift-enter"));
            for requires in [false, true] {
                let context = WhenContext::new(mac_platform)
                    .set("composerFocus", true)
                    .set("turnRunning", true)
                    .set("composerRequiresModifier", requires);
                assert_eq!(
                    resolve(&shifted, defaults(), &context),
                    Some(if requires {
                        "composer.sendAlternate"
                    } else {
                        "thread.steerQueuedMessage"
                    })
                );
                let expected = Shortcut {
                    key: "enter".into(),
                    modifier: true,
                    shift: requires,
                    ..Shortcut::default()
                };
                assert_eq!(
                    label_for_command(defaults(), "composer.sendAlternate", &context),
                    Some(format_label(&expected, mac_platform))
                );
                assert_eq!(
                    resolve(&shifted, defaults(), &context.set("composerFocus", false)),
                    Some("thread.steerQueuedMessage")
                );
            }
        }
    }

    #[test]
    fn copy_number_and_reference_survive_an_older_server() {
        let older: Vec<Rule> = defaults()
            .iter()
            .filter(|r| {
                r.command != "pullRequest.copyNumber" && r.command != "thread.copyReference"
            })
            .cloned()
            .chain(rules(&[(
                "mod+shift+8",
                "thread.copyReference",
                Some("!terminalFocus"),
            )]))
            .collect();
        let merged = merge_with_defaults(&older);
        for (typed, command) in [
            ("cmd-shift-k", Some("pullRequest.copyNumber")),
            ("cmd-shift-8", Some("thread.copyReference")),
            ("cmd-shift-c", None),
            ("cmd-shift-y", None),
        ] {
            assert_eq!(resolve(&key(typed), &merged, &mac()), command);
        }
    }

    #[test]
    fn labels_skip_shadowed_chords_and_follow_the_context() {
        let shadowed = rules(&[
            ("mod+shift+1", "thread.jump.1", None),
            ("mod+shift+1", "thread.jump.7", None),
        ]);
        assert_eq!(label_for_command(&shadowed, "thread.jump.1", &mac()), None);
        assert_eq!(
            label_for_command(&shadowed, "thread.jump.7", &mac()).as_deref(),
            Some("⇧⌘1")
        );
        let split = rules(&[
            ("mod+d", "diff.toggle", None),
            ("mod+d", "terminal.split", Some("terminalFocus")),
        ]);
        let terminal = linux().set("terminalFocus", true);
        assert_eq!(
            label_for_command(&split, "diff.toggle", &linux()).as_deref(),
            Some("Ctrl+D")
        );
        assert_eq!(label_for_command(&split, "diff.toggle", &terminal), None);
        assert_eq!(
            label_for_command(&split, "terminal.split", &terminal).as_deref(),
            Some("Ctrl+D")
        );
    }

    #[test]
    fn effective_shortcuts_skip_chords_a_later_rule_takes() {
        let reopen = "mod+shift+t";
        let bindings = rules(&[
            (reopen, "view.reopenClosed", None),
            ("mod+shift+y", "view.reopenClosed", Some("previewFocus")),
            (reopen, "preview.toggle", Some("previewFocus")),
        ]);
        let preview = mac().set("previewFocus", true).set("previewOpen", true);
        assert_eq!(
            effective_shortcuts(&bindings, "view.reopenClosed", &preview),
            vec![parse_shortcut("mod+shift+y").unwrap()]
        );
        assert_eq!(
            effective_shortcuts(&bindings, "view.reopenClosed", &mac()),
            vec![parse_shortcut(reopen).unwrap()]
        );
    }

    #[test]
    fn formats_labels_like_the_web() {
        let label = |key: &str, mac: bool| format_label(&parse_shortcut(key).unwrap(), mac);
        assert_eq!(label("mod+shift+n", false), "Ctrl+Shift+N");
        assert_eq!(label("mod+shift+n", true), "⇧⌘N");
        assert_eq!(label("mod+alt+shift+a", true), "⌥⇧⌘A");
        assert_eq!(label("ctrl+alt+[", false), "Ctrl+Alt+[");
        assert_eq!(label("shift+f6", false), "Shift+F6");
        assert_eq!(label("alt+arrowup", true), "⌥Up");
        assert_eq!(label("mod+space", false), "Ctrl+Space");
        assert_eq!(label("esc", false), "Esc");
        assert_eq!(label("meta+k", false), "Meta+K");
        assert_eq!(label("ctrl+k", true), "⌃K");
        assert_eq!(label("mod+pagedown", false), "Ctrl+PageDown");
        assert_eq!(label("mod+enter", false), "Ctrl+Enter");
    }

    #[test]
    fn thread_jump_hints_follow_held_modifiers() {
        let held = Modifiers {
            platform: true,
            ..Modifiers::default()
        };
        assert!(shows_thread_jump_hints(&held, defaults(), &mac()));
        assert!(!shows_thread_jump_hints(
            &held,
            defaults(),
            &mac().set("terminalFocus", true)
        ));
        assert!(!shows_thread_jump_hints(
            &held,
            defaults(),
            &mac().set("isDesktop", false)
        ));
        let shift = Modifiers {
            platform: true,
            shift: true,
            ..Modifiers::default()
        };
        assert!(!shows_thread_jump_hints(&shift, defaults(), &mac()));
    }

    #[test]
    fn gpui_keystrokes_spell_keys_and_shifted_glyphs() {
        let strokes = |key: &str, mac: bool| gpui_keystrokes(&parse_shortcut(key).unwrap(), mac);
        assert_eq!(strokes("mod+shift+[", false), ["ctrl-shift-[", "ctrl-{"]);
        assert_eq!(strokes("mod+shift+[", true), ["shift-cmd-[", "cmd-{"]);
        assert_eq!(strokes("mod+shift+arrowup", false), ["ctrl-shift-up"]);
        assert_eq!(strokes("mod+-", false), ["ctrl--"]);
        assert_eq!(strokes("mod++", false), ["ctrl-+"]);
        assert_eq!(strokes("alt+space", false), ["alt-space"]);
        assert_eq!(strokes("meta+k", false), ["cmd-k"]);
        assert_eq!(strokes("cmd+shift+]", true), ["shift-cmd-]", "cmd-}"]);
        assert_eq!(strokes("shift+f6", false), ["shift-f6"]);
        for (source, typed) in [
            ("mod+-", "ctrl--"),
            ("mod++", "ctrl-+"),
            ("mod+=", "ctrl-="),
        ] {
            assert!(matches_keystroke(
                &key(typed),
                &parse_shortcut(source).unwrap(),
                false
            ));
        }
    }

    fn contexts(stack: &[&str]) -> Vec<KeyContext> {
        stack
            .iter()
            .map(|c| KeyContext::parse(c).unwrap())
            .collect()
    }

    fn depth(gate: &Gate, stack: &[KeyContext]) -> Option<usize> {
        match gate {
            Gate::Always => Some(stack.len()),
            Gate::Never => None,
            Gate::When(p) => p.depth_of(stack),
        }
    }

    #[test]
    fn gates_read_the_whole_stack_at_full_depth() {
        let when = |source: &str| gate(parse_when(source).as_ref(), false);
        let composer = contexts(&["Root", "Workspace turnRunning", "composerFocus", "Input"]);
        assert_eq!(
            depth(&when("composerFocus && turnRunning"), &composer),
            Some(4)
        );
        assert_eq!(depth(&when("!terminalFocus"), &composer), Some(4));
        assert_eq!(depth(&when("editableFocus"), &composer), Some(4));
        assert_eq!(
            depth(&when("!terminalFocus && !editableFocus"), &composer),
            None
        );
        assert_eq!(depth(&when("draftThreadRoute"), &composer), None);
        let terminal = contexts(&["Root", "Workspace", "Terminal terminalFocus"]);
        assert_eq!(depth(&when("terminalFocus && !isMac"), &terminal), Some(3));
        assert_eq!(when("terminalFocus && isMac"), Gate::Never);
        assert_eq!(when("isDesktop"), Gate::Always);
        assert_eq!(when("!isWeb || false"), Gate::Always);
        assert_eq!(
            depth(&when("rightPanelOpen || unknownThing"), &terminal),
            None
        );
    }

    #[test]
    fn bindings_keep_rule_order_and_split_the_send_preference() {
        let bindings = gpui_bindings(
            &rules(&[
                (
                    "mod+enter",
                    "composer.sendAlternate",
                    Some("composerFocus && turnRunning"),
                ),
                ("mod+j", "terminal.toggle", Some("false")),
                ("mod+shift+]", "thread.next", None),
            ]),
            false,
        );
        let strokes: Vec<&str> = bindings.iter().map(|b| b.keystroke.as_str()).collect();
        assert_eq!(
            strokes,
            ["ctrl-enter", "ctrl-shift-enter", "ctrl-shift-]", "ctrl-}"]
        );
        let stack = contexts(&[
            "Workspace turnRunning composerRequiresModifier",
            "composerFocus Input",
        ]);
        assert_eq!(depth(&bindings[0].gate, &stack), None);
        assert_eq!(depth(&bindings[1].gate, &stack), Some(2));
        assert_eq!(depth(&bindings[2].gate, &stack), Some(2));
        let recording = contexts(&["Workspace", "keybindingCapture"]);
        assert!(bindings.iter().all(|b| depth(&b.gate, &recording).is_none()));
    }

    mod keymap {
        use gpui_kit::gpui;
        gpui_kit::actions!(keybinding_tests, [Rule0, Rule1, Rule2, Rule3, InputOutdent]);
    }

    /// The translated rules in GPUI's own keymap, after a gpui-kit `Input` binding on the same
    /// chord: the winner for a keystroke in a context stack.
    fn keymap_winner(
        list: &[(&str, &str, Option<&str>)],
        typed: &str,
        stack: &[&str],
    ) -> Option<String> {
        use gpui_kit::{KeyBinding, Keymap};
        let compiled = rules(list);
        let mut bindings = vec![KeyBinding::new(
            "ctrl-[",
            keymap::InputOutdent,
            Some("Input"),
        )];
        for binding in gpui_bindings(&compiled, false) {
            let index = compiled
                .iter()
                .position(|r| r.command == binding.command)
                .unwrap();
            let context = match &binding.gate {
                Gate::Always => None,
                Gate::Never => continue,
                Gate::When(predicate) => {
                    let text = predicate.to_string();
                    assert_eq!(
                        &KeyBindingContextPredicate::parse(&text).unwrap(),
                        predicate
                    );
                    Some(text)
                }
            };
            let keystroke: &'static str = Box::leak(binding.keystroke.into_boxed_str());
            let context = context.as_deref();
            bindings.push(match index {
                0 => KeyBinding::new(keystroke, keymap::Rule0, context),
                1 => KeyBinding::new(keystroke, keymap::Rule1, context),
                2 => KeyBinding::new(keystroke, keymap::Rule2, context),
                _ => KeyBinding::new(keystroke, keymap::Rule3, context),
            });
        }
        let (matched, _) =
            Keymap::new(bindings).bindings_for_input(&[key(typed)], &contexts(stack));
        let action = matched.first()?.action().name();
        let index = ["Rule0", "Rule1", "Rule2", "Rule3"]
            .iter()
            .position(|n| action.ends_with(n));
        Some(index.map_or_else(|| action.to_owned(), |i| compiled[i].command.clone()))
    }

    #[test]
    fn gpuis_keymap_picks_the_rule_the_web_resolver_picks() {
        let list = [
            ("mod+n", "terminal.new", Some("terminalFocus")),
            ("mod+n", "chat.new", Some("!terminalFocus")),
            ("mod+[", "navigation.back", Some("!terminalFocus")),
            ("mod+w", "terminal.close", Some("terminalFocus")),
        ];
        let composer = ["Root", "Workspace turnRunning", "composerFocus", "Input"];
        let terminal = ["Root", "Workspace", "Terminal terminalFocus"];
        assert_eq!(
            keymap_winner(&list, "ctrl-n", &composer).as_deref(),
            Some("chat.new")
        );
        assert_eq!(
            keymap_winner(&list, "ctrl-n", &terminal).as_deref(),
            Some("terminal.new")
        );
        // An app rule ties with gpui-kit's field binding on depth and wins on order, as the
        // web's window listener runs before the field's default.
        assert_eq!(
            keymap_winner(&list, "ctrl-[", &composer).as_deref(),
            Some("navigation.back")
        );
        assert_eq!(keymap_winner(&list, "ctrl-[", &terminal), None);
        assert_eq!(keymap_winner(&list, "ctrl-w", &composer), None);
        // A later global rule outranks an earlier focused one, deeper or not.
        let global_later = [
            ("mod+n", "terminal.new", Some("terminalFocus")),
            ("mod+n", "chat.new", None),
        ];
        assert_eq!(
            keymap_winner(&global_later, "ctrl-n", &terminal).as_deref(),
            Some("chat.new")
        );
    }

    #[test]
    fn a_focused_terminal_keeps_ctrl_b_but_not_cmd_b() {
        let terminal = contexts(&["Workspace", "Terminal terminalFocus"]);
        let sidebar = |mac: bool| {
            gpui_bindings(defaults(), mac)
                .into_iter()
                .find(|b| b.command == "sidebar.toggle")
                .unwrap()
        };
        assert_eq!(sidebar(false).keystroke, "ctrl-b");
        assert_eq!(depth(&sidebar(false).gate, &terminal), None);
        assert_eq!(
            depth(&sidebar(false).gate, &contexts(&["Workspace"])),
            Some(1)
        );
        assert_eq!(depth(&sidebar(true).gate, &terminal), Some(2));
    }
}
