//! Adding, changing and removing this app's capture binding in a Niri or Hyprland config while
//! leaving every other byte alone (`captureConfigEdit.ts`).

use super::kdl::{self, Node};
use crate::model::keybindings;
use crate::snapshot::linux::session::niri_binding;
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Niri,
    Hyprland,
    HyprlandLua,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys {
    pub label: String,
    pub modifiers: String,
    pub key: String,
    pub mask: u32,
}

/// `captureConfigKeys`: a letter, number or function key with Ctrl, Alt or Super.
pub fn keys(input: Option<&str>) -> Result<Keys, String> {
    static SUPER: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?i)super").expect("static regex"));
    let input = input.unwrap_or("Ctrl+Shift+2");
    let parsed = keybindings::parse_shortcut(&SUPER.replace_all(input, "meta"));
    let refusal = || "Choose a letter, number, or function key with Ctrl, Alt, or Super.".to_owned();
    let keys = parsed.ok_or_else(refusal)?;
    if keys.modifier
        || keys.key.chars().any(char::is_whitespace)
        || !crate::snapshot::shortcut::is_letter_digit_or_function(&keys.key)
        || !(keys.ctrl || keys.alt || keys.meta)
    {
        return Err(refusal());
    }
    let modifiers: Vec<&str> = [
        (keys.ctrl, "Ctrl"),
        (keys.alt, "Alt"),
        (keys.shift, "Shift"),
        (keys.meta, "Super"),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, name)| *name)
    .collect();
    let key = keys.key.to_uppercase();
    let mut label = modifiers.clone();
    label.push(&key);
    Ok(Keys {
        label: label.join("+"),
        modifiers: modifiers.iter().map(|m| m.to_uppercase()).collect::<Vec<_>>().join(" "),
        mask: u32::from(keys.shift) | u32::from(keys.ctrl) << 2 | u32::from(keys.alt) << 3 | u32::from(keys.meta) << 6,
        key,
    })
}

fn same_keys(left: &str, right: &str) -> bool {
    match (keys(Some(left)), keys(Some(right))) {
        (Ok(a), Ok(b)) => a.label == b.label,
        _ => false,
    }
}

fn valid_app_id(app_id: &str) -> bool {
    !app_id.is_empty()
        && app_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// `captureConfigBinding`.
pub fn binding(format: Format, app_id: &str, keys_text: &str) -> Result<String, String> {
    if !valid_app_id(app_id) {
        return Err("Invalid capture application ID.".into());
    }
    let chord = keys(Some(keys_text))?;
    let action = format!("{app_id}:capture-window");
    Ok(match format {
        Format::Niri => niri_binding(app_id).replacen("Ctrl+Shift+2", &chord.label, 1),
        Format::HyprlandLua => format!(
            "hl.bind(\"{}\", hl.dsp.global(\"{action}\"))",
            chord.label.to_uppercase().replace('+', " + ")
        ),
        Format::Hyprland => format!("bind = {}, {}, global, {action}", chord.modifiers, chord.key),
    })
}

fn niri_binds(source: &str) -> Result<Option<Node>, String> {
    let blocks: Vec<Node> = kdl::read_nodes(source)?
        .into_iter()
        .filter(|node| node.name == "binds")
        .collect();
    if blocks.len() > 1 || blocks.iter().any(|node| node.close.is_none()) {
        return Err("This Niri config has an unexpected binds section. Check it in Advanced.".into());
    }
    Ok(blocks.into_iter().next())
}

fn niri_capture_node(node: &Node, app_id: &str) -> bool {
    let Ok(expected) = binding(Format::Niri, app_id, "Ctrl+Shift+2").and_then(|b| kdl::read_nodes(&b)) else {
        return false;
    };
    let Some(expected) = expected.first().and_then(|n| n.children.first()) else {
        return false;
    };
    let values = |node: &Node| node.header.iter().map(|t| t.value.clone()).collect::<Vec<_>>();
    node.children.len() == 1
        && node.children[0].children.is_empty()
        && values(&node.children[0]) == values(expected)
}

struct Bind {
    start: usize,
    end: usize,
    keys: String,
    action: String,
}

fn hyprland_binds(source: &str, lua: bool) -> Vec<Bind> {
    static LEGACY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*bind[a-z]*\s*=\s*([^,]*),\s*([^,]*),\s*([^,]*),\s*(.*?)\s*(?:#.*)?$").expect("static regex")
    });
    static MODERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^\s*hl\.bind\(\s*(?:"(.*?)"|'(.*?)')\s*,\s*hl\.dsp\.global\(\s*(?:"(.*?)"|'(.*?)')\s*\)\s*\)\s*;?\s*(?:--.*)?$"#)
            .expect("static regex")
    });
    static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("static regex"));
    let mut binds = Vec::new();
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if !lua && let Some(m) = LEGACY.captures(trimmed) {
            let group = |i: usize| m.get(i).map_or("", |g| g.as_str()).trim();
            binds.push(Bind {
                start,
                end: start + line.len(),
                keys: format!("{}+{}", SPACES.replace_all(group(1), "+"), group(2)),
                action: if group(3) == "global" {
                    group(4).to_owned()
                } else {
                    String::new()
                },
            });
        }
        if lua && let Some(m) = MODERN.captures(trimmed) {
            let pick = |a: usize, b: usize| m.get(a).or_else(|| m.get(b)).map_or("", |g| g.as_str()).to_owned();
            binds.push(Bind {
                start,
                end: start + line.len(),
                keys: pick(1, 2),
                action: pick(3, 4),
            });
        }
        start += line.len();
    }
    binds
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Include {
    pub path: String,
    pub optional: bool,
}

/// `niriConfigIncludes`: the real top-level `include` directives.
pub fn niri_includes(source: &str) -> Result<Vec<Include>, String> {
    kdl::read_nodes(source)?
        .into_iter()
        .filter(|node| node.name == "include")
        .map(|node| {
            let header = &node.header;
            let path = header
                .iter()
                .enumerate()
                .find(|(index, token)| *index > 0 && token.quoted && header[index - 1].value != "=")
                .map(|(_, token)| token.value.clone())
                .ok_or_else(|| "Couldn't resolve a Niri include. Choose the config in Advanced.".to_owned())?;
            let optional = header.iter().enumerate().any(|(index, token)| {
                token.value == "optional"
                    && header.get(index + 1).is_some_and(|t| t.value == "=")
                    && header.get(index + 2).is_some_and(|t| t.value == "true")
            });
            Ok(Include { path, optional })
        })
        .collect()
}

/// `niriConfigConflict`: another binding already uses these keys.
pub fn niri_conflict(source: &str, app_id: &str, keys_text: &str) -> Result<bool, String> {
    Ok(niri_binds(source)?.is_some_and(|binds| {
        binds
            .children
            .iter()
            .any(|node| same_keys(&node.name, keys_text) && !niri_capture_node(node, app_id))
    }))
}

fn remove_ranges(source: &str, ranges: &[(usize, usize)]) -> String {
    let mut sorted = ranges.to_vec();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut result = source.to_owned();
    for (start, end) in sorted {
        let line_start = source[..start].rfind('\n').map_or(0, |n| n + 1);
        let line_end = source[end..].find('\n').map_or(source.len(), |n| end + n);
        let whole = source[line_start..start].trim().is_empty() && source[end..line_end].trim().is_empty();
        let (from, to) = if whole {
            (line_start, (line_end + 1).min(source.len()))
        } else {
            (start, end)
        };
        result.replace_range(from..to.min(result.len()), "");
    }
    result
}

/// A top-level `return` must end a Lua chunk, so appending after it would break the config.
fn lua_top_level_return(source: &str) -> bool {
    static STRIP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"--[^\n]*|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'"#).expect("static regex")
    });
    static WORDS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:function|if|do|repeat|end|until|return)\b").expect("static regex"));
    let code = STRIP.replace_all(source, " ");
    let mut depth: i32 = 0;
    for word in WORDS.find_iter(&code) {
        match word.as_str() {
            "return" if depth == 0 => return true,
            "return" => {}
            "end" | "until" => depth -= 1,
            _ => depth += 1,
        }
    }
    false
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub after: String,
    pub shortcut: String,
}

/// `editCaptureConfig`.
pub fn edit(source: &str, format: Format, app_id: &str, install: bool, requested: Option<&str>) -> Result<Edit, String> {
    static LONG_BRACKET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[=*\[").expect("static regex"));
    if format == Format::HyprlandLua && (LONG_BRACKET.is_match(source) || lua_top_level_return(source)) {
        return Err(
            "This Lua config needs a manual edit. Choose your bindings file or use manual setup in Advanced.".into(),
        );
    }
    let niri = format == Format::Niri;
    let existing: Vec<(usize, usize, String)> = if niri {
        niri_binds(source)?
            .map(|binds| binds.children)
            .unwrap_or_default()
            .into_iter()
            .filter(|node| niri_capture_node(node, app_id))
            .map(|node| (node.start, node.end, node.name))
            .collect()
    } else {
        let action = format!("{app_id}:capture-window");
        hyprland_binds(source, format == Format::HyprlandLua)
            .into_iter()
            .filter(|bind| bind.action == action)
            .map(|bind| (bind.start, bind.end, bind.keys))
            .collect()
    };
    let keys_label = keys(requested.or(existing.first().map(|e| e.2.as_str())))?.label;
    if install && existing.len() == 1 && same_keys(&existing[0].2, &keys_label) {
        return Ok(Edit {
            after: source.to_owned(),
            shortcut: keys_label,
        });
    }
    let ranges: Vec<(usize, usize)> = existing.iter().map(|e| (e.0, e.1)).collect();
    let mut after = remove_ranges(source, &ranges);
    if !install {
        return Ok(Edit {
            after,
            shortcut: keys_label,
        });
    }
    let conflict = if niri {
        niri_conflict(&after, app_id, &keys_label)?
    } else {
        hyprland_binds(&after, false)
            .iter()
            .any(|bind| same_keys(&bind.keys, &keys_label))
    };
    if conflict {
        return Err(format!("{keys_label} is already used in this config. Choose another shortcut."));
    }
    let newline = if source.contains("\r\n") { "\r\n" } else { "\n" };
    let line = binding(format, app_id, &keys_label)?;
    let separator = if !after.is_empty() && !after.ends_with('\n') {
        newline
    } else {
        ""
    };
    if niri {
        match niri_binds(&after)?.and_then(|block| block.close) {
            Some(close) => {
                let line_start = after[..close].rfind('\n').map_or(0, |n| n + 1);
                let indent = after[line_start..close].to_owned();
                if indent.trim().is_empty() {
                    after.insert_str(line_start, &format!("{indent}    {line}{newline}"));
                } else {
                    after.insert_str(close, &format!("{newline}    {line}{newline}"));
                }
            }
            None => after.push_str(&format!("{separator}{newline}binds {{{newline}    {line}{newline}}}{newline}")),
        }
        kdl::read_nodes(&after)?;
    } else {
        // Never append executable Lua inside a block or string, or after an early return.
        after.push_str(&format!("{separator}{newline}{line}{newline}"));
    }
    Ok(Edit {
        after,
        shortcut: keys_label,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "com.t3tools.T3Code";

    fn niri() -> String {
        binding(Format::Niri, APP, "Ctrl+Shift+2").unwrap()
    }

    #[test]
    fn inserts_into_the_existing_binds_preserving_other_text() {
        let before = "// My desktop\ninput { keyboard { xkb { layout \"us\"; }; }; }\nbinds {\n    Mod+Q { spawn \"kitty\"; } // keep me\n}\n";
        let result = edit(before, Format::Niri, APP, true, None).unwrap();
        assert_eq!(result.after, before.replacen("\n}\n", &format!("\n    {}\n}}\n", niri()), 1));
        let blocks = kdl::read_nodes(&result.after).unwrap();
        assert_eq!(blocks.iter().filter(|n| n.name == "binds").count(), 1);
    }

    #[test]
    fn ignores_commented_nested_and_string_valued_binds() {
        let valid = "// binds { fake\n/* binds { /* nested */ } */\n/- binds { Ctrl+Shift+2 { quit; } }\nrecent-windows { binds { Alt+Tab { next-window; } }; }\nspawn-at-startup \"echo\" r#\"binds { }\"#\n\"binds\" {\n    Mod+Q { spawn \"a } b\"; }\n}\n";
        let result = edit(valid, Format::Niri, APP, true, None).unwrap();
        assert!(result.after.contains(&format!("    {}\n}}\n", niri())));
        let prefix = &valid[..valid.find("\"binds\" {").unwrap()];
        assert!(result.after.starts_with(prefix));
    }

    #[test]
    fn handles_compact_or_absent_binds() {
        for before in ["binds {}", "binds { Mod+Q { quit; }; }", "input { }\n", ""] {
            let result = edit(before, Format::Niri, APP, true, None).unwrap();
            let nodes = kdl::read_nodes(&result.after).unwrap();
            let block = nodes.iter().find(|n| n.name == "binds").unwrap();
            assert!(block.children.iter().any(|n| n.name == "Ctrl+Shift+2"), "{before}");
        }
    }

    #[test]
    fn preserves_crlf_and_the_bom() {
        let before = "\u{feff}binds {\r\n}\r\n";
        assert_eq!(
            edit(before, Format::Niri, APP, true, None).unwrap().after,
            format!("\u{feff}binds {{\r\n    {}\r\n}}\r\n", niri())
        );
    }

    #[test]
    fn does_not_duplicate_an_existing_custom_binding() {
        let before = format!("binds {{\n    {}\n}}\n", niri().replace("Ctrl+Shift+2", "Alt+Ctrl+Y"));
        let result = edit(&before, Format::Niri, APP, true, None).unwrap();
        assert_eq!(result.after, before);
        assert_eq!(result.shortcut, "Ctrl+Alt+Y");
    }

    #[test]
    fn replaces_and_removes_only_this_apps_binding() {
        let other = binding(Format::Niri, "com.t3tools.Other", "Ctrl+Alt+4").unwrap();
        let before = format!("binds {{\n    {}\n    {other}\n}}\n", niri());
        let result = edit(&before, Format::Niri, APP, true, Some("Ctrl+Alt+Y")).unwrap();
        assert!(result.after.contains(&other));
        assert!(!result.after.contains("Ctrl+Shift+2"));
        assert!(result.after.contains("Ctrl+Alt+Y"));
        let removed = edit(&result.after, Format::Niri, APP, false, None).unwrap();
        assert_eq!(removed.after, format!("binds {{\n    {other}\n}}\n"));
    }

    #[test]
    fn refuses_occupied_keys_in_any_modifier_order() {
        let before = "binds { Shift+Control+2 { quit; } }";
        assert!(niri_conflict(before, APP, "Ctrl+Shift+2").unwrap());
        assert!(edit(before, Format::Niri, APP, true, None).unwrap_err().contains("already used"));
    }

    #[test]
    fn fails_safely_for_malformed_structure() {
        for source in ["binds {", "binds {}\nbinds {}", "/* unfinished", "spawn \"unfinished"] {
            assert!(edit(source, Format::Niri, APP, true, None).is_err(), "{source}");
        }
    }

    #[test]
    fn reads_only_real_top_level_includes() {
        assert_eq!(
            niri_includes("// include \"no\"\n/- include \"no\"\ninclude \"keys.kdl\"\ninclude optional=true \"extra.kdl\"")
                .unwrap(),
            vec![
                Include {
                    path: "keys.kdl".into(),
                    optional: false
                },
                Include {
                    path: "extra.kdl".into(),
                    optional: true
                },
            ]
        );
    }

    #[test]
    fn hyprland_edits_are_idempotent_and_reversible() {
        for (format, before) in [
            (Format::Hyprland, "# Keep my preferences\n$mainMod = SUPER\n"),
            (
                Format::HyprlandLua,
                "-- Keep my preferences\nhl.config({ general = { border_size = 2 } })\n",
            ),
        ] {
            let added = edit(before, format, APP, true, None).unwrap();
            assert!(added.after.starts_with(before));
            assert_eq!(edit(&added.after, format, APP, true, None).unwrap().after, added.after);
            let changed = edit(&added.after, format, APP, true, Some("Ctrl+Alt+Y")).unwrap();
            assert!(!changed.after.contains(&binding(format, APP, "Ctrl+Shift+2").unwrap()));
            assert!(changed.after.contains(&binding(format, APP, "Ctrl+Alt+Y").unwrap()));
            assert_eq!(edit(&changed.after, format, APP, false, None).unwrap().after.trim(), before.trim());
        }
    }

    #[test]
    fn does_not_steal_an_existing_legacy_shortcut() {
        let error = edit("bind = SHIFT CTRL, 2, exec, kitty\n", Format::Hyprland, APP, true, None).unwrap_err();
        assert!(error.contains("already used"));
    }

    #[test]
    fn does_not_guess_how_to_edit_complex_lua() {
        for source in [
            "return {}",
            "local M = {}\n  return M",
            "--[[\nhl.bind(\"CTRL + SHIFT + 2\", hl.dsp.global(\"com.t3tools.T3Code:capture-window\"))\n]]",
        ] {
            assert!(edit(source, Format::HyprlandLua, APP, true, None).unwrap_err().contains("manual edit"));
        }
    }

    #[test]
    fn edits_lua_that_returns_early_inside_a_function() {
        let before = "local function sync(window)\n  if window == nil then\n    return\n  end\n  hl.unbind(\"SUPER + Q\")\nend\nhl.on(\"window.active\", sync)\n";
        let added = edit(before, Format::HyprlandLua, APP, true, None).unwrap();
        assert_eq!(
            added.after,
            format!("{before}\n{}\n", binding(Format::HyprlandLua, APP, "Ctrl+Shift+2").unwrap())
        );
        assert_eq!(edit(&added.after, Format::HyprlandLua, APP, false, None).unwrap().after.trim(), before.trim());
    }

    #[test]
    fn rejects_unsafe_or_ambiguous_keys() {
        for keys in ["Ctrl+\"\nexec", "Ctrl+;", "2", "Mod+2"] {
            assert!(edit("", Format::Hyprland, APP, true, Some(keys)).is_err(), "{keys:?}");
        }
    }
}
