//! One tool call's diff (`lib/toolCallDiff.ts`): the patch a `file_change` item recorded, made
//! whole when a provider kept only hunks or file contents, or built from its before and after
//! text; and the patch's files as Pierre's parser reads them, headers with or without a
//! `diff --git` line.

use super::diff::{Change, DiffPreview, FileStat, SourceInfo};
use serde_json::Value;

const TRANSPORT_SUFFIX: &str = "\n… output truncated for transport";
/// `structuredPatch`'s `maxEditLength`: a longer edit keeps the recorded patch.
const MAX_EDIT_LENGTH: usize = 1_000;

/// What the Diff panel shows for a tool call.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolCallDiff {
    pub patch: Option<String>,
    /// File content the provider recorded without a diff: a label and the text.
    pub content: Vec<(String, String)>,
    pub truncated: bool,
}

/// One file of a unified patch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PatchFile {
    pub path: String,
    pub prev: Option<String>,
    pub change: Change,
    pub hunks: usize,
    pub additions: u64,
    pub deletions: u64,
    /// Its hunks, from the first `@@`.
    pub body: String,
}

fn recorded_text(value: Option<&str>) -> (Option<String>, bool) {
    match value {
        Some(text) => match text.strip_suffix(TRANSPORT_SUFFIX) {
            Some(cut) => (Some(cut.to_owned()), true),
            None => (Some(text.to_owned()), false),
        },
        None => (None, false),
    }
}

/// Git's quoted path (`"a/x\ty"`), decoded; anything else as it is.
fn unquote(name: &str) -> String {
    let Some(inner) = name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) else {
        return name.to_owned();
    };
    let mut bytes = Vec::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('n') => bytes.push(b'\n'),
            Some('t') => bytes.push(b'\t'),
            Some('r') => bytes.push(b'\r'),
            Some('a') => bytes.push(7),
            Some('b') => bytes.push(8),
            Some('f') => bytes.push(12),
            Some('v') => bytes.push(11),
            Some('u') => {
                let hex: String = (0..4).filter_map(|_| chars.next()).collect();
                if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    let mut buf = [0; 4];
                    bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
            }
            Some(d @ '0'..='7') => {
                let mut value = d.to_digit(8).unwrap_or(0);
                for _ in 0..2 {
                    match chars.peek().and_then(|c| c.to_digit(8)) {
                        Some(digit) => {
                            value = value * 8 + digit;
                            chars.next();
                        }
                        None => break,
                    }
                }
                bytes.push(value as u8);
            }
            Some(other) => {
                let mut buf = [0; 4];
                bytes.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
            }
            None => bytes.push(b'\\'),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A header's name without its `a/` or `b/` side.
fn header_name(raw: &str) -> Option<String> {
    let name = unquote(raw.trim_end_matches('\r'));
    if name == "/dev/null" {
        return None;
    }
    Some(
        name.strip_prefix("a/")
            .or_else(|| name.strip_prefix("b/"))
            .unwrap_or(&name)
            .to_owned(),
    )
}

/// The two names of a `diff --git` line, quoted or not.
fn git_names(rest: &str) -> Option<(String, String)> {
    let quoted_end = |s: &str| {
        let mut escaped = false;
        for (i, c) in s.char_indices().skip(1) {
            match c {
                '\\' if !escaped => escaped = true,
                '"' if !escaped => return Some(i + 1),
                _ => escaped = false,
            }
        }
        None
    };
    let (old, new) = if rest.starts_with('"') {
        let end = quoted_end(rest)?;
        (&rest[..end], rest[end..].trim_start())
    } else {
        split_git_names(rest)?
    };
    Some((header_name(old)?, header_name(new)?))
}

fn hunk_counts(header: &str) -> Option<(u64, u64)> {
    let body = header.strip_prefix("@@ ")?;
    let mut parts = body.split_whitespace();
    let count = |s: &str| s.split_once(',').map_or(Some(1), |(_, n)| n.parse().ok());
    let old = count(parts.next()?.strip_prefix('-')?)?;
    let new = count(parts.next()?.strip_prefix('+')?)?;
    Some((old, new))
}

/// `parsePatchFiles`' files: each starts at `diff --git`, at `Index:`, or at a `---`/`+++`
/// pair outside a hunk, and a hunk lasts for the lines its header counts.
pub fn parse_patch(patch: &str) -> Vec<PatchFile> {
    let lines: Vec<&str> = patch.split('\n').collect();
    let mut files: Vec<PatchFile> = Vec::new();
    let mut current: Option<PatchFile> = None;
    // Lines of the hunk under way still to come, old side and new side.
    let mut left = (0u64, 0u64);
    let mut headers_seen = false;
    let mut i = 0;
    let finish = |current: &mut Option<PatchFile>, files: &mut Vec<PatchFile>| {
        if let Some(file) = current.take() {
            files.push(file);
        }
    };
    while i < lines.len() {
        let line = lines[i];
        let in_hunk = left.0 > 0 || left.1 > 0;
        if in_hunk {
            if let Some(file) = current.as_mut() {
                match line.as_bytes().first() {
                    Some(b'+') => {
                        file.additions += 1;
                        left.1 = left.1.saturating_sub(1);
                    }
                    Some(b'-') => {
                        file.deletions += 1;
                        left.0 = left.0.saturating_sub(1);
                    }
                    Some(b'\\') => {}
                    _ => {
                        left.0 = left.0.saturating_sub(1);
                        left.1 = left.1.saturating_sub(1);
                    }
                }
                file.body.push_str(line);
                file.body.push('\n');
            }
            i += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            finish(&mut current, &mut files);
            let (prev, path) = git_names(rest).unwrap_or_default();
            current = Some(PatchFile {
                change: if prev != path { Change::Renamed } else { Change::Modified },
                prev: (prev != path).then_some(prev),
                path,
                ..Default::default()
            });
            headers_seen = false;
        } else if line.starts_with("Index: ") {
            finish(&mut current, &mut files);
            current = Some(PatchFile::default());
            headers_seen = false;
        } else if let Some(old) = line.strip_prefix("--- ")
            && let Some(new) = lines.get(i + 1).and_then(|l| l.strip_prefix("+++ "))
        {
            if headers_seen || current.as_ref().is_none_or(|f| f.hunks > 0) {
                finish(&mut current, &mut files);
                current = Some(PatchFile::default());
            }
            let file = current.get_or_insert_with(PatchFile::default);
            let (old, new) = (header_name(old), header_name(new));
            match (&old, &new) {
                (None, Some(_)) => file.change = Change::Added,
                (Some(_), None) => file.change = Change::Deleted,
                (Some(o), Some(n)) if o != n => file.change = Change::Renamed,
                _ => {}
            }
            if let Some(path) = new.clone().or_else(|| old.clone()) {
                file.path = path;
            }
            file.prev = old.filter(|o| new.as_ref().is_some_and(|n| n != o));
            headers_seen = true;
            i += 2;
            continue;
        } else if line.starts_with("@@ ") && current.is_some() {
            if let Some(file) = current.as_mut() {
                file.hunks += 1;
                file.body.push_str(line);
                file.body.push('\n');
            }
            left = hunk_counts(line).unwrap_or((0, 0));
        } else if let Some(file) = current.as_mut() {
            if line.starts_with("new file mode") {
                file.change = Change::Added;
            } else if line.starts_with("deleted file mode") {
                file.change = Change::Deleted;
            }
        }
        i += 1;
    }
    finish(&mut current, &mut files);
    files.retain(|f| !f.path.is_empty());
    files
}

impl DiffPreview {
    /// A preview of a patch's files, each with its own hunks.
    pub fn from_files(files: Vec<PatchFile>, truncated: bool) -> Self {
        Self {
            files: files
                .iter()
                .map(|f| FileStat {
                    path: f.path.clone(),
                    additions: f.additions,
                    deletions: f.deletions,
                    change: f.change,
                })
                .collect(),
            patches: files.into_iter().map(|f| (f.path, f.body)).collect(),
            truncated,
            base_ref: None,
            head_ref: None,
            source: SourceInfo::default(),
        }
    }
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""))
}

fn change_field<'a>(change: Option<&'a Value>, key: &str) -> Option<&'a str> {
    change?.get(key)?.as_str()
}

/// `toolCallPatch`: a recorded patch, made whole when a provider kept only hunks or an added or
/// deleted file's contents.
fn tool_call_patch(diff: Option<&str>, file_name: &str, changes: &[Value]) -> Option<String> {
    let patch = diff.filter(|p| !p.is_empty())?;
    let change = changes.first();
    let operation = change_field(change, "operation");
    // OpenCode records a multi-file patch with an `Index:` line before each file.
    let open_code = changes.len() > 1 && patch.starts_with("Index: ");
    let raw_operation = !open_code && matches!(operation, Some("add" | "delete"));
    if patch.starts_with("diff --git ") || patch.starts_with("--- ") {
        if !raw_operation {
            return Some(patch.to_owned());
        }
        let parsed = parse_patch(patch);
        let whole = !parsed.is_empty()
            && parsed.iter().all(|file| {
                let path = file.path.replace('\\', "/");
                (file.hunks > 0 || changes.len() > 1)
                    && changes.iter().any(|recorded| {
                        let recorded_path = change_field(Some(recorded), "path").unwrap_or("").replace('\\', "/");
                        let sided = match change_field(Some(recorded), "operation") {
                            Some("add") => file.deletions == 0,
                            Some("delete") => file.additions == 0,
                            _ => true,
                        };
                        sided && (recorded_path == path || recorded_path.ends_with(&format!("/{path}")))
                    })
            });
        if whole {
            return Some(patch.to_owned());
        }
    }
    let mut patch = patch.to_owned();
    // Codex can record added or deleted file contents, or bare hunks, instead of a patch.
    if raw_operation || !patch.trim_start().starts_with("@@ ") {
        if !raw_operation {
            return Some(patch);
        }
        let final_newline = patch.ends_with('\n');
        let mut lines: Vec<&str> = patch.split('\n').collect();
        if final_newline {
            lines.pop();
        }
        let added = operation == Some("add");
        let range = format!("1,{}", lines.len());
        let mark = if added { "+" } else { "-" };
        let body: Vec<String> = lines.iter().map(|l| format!("{mark}{l}")).collect();
        patch = format!(
            "@@ -{} +{} @@\n{}\n{}",
            if added { "0,0" } else { &range },
            if added { &range } else { "0,0" },
            body.join("\n"),
            if final_newline { "" } else { "\\ No newline at end of file\n" }
        );
    }
    let old_path = change_field(change, "oldPath").unwrap_or(file_name);
    let new_path = change_field(change, "path").unwrap_or(file_name);
    let before = if operation == Some("add") { "/dev/null".to_owned() } else { json_string(&format!("a/{old_path}")) };
    let after = if operation == Some("delete") { "/dev/null".to_owned() } else { json_string(&format!("b/{new_path}")) };
    Some(format!(
        "diff --git {} {}\n--- {before}\n+++ {after}\n{}",
        json_string(&format!("a/{old_path}")),
        json_string(&format!("b/{new_path}")),
        patch.trim_start()
    ))
}

/// Where a header name can start: after an optional quote and an optional `a/` or `b/`, the
/// longer tried first, as the web's `^("?(?:[ab]/)?)` backtracks.
fn leads(name: &str) -> Vec<usize> {
    let quote = usize::from(name.starts_with('"'));
    let sided = name[quote..].starts_with("a/") || name[quote..].starts_with("b/");
    if sided { vec![quote + 2, quote] } else { vec![quote] }
}

/// The name without the root's segments at its start, each followed by separators: a POSIX
/// segment's backslash may be doubled (a quoted name escapes it), Windows compares without case.
fn strip_root(name: &str, segments: &[&str], windows: bool) -> Option<String> {
    'lead: for lead in leads(name) {
        let mut at = lead;
        for segment in segments {
            for c in segment.chars() {
                let next = name[at..].chars().next();
                let same = match next {
                    Some(n) if windows => n.to_lowercase().eq(c.to_lowercase()),
                    Some(n) => n == c,
                    None => false,
                };
                if !same {
                    continue 'lead;
                }
                at += next.map_or(0, char::len_utf8);
                if c == '\\' && name[at..].starts_with('\\') {
                    at += 1;
                }
            }
            let separators = name[at..].chars().take_while(|&c| c == '/' || (windows && c == '\\')).count();
            if separators == 0 {
                continue 'lead;
            }
            at += separators;
        }
        return Some(format!("{}{}", &name[..lead], &name[at..]));
    }
    None
}

/// `relativeHeaderPaths`: Claude records absolute paths, so names under the workspace become
/// relative to it. Only header lines, from a `diff --git` line to its first hunk, change.
fn relative_header_paths(patch: Option<String>, root: Option<&str>) -> Option<String> {
    let patch = patch?;
    let root = root.unwrap_or("");
    let windows = {
        let b = root.as_bytes();
        (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
            || root.starts_with("\\\\")
    };
    let split: Vec<&str> = if windows { root.split(['\\', '/']).collect() } else { root.split('/').collect() };
    // Runs of separators split once, and a root starting with one keeps it as an empty segment.
    let mut segments: Vec<&str> = split.iter().copied().filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return Some(patch);
    }
    if split.first() == Some(&"") {
        segments.insert(0, "");
    }
    let relative = |name: &str| strip_root(name, &segments, windows).unwrap_or_else(|| name.to_owned());
    let mut in_header = true;
    let lines: Vec<String> = patch
        .split('\n')
        .map(|line| {
            if let Some(rest) = line.strip_prefix("diff --git ") {
                in_header = true;
                return match split_git_names(rest) {
                    Some((old, new)) => format!("diff --git {} {}", relative(old), relative(new)),
                    None => line.to_owned(),
                };
            }
            if line.starts_with("@@") {
                in_header = false;
            }
            if in_header {
                for marker in ["---", "+++"] {
                    if let Some(rest) = line.strip_prefix(marker) {
                        let space = rest.len() - rest.trim_start().len();
                        if space > 0 && space < rest.len() {
                            return format!("{marker}{}{}", &rest[..space], relative(&rest[space..]));
                        }
                    }
                }
            }
            line.to_owned()
        })
        .collect();
    Some(lines.join("\n"))
}

/// The raw names of a `diff --git` line, split as Pierre's parser does: the first ` b/` or
/// ` "b/` that leaves a whole second name.
fn split_git_names(rest: &str) -> Option<(&str, &str)> {
    if rest.starts_with("\"a/") {
        let mut escaped = false;
        for (i, c) in rest.char_indices().skip(1) {
            match c {
                '\\' if !escaped => escaped = true,
                '"' if !escaped => {
                    let new = rest.get(i + 2..)?;
                    return (rest.as_bytes().get(i + 1) == Some(&b' ')).then_some((&rest[..=i], new));
                }
                _ => escaped = false,
            }
        }
        return None;
    }
    if !rest.starts_with("a/") || rest.len() < 3 {
        return None;
    }
    let at = [rest[3..].find(" b/"), rest[3..].find(" \"b/").filter(|&at| rest.ends_with('"') && at + 3 < rest.len())]
        .into_iter()
        .flatten()
        .min()?
        + 3;
    Some((&rest[..at], &rest[at + 1..]))
}

/// `structuredPatch` with three lines of context, as `formatPatch` writes it with file headers
/// only; `None` past the edit length the web gives up at.
fn structured_patch(old_name: &str, new_name: &str, before: &str, after: &str) -> Option<String> {
    use similar::{DiffOp, TextDiff};
    let diff = TextDiff::from_lines(before, after);
    let edits: usize = diff
        .ops()
        .iter()
        .map(|op| match *op {
            DiffOp::Equal { .. } => 0,
            DiffOp::Delete { old_len, .. } => old_len,
            DiffOp::Insert { new_len, .. } => new_len,
            DiffOp::Replace { old_len, new_len, .. } => old_len + new_len,
        })
        .sum();
    if edits > MAX_EDIT_LENGTH {
        return None;
    }
    let mut unified = diff.unified_diff();
    unified.context_radius(3);
    let hunks: Vec<String> = unified.iter_hunks().map(|hunk| hunk.to_string()).collect();
    if hunks.is_empty() {
        return None;
    }
    let mut out = format!("--- {old_name}\n+++ {new_name}\n");
    for hunk in hunks {
        out.push_str(&hunk);
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    Some(out)
}

/// `toolCallDiff`: a `file_change` item's patch, named from `workspace_root`.
pub fn tool_call_diff(item: &Value, workspace_root: Option<&str>) -> ToolCallDiff {
    let text = |key: &str| item.get(key).and_then(Value::as_str);
    let changes: Vec<Value> = item.get("changes").and_then(Value::as_array).cloned().unwrap_or_default();
    let change = changes.first();
    let file_name = text("fileName").unwrap_or("");
    let (diff, diff_cut) = recorded_text(text("diffStr"));
    let operation = change_field(change, "operation");
    let empty = (diff.as_deref() == Some("")).then_some("");
    let (before, before_cut) = recorded_text(text("oldStr").or(if operation == Some("delete") { empty } else { None }));
    let (after, after_cut) = recorded_text(text("newStr").or(if operation == Some("add") { empty } else { None }));
    let truncated = diff_cut || before_cut || after_cut;
    let recorded = match (&before, &after) {
        (Some(before), Some(after))
            if diff.as_deref().is_none_or(|d| d.trim().is_empty())
                && !truncated
                && text("status") == Some("completed")
                && changes.len() <= 1
                && before != after =>
        {
            structured_patch(
                change_field(change, "oldPath").unwrap_or(file_name),
                change_field(change, "path").unwrap_or(file_name),
                before,
                after,
            )
        }
        _ => None,
    };
    let patch = recorded.or_else(|| tool_call_patch(diff.as_deref(), file_name, &changes));
    let content = if patch.as_deref().is_some_and(|p| !p.trim().is_empty()) {
        Vec::new()
    } else {
        [("Recorded content before", before), ("Recorded content after", after)]
            .into_iter()
            .filter_map(|(label, text)| Some((label.to_owned(), text?)))
            .collect()
    };
    ToolCallDiff {
        patch: relative_header_paths(patch, workspace_root),
        content,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn paths(patch: Option<&str>) -> Vec<String> {
        parse_patch(patch.unwrap_or("")).into_iter().map(|f| f.path).collect()
    }

    fn file(patch: Option<&str>) -> PatchFile {
        parse_patch(patch.unwrap_or("")).into_iter().next().expect("a file")
    }

    #[test]
    fn builds_a_diff_from_the_before_and_after_of_a_completed_edit() {
        let diff = tool_call_diff(
            &json!({
                "fileName": "/workspace/src/file with spaces.ts",
                "oldStr": "  validateRetries();\n  return options;",
                "newStr": "  validateRetries();\n  validateAllowance();\n  return options;",
                "status": "completed",
            }),
            Some("/workspace"),
        );
        assert!(diff.content.is_empty());
        let parsed = file(diff.patch.as_deref());
        assert_eq!(parsed.path, "src/file with spaces.ts");
        assert_eq!((parsed.additions, parsed.deletions), (1, 0));
    }

    #[test]
    fn recorded_hunks_get_headers_with_renamed_paths() {
        for (changes, path) in [(json!(null), "old.ts"), (json!([{"operation": "update", "oldPath": "old.ts", "path": "new.ts"}]), "new.ts")] {
            let mut item = json!({"fileName": "old.ts", "diffStr": "@@ -1 +1 @@\n-before\n+after\n"});
            if !changes.is_null() {
                item["changes"] = changes;
            }
            let parsed = file(tool_call_diff(&item, None).patch.as_deref());
            assert_eq!(parsed.path, path);
            assert!(parsed.body.contains("+after") && parsed.body.contains("-before"));
        }
    }

    #[test]
    fn added_and_deleted_file_contents_become_a_file_diff() {
        for operation in ["add", "delete"] {
            for (content, ending) in [
                ("first\nsecond", ""),
                ("@@ -0,0 +1 @@\n+content", "\n"),
                ("first\nsecond", "\n"),
                ("--- notes\nsecond", "\n"),
                ("--- a/embedded.ts\n+++ b/embedded.ts\n@@ -1 +1 @@\n-before\n+after", "\n"),
            ] {
                let recorded = format!("{content}{ending}");
                let diff = tool_call_diff(
                    &json!({"fileName": "file with spaces.ts", "diffStr": recorded, "changes": [{"operation": operation, "path": "file with spaces.ts"}]}),
                    None,
                );
                let parsed = file(diff.patch.as_deref());
                assert_eq!(parsed.path, "file with spaces.ts", "{operation} {content:?}");
                let lines = content.split('\n').count() as u64;
                let (added, deleted) = if operation == "add" { (lines, 0) } else { (0, lines) };
                assert_eq!((parsed.additions, parsed.deletions), (added, deleted), "{operation} {content:?}");
            }
        }
    }

    #[test]
    fn content_only_writes_stay_out_of_the_patch() {
        for (operation, label) in [("add", "Recorded content after"), ("delete", "Recorded content before")] {
            let diff = tool_call_diff(&json!({"fileName": "empty.ts", "diffStr": "", "changes": [{"operation": operation, "path": "empty.ts"}]}), None);
            assert_eq!(diff.content, [(label.to_owned(), String::new())]);
        }
        for status in ["running", "cancelled", "failed"] {
            let diff = tool_call_diff(&json!({"fileName": "a.ts", "oldStr": "before", "newStr": "", "status": status}), None);
            assert_eq!(
                diff,
                ToolCallDiff {
                    patch: None,
                    content: vec![("Recorded content before".into(), "before".into()), ("Recorded content after".into(), String::new())],
                    truncated: false,
                }
            );
        }
        let after = tool_call_diff(&json!({"fileName": "a.ts", "newStr": "after"}), None);
        assert_eq!(after.content, [("Recorded content after".to_owned(), "after".to_owned())]);
    }

    #[test]
    fn transport_truncation_markers_come_off() {
        let diff = tool_call_diff(
            &json!({"fileName": "a.ts", "diffStr": format!("first\nsecond{TRANSPORT_SUFFIX}"), "changes": [{"operation": "add", "path": "a.ts"}]}),
            None,
        );
        assert!(diff.truncated);
        assert!(!diff.patch.as_deref().unwrap_or("").contains("output truncated"));
        assert_eq!(paths(diff.patch.as_deref()), ["a.ts"]);
        let cut = tool_call_diff(&json!({"fileName": "a.ts", "oldStr": format!("before{TRANSPORT_SUFFIX}"), "newStr": "after"}), None);
        assert_eq!(cut.patch, None);
        assert!(cut.truncated);
        assert_eq!(cut.content[0].1, "before");
    }

    #[test]
    fn files_under_the_workspace_are_named_relative_to_it_in_headers_only() {
        let root = "/Users/me/project";
        let claude = format!("--- {root}/docs/plan.md\n+++ {root}/docs/plan.md\n@@ -2 +2 @@\n-- {root}/x\n++ {root}/y\n");
        let patch = tool_call_diff(&json!({"fileName": format!("{root}/docs/plan.md"), "diffStr": claude}), Some(root)).patch;
        assert_eq!(paths(patch.as_deref()), ["docs/plan.md"]);
        assert!(patch.unwrap().contains(&format!("\n-- {root}/x\n++ {root}/y\n")));
        let hunk = "@@ -1 +1 @@\n-x\n+y\n";
        let synthesized = tool_call_diff(&json!({"fileName": format!("{root}/src/a.ts"), "diffStr": hunk}), Some(&format!("{root}/"))).patch;
        assert_eq!(paths(synthesized.as_deref()), ["src/a.ts"]);
        let outside = tool_call_diff(&json!({"fileName": "/elsewhere/b.ts", "diffStr": hunk}), Some(root)).patch;
        assert_eq!(paths(outside.as_deref()), ["/elsewhere/b.ts"]);
        for (name, workspace) in [("repo/src/a.ts", "/repo"), ("/repo/back/slash/a.ts", "/repo/back\\slash")] {
            let diff = format!("--- {name}\n+++ {name}\n{hunk}");
            assert_eq!(tool_call_diff(&json!({"fileName": name, "diffStr": diff}), Some(workspace)).patch.as_deref(), Some(diff.as_str()));
        }
        let backslash = tool_call_diff(&json!({"fileName": "/repo/back\\slash/a.ts", "diffStr": hunk}), Some("/repo/back\\slash")).patch;
        assert_eq!(paths(backslash.as_deref()), ["a.ts"]);
        let two = [
            format!("diff --git a/{root}/a.ts b/{root}/a.ts"),
            format!("--- a/{root}/a.ts"),
            format!("+++ b/{root}/a.ts"),
            hunk.trim_end().to_owned(),
            format!("diff --git a/backup{root}/b.ts b/backup{root}/b.ts"),
            format!("--- a/backup{root}/b.ts"),
            format!("+++ b/backup{root}/b.ts"),
            hunk.to_owned(),
        ]
        .join("\n");
        let both = tool_call_diff(&json!({"fileName": format!("{root}/a.ts"), "diffStr": two}), Some(root)).patch;
        assert_eq!(paths(both.as_deref()), ["a.ts".to_owned(), format!("backup{root}/b.ts")]);
        let spaced = tool_call_diff(&json!({"fileName": format!("{root}/docs {root}/a.md"), "diffStr": hunk}), Some(root)).patch;
        assert_eq!(paths(spaced.as_deref()), [format!("docs {root}/a.md")]);
        let windows = tool_call_diff(&json!({"fileName": "C:\\repo\\src\\a.ts", "diffStr": hunk}), Some("c:\\repo")).patch;
        assert_eq!(paths(windows.as_deref()), ["src\\a.ts"]);
    }

    #[test]
    fn a_quoted_name_keeps_its_tab() {
        let diff = "--- /dev/null\n+++ \"/w/name\\tpart.txt\"\n@@ -0,0 +1,1 @@\n+hello\n";
        let parsed = file(tool_call_diff(&json!({"fileName": "/w/name\tpart.txt", "diffStr": diff}), Some("/w")).patch.as_deref());
        assert_eq!(parsed.path, "name\tpart.txt");
        assert_eq!((parsed.additions, parsed.deletions, parsed.change), (1, 0, Change::Added));
    }

    #[test]
    fn a_multi_file_patch_starting_with_an_empty_file_stays_whole() {
        let diff = [
            "diff --git \"a/empty.ts\" \"b/empty.ts\"",
            "--- /dev/null",
            "+++ \"b/empty.ts\"",
            "diff --git \"a/c.ts\" \"b/c.ts\"",
            "--- \"a/c.ts\"",
            "+++ \"b/c.ts\"",
            "@@ -1 +1 @@",
            "-before",
            "+after",
            "diff --git \"a/gone.ts\" \"b/gone.ts\"",
            "--- \"a/gone.ts\"",
            "+++ /dev/null",
            "",
        ]
        .join("\n");
        let item = json!({"fileName": "empty.ts", "diffStr": diff, "changes": [
            {"operation": "add", "path": "empty.ts"}, {"operation": "update", "path": "c.ts"}, {"operation": "delete", "path": "gone.ts"},
        ]});
        assert_eq!(tool_call_diff(&item, None).patch.as_deref(), Some(diff.as_str()));
        assert_eq!(paths(Some(&diff)), ["empty.ts", "c.ts", "gone.ts"]);
    }

    #[test]
    fn open_code_patches_stay_whole_but_a_lone_added_file_is_wrapped() {
        let file = |path: &str, hunk: &str| format!("Index: {path}\n{}\n--- {path}\n+++ {path}\n{hunk}\n", "=".repeat(67));
        let added = file("/w/new.txt", "@@ -0,0 +1,1 @@\n+new\n");
        let two = format!("{added}{}", file("/w/empty.txt", ""));
        let item = json!({"fileName": "/w/new.txt", "diffStr": two, "changes": [{"operation": "add", "path": "/w/new.txt"}, {"operation": "add", "path": "/w/empty.txt"}]});
        assert_eq!(tool_call_diff(&item, None).patch.as_deref(), Some(two.as_str()));
        let lone = json!({"fileName": "/w/new.txt", "diffStr": added, "changes": [{"operation": "add", "path": "/w/new.txt"}]});
        assert!(tool_call_diff(&lone, None).patch.unwrap().contains("+Index: /w/new.txt\n"));
    }

    #[test]
    fn complete_patches_and_unsupported_output_are_kept() {
        for operation in ["add", "delete"] {
            let add = operation == "add";
            let diff = [
                "diff --git a/a.ts b/a.ts",
                if add { "--- /dev/null" } else { "--- a/a.ts" },
                if add { "+++ b/a.ts" } else { "+++ /dev/null" },
                if add { "@@ -0,0 +1 @@" } else { "@@ -1 +0,0 @@" },
                if add { "+content" } else { "-content" },
                "",
            ]
            .join("\n");
            let item = json!({"fileName": "a.ts", "diffStr": diff, "changes": [{"operation": operation, "path": "a.ts"}]});
            assert_eq!(tool_call_diff(&item, None).patch.as_deref(), Some(diff.as_str()));
        }
        for diff in [None, Some(""), Some("provider output"), Some("--- a/a.ts\n+++ b/a.ts\n@@ -1 +1 @@\n-a\n+b\n")] {
            let mut item = json!({"fileName": "a.ts"});
            if let Some(diff) = diff {
                item["diffStr"] = json!(diff);
            }
            let expected = diff.filter(|d| !d.is_empty());
            assert_eq!(tool_call_diff(&item, None).patch.as_deref(), expected);
        }
    }
}
