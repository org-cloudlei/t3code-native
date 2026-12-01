//! The YAML electron-builder writes for update feeds (`latest*.yml`, `app-update.yml`), which
//! electron-updater reads with js-yaml: block mappings and sequences, plain and quoted scalars,
//! literal and folded block scalars, and empty flow collections.

use serde_json::{Map, Value};

struct Line<'a> {
    indent: usize,
    text: &'a str,
    raw: &'a str,
}

pub fn parse(source: &str) -> Result<Value, String> {
    let mut lines: Vec<Line> = source
        .lines()
        .map(|raw| {
            let raw = raw.strip_suffix('\r').unwrap_or(raw);
            let text = raw.trim_start_matches(' ');
            Line { indent: raw.len() - text.len(), text: text.trim_end(), raw }
        })
        .collect();
    let mut at = 0;
    skip_blank(&lines, &mut at);
    if lines.get(at).is_some_and(|line| line.text == "---") {
        at += 1;
        skip_blank(&lines, &mut at);
    }
    let Some(first) = lines.get(at) else {
        return Ok(Value::Null);
    };
    let indent = first.indent;
    let value = node(&mut lines, &mut at, indent)?;
    skip_blank(&lines, &mut at);
    match lines.get(at) {
        Some(line) if line.text != "..." => Err(format!("unexpected line: {}", line.raw)),
        _ => Ok(value),
    }
}

fn is_blank(line: &Line) -> bool {
    line.text.is_empty() || line.text.starts_with('#')
}

fn skip_blank(lines: &[Line], at: &mut usize) {
    while lines.get(*at).is_some_and(is_blank) {
        *at += 1;
    }
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

fn node(lines: &mut [Line], at: &mut usize, indent: usize) -> Result<Value, String> {
    skip_blank(lines, at);
    match lines.get(*at) {
        Some(line) if is_item(line.text) => sequence(lines, at, indent),
        Some(line) if key_split(line.text).is_some() => mapping(lines, at, indent),
        Some(line) => {
            let value = scalar(line.text)?;
            *at += 1;
            Ok(value)
        }
        None => Ok(Value::Null),
    }
}

fn sequence(lines: &mut [Line], at: &mut usize, indent: usize) -> Result<Value, String> {
    let mut items = Vec::new();
    loop {
        skip_blank(lines, at);
        let Some(line) = lines.get(*at) else { break };
        if line.indent != indent || !is_item(line.text) {
            break;
        }
        let rest = line.text[1..].trim_start();
        if rest.is_empty() {
            *at += 1;
            skip_blank(lines, at);
            match lines.get(*at) {
                Some(next) if next.indent > indent => {
                    let child = next.indent;
                    items.push(node(lines, at, child)?);
                }
                _ => items.push(Value::Null),
            }
            continue;
        }
        // The item's content continues as a node indented where its text starts.
        let offset = line.text.len() - rest.len();
        let (raw, child) = (line.raw, indent + offset);
        lines[*at] = Line { indent: child, text: rest, raw };
        items.push(node(lines, at, child)?);
    }
    Ok(Value::Array(items))
}

fn mapping(lines: &mut [Line], at: &mut usize, indent: usize) -> Result<Value, String> {
    let mut map = Map::new();
    loop {
        skip_blank(lines, at);
        let Some(line) = lines.get(*at) else { break };
        if line.indent != indent || is_item(line.text) {
            break;
        }
        let Some((key, rest)) = key_split(line.text) else {
            return Err(format!("expected a key: {}", line.raw));
        };
        let key = match scalar(key)? {
            Value::String(key) => key,
            other => other.to_string(),
        };
        *at += 1;
        let value = if rest.is_empty() {
            skip_blank(lines, at);
            match lines.get(*at) {
                Some(next) if next.indent > indent => {
                    let child = next.indent;
                    node(lines, at, child)?
                }
                // js-yaml takes a sequence at the key's own indent as its value.
                Some(next) if next.indent == indent && is_item(next.text) => sequence(lines, at, indent)?,
                _ => Value::Null,
            }
        } else if let Some(header) = rest.strip_prefix('|').or_else(|| rest.strip_prefix('>')) {
            Value::String(block(lines, at, indent, rest.starts_with('>'), header)?)
        } else {
            scalar(rest)?
        };
        map.insert(key, value);
    }
    Ok(Value::Object(map))
}

/// `key: rest` or `key:`, with the key possibly quoted; `None` when the text is no mapping entry.
fn key_split(text: &str) -> Option<(&str, &str)> {
    let end = match text.as_bytes().first() {
        Some(quote @ (b'"' | b'\'')) => {
            let mut i = 1;
            let bytes = text.as_bytes();
            loop {
                match bytes.get(i) {
                    None => return None,
                    Some(b'\\') if *quote == b'"' => i += 2,
                    Some(b) if b == quote => {
                        if *quote == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                            i += 2;
                        } else {
                            break i + 1;
                        }
                    }
                    _ => i += 1,
                }
            }
        }
        _ => {
            let colon = text.match_indices(':').find(|(i, _)| {
                matches!(text.as_bytes().get(i + 1), None | Some(b' '))
            })?;
            colon.0
        }
    };
    let after = text.get(end..)?;
    let rest = after.strip_prefix(':')?;
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    Some((text[..end].trim_end(), rest.trim()))
}

/// A `|` or `>` block scalar with its chomping indicator (`-`, `+`, or clip).
fn block(lines: &[Line], at: &mut usize, indent: usize, folded: bool, header: &str) -> Result<String, String> {
    let header = header.split(" #").next().unwrap_or_default().trim();
    let chomp = if header.contains('-') {
        '-'
    } else if header.contains('+') {
        '+'
    } else {
        ' '
    };
    let explicit = header.chars().find(|c| c.is_ascii_digit()).and_then(|c| c.to_digit(10));
    let mut body: Vec<&str> = Vec::new();
    let mut block_indent = explicit.map(|n| indent + n as usize);
    while let Some(line) = lines.get(*at) {
        if line.text.is_empty() {
            body.push("");
            *at += 1;
            continue;
        }
        let needed = *block_indent.get_or_insert(line.indent);
        if line.indent < needed || line.indent <= indent {
            break;
        }
        body.push(&line.raw[needed..]);
        *at += 1;
    }
    let trailing = body.iter().rev().take_while(|line| line.is_empty()).count();
    let content = &body[..body.len() - trailing];
    let mut text = String::new();
    if folded {
        for (i, line) in content.iter().enumerate() {
            if i > 0 {
                let previous = content[i - 1];
                let more_indented = |s: &str| s.starts_with(' ') || s.starts_with('\t');
                if line.is_empty() || previous.is_empty() || more_indented(line) || more_indented(previous) {
                    text.push('\n');
                } else {
                    text.push(' ');
                }
            }
            text.push_str(line);
        }
    } else {
        text = content.join("\n");
    }
    match chomp {
        '-' => {}
        '+' => {
            if !content.is_empty() {
                text.push('\n');
            }
            text.push_str(&"\n".repeat(trailing));
        }
        _ => {
            if !content.is_empty() {
                text.push('\n');
            }
        }
    }
    Ok(text)
}

fn scalar(text: &str) -> Result<Value, String> {
    let text = text.trim();
    if let Some(inner) = text.strip_prefix('\'') {
        let Some(inner) = inner.strip_suffix('\'') else {
            return Err(format!("unterminated string: {text}"));
        };
        return Ok(Value::String(inner.replace("''", "'")));
    }
    if text.starts_with('"') {
        return double_quoted(text).map(Value::String);
    }
    let plain = match text.find(" #") {
        Some(comment) => text[..comment].trim_end(),
        None => text,
    };
    Ok(match plain {
        "" | "~" | "null" | "Null" | "NULL" => Value::Null,
        "true" | "True" | "TRUE" => Value::Bool(true),
        "false" | "False" | "FALSE" => Value::Bool(false),
        "[]" => Value::Array(Vec::new()),
        "{}" => Value::Object(Map::new()),
        _ => match plain.parse::<i64>() {
            Ok(number) if plain.trim_start_matches(['-', '+']).chars().all(|c| c.is_ascii_digit()) => {
                Value::from(number)
            }
            _ => Value::String(plain.to_owned()),
        },
    })
}

fn double_quoted(text: &str) -> Result<String, String> {
    let inner = text
        .strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .ok_or_else(|| format!("unterminated string: {text}"))?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('u') => {
                let code: String = chars.by_ref().take(4).collect();
                let c = u32::from_str_radix(&code, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or_else(|| format!("bad escape \\u{code}"))?;
                out.push(c);
            }
            Some(other) => out.push(other),
            None => return Err(format!("bad escape in {text}")),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use serde_json::json;

    #[test]
    fn reads_an_electron_builder_feed() {
        let feed = "version: 0.1.13\nfiles:\n  - url: T3-Code-x86_64.AppImage\n    sha512: wrZm+/a==\n    size: 256003692\n    blockMapSize: 267376\n  - url: T3-Code-0.1.13-amd64.deb\n    sha512: IDq2==\n    size: 208526808\npath: T3-Code-x86_64.AppImage\nsha512: wrZm+/a==\nreleaseDate: '2026-11-26T19:27:52.315Z'\n";
        assert_eq!(
            parse(feed).unwrap(),
            json!({
                "version": "0.1.13",
                "files": [
                    {"url": "T3-Code-x86_64.AppImage", "sha512": "wrZm+/a==", "size": 256003692, "blockMapSize": 267376},
                    {"url": "T3-Code-0.1.13-amd64.deb", "sha512": "IDq2==", "size": 208526808},
                ],
                "path": "T3-Code-x86_64.AppImage",
                "sha512": "wrZm+/a==",
                "releaseDate": "2026-11-26T19:27:52.315Z",
            })
        );
    }

    #[test]
    fn reads_quoted_versions_block_notes_and_note_lists() {
        let feed = "version: '0.1.14-nightly.20261130.3'\nreleaseName: \"v0.1.14 \\\"night\\\"\"\nreleaseNotes: |-\n  - Fixes a crash\n\n  - Faster startup\nfiles: []\n";
        let value = parse(feed).unwrap();
        assert_eq!(value["version"], "0.1.14-nightly.20261130.3");
        assert_eq!(value["releaseName"], "v0.1.14 \"night\"");
        assert_eq!(value["releaseNotes"], "- Fixes a crash\n\n- Faster startup");
        assert_eq!(value["files"], json!([]));

        let listed = "releaseNotes:\n- version: 1.2.0\n  note: >-\n    one\n    two\n- version: 1.1.0\n  note: null\n";
        assert_eq!(
            parse(listed).unwrap(),
            json!({"releaseNotes": [{"version": "1.2.0", "note": "one two"}, {"version": "1.1.0", "note": null}]})
        );
    }

    #[test]
    fn reads_app_update_yml_and_rejects_garbage() {
        let config = "owner: pingdotgg\nrepo: t3code\nprovider: github\nreleaseType: release\nupdaterCacheDirName: t3code-updater\n";
        assert_eq!(parse(config).unwrap()["provider"], "github");
        assert_eq!(parse("url: http://localhost:3000 # mock\n").unwrap()["url"], "http://localhost:3000");
        assert!(parse("version: 1\n  oops: [\n").is_err());
        assert!(parse("'unterminated: x\n").is_err());
    }
}
