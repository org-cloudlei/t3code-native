//! The capture shortcut: `SnapShotShortcut` (`packages/contracts/src/settings.ts`), the desktop
//! side's checks and accelerators (`snapShot.ts`, `linuxCaptureSession.ts`), and the labels the
//! settings recorder shows (`lib/snapShotShortcut.ts`).

use crate::model::keybindings::{self, Shortcut};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Modifier {
    Shift,
    Meta,
    Control,
    Alt,
}

impl Modifier {
    pub const ALL: [Modifier; 4] = [
        Modifier::Shift,
        Modifier::Meta,
        Modifier::Control,
        Modifier::Alt,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Modifier::Shift => "shift",
            Modifier::Meta => "meta",
            Modifier::Control => "control",
            Modifier::Alt => "alt",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == value)
    }
}

/// `SnapShotShortcut`: both Shift keys, another modifier pair, or a key chord.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SnapShotShortcut {
    #[default]
    BothShiftKeys,
    ModifierPair(Modifier),
    Chord(Shortcut),
}


impl SnapShotShortcut {
    /// Decodes the settings value; a chord needs a modifier (`SnapShotKeyChord`).
    pub fn from_json(value: &Value) -> Option<Self> {
        match value.get("kind").and_then(Value::as_str) {
            Some("both-shift-keys") => return Some(Self::BothShiftKeys),
            Some("modifier-pair") => {
                return value
                    .get("modifier")
                    .and_then(Value::as_str)
                    .and_then(Modifier::parse)
                    .map(Self::ModifierPair);
            }
            Some(_) => return None,
            None => {}
        }
        let flag = |key: &str| value.get(key).and_then(Value::as_bool);
        let key = value.get("key").and_then(Value::as_str)?;
        if key.is_empty() {
            return None;
        }
        let chord = Shortcut {
            key: key.to_owned(),
            meta: flag("metaKey")?,
            ctrl: flag("ctrlKey")?,
            shift: flag("shiftKey")?,
            alt: flag("altKey")?,
            modifier: flag("modKey")?,
        };
        (chord.meta || chord.ctrl || chord.shift || chord.alt || chord.modifier)
            .then_some(Self::Chord(chord))
    }

    pub fn to_json(&self) -> Value {
        match self {
            Self::BothShiftKeys => json!({"kind": "both-shift-keys"}),
            Self::ModifierPair(modifier) => {
                json!({"kind": "modifier-pair", "modifier": modifier.as_str()})
            }
            Self::Chord(chord) => chord_json(chord),
        }
    }

    /// `snapShotShortcutModifierPair` for pair shortcuts.
    pub fn pair(&self) -> Option<Modifier> {
        match self {
            Self::BothShiftKeys => Some(Modifier::Shift),
            Self::ModifierPair(modifier) => Some(*modifier),
            Self::Chord(_) => None,
        }
    }

    pub fn chord(&self) -> Option<&Shortcut> {
        match self {
            Self::Chord(chord) => Some(chord),
            _ => None,
        }
    }

    /// What the recorder saves for a held pair.
    pub fn from_pair(modifier: Modifier) -> Self {
        if modifier == Modifier::Shift {
            Self::BothShiftKeys
        } else {
            Self::ModifierPair(modifier)
        }
    }
}

pub fn chord_json(chord: &Shortcut) -> Value {
    json!({
        "key": chord.key,
        "metaKey": chord.meta,
        "ctrlKey": chord.ctrl,
        "shiftKey": chord.shift,
        "altKey": chord.alt,
        "modKey": chord.modifier,
    })
}

/// `snapShotModifierPairLabel`.
pub fn pair_label(modifier: Modifier, apple: bool) -> String {
    let label = match (modifier, apple) {
        (Modifier::Shift, _) => "Shift",
        (Modifier::Meta, true) => "Command",
        (Modifier::Control, true) => "Control",
        (Modifier::Alt, true) => "Option",
        (Modifier::Meta, false) => "Super",
        (Modifier::Control, false) => "Ctrl",
        (Modifier::Alt, false) => "Alt",
    };
    format!("{label} + {label}")
}

/// `snapShotShortcutRegistrationFailureMessage`.
pub fn registration_failure_message(shortcut: &SnapShotShortcut, mac: bool) -> String {
    match shortcut.pair() {
        Some(modifier) => format!("{} is not available on this system.", pair_label(modifier, mac)),
        None => "This shortcut is already used by the system or another app.".into(),
    }
}

/// `snapShotShortcutSystemConflict`.
pub fn system_conflict(shortcut: &Shortcut) -> Option<String> {
    let modifiers = [
        shortcut.modifier,
        shortcut.meta,
        shortcut.ctrl,
        shortcut.alt,
        shortcut.shift,
    ]
    .iter()
    .filter(|on| **on)
    .count();
    if modifiers != 1 {
        return None;
    }
    if shortcut.shift {
        return Some(
            "Shift combinations are used for typing and text selection. Add another modifier."
                .into(),
        );
    }
    let key = shortcut.key.to_lowercase();
    if shortcut.modifier {
        let action = match key.as_str() {
            "a" => "Select All",
            "c" => "Copy",
            "f" => "Find",
            "n" => "New",
            "o" => "Open",
            "p" => "Print",
            "q" => "Quit",
            "s" => "Save",
            "t" => "New Tab",
            "v" => "Paste",
            "w" => "Close Window",
            "x" => "Cut",
            "z" => "Undo",
            _ => return None,
        };
        return Some(format!("This shortcut is {action} in most apps."));
    }
    if shortcut.ctrl && ["c", "d", "z"].contains(&key.as_str()) {
        return Some("This shortcut controls running commands in terminals.".into());
    }
    if shortcut.alt && key == "tab" {
        return Some("The system uses Alt+Tab to switch apps.".into());
    }
    if shortcut.meta && (key == "l" || key == " ") {
        return Some("The system already uses this shortcut.".into());
    }
    None
}

/// `toElectronAccelerator`, the key a global hotkey registers under.
pub fn accelerator(shortcut: &Shortcut) -> String {
    let mut parts = Vec::new();
    if shortcut.modifier {
        parts.push("CommandOrControl".to_owned());
    }
    if shortcut.meta {
        parts.push("Super".to_owned());
    }
    if shortcut.ctrl {
        parts.push("Control".to_owned());
    }
    if shortcut.alt {
        parts.push("Alt".to_owned());
    }
    if shortcut.shift {
        parts.push("Shift".to_owned());
    }
    parts.push(match shortcut.key.as_str() {
        " " => "Space".to_owned(),
        "+" => "Plus".to_owned(),
        "arrowdown" => "Down".to_owned(),
        "arrowleft" => "Left".to_owned(),
        "arrowright" => "Right".to_owned(),
        "arrowup" => "Up".to_owned(),
        "escape" => "Esc".to_owned(),
        key => key.to_uppercase(),
    });
    parts.join("+")
}

/// `sameSnapShotShortcut` on the desktop side: pairs by modifier, chords by accelerator.
pub fn same(left: &SnapShotShortcut, right: &SnapShotShortcut) -> bool {
    match (left.pair(), right.pair()) {
        (Some(a), Some(b)) => a == b,
        (None, None) => left
            .chord()
            .zip(right.chord())
            .is_some_and(|(a, b)| accelerator(a) == accelerator(b)),
        _ => false,
    }
}

/// `sameSnapShotShortcut` in the settings page: chords as the platform types them.
pub fn same_for_platform(left: &SnapShotShortcut, right: &SnapShotShortcut, mac: bool) -> bool {
    match (left.pair(), right.pair()) {
        (Some(a), Some(b)) => a == b,
        (None, None) => left.chord().zip(right.chord()).is_some_and(|(a, b)| {
            keybindings::conflict_key(a, mac) == keybindings::conflict_key(b, mac)
        }),
        _ => false,
    }
}

/// `portalShortcutTrigger`: the XDG shortcuts spec's trigger for a chord.
pub fn portal_trigger(shortcut: &Shortcut) -> Result<String, String> {
    let key = shortcut.key.to_lowercase();
    let named = match key.as_str() {
        " " => Some("space"),
        "escape" | "esc" => Some("Escape"),
        "enter" => Some("Return"),
        "tab" => Some("Tab"),
        "backspace" => Some("BackSpace"),
        "delete" => Some("Delete"),
        "insert" => Some("Insert"),
        "home" => Some("Home"),
        "end" => Some("End"),
        "pageup" => Some("Page_Up"),
        "pagedown" => Some("Page_Down"),
        "arrowup" | "up" => Some("Up"),
        "arrowdown" | "down" => Some("Down"),
        "arrowleft" | "left" => Some("Left"),
        "arrowright" | "right" => Some("Right"),
        "+" => Some("plus"),
        "-" => Some("minus"),
        "=" => Some("equal"),
        "," => Some("comma"),
        "." => Some("period"),
        "/" => Some("slash"),
        ";" => Some("semicolon"),
        "'" => Some("apostrophe"),
        "[" => Some("bracketleft"),
        "]" => Some("bracketright"),
        "\\" => Some("backslash"),
        "`" => Some("grave"),
        "!" => Some("exclam"),
        "@" => Some("at"),
        "#" => Some("numbersign"),
        "$" => Some("dollar"),
        "%" => Some("percent"),
        "^" => Some("asciicircum"),
        "&" => Some("ampersand"),
        "*" => Some("asterisk"),
        "(" => Some("parenleft"),
        ")" => Some("parenright"),
        "_" => Some("underscore"),
        ":" => Some("colon"),
        "\"" => Some("quotedbl"),
        "{" => Some("braceleft"),
        "}" => Some("braceright"),
        "|" => Some("bar"),
        "<" => Some("less"),
        ">" => Some("greater"),
        "?" => Some("question"),
        "~" => Some("asciitilde"),
        _ => None,
    };
    let keysym = match named {
        Some(name) => name.to_owned(),
        None if is_letter_digit_or_function(&key) => key.to_uppercase(),
        None => {
            return Err(
                "This key isn't supported as a Wayland capture shortcut. Choose another key."
                    .into(),
            );
        }
    };
    let mut parts = Vec::new();
    if shortcut.ctrl || shortcut.modifier {
        parts.push("CTRL".to_owned());
    }
    if shortcut.alt {
        parts.push("ALT".to_owned());
    }
    if shortcut.shift {
        parts.push("SHIFT".to_owned());
    }
    if shortcut.meta {
        parts.push("LOGO".to_owned());
    }
    parts.push(keysym);
    Ok(parts.join("+"))
}

/// `^[a-z0-9]$` or `f1`–`f24`.
pub fn is_letter_digit_or_function(key: &str) -> bool {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => c.is_ascii_lowercase() || c.is_ascii_digit(),
        (Some('f'), Some(_)) => key[1..]
            .parse::<u32>()
            .is_ok_and(|n| (1..=24).contains(&n) && !key[1..].starts_with('0')),
        _ => false,
    }
}

/// `parseDesktopSnapShotShortcut`: a desktop's shortcut label (`Ctrl+Shift+2`, GTK's
/// `<Control><Shift>2`) as a chord the recorder can show.
pub fn parse_desktop_label(label: &str) -> Option<Shortcut> {
    let mut text = label.trim();
    if text.len() >= 6 && text[..6].eq_ignore_ascii_case("press ") {
        text = text[6..].trim_start();
    }
    if text.is_empty() {
        return None;
    }
    let gtk = gtk_accelerator(text);
    let input = replace_modifier_words(gtk.as_deref().unwrap_or(text));
    if input != "+" && input.ends_with('+') && !input.ends_with("++") {
        return None;
    }
    let mut shortcut = keybindings::parse_shortcut(&input)?;
    let key = match shortcut.key.as_str() {
        "return" => "enter",
        "page_up" => "pageup",
        "page_down" => "pagedown",
        "left" => "arrowleft",
        "right" => "arrowright",
        "up" => "arrowup",
        "down" => "arrowdown",
        "plus" => "+",
        "minus" => "-",
        other => other,
    }
    .to_owned();
    let single = {
        let mut chars = key.chars();
        matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_whitespace() && c != '<' && c != '>')
    };
    let named = matches!(
        key.as_str(),
        "enter"
            | "tab"
            | "escape"
            | "backspace"
            | "delete"
            | "insert"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "arrowleft"
            | "arrowright"
            | "arrowup"
            | "arrowdown"
            | "pause"
            | "printscreen"
    ) || (key.starts_with('f') && is_letter_digit_or_function(&key) && key.len() > 1);
    if key != " " && !single && !named {
        return None;
    }
    shortcut.key = key;
    Some(shortcut)
}

/// `<Control><Shift>2` as `Control+Shift+2`.
fn gtk_accelerator(text: &str) -> Option<String> {
    if !text.starts_with('<') {
        return None;
    }
    let mut rest = text;
    let mut out = String::new();
    while let Some(inner) = rest.strip_prefix('<') {
        let end = inner.find('>')?;
        let name = &inner[..end];
        if name.is_empty() || name.contains('<') {
            return None;
        }
        out.push_str(name);
        out.push('+');
        rest = &inner[end + 1..];
    }
    if rest.is_empty() || rest.contains('<') || rest.contains('>') {
        return None;
    }
    out.push_str(rest);
    Some(out)
}

/// `\b(super|win|primary)\b` → `meta` (or `ctrl` for primary), case-insensitively.
fn replace_modifier_words(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        match word.to_ascii_lowercase().as_str() {
            "super" | "win" => out.push_str("meta"),
            "primary" => out.push_str("ctrl"),
            _ => out.push_str(word),
        }
        word.clear();
    };
    for c in input.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Windows,
    Linux,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::Mac
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}

fn modifier_key_label(modifier: Modifier, platform: Platform) -> &'static str {
    match (modifier, platform) {
        (Modifier::Shift, _) => "⇧",
        (Modifier::Meta, Platform::Mac) => "⌘",
        (Modifier::Control, Platform::Mac) => "⌃",
        (Modifier::Alt, Platform::Mac) => "⌥",
        (Modifier::Meta, Platform::Windows) => "⊞",
        (Modifier::Meta, Platform::Linux) => "Super",
        (Modifier::Control, _) => "Ctrl",
        (Modifier::Alt, _) => "Alt",
    }
}

/// `snapShotShortcutKeyLabels`: the keys `SnapShotShortcutKeys` draws.
pub fn key_labels(shortcut: &SnapShotShortcut, platform: Platform) -> Vec<String> {
    let chord = match shortcut {
        SnapShotShortcut::Chord(chord) => chord,
        pair => {
            let label = modifier_key_label(pair.pair().unwrap_or(Modifier::Shift), platform);
            return vec![label.to_owned(), label.to_owned()];
        }
    };
    let mac = platform == Platform::Mac;
    let modifiers = [
        (chord.ctrl || (chord.modifier && !mac), Modifier::Control),
        (chord.alt, Modifier::Alt),
        (chord.shift, Modifier::Shift),
        (chord.meta || (chord.modifier && mac), Modifier::Meta),
    ];
    modifiers
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, modifier)| modifier_key_label(*modifier, platform).to_owned())
        .chain(std::iter::once(keybindings::key_label(&chord.key)))
        .collect()
}

/// `snapShotKeybindingConflict`: the app command a chord would shadow.
pub fn keybinding_conflict<'a>(
    shortcut: &SnapShotShortcut,
    rules: &'a [keybindings::Rule],
    mac: bool,
) -> Option<&'a str> {
    let chord = shortcut.chord()?;
    let key = keybindings::conflict_key(chord, mac);
    rules
        .iter()
        .find(|rule| keybindings::conflict_key(&rule.shortcut, mac) == key)
        .map(|rule| rule.command.as_str())
}

/// `isWaylandSession`: session variables first, then a live `wayland-N` socket in the runtime
/// directory (shell discovery can strip the variables).
pub fn is_wayland_session(env: &dyn Fn(&str) -> Option<String>) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let session = env("XDG_SESSION_TYPE").map(|s| s.to_lowercase());
    if session.as_deref() == Some("wayland") || env("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty())
    {
        return true;
    }
    if session.as_deref() == Some("x11") {
        return false;
    }
    let Some(runtime) = env("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) else {
        return false;
    };
    live_wayland_socket(std::path::Path::new(&runtime))
}

#[cfg(target_os = "linux")]
fn live_wayland_socket(runtime: &std::path::Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    let Ok(table) = std::fs::read_to_string("/proc/net/unix") else {
        return false;
    };
    let live: std::collections::HashSet<&str> = table
        .lines()
        .filter_map(|line| line.rfind(" /").map(|at| &line[at + 1..]))
        .collect();
    let Ok(entries) = std::fs::read_dir(runtime) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.strip_prefix("wayland-")
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            && entry.file_type().is_ok_and(|t| t.is_socket())
            && live.contains(runtime.join(&*name).to_string_lossy().as_ref())
    })
}

#[cfg(not(target_os = "linux"))]
fn live_wayland_socket(_: &std::path::Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(input: &str) -> Shortcut {
        keybindings::parse_shortcut(input).unwrap()
    }

    #[test]
    fn maps_recorded_chords_to_accelerators() {
        for (recorded, expected) in [
            ("mod+shift+arrowup", "CommandOrControl+Shift+Up"),
            ("mod+shift+arrowdown", "CommandOrControl+Shift+Down"),
            ("ctrl+alt+arrowleft", "Control+Alt+Left"),
            ("ctrl+alt+arrowright", "Control+Alt+Right"),
            ("mod+shift+esc", "CommandOrControl+Shift+Esc"),
            ("mod+shift+space", "CommandOrControl+Shift+Space"),
            ("mod+shift+2", "CommandOrControl+Shift+2"),
        ] {
            assert_eq!(accelerator(&chord(recorded)), expected, "{recorded}");
        }
    }

    #[test]
    fn shortcuts_round_trip_through_settings_json() {
        for shortcut in [
            SnapShotShortcut::BothShiftKeys,
            SnapShotShortcut::ModifierPair(Modifier::Alt),
            SnapShotShortcut::Chord(chord("mod+shift+2")),
        ] {
            assert_eq!(SnapShotShortcut::from_json(&shortcut.to_json()), Some(shortcut));
        }
        // `SnapShotKeyChord` requires a modifier.
        assert_eq!(SnapShotShortcut::from_json(&chord_json(&chord("k"))), None);
        assert_eq!(SnapShotShortcut::from_json(&json!({"kind": "modifier-pair"})), None);
    }

    #[test]
    fn pairs_compare_by_modifier_and_chords_by_accelerator() {
        assert!(same(
            &SnapShotShortcut::BothShiftKeys,
            &SnapShotShortcut::ModifierPair(Modifier::Shift)
        ));
        assert!(!same(
            &SnapShotShortcut::BothShiftKeys,
            &SnapShotShortcut::Chord(chord("shift+a"))
        ));
        assert!(same(
            &SnapShotShortcut::Chord(chord("mod+shift+2")),
            &SnapShotShortcut::Chord(chord("shift+mod+2"))
        ));
        // The settings page compares chords as typed: Mod is Cmd on macOS.
        assert!(same_for_platform(
            &SnapShotShortcut::Chord(chord("mod+2")),
            &SnapShotShortcut::Chord(chord("meta+2")),
            true
        ));
        assert!(!same_for_platform(
            &SnapShotShortcut::Chord(chord("mod+2")),
            &SnapShotShortcut::Chord(chord("meta+2")),
            false
        ));
    }

    #[test]
    fn flags_system_conflicts_for_single_modifier_chords() {
        assert_eq!(
            system_conflict(&chord("mod+c")).as_deref(),
            Some("This shortcut is Copy in most apps.")
        );
        assert!(system_conflict(&chord("shift+a")).unwrap().starts_with("Shift combinations"));
        assert!(system_conflict(&chord("ctrl+d")).unwrap().contains("terminals"));
        assert!(system_conflict(&chord("alt+tab")).unwrap().contains("Alt+Tab"));
        assert!(system_conflict(&chord("meta+space")).is_some());
        assert_eq!(system_conflict(&chord("mod+shift+c")), None);
        assert_eq!(system_conflict(&chord("mod+k")), None);
    }

    #[test]
    fn names_unavailable_pairs_per_platform() {
        assert_eq!(
            registration_failure_message(&SnapShotShortcut::ModifierPair(Modifier::Meta), true),
            "Command + Command is not available on this system."
        );
        assert_eq!(
            registration_failure_message(&SnapShotShortcut::ModifierPair(Modifier::Meta), false),
            "Super + Super is not available on this system."
        );
        assert_eq!(
            registration_failure_message(&SnapShotShortcut::Chord(chord("ctrl+shift+2")), false),
            "This shortcut is already used by the system or another app."
        );
    }

    #[test]
    fn builds_portal_triggers() {
        assert_eq!(portal_trigger(&chord("mod+shift+2")).unwrap(), "CTRL+SHIFT+2");
        assert_eq!(portal_trigger(&chord("alt+meta+f12")).unwrap(), "ALT+LOGO+F12");
        assert_eq!(portal_trigger(&chord("ctrl+shift+/")).unwrap(), "CTRL+SHIFT+slash");
        assert_eq!(portal_trigger(&chord("ctrl+space")).unwrap(), "CTRL+space");
        assert_eq!(portal_trigger(&chord("ctrl+arrowup")).unwrap(), "CTRL+Up");
        assert!(portal_trigger(&chord("ctrl+f25")).is_err());
        assert!(portal_trigger(&chord("ctrl+é")).is_err());
    }

    /// `lib/snapShotShortcut.test.ts`.
    #[test]
    fn formats_desktop_approved_shortcut_labels() {
        for (label, expected) in [
            ("Press <Shift><Control>2", vec!["Ctrl", "⇧", "2"]),
            ("Ctrl+Shift+8", vec!["Ctrl", "⇧", "8"]),
            ("Meta+F12", vec!["Super", "F12"]),
            ("<Primary><Alt>Return", vec!["Ctrl", "Alt", "Enter"]),
            ("<Super>Left", vec!["Super", "Left"]),
            ("<Control>space", vec!["Ctrl", "Space"]),
            ("<Control>plus", vec!["Ctrl", "+"]),
            ("Ctrl++", vec!["Ctrl", "+"]),
            ("<Control>Page_Up", vec!["Ctrl", "PageUp"]),
            ("<Shift>Page_Down", vec!["⇧", "PageDown"]),
        ] {
            let shortcut = parse_desktop_label(label).unwrap_or_else(|| panic!("{label}"));
            assert_eq!(
                key_labels(&SnapShotShortcut::Chord(shortcut), Platform::Linux),
                expected,
                "{label}"
            );
        }
        for label in [
            "",
            "Ctrl+",
            "Press the shortcut configured in your desktop",
            "<Unknown>2",
            "<Control>UnknownKey",
        ] {
            assert_eq!(parse_desktop_label(label), None, "{label}");
        }
    }

    #[test]
    fn labels_keys_per_platform() {
        assert_eq!(key_labels(&SnapShotShortcut::BothShiftKeys, Platform::Mac), ["⇧", "⇧"]);
        assert_eq!(
            key_labels(&SnapShotShortcut::ModifierPair(Modifier::Meta), Platform::Windows),
            ["⊞", "⊞"]
        );
        assert_eq!(
            key_labels(&SnapShotShortcut::ModifierPair(Modifier::Meta), Platform::Linux),
            ["Super", "Super"]
        );
        assert_eq!(
            key_labels(&SnapShotShortcut::Chord(chord("mod+shift+2")), Platform::Mac),
            ["⇧", "⌘", "2"]
        );
        assert_eq!(
            key_labels(&SnapShotShortcut::Chord(chord("mod+alt+k")), Platform::Linux),
            ["Ctrl", "Alt", "K"]
        );
        assert_eq!(pair_label(Modifier::Alt, true), "Option + Option");
    }

    #[test]
    fn finds_conflicting_app_keybindings() {
        let rules = vec![keybindings::Rule {
            command: "terminal.toggle".into(),
            shortcut: chord("mod+j"),
            when: None,
        }];
        assert_eq!(
            keybinding_conflict(&SnapShotShortcut::Chord(chord("ctrl+j")), &rules, false),
            Some("terminal.toggle")
        );
        assert_eq!(
            keybinding_conflict(&SnapShotShortcut::Chord(chord("ctrl+j")), &rules, true),
            None
        );
        assert_eq!(keybinding_conflict(&SnapShotShortcut::BothShiftKeys, &rules, false), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn falls_back_to_a_live_runtime_socket() {
        let dir = std::env::temp_dir().join(format!("t3-wayland-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let runtime = dir.to_string_lossy().into_owned();
        let env = |vars: Vec<(&'static str, String)>| {
            move |name: &str| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone())
        };
        let only_runtime = env(vec![("XDG_RUNTIME_DIR", runtime.clone())]);
        assert!(!is_wayland_session(&only_runtime));
        let socket = dir.join("wayland-0");
        std::fs::write(&socket, "").unwrap();
        assert!(!is_wayland_session(&only_runtime));
        std::fs::remove_file(&socket).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert!(is_wayland_session(&only_runtime));
        assert!(!is_wayland_session(&env(vec![
            ("XDG_RUNTIME_DIR", runtime.clone()),
            ("XDG_SESSION_TYPE", "x11".into()),
        ])));
        assert!(!is_wayland_session(&env(vec![(
            "XDG_RUNTIME_DIR",
            "/nonexistent-t3-test".into()
        )])));
        drop(listener);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
