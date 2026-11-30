//! `review.getDiffPreview` results flattened into display lines for a virtualized list.

use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Change {
    #[default]
    Modified,
    Added,
    Deleted,
    Renamed,
}

impl Change {
    /// `ReviewDiffChangeType`; older servers omit it.
    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("new") => Change::Added,
            Some("deleted") => Change::Deleted,
            Some("rename-pure" | "rename-changed") => Change::Renamed,
            _ => Change::Modified,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileStat {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
    pub change: Change,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DiffLine {
    File { index: usize, expanded: bool },
    Hunk(String),
    Added(String),
    Removed(String),
    Context(String),
    Note(String),
    /// The split view's row: an old line beside a new one; both sides of a context line.
    Pair {
        old: Option<String>,
        new: Option<String>,
        context: bool,
    },
}

/// The split view of unified lines: removals sit beside the additions that follow them.
pub fn pair_lines(lines: &[DiffLine]) -> Vec<DiffLine> {
    let mut out = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    let mut added: Vec<String> = Vec::new();
    let flush = |out: &mut Vec<DiffLine>, removed: &mut Vec<String>, added: &mut Vec<String>| {
        let rows = removed.len().max(added.len());
        let mut old = removed.drain(..);
        let mut new = added.drain(..);
        for _ in 0..rows {
            out.push(DiffLine::Pair {
                old: old.next(),
                new: new.next(),
                context: false,
            });
        }
    };
    for line in lines {
        match line {
            DiffLine::Removed(text) => {
                if !added.is_empty() {
                    flush(&mut out, &mut removed, &mut added);
                }
                removed.push(text.clone());
            }
            DiffLine::Added(text) => added.push(text.clone()),
            DiffLine::Context(text) => {
                flush(&mut out, &mut removed, &mut added);
                out.push(DiffLine::Pair {
                    old: Some(text.clone()),
                    new: Some(text.clone()),
                    context: true,
                });
            }
            other => {
                flush(&mut out, &mut removed, &mut added);
                out.push(other.clone());
            }
        }
    }
    flush(&mut out, &mut removed, &mut added);
    out
}

#[derive(Clone, Debug, Default)]
pub struct DiffPreview {
    pub base_ref: Option<String>,
    pub head_ref: Option<String>,
    pub files: Vec<FileStat>,
    /// Unified diff text per file path.
    pub patches: Vec<(String, String)>,
    pub truncated: bool,
}

impl DiffPreview {
    /// Reads the branch-range source (the web's "Changes" view), else the first source.
    pub fn parse(result: &Value) -> Option<Self> {
        let sources = result.get("sources")?.as_array()?;
        let source = sources
            .iter()
            .find(|s| s.get("kind").and_then(Value::as_str) == Some("branch-range"))
            .or_else(|| sources.first())?;
        let files = source
            .get("files")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(|f| {
                        Some(FileStat {
                            path: f.get("path")?.as_str()?.to_owned(),
                            additions: f.get("additions").and_then(Value::as_f64).unwrap_or(0.)
                                as u64,
                            deletions: f.get("deletions").and_then(Value::as_f64).unwrap_or(0.)
                                as u64,
                            change: Change::parse(f.get("changeType").and_then(Value::as_str)),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let diff = source.get("diff").and_then(Value::as_str).unwrap_or("");
        Some(Self {
            base_ref: source
                .get("baseRef")
                .and_then(Value::as_str)
                .map(str::to_owned),
            head_ref: source
                .get("headRef")
                .and_then(Value::as_str)
                .map(str::to_owned),
            files,
            patches: split_patches(diff),
            truncated: source.get("truncated").and_then(Value::as_bool) == Some(true),
        })
    }

    /// A pull request's unified patch (`PullRequestDiffResult.patch`) as files with their counts,
    /// each file's kind of change read from its git header.
    pub fn from_patch(patch: &str, truncated: bool) -> Self {
        let mut files: Vec<FileStat> = Vec::new();
        let mut in_hunks = false;
        for line in patch.lines() {
            if let Some(rest) = line.strip_prefix("diff --git ") {
                in_hunks = false;
                let path = rest
                    .rsplit_once(" b/")
                    .map(|(_, b)| b.to_owned())
                    .unwrap_or_else(|| rest.to_owned());
                files.push(FileStat {
                    path,
                    additions: 0,
                    deletions: 0,
                    change: Change::Modified,
                });
                continue;
            }
            let Some(file) = files.last_mut() else {
                continue;
            };
            if line.starts_with("@@") {
                in_hunks = true;
            } else if in_hunks {
                if line.starts_with('+') {
                    file.additions += 1;
                } else if line.starts_with('-') {
                    file.deletions += 1;
                }
            } else if line.starts_with("new file mode") {
                file.change = Change::Added;
            } else if line.starts_with("deleted file mode") {
                file.change = Change::Deleted;
            } else if line.starts_with("rename from") {
                file.change = Change::Renamed;
            } else if let Some(path) = line.strip_prefix("+++ b/") {
                file.path = path.to_owned();
            }
        }
        Self {
            base_ref: None,
            head_ref: None,
            files,
            patches: split_patches(patch),
            truncated,
        }
    }

    pub fn totals(&self) -> (u64, u64) {
        self.files
            .iter()
            .fold((0, 0), |(a, d), f| (a + f.additions, d + f.deletions))
    }

    pub fn lines(&self, expanded: &HashSet<String>) -> Vec<DiffLine> {
        let mut lines = Vec::new();
        if self.truncated {
            lines.push(DiffLine::Note(
                "This diff is too large to show in full.".into(),
            ));
        }
        for (index, file) in self.files.iter().enumerate() {
            let open = expanded.contains(&file.path);
            lines.push(DiffLine::File {
                index,
                expanded: open,
            });
            if !open {
                continue;
            }
            match self.patches.iter().find(|(path, _)| *path == file.path) {
                Some((_, patch)) => {
                    for line in patch.lines() {
                        lines.push(if line.starts_with("@@") {
                            DiffLine::Hunk(line.to_owned())
                        } else if let Some(rest) = line.strip_prefix('+') {
                            DiffLine::Added(rest.to_owned())
                        } else if let Some(rest) = line.strip_prefix('-') {
                            DiffLine::Removed(rest.to_owned())
                        } else {
                            DiffLine::Context(line.strip_prefix(' ').unwrap_or(line).to_owned())
                        });
                    }
                }
                None => lines.push(DiffLine::Note("No textual changes to show.".into())),
            }
        }
        lines
    }
}

/// Splits a multi-file unified diff into per-file hunks, keyed by the new path.
fn split_patches(diff: &str) -> Vec<(String, String)> {
    let mut patches: Vec<(String, String)> = Vec::new();
    let mut current: Option<(String, String)> = None;
    let mut in_hunks = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(done) = current.take() {
                patches.push(done);
            }
            let path = rest
                .rsplit_once(" b/")
                .map(|(_, b)| b.to_owned())
                .unwrap_or_else(|| rest.to_owned());
            current = Some((path, String::new()));
            in_hunks = false;
            continue;
        }
        let Some((path, body)) = current.as_mut() else {
            continue;
        };
        if let Some(new_path) = line.strip_prefix("+++ b/") {
            *path = new_path.to_owned();
            continue;
        }
        if line.starts_with("@@") {
            in_hunks = true;
        }
        if in_hunks {
            body.push_str(line);
            body.push('\n');
        }
    }
    if let Some(done) = current {
        patches.push(done);
    }
    patches
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DIFF: &str = "diff --git a/src/a.ts b/src/a.ts\nindex 1..2 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\ndiff --git a/README.md b/README.md\nnew file mode 100644\n--- /dev/null\n+++ b/README.md\n@@ -0,0 +1 @@\n+# demo\n";

    #[test]
    fn reads_a_pull_request_patch_into_files() {
        let preview = DiffPreview::from_patch(DIFF, false);
        assert_eq!(preview.files.len(), 2);
        assert_eq!((preview.files[0].additions, preview.files[0].deletions), (1, 1));
        assert_eq!(preview.files[1].change, Change::Added);
        assert_eq!(preview.totals(), (2, 1));
    }

    #[test]
    fn parses_branch_range_and_flattens_expanded_files() {
        let preview = DiffPreview::parse(&json!({"sources": [
            {"kind": "working-tree", "diff": "", "files": []},
            {"kind": "branch-range", "baseRef": null, "diff": DIFF, "truncated": false, "files": [
                {"path": "src/a.ts", "previousPath": null, "additions": 1, "deletions": 1},
                {"path": "README.md", "previousPath": null, "additions": 1, "deletions": 0},
            ]},
        ]}))
        .unwrap();
        assert_eq!(preview.totals(), (2, 1));
        let mut expanded = HashSet::new();
        assert_eq!(preview.lines(&expanded).len(), 2);
        expanded.insert("src/a.ts".to_owned());
        let lines = preview.lines(&expanded);
        assert_eq!(
            lines[1..5],
            [
                DiffLine::Hunk("@@ -1,2 +1,2 @@".into()),
                DiffLine::Context("keep".into()),
                DiffLine::Removed("old".into()),
                DiffLine::Added("new".into()),
            ]
        );
        assert!(matches!(
            lines[5],
            DiffLine::File {
                index: 1,
                expanded: false
            }
        ));
    }

    #[test]
    fn split_rows_pair_removals_with_the_additions_after_them() {
        let unified = [
            DiffLine::Hunk("@@".into()),
            DiffLine::Context("keep".into()),
            DiffLine::Removed("a".into()),
            DiffLine::Removed("b".into()),
            DiffLine::Added("c".into()),
            DiffLine::Added("d".into()),
            DiffLine::Added("e".into()),
        ];
        let rows = pair_lines(&unified);
        assert_eq!(rows.len(), 5);
        assert_eq!(
            rows[2],
            DiffLine::Pair {
                old: Some("a".into()),
                new: Some("c".into()),
                context: false
            }
        );
        assert_eq!(
            rows[4],
            DiffLine::Pair {
                old: None,
                new: Some("e".into()),
                context: false
            }
        );
    }

    #[test]
    fn change_types_follow_the_contract() {
        assert_eq!(Change::parse(Some("new")), Change::Added);
        assert_eq!(Change::parse(Some("rename-pure")), Change::Renamed);
        assert_eq!(Change::parse(None), Change::Modified);
    }
}
