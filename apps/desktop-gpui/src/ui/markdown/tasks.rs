//! Ticking a task list item edits its markdown (`packages/shared/src/markdownTaskEdits.ts`).

fn blank(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

/// `taskListMarkerOffset`: where the `[ ]` of the task item starting at `item_start` is, after
/// its bullet, or on the next line (past any blockquote prefix) when the bullet stands alone.
pub fn marker_offset(markdown: &str, item_start: usize) -> Option<usize> {
    let b = markdown.as_bytes();
    let skip_blank = |mut i: usize| {
        while b.get(i).copied().is_some_and(blank) {
            i += 1;
        }
        i
    };
    let mut i = skip_blank(item_start);
    match b.get(i)? {
        b'-' | b'+' | b'*' => i += 1,
        _ => {
            let digits = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == digits || !matches!(b.get(i), Some(b'.' | b')')) {
                return None;
            }
            i += 1;
        }
    }
    let gap = i;
    i = skip_blank(i);
    match b.get(i) {
        Some(b'\r' | b'\n') => {
            i += if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
            loop {
                let quoted = skip_blank(i);
                if b.get(quoted) != Some(&b'>') {
                    break;
                }
                i = quoted + 1;
            }
            i = skip_blank(i);
        }
        _ if i == gap => return None,
        _ => {}
    }
    (b.get(i) == Some(&b'[')
        && matches!(b.get(i + 1), Some(b' ' | b'x' | b'X'))
        && b.get(i + 2) == Some(&b']'))
    .then_some(i)
}

/// `setMarkdownTaskChecked`: the markdown with the marker at `offset` ticked or cleared; a stale
/// offset leaves it as it is.
pub fn set_checked(markdown: &str, offset: usize, checked: bool) -> String {
    let b = markdown.as_bytes();
    if b.get(offset) != Some(&b'[')
        || !matches!(b.get(offset + 1), Some(b' ' | b'x' | b'X'))
        || b.get(offset + 2) != Some(&b']')
    {
        return markdown.to_owned();
    }
    let mark = if checked { "x" } else { " " };
    format!("{}{mark}{}", &markdown[..offset + 1], &markdown[offset + 2..])
}

#[cfg(test)]
mod tests {
    use super::{marker_offset, set_checked};

    #[test]
    fn finds_the_marker_on_the_line_after_a_bare_bullet() {
        assert_eq!(marker_offset("-\n  [ ] Task", 0), Some(4));
        assert_eq!(marker_offset("-\r\n  [ ] Task", 0), Some(5));
        assert_eq!(marker_offset("-\r  [ ] Task", 0), Some(4));
        assert_eq!(marker_offset("> > 1.\n> >    [ ] Task", 4), Some(14));
        assert_eq!(marker_offset("- First\n- Second", 0), None);
        assert_eq!(marker_offset("  - [x] Nested", 0), Some(4));
    }

    #[test]
    fn checks_and_unchecks_the_marker_at_the_offset() {
        let markdown = "- [ ] First\n- [x] Second\n";
        assert_eq!(set_checked(markdown, 2, true), "- [x] First\n- [x] Second\n");
        assert_eq!(set_checked(markdown, 14, false), "- [ ] First\n- [ ] Second\n");
        assert_eq!(set_checked("1. [X] Ordered\n", 3, false), "1. [ ] Ordered\n");
    }

    #[test]
    fn a_stale_offset_leaves_the_markdown() {
        let markdown = "- [ ] First\n- [x] Second\n";
        assert_eq!(set_checked(markdown, 0, true), markdown);
        assert_eq!(set_checked(markdown, 200, true), markdown);
    }
}
