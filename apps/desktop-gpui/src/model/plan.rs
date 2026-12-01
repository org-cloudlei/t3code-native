//! Proposed plan text: `packages/shared/src/proposedPlanText.ts` and `apps/web/src/proposedPlan.ts`.

/// A heading found in the plan: its first and last line, and its text.
struct Heading {
    index: usize,
    end: usize,
    text: String,
}

/// `headingText`: an ATX heading's text without its closing hashes, `Some("")` for a bare `#`.
fn heading_text(line: &str) -> Option<String> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let hashes = rest.len() - rest.trim_start_matches('#').len();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let text = &rest[hashes..];
    if !text.is_empty() && !text.starts_with([' ', '\t']) {
        return None;
    }
    let mut text = text.trim_end();
    // A closing run of hashes after whitespace is not part of the text.
    let without = text.trim_end_matches('#');
    if without.len() < text.len() && (without.is_empty() || without.ends_with([' ', '\t'])) {
        text = without;
    }
    Some(text.trim().to_owned())
}

fn fence_marker(line: &str) -> Option<(char, usize)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let marker = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let count = rest.len() - rest.trim_start_matches(marker).len();
    (count >= 3).then_some((marker, count))
}

fn setext_underline(line: &str) -> bool {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = line[indent.min(line.len())..].trim_end();
    indent <= 3
        && !rest.is_empty()
        && (rest.chars().all(|c| c == '=') || rest.chars().all(|c| c == '-'))
}

/// `findPlanTitle`: the first heading with text, ATX or setext, outside code fences.
fn find_title(lines: &[&str]) -> Option<Heading> {
    let mut fence: Option<(char, usize)> = None;
    let mut paragraph: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        if let Some((marker, count)) = fence {
            if fence_marker(line).is_some_and(|(m, c)| m == marker && c >= count)
                && line.trim().chars().all(|c| c == marker)
            {
                fence = None;
            }
            continue;
        }
        if let Some(open) = fence_marker(line) {
            fence = Some(open);
            paragraph = None;
            continue;
        }
        if line.trim().is_empty() {
            paragraph = None;
            continue;
        }
        if let Some(text) = heading_text(line) {
            paragraph = None;
            if !text.is_empty() {
                return Some(Heading {
                    index,
                    end: index,
                    text,
                });
            }
            continue;
        }
        if let Some(start) = paragraph
            && setext_underline(line)
        {
            let text = lines[start..index]
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if !text.is_empty() {
                return Some(Heading {
                    index: start,
                    end: index,
                    text,
                });
            }
            paragraph = None;
            continue;
        }
        if paragraph.is_none() {
            paragraph = Some(index);
        }
    }
    None
}

fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = text;
    loop {
        match rest.find(['\r', '\n']) {
            Some(at) => {
                lines.push(&rest[..at]);
                let skip = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
                rest = &rest[at + skip..];
            }
            None => {
                lines.push(rest);
                return lines;
            }
        }
    }
}

/// `proposedPlanTitle`.
pub fn title(plan: &str) -> Option<String> {
    let source = plan.strip_prefix('\u{feff}').unwrap_or(plan);
    find_title(&split_lines(source)).map(|h| h.text)
}

/// `displayedPlanMarkdown`: the plan without the title the card already shows (and a leading
/// "Summary" heading); the separator line is a zero-based index into the result.
pub fn displayed(plan: &str) -> (String, Option<usize>) {
    let source = plan.strip_prefix('\u{feff}').unwrap_or(plan);
    let lines = split_lines(source.trim_end());
    let title = find_title(&split_lines(source));
    let mut start = 0;
    let mut comment_start: Option<usize> = None;
    let mut preamble: Vec<(usize, usize)> = Vec::new();
    for line in &lines {
        let indent = line.len() - line.trim_start_matches(' ').len();
        if comment_start.is_none() && indent <= 3 && line[indent..].starts_with("<!--") {
            comment_start = Some(start);
        }
        if comment_start.is_none()
            && !line.trim().is_empty()
            && heading_text(line).as_deref() != Some("")
        {
            break;
        }
        if let Some(open) = comment_start
            && let Some(end) = line.find("-->")
        {
            if !preamble.is_empty() || !line[end + 3..].trim().is_empty() {
                preamble.push((open, start + 1));
            }
            comment_start = None;
        }
        start += 1;
    }
    let first = preamble.first().copied();
    if title.is_none()
        && let Some((open, _)) = first
    {
        return (lines[open..].join("\n"), None);
    }
    let content_start = start;
    if let Some(title) = &title {
        start = title.end + 1;
    }
    let blank = |at: usize| lines.get(at).is_some_and(|l| l.trim().is_empty());
    while blank(start) {
        start += 1;
    }
    if heading_text(lines.get(start).copied().unwrap_or(""))
        .is_some_and(|text| text.to_lowercase() == "summary")
    {
        start += 1;
        while blank(start) {
            start += 1;
        }
    }
    let body = lines.get(start..).map(|l| l.join("\n")).unwrap_or_default();
    if let Some(title) = &title
        && title.index > content_start
    {
        let from = first.map_or(content_start, |(open, _)| open);
        let before = lines[from..title.index].join("\n").trim_end().to_owned();
        if body.is_empty() {
            return (before, None);
        }
        // A link definition keeps adjacent lists apart; its label is one the plan never uses.
        let used: std::collections::HashSet<String> = format!("{before}\n{body}")
            .split(|c: char| !c.is_ascii_digit())
            .filter(|run| !run.is_empty())
            .map(str::to_owned)
            .collect();
        let mut label = 0;
        while used.contains(&label.to_string()) {
            label += 1;
        }
        let separator = before.split('\n').count() + 1;
        return (format!("{before}\n\n[{label}]: <>\n\n{body}"), Some(separator));
    }
    if first.is_none() {
        return (body, None);
    }
    let preamble = preamble
        .iter()
        .map(|(open, end)| lines[*open..*end].join("\n"))
        .collect::<Vec<_>>()
        .join("\n");
    if body.is_empty() {
        (preamble, None)
    } else {
        (format!("{preamble}\n\n{body}"), None)
    }
}

/// `buildCollapsedProposedPlanPreviewMarkdown`: the plan's first `max_lines` visible lines, an
/// open fence closed, and `...` when more follows.
pub fn collapsed_preview(plan: &str, max_lines: usize) -> String {
    let (markdown, separator) = displayed(plan);
    let lines: Vec<String> = split_lines(markdown.trim_end())
        .into_iter()
        .map(|l| l.trim_end().to_owned())
        .collect();
    let mut preview: Vec<String> = Vec::new();
    let mut visible = 0;
    let mut more = false;
    let mut open: Option<(String, String)> = None;
    for (index, line) in lines.iter().enumerate() {
        let shown = Some(index) != separator && !line.trim().is_empty();
        if shown && visible >= max_lines {
            more = true;
            break;
        }
        preview.push(line.clone());
        if shown {
            visible += 1;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent > 3 {
            continue;
        }
        let rest = &line[indent..];
        let Some(marker) = rest.chars().next().filter(|c| *c == '`' || *c == '~') else {
            continue;
        };
        let count = rest.len() - rest.trim_start_matches(marker).len();
        if count < 3 || (marker == '`' && rest[count..].contains('`')) {
            continue;
        }
        let fence = rest[..count].to_owned();
        match &open {
            None => open = Some((fence, line[..indent].to_owned())),
            Some((opened, _))
                if fence.starts_with(opened.chars().next().unwrap_or('`'))
                    && fence.len() >= opened.len()
                    && line.trim() == fence =>
            {
                open = None
            }
            _ => {}
        }
    }
    while preview.last().is_some_and(|l| l.trim().is_empty()) {
        preview.pop();
    }
    if preview.is_empty() {
        return title(plan).unwrap_or_else(|| crate::i18n::t("Plan preview unavailable."));
    }
    if let Some((fence, indent)) = open {
        preview.push(format!("{indent}{fence}"));
    }
    if more {
        preview.push(String::new());
        preview.push("...".into());
    }
    preview.join("\n")
}

/// `buildProposedPlanMarkdownFilename`.
pub fn filename(plan: &str) -> String {
    let title = title(plan).unwrap_or_else(|| "plan".into()).to_lowercase();
    let stripped: String = title
        .chars()
        .filter(|c| !"`'\".,!?()[]{}".contains(*c))
        .collect();
    let mut slug = String::new();
    for c in stripped.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    format!("{}.md", if slug.is_empty() { "plan" } else { slug })
}

/// `normalizePlanMarkdownForExport`.
pub fn export(plan: &str) -> String {
    format!("{}\n", plan.trim_end())
}

/// Whether the card folds the plan: over 900 characters or 20 lines.
pub fn can_collapse(plan: &str) -> bool {
    plan.encode_utf16().count() > 900 || plan.split('\n').count() > 20
}

/// `headingLevelOffset={3}`: every ATX heading outside a code fence three levels deeper.
pub fn offset_headings(markdown: &str, offset: usize) -> String {
    let mut fence: Option<(char, usize)> = None;
    let mut out = Vec::new();
    for line in markdown.split('\n') {
        if let Some((marker, count)) = fence {
            if fence_marker(line).is_some_and(|(m, c)| m == marker && c >= count)
                && line.trim().chars().all(|c| c == marker)
            {
                fence = None;
            }
            out.push(line.to_owned());
            continue;
        }
        if let Some(open) = fence_marker(line) {
            fence = Some(open);
            out.push(line.to_owned());
            continue;
        }
        if heading_text(line).is_some() {
            let indent = line.len() - line.trim_start_matches(' ').len();
            let rest = &line[indent..];
            let hashes = rest.len() - rest.trim_start_matches('#').len();
            let level = (hashes + offset).min(6);
            out.push(format!("{}{}{}", &line[..indent], "#".repeat(level), &rest[hashes..]));
        } else {
            out.push(line.to_owned());
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_come_from_the_first_heading() {
        assert_eq!(title("# Add clamp\n\nSteps").as_deref(), Some("Add clamp"));
        assert_eq!(title("intro\n\n## Plan ##\n").as_deref(), Some("Plan"));
        assert_eq!(title("```\n# not\n```\nTitle\n===").as_deref(), Some("Title"));
        assert_eq!(title("no heading"), None);
    }

    #[test]
    fn displayed_drops_the_title_and_summary() {
        let (body, separator) = displayed("# Add clamp\n\n## Summary\n\nDo it.\n\n- one");
        assert_eq!(body, "Do it.\n\n- one");
        assert_eq!(separator, None);
        let (body, separator) = displayed("Context first\n\n# Title\n\n- step");
        assert_eq!(body, "Context first\n\n[0]: <>\n\n- step");
        assert_eq!(separator, Some(2));
    }

    #[test]
    fn previews_cut_and_close_fences() {
        let plan = format!("# T\n\n```sh\n{}\n```", (1..30).map(|i| format!("echo {i}")).collect::<Vec<_>>().join("\n"));
        let preview = collapsed_preview(&plan, 3);
        assert_eq!(preview, "```sh\necho 1\necho 2\n```\n\n...");
    }

    #[test]
    fn filenames_are_slugs() {
        assert_eq!(filename("# Add `clamp()` to math!"), "add-clamp-to-math.md");
        assert_eq!(filename("text"), "plan.md");
    }

    #[test]
    fn headings_move_down_three_levels() {
        assert_eq!(
            offset_headings("## Steps\n```\n# x\n```\n### Deep", 3),
            "##### Steps\n```\n# x\n```\n###### Deep"
        );
    }
}
