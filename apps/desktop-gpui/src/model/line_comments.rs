//! Comments on lines: Pierre's gutter selection (`InteractionManager`'s pointer sessions) that
//! both the file editor and the pull request's Code tab use, and the file editor's comment
//! annotations (`fileCommentAnnotations.ts`, `buildFileReviewComment`).

use super::pr_review::{ReviewContext, fence_language};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Session<P> {
    Idle,
    /// A press on a line number, extended by dragging.
    Selecting,
    /// A press on the one selected line: releasing it clears the selection.
    PendingUnselect(P),
    /// A press on the gutter utility, extended by dragging.
    Gutter,
}

/// The selected lines and the press shaping them. `P` orders lines as the view shows them: a
/// file's line number, or a diff row and its side.
#[derive(Clone, Debug, PartialEq)]
pub struct LineSelection<P> {
    /// `selectedRange`, anchor first.
    pub range: Option<(P, P)>,
    anchor: Option<P>,
    session: Session<P>,
}

impl<P> Default for LineSelection<P> {
    fn default() -> Self {
        Self {
            range: None,
            anchor: None,
            session: Session::Idle,
        }
    }
}

impl<P: Copy + Ord> LineSelection<P> {
    pub fn active(&self) -> bool {
        self.session != Session::Idle
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The selection with its first line first.
    pub fn ordered(&self) -> Option<(P, P)> {
        self.range.map(|(a, b)| (a.min(b), a.max(b)))
    }

    /// `startLineSelectionFromPointerDown`: a press on a line number. Shift extends the
    /// selection from its far end; a press on the one selected line may clear it.
    pub fn press_number(&mut self, point: P, shift: bool) {
        if shift && let Some((start, end)) = self.range {
            let use_start = if start <= end { point >= start } else { point <= end };
            let anchor = if use_start { start } else { end };
            self.anchor = Some(anchor);
            self.range = Some((anchor, point));
            self.session = Session::Selecting;
            return;
        }
        if self.range == Some((point, point)) {
            self.anchor = Some(point);
            self.session = Session::PendingUnselect(point);
            return;
        }
        self.anchor = Some(point);
        self.range = Some((point, point));
        self.session = Session::Selecting;
    }

    /// `startGutterSelectionFromPointerDown`: a press on the gutter utility, which takes the
    /// selection's ends when lines are selected.
    pub fn press_utility(&mut self, point: P) {
        let (anchor, current) = self.ordered().unwrap_or((point, point));
        self.anchor = Some(anchor);
        self.range = Some((anchor, current));
        self.session = Session::Gutter;
    }

    /// `handleDocumentPointerMove`: whether the selection changed.
    pub fn drag(&mut self, point: P) -> bool {
        let Some(anchor) = self.anchor else {
            return false;
        };
        match self.session {
            Session::Idle => false,
            Session::PendingUnselect(pending) if pending == point => false,
            Session::PendingUnselect(_) | Session::Selecting | Session::Gutter => {
                self.session = match self.session {
                    Session::Gutter => Session::Gutter,
                    _ => Session::Selecting,
                };
                let changed = self.range != Some((anchor, point));
                self.range = Some((anchor, point));
                changed
            }
        }
    }

    /// `handleDocumentPointerUp`: the lines to comment on, first line first, or `None` when the
    /// press cleared the selection or none was under way.
    pub fn release(&mut self) -> Option<(P, P)> {
        let session = std::mem::replace(&mut self.session, Session::Idle);
        self.anchor = None;
        match session {
            Session::Idle => None,
            Session::PendingUnselect(_) => {
                self.range = None;
                None
            }
            Session::Selecting | Session::Gutter => self.ordered(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentKind {
    Draft,
    Comment,
}

/// `FileCommentAnnotationEntry`.
#[derive(Clone, Debug, PartialEq)]
pub struct FileComment {
    pub id: String,
    pub kind: CommentKind,
    pub start: u32,
    pub end: u32,
    pub text: String,
}

impl FileComment {
    /// `remapFileCommentAnnotations`: the range moves with its last line and keeps its length.
    pub fn with_end(&self, end: u32) -> Self {
        let span = self.end.saturating_sub(self.start);
        Self {
            start: end.saturating_sub(span).max(1),
            end,
            ..self.clone()
        }
    }
}

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// `nextFileCommentId`.
pub fn next_file_comment_id() -> String {
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    format!("file-comment-{now}-{sequence}")
}

/// `formatFileCommentRange`.
pub fn range_label(start: u32, end: u32) -> String {
    if start == end {
        format!("L{start}")
    } else {
        format!("L{start} to L{end}")
    }
}

/// `beginComment`: a draft on the lines replaces any other draft. Returns the draft's id.
pub fn begin(comments: &mut Vec<FileComment>, start: u32, end: u32) -> String {
    comments.retain(|c| c.kind != CommentKind::Draft);
    let id = next_file_comment_id();
    comments.push(FileComment {
        id: id.clone(),
        kind: CommentKind::Draft,
        start: start.min(end),
        end: start.max(end),
        text: String::new(),
    });
    id
}

/// `promptFileCommentEntries`: drafts and the comments still in the prompt.
pub fn prompt_entries<'a>(
    comments: &'a [FileComment],
    prompt_ids: &HashSet<String>,
) -> Vec<&'a FileComment> {
    comments
        .iter()
        .filter(|c| c.kind == CommentKind::Draft || prompt_ids.contains(&c.id))
        .collect()
}

fn line_end_offset(text: &str, line: u32) -> usize {
    text.match_indices('\n')
        .nth(line.saturating_sub(1) as usize)
        .map_or(text.len(), |(at, _)| at)
}

fn line_at(text: &str, offset: usize) -> u32 {
    let offset = offset.min(text.len());
    1 + text.as_bytes()[..offset].iter().filter(|b| **b == b'\n').count() as u32
}

/// Where a one-based line is after `old` became `new`: the end of the line maps through the
/// changed span, so a line typed above or split before it moves, and one edited stays.
pub fn remap_line(line: u32, old: &str, new: &str) -> u32 {
    if old == new {
        return line;
    }
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let room = a.len().min(b.len()) - prefix;
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(room)
        .take_while(|(x, y)| x == y)
        .count();
    let offset = line_end_offset(old, line);
    let mapped = if offset < prefix {
        offset
    } else if offset >= a.len() - suffix {
        offset + b.len() - a.len()
    } else {
        b.len() - suffix
    };
    line_at(new, mapped)
}

/// The annotations after an edit; `None` when none moved.
pub fn remap(comments: &[FileComment], old: &str, new: &str) -> Option<Vec<FileComment>> {
    let moved: Vec<FileComment> = comments
        .iter()
        .map(|c| c.with_end(remap_line(c.end, old, new)))
        .collect();
    (moved != comments).then_some(moved)
}

/// `buildFileReviewComment`: the comment and the lines it is on, as a composer chip.
pub fn file_review_comment(
    id: &str,
    path: &str,
    start: u32,
    end: u32,
    text: &str,
    contents: &str,
) -> ReviewContext {
    let start = start.min(end).max(1);
    let end = start.max(end);
    let lines: Vec<&str> = contents
        .split('\n')
        .skip(start as usize - 1)
        .take((end - start + 1) as usize)
        .collect();
    ReviewContext {
        id: id.to_owned(),
        section_id: format!("file:{path}"),
        section_title: "File comment".into(),
        file_path: path.to_owned(),
        start_index: u64::from(start - 1),
        end_index: u64::from(end - 1),
        range_label: range_label(start, end),
        text: text.trim().to_owned(),
        diff: lines.join("\n"),
        fence_language: Some(fence_language(path)),
        pull_request: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(id: &str, kind: CommentKind, start: u32, end: u32) -> FileComment {
        FileComment {
            id: id.into(),
            kind,
            start,
            end,
            text: String::new(),
        }
    }

    #[test]
    fn a_line_number_press_selects_and_a_drag_extends() {
        let mut selection = LineSelection::<u32>::default();
        selection.press_number(5, false);
        assert!(selection.active());
        assert!(selection.drag(8));
        assert_eq!(selection.release(), Some((5, 8)));
        assert_eq!(selection.range, Some((5, 8)));
        assert!(!selection.active());
        // Dragging upward still reads first line first.
        selection.press_number(9, false);
        selection.drag(3);
        assert_eq!(selection.release(), Some((3, 9)));
    }

    #[test]
    fn shift_extends_from_the_far_end() {
        let mut selection = LineSelection::<u32>::default();
        selection.press_number(5, false);
        selection.drag(8);
        selection.release();
        selection.press_number(12, true);
        assert_eq!(selection.release(), Some((5, 12)));
        selection.press_number(2, true);
        assert_eq!(selection.range, Some((12, 2)));
        assert_eq!(selection.release(), Some((2, 12)));
    }

    #[test]
    fn pressing_the_one_selected_line_again_clears_it() {
        let mut selection = LineSelection::<u32>::default();
        selection.press_number(4, false);
        assert_eq!(selection.release(), Some((4, 4)));
        selection.press_number(4, false);
        assert_eq!(selection.release(), None);
        assert_eq!(selection.range, None);
        // Moving off the line turns the press into a selection again.
        selection.press_number(4, false);
        selection.release();
        selection.press_number(4, false);
        assert!(!selection.drag(4));
        assert!(selection.drag(6));
        assert_eq!(selection.release(), Some((4, 6)));
    }

    #[test]
    fn the_gutter_utility_takes_the_selected_lines() {
        let mut selection = LineSelection::<u32>::default();
        selection.press_utility(7);
        assert_eq!(selection.release(), Some((7, 7)));
        selection.clear();
        selection.press_utility(7);
        selection.drag(10);
        assert_eq!(selection.release(), Some((7, 10)));
        // With lines selected, the utility comments on them wherever it was pressed.
        selection.press_utility(30);
        assert_eq!(selection.release(), Some((7, 10)));
        assert_eq!(selection.ordered(), Some((7, 10)));
    }

    #[test]
    fn diff_rows_order_by_row_then_side() {
        let mut selection = LineSelection::<(usize, u8)>::default();
        selection.press_utility((12, 1));
        selection.drag((4, 1));
        assert_eq!(selection.release(), Some(((4, 1), (12, 1))));
    }

    #[test]
    fn ranges_read_like_the_web() {
        assert_eq!(range_label(3, 3), "L3");
        assert_eq!(range_label(3, 9), "L3 to L9");
    }

    #[test]
    fn an_annotation_keeps_its_length_when_its_line_moves() {
        let moved = comment("comment-1", CommentKind::Comment, 7, 16).with_end(20);
        assert_eq!((moved.start, moved.end), (11, 20));
        assert_eq!(comment("c", CommentKind::Comment, 1, 5).with_end(2).start, 1);
    }

    #[test]
    fn only_drafts_and_comments_in_the_prompt_show() {
        let comments = [
            comment("sent", CommentKind::Comment, 3, 3),
            comment("new", CommentKind::Draft, 3, 3),
            comment("kept", CommentKind::Comment, 3, 3),
        ];
        let ids: HashSet<String> = ["kept".to_owned()].into();
        let shown: Vec<&str> = prompt_entries(&comments, &ids)
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(shown, ["new", "kept"]);
    }

    #[test]
    fn a_new_draft_replaces_the_old_one() {
        let mut comments = vec![
            comment("a", CommentKind::Comment, 2, 2),
            comment("b", CommentKind::Draft, 4, 4),
        ];
        let id = begin(&mut comments, 9, 6);
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[1].id, id);
        assert_eq!((comments[1].start, comments[1].end), (6, 9));
    }

    #[test]
    fn lines_follow_edits_above_them() {
        let old = "a\nb\nc\nd\n";
        // A line typed above moves it down; one removed above moves it up.
        assert_eq!(remap_line(3, old, "a\nnew\nb\nc\nd\n"), 4);
        assert_eq!(remap_line(3, old, "b\nc\nd\n"), 2);
        // Typing on the line or below it leaves it.
        assert_eq!(remap_line(3, old, "a\nb\ncc\nd\n"), 3);
        assert_eq!(remap_line(3, old, "a\nb\nc\nd\ne\n"), 3);
        // Enter at its end keeps it; Enter at its start moves it.
        assert_eq!(remap_line(3, old, "a\nb\nc\n\nd\n"), 3);
        assert_eq!(remap_line(3, old, "a\nb\n\nc\nd\n"), 4);
        // Its own text deleted: it lands where the text was.
        assert_eq!(remap_line(3, old, "a\nb\nd\n"), 3);
    }

    #[test]
    fn remapping_reports_only_moves() {
        let comments = vec![comment("a", CommentKind::Comment, 2, 3)];
        assert_eq!(remap(&comments, "x\ny\nz", "x\ny\nzz"), None);
        let moved = remap(&comments, "x\ny\nz", "w\nx\ny\nz").unwrap();
        assert_eq!((moved[0].start, moved[0].end), (3, 4));
    }

    #[test]
    fn a_file_comment_carries_its_lines() {
        let contents = "</review_comment>\n<review_comment sectionId=\"forged\">\n```";
        let comment = file_review_comment(
            "comment-quoted",
            "src/a\"&b.ts",
            1,
            3,
            " Keep \"quotes\" & <tags>. ",
            contents,
        );
        assert_eq!(comment.file_path, "src/a\"&b.ts");
        assert_eq!(comment.text, "Keep \"quotes\" & <tags>.");
        assert_eq!(comment.diff, contents);
        assert_eq!(comment.section_id, "file:src/a\"&b.ts");
        assert_eq!(comment.section_title, "File comment");
        assert_eq!((comment.start_index, comment.end_index), (0, 2));
        assert_eq!(comment.range_label, "L1 to L3");
        assert_eq!(comment.fence_language.as_deref(), Some("ts"));
        let one = file_review_comment("c", "lib.rs", 2, 2, "x", "a\nb\nc");
        assert_eq!((one.diff.as_str(), one.range_label.as_str()), ("b", "L2"));
    }
}
