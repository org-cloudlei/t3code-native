//! A composer prompt's inline references, as the web finds them in the prompt text it sends:
//! `packages/shared/src/composerInlineTokens.ts`, `apps/web/src/composer-editor-mentions.ts`,
//! `client-runtime/src/composerModelMentions.ts` and `shared/src/composerContextReferences.ts`.
//! The records a message carries for them come from `apps/web/src/lib/composerContextRecords.ts`,
//! and a reply's opening from `lib/assistantTextSelection.ts` and `shared/assistantCitations.ts`.
//!
//! Offsets are UTF-8 bytes, except where the web stores JavaScript string offsets (UTF-16 units).

use crate::commands;
use serde_json::{Value, json};

/// JavaScript's `\s`.
pub fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// A file link (`[name](path)`) or a bare `@path`.
    Mention {
        path: String,
    },
    Skill {
        name: String,
    },
    Model {
        instance: String,
        model: String,
    },
    /// `[label](t3-context://v1/<kind>/<id>)`.
    Context {
        kind: String,
        context_id: String,
        label: String,
    },
    /// `[Assistant quote](t3-citation://v1/…)` (`serializeAssistantCitation`).
    Citation {
        href: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
}

fn followed_by_space(text: &str, at: usize) -> bool {
    text[at..].chars().next().is_some_and(js_space)
}

/// `(^|\s)` before `at`, where a previous match ending at `last_end` may not lend its characters.
fn starts_word(text: &str, at: usize, last_end: usize) -> bool {
    at == 0
        || text[..at]
            .chars()
            .next_back()
            .is_some_and(|c| js_space(c) && at - c.len_utf8() >= last_end)
}

/// `decodeURIComponent`, or `None` where it throws.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `composerFileLinkPath`: drops only the `./` the serializer adds.
fn file_link_path(encoded: &str, decoded: String) -> String {
    if !encoded.starts_with("./") {
        return decoded;
    }
    let bare = &decoded[2.min(decoded.len())..];
    if commands::file_link_destination(bare) == encoded {
        bare.to_owned()
    } else {
        decoded
    }
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// `URI_SCHEME_REGEX` without `WINDOWS_DRIVE_PATH_REGEX`.
fn has_external_scheme(path: &str) -> bool {
    let mut chars = path.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    let Some(colon) = path.find(':') else {
        return false;
    };
    let scheme = path[1..colon]
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
    let drive = colon == 1 && path[2..].starts_with(['/', '\\']);
    scheme && !drive
}

/// `FILE_LINK_TOKEN_REGEX`'s label at `at` (after `[`): its end (the `]`) and unescaped text.
fn file_link_label(text: &str, at: usize) -> Option<(usize, String)> {
    let mut label = String::new();
    let mut units = 0;
    let mut i = at;
    loop {
        let rest = &text[i..];
        let c = rest.chars().next()?;
        if c == ']' {
            return Some((i, label));
        }
        if units >= 512 {
            return None;
        }
        units += 1;
        if c == '\\' {
            let escaped = rest[1..].chars().next()?;
            if matches!(escaped, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                return None;
            }
            label.push(escaped);
            i += 1 + escaped.len_utf8();
        } else if rest.starts_with("&#91;") || rest.starts_with("&#93;") {
            label.push(if rest.starts_with("&#91;") { '[' } else { ']' });
            i += 5;
        } else if c == '[' {
            return None;
        } else {
            label.push(c);
            i += c.len_utf8();
        }
    }
}

fn file_link_tokens(text: &str, out: &mut Vec<Token>) {
    let mut last_end = 0;
    for (at, _) in text.match_indices('[') {
        if at < last_end || !starts_word(text, at, last_end) {
            continue;
        }
        let Some((close, label)) = file_link_label(text, at + 1) else {
            continue;
        };
        let rest = &text[close + 1..];
        if !rest.starts_with('(') {
            continue;
        }
        let destination_len = rest[1..]
            .find(|c: char| c == ')' || js_space(c))
            .unwrap_or(rest.len() - 1);
        let destination = &rest[1..1 + destination_len];
        let end = close + 1 + 1 + destination_len + 1;
        if destination.is_empty()
            || !rest[1 + destination_len..].starts_with(')')
            || !followed_by_space(text, end)
        {
            continue;
        }
        last_end = end;
        if destination.starts_with("//") {
            continue;
        }
        let decoded = percent_decode(destination).unwrap_or_else(|| destination.to_owned());
        let external = has_external_scheme(&decoded);
        let path = file_link_path(destination, decoded);
        if path.is_empty() || external || label != basename(&path) {
            continue;
        }
        out.push(Token {
            kind: TokenKind::Mention { path },
            start: at,
            end,
        });
    }
}

/// `SCOPED_PACKAGE_REFERENCE_REGEX`: `@scope/name` is a package, not a path.
fn is_scoped_package(path: &str) -> bool {
    let word = |part: &str| {
        let mut chars = part.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
    };
    let mut parts = path.splitn(3, '/');
    let (Some(scope), Some(name)) = (parts.next(), parts.next()) else {
        return false;
    };
    word(scope)
        && word(name)
        && parts.next().is_none_or(|rest| !rest.is_empty())
        && !path.ends_with('/')
}

/// `DECORATOR_CALL_REFERENCE_REGEX`: `@Component(` is code.
fn is_decorator_call(path: &str) -> bool {
    let mut chars = path.char_indices();
    if !chars
        .next()
        .is_some_and(|(_, c)| c.is_alphabetic() || c == '_' || c == '$')
    {
        return false;
    }
    for (_, c) in chars {
        if c == '(' {
            return true;
        }
        if !(c.is_alphanumeric() || "_.$\u{200c}\u{200d}".contains(c)) {
            return false;
        }
    }
    false
}

fn at_mention_tokens(text: &str, out: &mut Vec<Token>) {
    let mut last_end = 0;
    for (at, _) in text.match_indices('@') {
        if at < last_end || !starts_word(text, at, last_end) {
            continue;
        }
        let rest = &text[at + 1..];
        let (path, end, quoted) = if let Some(body) = rest.strip_prefix('"') {
            let mut path = String::new();
            let mut chars = body.char_indices();
            let mut close = None;
            while let Some((i, c)) = chars.next() {
                match c {
                    '"' => {
                        close = Some(i);
                        break;
                    }
                    '\\' => match chars.next() {
                        Some((_, e)) if e == '"' || e == '\\' => path.push(e),
                        Some((_, e)) if !matches!(e, '\n' | '\r' | '\u{2028}' | '\u{2029}') => {
                            path.push('\\');
                            path.push(e);
                        }
                        _ => break,
                    },
                    c => path.push(c),
                }
            }
            let Some(close) = close else {
                continue;
            };
            (path, at + 2 + close + 1, true)
        } else {
            let len = rest
                .find(|c: char| js_space(c) || c == '@' || c == '"')
                .unwrap_or(rest.len());
            (rest[..len].to_owned(), at + 1 + len, false)
        };
        if !followed_by_space(text, end) || (!quoted && path.is_empty()) {
            continue;
        }
        last_end = end;
        if path.is_empty() || (!quoted && (is_scoped_package(&path) || is_decorator_call(&path))) {
            continue;
        }
        out.push(Token {
            kind: TokenKind::Mention { path },
            start: at,
            end,
        });
    }
}

/// `\p{Sc}`.
pub fn is_currency_symbol(c: char) -> bool {
    matches!(c,
        '$' | '\u{a2}'..='\u{a5}' | '\u{58f}' | '\u{60b}' | '\u{7fe}' | '\u{7ff}' | '\u{9f2}'
        | '\u{9f3}' | '\u{9fb}' | '\u{af1}' | '\u{bf9}' | '\u{e3f}' | '\u{17db}'
        | '\u{20a0}'..='\u{20c0}' | '\u{a838}' | '\u{fdfc}' | '\u{fe69}' | '\u{ff04}'
        | '\u{ffe0}' | '\u{ffe1}' | '\u{ffe5}' | '\u{ffe6}')
}

/// `SKILL_TOKEN_REGEX`: a currency symbol, then a name with a letter that is not an amount,
/// before whitespace.
fn skill_tokens(text: &str, out: &mut Vec<Token>) {
    let mut last_end = 0;
    for (at, c) in text.char_indices() {
        if !is_currency_symbol(c) || at < last_end || !starts_word(text, at, last_end) {
            continue;
        }
        let name_start = at + c.len_utf8();
        let rest = &text[name_start..];
        let name_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || ":_-".contains(c)))
            .unwrap_or(rest.len());
        let name = &rest[..name_len];
        if !name.starts_with(|c: char| c.is_ascii_alphanumeric())
            || !name.contains(|c: char| c.is_ascii_alphabetic())
            || is_amount(rest)
        {
            continue;
        }
        let end = name_start + name_len;
        if !followed_by_space(text, end) {
            continue;
        }
        last_end = end;
        out.push(Token {
            kind: TokenKind::Skill {
                name: name.to_owned(),
            },
            start: at,
            end,
        });
    }
}

/// The negative lookahead `[0-9][0-9_]*(?:[kKmMbBtT]|[eE][0-9]+)?(?:\s|$)`.
fn is_amount(rest: &str) -> bool {
    if !rest.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let after_digits = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == '_');
    let ends = |s: &str| s.is_empty() || s.starts_with(js_space);
    if ends(after_digits) {
        return true;
    }
    if let Some(after) = after_digits.strip_prefix(['k', 'K', 'm', 'M', 'b', 'B', 't', 'T'])
        && ends(after)
    {
        return true;
    }
    if let Some(after) = after_digits.strip_prefix(['e', 'E'])
        && after.starts_with(|c: char| c.is_ascii_digit())
    {
        return ends(after.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    false
}

/// `formatComposerModelMention`.
pub fn model_mention(instance: &str, model: &str) -> String {
    format!("model:{instance}/{model}")
}

/// `trimModelSlug`: sentence punctuation and unbalanced closing brackets leave the slug.
fn trim_model_slug(slug: &str) -> &str {
    let count = |c: char| slug.matches(c).count() as i64;
    let mut end = slug.len();
    let mut unmatched: [Option<i64>; 2] = [None, None];
    while end > 0 {
        let last = slug[..end].chars().next_back().unwrap_or(' ');
        if ".;:!?".contains(last) {
            end -= 1;
            continue;
        }
        let (slot, opening) = match last {
            ')' => (0, '('),
            ']' => (1, '['),
            _ => break,
        };
        let excess = unmatched[slot].unwrap_or_else(|| count(last) - count(opening));
        if excess <= 0 {
            break;
        }
        unmatched[slot] = Some(excess - 1);
        end -= 1;
    }
    &slug[..end]
}

/// `collectComposerModelMentions`.
fn model_tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    if !text.contains("model:") {
        return out;
    }
    let mut last_end = 0;
    for (at, _) in text.match_indices("model:") {
        if at < last_end {
            continue;
        }
        let before = text[..at].chars().next_back();
        if before.is_some_and(|c| !(js_space(c) || ",([\"'".contains(c))) {
            continue;
        }
        let rest = &text[at + 6..];
        let mut chars = rest.chars();
        if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        let instance_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(rest.len());
        if !rest[instance_len..].starts_with('/') {
            continue;
        }
        let slug_rest = &rest[instance_len + 1..];
        let slug_len = slug_rest
            .find(|c: char| js_space(c) || ",\"'".contains(c))
            .unwrap_or(slug_rest.len());
        if slug_len == 0 {
            continue;
        }
        last_end = at + 6 + instance_len + 1 + slug_len;
        let model = trim_model_slug(&slug_rest[..slug_len]);
        if model.is_empty() {
            continue;
        }
        let end = at + 6 + instance_len + 1 + model.len();
        out.push(Token {
            kind: TokenKind::Model {
                instance: rest[..instance_len].to_owned(),
                model: model.to_owned(),
            },
            start: at,
            end,
        });
    }
    out
}

const CONTEXT_HREF_PREFIX: &str = "t3-context://v1/";

/// `parseComposerContextHref`.
pub fn parse_context_href(href: &str) -> Option<(String, String)> {
    let rest = href.strip_prefix(CONTEXT_HREF_PREFIX)?;
    let (kind, id) = rest.split_once('/')?;
    let kind_ok = kind.len() <= 40
        && kind.starts_with(|c: char| c.is_ascii_lowercase())
        && kind
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    let id_ok = (1..=128).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (kind_ok && id_ok).then(|| (kind.to_owned(), id.to_owned()))
}

/// `COMPOSER_CONTEXT_LABEL_MAX_CHARS`, in UTF-16 units.
const LABEL_MAX_UNITS: usize = 200;

/// `sanitizeComposerContextLabel`.
pub fn sanitize_label(label: &str, kind: &str) -> String {
    let spaced: String = label
        .chars()
        .map(|c| if "[]\\\r\n".contains(c) { ' ' } else { c })
        .collect();
    let normalized = spaced
        .split(js_space)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>();
    let normalized = normalized.join(" ");
    let cleaned = utf16_prefix(&normalized, LABEL_MAX_UNITS);
    if cleaned.is_empty() {
        kind.to_owned()
    } else {
        cleaned.to_owned()
    }
}

/// The longest prefix of at most `units` UTF-16 units that does not split a character.
pub fn utf16_prefix(text: &str, units: usize) -> &str {
    let mut count = 0;
    for (index, c) in text.char_indices() {
        count += c.len_utf16();
        if count > units {
            return &text[..index];
        }
    }
    text
}

/// `CONTEXT_LINK`: `(!?)\[([^[\]\n]{0,512})\]\((t3-context://v1/[^\s)]{1,200})\)`, outside closed
/// code fences.
pub fn context_references(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    if !text.contains("](t3-context:") {
        return out;
    }
    let fences = fenced_code_ranges(text);
    let mut last_end = 0;
    for (at, _) in text.match_indices('[') {
        if at < last_end {
            continue;
        }
        let image = at > last_end && text.as_bytes()[at - 1] == b'!';
        let start = if image { at - 1 } else { at };
        let rest = &text[at + 1..];
        let Some(close) = rest.find(['[', ']', '\n']) else {
            continue;
        };
        if !rest[close..].starts_with(']') || rest[..close].chars().count() > 512 {
            continue;
        }
        let label = &rest[..close];
        let after = &rest[close + 1..];
        let Some(href_rest) = after.strip_prefix('(') else {
            continue;
        };
        if !href_rest.starts_with(CONTEXT_HREF_PREFIX) {
            continue;
        }
        let tail = &href_rest[CONTEXT_HREF_PREFIX.len()..];
        let tail_len = tail
            .find(|c: char| c == ')' || js_space(c))
            .unwrap_or(tail.len());
        if tail_len == 0
            || tail[..tail_len].chars().count() > 200
            || !tail[tail_len..].starts_with(')')
        {
            continue;
        }
        let href = &href_rest[..CONTEXT_HREF_PREFIX.len() + tail_len];
        let end = at + 1 + close + 2 + href.len() + 1;
        last_end = end;
        if fences.iter().any(|f| start < f.end && end > f.start) {
            continue;
        }
        let Some((kind, context_id)) = parse_context_href(href) else {
            continue;
        };
        out.push(Token {
            kind: TokenKind::Context {
                label: sanitize_label(label, &kind),
                kind,
                context_id,
            },
            start,
            end,
        });
    }
    out
}

/// `fencedCodeRanges`: only closed fences, whose references stay text.
fn fenced_code_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    if !text.contains("```") && !text.contains("~~~") {
        return Vec::new();
    }
    let Ok(root) = markdown::to_mdast(text, &markdown::ParseOptions::gfm()) else {
        return Vec::new();
    };
    let mut ranges = Vec::new();
    fn visit(node: &markdown::mdast::Node, text: &str, ranges: &mut Vec<std::ops::Range<usize>>) {
        if let markdown::mdast::Node::Code(_) = node {
            let Some(position) = node.position() else {
                return;
            };
            let source = &text[position.start.offset..position.end.offset];
            let fence = |s: &str| {
                let c = s.chars().next().filter(|c| *c == '`' || *c == '~')?;
                let n = s.chars().take_while(|x| *x == c).count();
                (n >= 3).then_some((c, n))
            };
            let opener = fence(source);
            let last_line_start = source.rfind(['\n', '\r']).map_or(0, |i| i + 1);
            let last = source[last_line_start..].trim_start_matches([' ', '\t', '>']);
            let closer = fence(last).filter(|(c, n)| {
                last[c.len_utf8() * n..]
                    .chars()
                    .all(|x| x == ' ' || x == '\t')
            });
            if let (Some((oc, on)), Some((cc, cn))) = (opener, closer)
                && last_line_start > 0
                && oc == cc
                && cn >= on
            {
                ranges.push(position.start.offset..position.end.offset);
            }
            return;
        }
        for child in node.children().into_iter().flatten() {
            visit(child, text, ranges);
        }
    }
    visit(&root, text, &mut ranges);
    ranges
}

/// `collectComposerPromptInlineTokens` without math ranges or assistant quotes: file links and
/// `@` mentions, `$skill`s, `model:` mentions and context references, in order, never overlapping.
pub fn inline_tokens(text: &str) -> Vec<Token> {
    let mut tokens = file_and_skill_tokens(text);
    // Like `$skill`, a typed reference waits for whitespace so `gpt-6` cannot chip while typing
    // `gpt-6.1`.
    let models: Vec<Token> = model_tokens(text)
        .into_iter()
        .filter(|m| followed_by_space(text, m.end))
        .filter(|m| !tokens.iter().any(|t| m.start < t.end && m.end > t.start))
        .collect();
    tokens.extend(models);
    tokens.sort_by_key(|t| t.start);
    let mut links = context_references(text);
    links.extend(citation_tokens(text));
    if links.is_empty() {
        return tokens;
    }
    tokens.retain(|t| !links.iter().any(|l| t.start < l.end && t.end > l.start));
    tokens.extend(links);
    tokens.sort_by_key(|t| t.start);
    tokens
}

/// `CITATION_LINK`: each `[Assistant quote](t3-citation://v1/…)` in the prompt.
pub fn citation_tokens(text: &str) -> Vec<Token> {
    const OPEN: &str = "[Assistant quote](t3-citation://v1/";
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find(OPEN) {
        let start = from + found;
        let href_start = start + "[Assistant quote](".len();
        let Some(close) = text[href_start..].find(|c: char| c == ')' || c.is_whitespace()) else {
            break;
        };
        let end = href_start + close;
        from = end;
        if !text[end..].starts_with(')') {
            continue;
        }
        out.push(Token {
            kind: TokenKind::Citation {
                href: text[href_start..end].to_owned(),
            },
            start,
            end: end + 1,
        });
    }
    out
}

/// `collectComposerInlineTokens` without math ranges.
fn file_and_skill_tokens(text: &str) -> Vec<Token> {
    let mut found = Vec::new();
    file_link_tokens(text, &mut found);
    at_mention_tokens(text, &mut found);
    skill_tokens(text, &mut found);
    found.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut tokens: Vec<Token> = Vec::new();
    let mut cursor = 0;
    for token in found {
        if token.start < cursor {
            continue;
        }
        cursor = token.end;
        tokens.push(token);
    }
    tokens
}

/// `collectInlineContextIds`: each referenced context once, in order.
pub fn context_ids(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for token in context_references(text) {
        if let TokenKind::Context { context_id, .. } = token.kind
            && !ids.contains(&context_id)
        {
            ids.push(context_id);
        }
    }
    ids
}

/// `replaceComposerContextReferences(text, reference => reference.label)`: chips as their labels,
/// as a link or a copy carries them.
pub fn labeled_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for token in context_references(text) {
        if let TokenKind::Context { label, .. } = &token.kind {
            out.push_str(&text[cursor..token.start]);
            out.push_str(label);
            cursor = token.end;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

/// `PROMPT_LINK_MAX_PROMPT_LENGTH`, in UTF-16 units.
const PROMPT_LINK_MAX_UNITS: usize = 8_000;
/// `DEFAULT_HOSTED_APP_URL`.
const HOSTED_APP_URL: &str = "https://app.t3.codes";

/// `promptLinkFor`: a link that opens a new thread with this prompt on the hosted app, or `None`
/// when there is no prompt or it cannot fit in one.
pub fn prompt_link(prompt: &str) -> Option<String> {
    let trimmed = prompt.trim();
    let trimmed = if trimmed == commands::ATTACHMENT_ONLY_PROMPT {
        ""
    } else {
        trimmed
    };
    if trimmed.is_empty() || trimmed.encode_utf16().count() > PROMPT_LINK_MAX_UNITS {
        return None;
    }
    // `URLSearchParams`: the form encoding, spaces as `+`.
    let mut encoded = String::with_capacity(trimmed.len() * 3);
    for byte in trimmed.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                encoded.push(byte as char)
            }
            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    Some(format!("{HOSTED_APP_URL}/new?prompt={encoded}"))
}

/// `recallableComposerPrompt`: a sent message's text as a draft can hold it again. Chips
/// whose records the draft cannot take back are dropped with a space beside them.
pub fn recallable_prompt(text: &str, kept: &[String]) -> String {
    let mut prompt = text.trim();
    if let Some(rest) = prompt.strip_prefix("Ultrathink:\n") {
        prompt = rest;
    }
    let mut prompt = prompt.to_owned();
    for token in context_references(&prompt.clone()).into_iter().rev() {
        let TokenKind::Context { context_id, .. } = &token.kind else {
            continue;
        };
        if kept.contains(context_id) {
            continue;
        }
        let (mut start, mut end) = (token.start, token.end);
        if prompt[end..].starts_with(' ') {
            end += 1;
        } else if start > 0 && prompt[..start].ends_with(' ') {
            start -= 1;
        }
        prompt.replace_range(start..end, "");
    }
    let trimmed = prompt.trim();
    if trimmed == commands::ATTACHMENT_ONLY_PROMPT
        || trimmed.starts_with("PLEASE IMPLEMENT THIS PLAN:\n")
    {
        return String::new();
    }
    trimmed.to_owned()
}

/// `fnv1a64` over UTF-16 units, forwards and backwards.
fn fnv1a64(value: &str) -> String {
    let units: Vec<u16> = value.encode_utf16().collect();
    let (mut forward, mut reverse) = (0x811c9dc5u32, 0x9dc5811cu32);
    for index in 0..units.len() {
        forward ^= units[index] as u32;
        forward = forward.wrapping_mul(0x01000193);
        reverse ^= units[units.len() - 1 - index] as u32;
        reverse = reverse.wrapping_mul(0x01000193);
    }
    format!("{forward:08x}{reverse:08x}")
}

/// `toComposerContextId`.
pub fn context_id(producer: &str) -> String {
    let valid = (1..=128).contains(&producer.len())
        && producer
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if valid {
        return producer.to_owned();
    }
    let mut slug = String::new();
    let mut dash = false;
    for c in producer.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            slug.push(c);
            dash = false;
        } else if !dash {
            slug.push('-');
            dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    let slug: String = slug.chars().take(48).collect();
    format!(
        "{}-{}",
        if slug.is_empty() { "ctx" } else { &slug },
        fnv1a64(producer)
    )
}

/// `toKindScopedComposerContextId`.
pub fn kind_scoped_id(kind: &str, producer: &str) -> String {
    context_id(&format!("{kind}_{producer}"))
}

/// `formatComposerContextReference`.
pub fn context_reference(kind: &str, context_id: &str, label: &str) -> String {
    format!(
        "{}[{}]({CONTEXT_HREF_PREFIX}{kind}/{context_id})",
        if kind == "image" { "!" } else { "" },
        sanitize_label(label, kind)
    )
}

/// `threadContextRecord`: one record per thread, so attaching it again reuses its chip.
pub fn thread_record(environment_id: &str, thread_id: &str, title: &str) -> Value {
    let label = sanitize_label(title, "thread");
    json!({
        "version": 1,
        "kind": "thread",
        "contextId": kind_scoped_id("thread", thread_id),
        "label": label,
        "environmentId": environment_id,
        "threadId": thread_id,
        "title": label,
    })
}

/// A record's `(contextId, kind, label)`, for its inline reference.
pub fn record_reference(record: &Value) -> Option<(String, String, String)> {
    let field = |key| record.get(key).and_then(Value::as_str).map(str::to_owned);
    Some((field("contextId")?, field("kind")?, field("label")?))
}

/// `RESPONSE_LABEL_MAX_CHARS`.
const RESPONSE_LABEL_UNITS: usize = 64;

/// `responseContextRecord` for a response without subagent results.
pub fn response_record(citation: Value, item_id: &str) -> Value {
    let text = citation.get("text").and_then(Value::as_str).unwrap_or("");
    let message_id = citation
        .get("messageId")
        .and_then(Value::as_str)
        .unwrap_or("");
    json!({
        "version": 1,
        "kind": "response",
        "contextId": kind_scoped_id("response", message_id),
        "label": sanitize_label(utf16_prefix(text, RESPONSE_LABEL_UNITS), "response"),
        "citation": citation,
        "itemId": item_id,
    })
}

/// `withReplyReference`: the reply leads the message, unless the text already points at it.
pub fn with_reply_reference(prompt: &str, reply: Option<&Value>) -> String {
    let Some((context_id, kind, label)) = reply.and_then(record_reference) else {
        return prompt.to_owned();
    };
    if context_ids(prompt).contains(&context_id) {
        return prompt.to_owned();
    }
    format!("{} {prompt}", context_reference(&kind, &context_id, &label))
}

/// `buildMessageContext` for the records this client attaches.
pub fn message_context(records: Vec<Value>) -> Option<Value> {
    (!records.is_empty()).then(|| json!({"version": 1, "records": records}))
}

/// `ASSISTANT_CITATION_CONTEXT_LENGTH`.
const CITATION_CONTEXT_UNITS: usize = 32;
/// `RESPONSE_OPENING_LENGTH`.
const OPENING_UNITS: usize = 300;

fn unit_space(unit: u16) -> bool {
    char::from_u32(unit as u32).is_some_and(js_space)
}

/// The UTF-16 length of `units` with each run of whitespace as one space.
fn normalized_len(units: &[u16]) -> usize {
    let mut len = 0;
    let mut in_space = false;
    for &unit in units {
        if unit_space(unit) {
            if !in_space {
                len += 1;
            }
            in_space = true;
        } else {
            len += 1;
            in_space = false;
        }
    }
    len
}

fn normalize_units(units: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    let mut in_space = false;
    for &unit in units {
        if unit_space(unit) {
            if !in_space {
                out.push(b' ' as u16);
            }
            in_space = true;
        } else {
            out.push(unit);
            in_space = false;
        }
    }
    out
}

fn splits_pair(units: &[u16], at: usize) -> bool {
    at > 0
        && at < units.len()
        && (0xd800..=0xdbff).contains(&units[at - 1])
        && (0xdc00..=0xdfff).contains(&units[at])
}

/// `createAssistantTextSelector` over UTF-16 offsets: the quote, its normalized offsets and up
/// to 32 units of normalized context each side.
fn text_selector(units: &[u16], raw_start: usize, raw_end: usize) -> Option<Value> {
    let quote = String::from_utf16_lossy(&units[raw_start..raw_end]);
    if quote.trim_matches(js_space).is_empty() {
        return None;
    }
    let normalized = normalize_units(units);
    let mut start = normalized_len(&units[..raw_start]);
    if raw_start > 0 && unit_space(units[raw_start - 1]) && unit_space(units[raw_start]) {
        start -= 1;
    }
    let end = normalized_len(&units[..raw_end]);
    let mut prefix_start = start.saturating_sub(CITATION_CONTEXT_UNITS);
    let mut suffix_end = normalized.len().min(end + CITATION_CONTEXT_UNITS);
    if splits_pair(&normalized, prefix_start) {
        prefix_start += 1;
    }
    if splits_pair(&normalized, suffix_end) {
        suffix_end -= 1;
    }
    Some(json!({
        "text": quote,
        "start": start,
        "end": end,
        "prefix": String::from_utf16_lossy(&normalized[prefix_start..start]),
        "suffix": String::from_utf16_lossy(&normalized[end..suffix_end]),
    }))
}

/// `createAssistantTextSelector` for a selection from UTF-16 offset `raw_start` to `raw_end` of
/// a response's text as it reads (`captureAssistantTextSelection`).
pub fn text_selection(text: &str, raw_start: usize, raw_end: usize) -> Option<Value> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let raw_end = raw_end.min(units.len());
    if raw_start >= raw_end {
        return None;
    }
    text_selector(&units, raw_start, raw_end)
}

/// `findAssistantCitationText`: where a quote sits in a response's text, as normalized UTF-16
/// offsets, or `None` when its context no longer singles it out.
pub fn find_quote(
    text: &str,
    quote: &str,
    prefix: &str,
    suffix: &str,
    start: usize,
    end: usize,
) -> Option<(usize, usize)> {
    let normalized = normalize_units(&text.encode_utf16().collect::<Vec<_>>());
    let norm = |s: &str| normalize_units(&s.encode_utf16().collect::<Vec<_>>());
    let quote = norm(quote);
    if String::from_utf16_lossy(&quote).trim_matches(js_space).is_empty() {
        return None;
    }
    let (prefix, suffix) = (norm(prefix), norm(suffix));
    let matches_context = |at: usize, until: usize| {
        normalized[at.saturating_sub(prefix.len())..at] == prefix[..]
            && normalized[until..(until + suffix.len()).min(normalized.len())] == suffix[..]
    };
    let mut found = (end >= start
        && end - start == quote.len()
        && end <= normalized.len()
        && normalized[start..end] == quote[..]
        && matches_context(start, end))
    .then_some((start, end));
    let mut only = None;
    let mut count = 0;
    let mut at = 0;
    while at + quote.len() <= normalized.len() {
        if normalized[at..at + quote.len()] == quote[..] {
            count += 1;
            only = Some((at, at + quote.len()));
            if matches_context(at, at + quote.len()) {
                if found.is_some_and(|(s, _)| s != at) {
                    return None;
                }
                found = Some((at, at + quote.len()));
            }
        }
        at += 1;
    }
    found.or(if count == 1 { only } else { None })
}

/// The raw UTF-16 offset in `text` of normalized offset `normalized` (`rawTextOffset`).
pub fn raw_offset(text: &str, normalized: usize) -> usize {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut seen = 0;
    let mut index = 0;
    while index < units.len() {
        if unit_space(units[index]) {
            let run_start = index;
            while index < units.len() && unit_space(units[index]) {
                index += 1;
            }
            if normalized <= seen + 1 {
                return if normalized > seen { index } else { run_start };
            }
            seen += 1;
        } else {
            if normalized <= seen {
                return index;
            }
            seen += 1;
            index += 1;
        }
    }
    units.len()
}

/// `captureAssistantMessageOpening`: the first 300 units of the response as it reads, else of
/// its source text.
pub fn message_opening(rendered: &str, source: &str) -> Option<Value> {
    let text = if rendered.trim_matches(js_space).is_empty() {
        source
    } else {
        rendered
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    let leading: usize = text
        .chars()
        .take_while(|c| js_space(*c))
        .map(char::len_utf16)
        .sum();
    let trimmed_end: usize = text.trim_end_matches(js_space).encode_utf16().count();
    let mut raw_end = trimmed_end.min(leading + OPENING_UNITS);
    if splits_pair(&units, raw_end) {
        raw_end -= 1;
    }
    if raw_end <= leading {
        return None;
    }
    text_selector(&units, leading, raw_end)
}

/// `{ version: 1, ...threadRef, messageId, ...opening }`.
pub fn citation(environment_id: &str, thread_id: &str, message_id: &str, opening: Value) -> Value {
    let mut citation = json!({
        "version": 1,
        "environmentId": environment_id,
        "threadId": thread_id,
        "messageId": message_id,
    });
    if let (Some(target), Some(source)) = (citation.as_object_mut(), opening.as_object()) {
        target.extend(source.clone());
    }
    citation
}

/// `assistantCitationLabel` without a comment: the whitespace-collapsed text cut at 64 units.
pub fn citation_label(text: &str) -> String {
    let mut flat = String::new();
    // `/\s+/g` keeps edge runs as one space each.
    let mut in_space = false;
    for c in text.chars() {
        if js_space(c) {
            if !in_space {
                flat.push(' ');
            }
            in_space = true;
        } else {
            flat.push(c);
            in_space = false;
        }
    }
    if flat.encode_utf16().count() <= 64 {
        return flat;
    }
    format!("{}…", utf16_prefix(&flat, 64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_links_form_encode_the_labeled_text() {
        let text = "Fix [Side chat](t3-context://v1/thread/thread_abc) & ship ✓";
        let labeled = labeled_text(text);
        assert_eq!(labeled, "Fix Side chat & ship ✓");
        assert_eq!(
            prompt_link(&labeled).as_deref(),
            Some("https://app.t3.codes/new?prompt=Fix+Side+chat+%26+ship+%E2%9C%93")
        );
        assert_eq!(prompt_link("  "), None);
        assert_eq!(prompt_link(commands::ATTACHMENT_ONLY_PROMPT), None);
        assert_eq!(prompt_link(&"a".repeat(8_001)), None);
    }

    #[test]
    fn recalled_prompts_keep_only_chips_with_records() {
        let text = "see [T](t3-context://v1/thread/thread_a) and [R](t3-context://v1/response/response_b) now";
        assert_eq!(
            recallable_prompt(text, &["thread_a".to_owned()]),
            "see [T](t3-context://v1/thread/thread_a) and now"
        );
        assert_eq!(recallable_prompt(commands::ATTACHMENT_ONLY_PROMPT, &[]), "");
    }

    fn kinds(text: &str) -> Vec<(TokenKind, &str)> {
        inline_tokens(text)
            .into_iter()
            .map(|t| (t.kind, &text[t.start..t.end]))
            .collect()
    }

    fn mention(path: &str) -> TokenKind {
        TokenKind::Mention { path: path.into() }
    }

    #[test]
    fn file_links_are_mentions_before_whitespace() {
        assert_eq!(
            kinds("[math.ts](math.ts) and [README.md](README.md) "),
            [
                (mention("math.ts"), "[math.ts](math.ts)"),
                (mention("README.md"), "[README.md](README.md)")
            ]
        );
        // The composer reads a link only before whitespace.
        assert!(kinds("[math.ts](math.ts)").is_empty());
        // The label must be the basename, and a URL is not a file.
        assert!(kinds("[x](math.ts) ").is_empty());
        assert!(kinds("[a](https://a) ").is_empty());
        let link = commands::file_link("src/read_me [1].md");
        assert_eq!(
            kinds(&format!("{link} ")),
            [(mention("src/read_me [1].md"), link.as_str())]
        );
        let odd = commands::file_link("c:notes");
        assert_eq!(kinds(&format!("{odd} "))[0].0, mention("c:notes"));
    }

    #[test]
    fn at_mentions_skip_packages_and_decorators() {
        assert_eq!(kinds("see @README.md now")[0].0, mention("README.md"));
        assert_eq!(kinds("@\"a b.ts\" x")[0].0, mention("a b.ts"));
        assert!(kinds("@scope/pkg x").is_empty());
        assert!(kinds("@Component(x) y").is_empty());
        assert!(kinds("a@b.c x").is_empty());
        assert!(kinds("@typing").is_empty());
    }

    #[test]
    fn skills_and_models_need_a_name_and_a_space() {
        let skill = |name: &str| TokenKind::Skill { name: name.into() };
        assert_eq!(kinds("$review now")[0].0, skill("review"));
        assert!(kinds("$review").is_empty());
        assert!(kinds("costs $20 or $20k ").is_empty());
        assert_eq!(kinds("$1e5x ")[0].0, skill("1e5x"));
        let model = TokenKind::Model {
            instance: "codex".into(),
            model: "gpt-5.1".into(),
        };
        assert_eq!(kinds("use model:codex/gpt-5.1. now"), []);
        assert_eq!(kinds("use model:codex/gpt-5.1 now")[0].0, model);
        assert_eq!(trim_model_slug("GPT-6.1-Sol[1m]"), "GPT-6.1-Sol[1m]");
        assert_eq!(trim_model_slug("opus)."), "opus");
    }

    #[test]
    fn context_references_win_over_mentions() {
        let thread = context_reference("thread", "thread_abc", "Replay [todo] list");
        assert_eq!(
            thread,
            "[Replay todo list](t3-context://v1/thread/thread_abc)"
        );
        let text = format!("look {thread} @x ");
        let found = kinds(&text);
        assert_eq!(
            found[0],
            (
                TokenKind::Context {
                    kind: "thread".into(),
                    context_id: "thread_abc".into(),
                    label: "Replay todo list".into()
                },
                thread.as_str()
            )
        );
        assert_eq!(found[1].0, mention("x"));
        assert_eq!(context_ids(&text), ["thread_abc"]);
        assert!(context_references(&format!("```\n{thread}\n```")).is_empty());
    }

    #[test]
    fn context_ids_match_the_web() {
        assert_eq!(kind_scoped_id("thread", "abc-123"), "thread_abc-123");
        // `toComposerContextId` in Node.
        assert_eq!(context_id("thread_a b"), "thread_a-b-4fe845138b4e0b8a");
        assert_eq!(context_id("thread_日本"), "thread_-657c1823421adb78");
        assert_eq!(sanitize_label("  a\n[b]  ", "thread"), "a b");
        assert_eq!(sanitize_label(" ", "thread"), "thread");
    }

    #[test]
    fn replies_lead_the_message_once() {
        let opening = message_opening("Done\nI added clamp.", "").unwrap();
        assert_eq!(opening["start"], 0);
        assert_eq!(opening["end"], 19);
        assert_eq!(opening["prefix"], "");
        assert_eq!(opening["suffix"], "");
        let citation = citation("env", "t1", "m1", opening);
        let record = response_record(citation, "item-1");
        assert_eq!(record["contextId"], "response_m1");
        assert_eq!(record["label"], "Done I added clamp.");
        let sent = with_reply_reference("  hi", Some(&record));
        assert_eq!(
            sent,
            "[Done I added clamp.](t3-context://v1/response/response_m1)   hi"
        );
        assert_eq!(with_reply_reference(&sent, Some(&record)), sent);
    }

    #[test]
    fn openings_cut_at_300_units_with_context() {
        let text = format!("  {}", "word ".repeat(80));
        let opening = message_opening(&text, "").unwrap();
        assert_eq!(opening["text"].as_str().unwrap().len(), 300);
        assert_eq!(opening["start"], 1);
        assert_eq!(opening["end"], 301);
        assert_eq!(opening["prefix"], " ");
        assert_eq!(opening["suffix"].as_str().unwrap().len(), 32);
        assert_eq!(citation_label("a\n\nb"), "a b");
        let text = "Done\nI added clamp next to sum and the tests pass.";
        let selected = text_selection(text, 13, 18).unwrap();
        assert_eq!(selected["text"], "clamp");
        assert_eq!(selected["prefix"], "Done I added ");
        assert_eq!(selected["suffix"], " next to sum and the tests pass.");
        let start = selected["start"].as_u64().unwrap() as usize;
        assert_eq!(
            find_quote(text, "clamp", "Done I added ", " next to sum", start, start + 5),
            Some((start, start + 5))
        );
        assert_eq!(raw_offset("a  b", 2), 3);
        assert_eq!(find_quote("a b a b", "a", "", "", 99, 100), None);
        assert_eq!(citation_label(&"x".repeat(70)).chars().count(), 65);
    }
}
