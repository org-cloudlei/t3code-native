//! What an agent's request cards show and send: `client-runtime/src/secretRequest.ts`,
//! `linkRequest.ts`, `handoffRequest.ts` and `feedbackRequest.ts`, and the approval text of
//! `client-runtime/src/state/threadRequests.ts`.

use super::thread::TurnItem;
use crate::i18n::{t, t_ctx, t_with};
use serde_json::{Value, json};

fn field<'a>(item: &'a TurnItem, key: &str) -> Option<&'a str> {
    item.raw.get(key).and_then(Value::as_str)
}

/// How a request card reads: its form, a line for a fork's inherited copy, or its outcome.
#[derive(Clone, Debug, PartialEq)]
pub enum Display {
    Pending,
    /// A request inherited from another thread can only be answered where it was asked.
    Elsewhere(String),
    Answered { outcome: Outcome, label: String },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// Saved, linked, accepted or sent.
    Done,
    /// Declined, ended, closed.
    Ended,
    Failed,
}

/// `secretRequestDisplay`.
pub fn secret_display(item: &TurnItem) -> Display {
    match field(item, "secretStatus").unwrap_or("pending") {
        "pending" if item.local => Display::Pending,
        "pending" => Display::Elsewhere(t("Waiting for an answer in the original thread")),
        "saved" => Display::Answered {
            outcome: Outcome::Done,
            label: t("Saved securely and kept private"),
        },
        "declined" => Display::Answered {
            outcome: Outcome::Ended,
            label: t("Declined"),
        },
        _ => Display::Answered {
            outcome: Outcome::Ended,
            label: t("Request ended"),
        },
    }
}

/// `SecretRequestInput`: one value the card asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct SecretInput {
    /// The field name, or "" for a request without fields.
    pub key: String,
    pub label: String,
    pub placeholder: String,
    /// Masked, with a toggle to show it.
    pub secret: bool,
}

/// `secretRequestInputs`.
pub fn secret_inputs(item: &TurnItem) -> Vec<SecretInput> {
    match item.raw.get("fields").and_then(Value::as_array) {
        None => vec![SecretInput {
            key: String::new(),
            label: field(item, "label").unwrap_or("").to_owned(),
            placeholder: field(item, "placeholder").map_or_else(|| t("Paste the secret"), str::to_owned),
            secret: true,
        }],
        Some(fields) => fields
            .iter()
            .map(|f| SecretInput {
                key: f.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
                label: f.get("label").and_then(Value::as_str).unwrap_or("").to_owned(),
                placeholder: f.get("placeholder").and_then(Value::as_str).unwrap_or("").to_owned(),
                secret: f.get("secret").and_then(Value::as_bool) != Some(false),
            })
            .collect(),
    }
}

/// `secretRequestPrivacyNote`: a `file` request lets the agent's commands read the value.
pub fn secret_privacy_note(item: &TurnItem) -> String {
    if field(item, "delivery") != Some("file") {
        t("Stored securely, never shown to the agent")
    } else if item.raw.get("fields").is_none() {
        t("Kept out of chat, in a private file this agent's commands can read for 24 hours")
    } else {
        t("Kept out of chat, in private files this agent's commands can read for 24 hours")
    }
}

/// `secretRequestPageUrl`: only http(s) with a host.
fn page_url(raw: &str) -> Option<url::Url> {
    let url = url::Url::parse(raw.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|h| !h.is_empty()))
        .then_some(url)
}

/// Drops trailing sentence punctuation; a `)` stays when the link opened a matching `(`.
fn trim_punctuation(link: &str) -> &str {
    let mut end = link.len();
    while end > 0 {
        let last = link[..end].chars().last().unwrap_or(' ');
        if !".,;:!?)".contains(last) {
            break;
        }
        let kept = &link[..end];
        if last == ')' && kept.matches('(').count() + 1 > kept.matches(')').count() {
            break;
        }
        end -= last.len_utf8();
    }
    &link[..end]
}

/// The one distinct http(s) link in `reason`, for agents that put it there instead of `url`.
fn reason_link(reason: &str) -> Option<String> {
    let mut links: Vec<String> = Vec::new();
    let mut rest = reason;
    while let Some(start) = rest.find("http") {
        let tail = &rest[start..];
        if !(tail.starts_with("http://") || tail.starts_with("https://")) {
            rest = &tail[4..];
            continue;
        }
        let before = rest[..start].chars().last();
        let end = tail
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(c, '<' | '>' | '"' | '\'' | '`')
                    || (before == Some('(') && c == ')')
                    || (before == Some('[') && c == ']')
            })
            .unwrap_or(tail.len());
        let link = match before {
            Some('`') | Some('<') => &tail[..end],
            _ => trim_punctuation(&tail[..end]),
        };
        let link = link.trim_end_matches(['*', '_']);
        let normal = page_url(link).map(|u| u.to_string()).unwrap_or_else(|| link.to_owned());
        if !links.contains(&normal) {
            links.push(normal);
        }
        rest = &tail[end..];
    }
    (links.len() == 1).then(|| links.remove(0))
}

/// `secretRequestLink`: the page to open, and its host.
pub fn secret_link(item: &TurnItem) -> Option<(String, String)> {
    let raw = field(item, "url")
        .map(str::to_owned)
        .or_else(|| reason_link(field(item, "reason").unwrap_or("")))?;
    let url = page_url(&raw)?;
    let host = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap_or("")),
        None => url.host_str().unwrap_or("").to_owned(),
    };
    Some((url.to_string(), host))
}

/// `secretRequestAnswerInput`: `None` until every input has a value.
pub fn secret_answer(item: &TurnItem, values: Option<&[(String, String)]>) -> Option<Value> {
    let base = |answer: Value| {
        json!({"threadId": item.raw.get("threadId"), "turnItemId": item.id, "answer": answer})
    };
    let Some(values) = values else {
        return Some(base(json!({"type": "decline"})));
    };
    let entries: Vec<(String, String)> = secret_inputs(item)
        .iter()
        .map(|input| {
            let value = values
                .iter()
                .find(|(key, _)| *key == input.key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default();
            (input.key.clone(), value)
        })
        .collect();
    if entries.iter().any(|(_, v)| v.is_empty()) {
        return None;
    }
    if item.raw.get("fields").is_none() {
        let secret = entries.first().map(|(_, v)| v.clone()).unwrap_or_default();
        return Some(base(json!({"type": "save", "secret": secret})));
    }
    let map: serde_json::Map<String, Value> =
        entries.into_iter().map(|(k, v)| (k, Value::String(v))).collect();
    Some(base(json!({"type": "save", "values": map})))
}

/// Known failure reasons by error tag, as the contracts' error classes word them.
fn failure_reason(tag: &str, reason: &str) -> Option<&'static str> {
    Some(match (tag, reason) {
        ("SecretRequestError", "load_failed") => "Could not load the secret request.",
        ("SecretRequestError", "not_found") => "This secret request no longer exists.",
        ("SecretRequestError", "already_answered") => "This secret request was already answered.",
        ("SecretRequestError", "fields_mismatch") => {
            "This request asks for different values. Update the app and try again."
        }
        ("SecretRequestError", "agent_stopped") => {
            "The agent that asked has stopped, so this secret can't be used."
        }
        ("SecretRequestError", "store_failed") => "Could not store the secret.",
        ("SecretRequestError", "reference_unreadable") => {
            "Could not read the secret from the secret provider."
        }
        ("SecretRequestError", "record_failed") => {
            "Saved the secret, but could not update the request."
        }
        ("PeerLinkRequestError", "load_failed") => "Could not load the link request.",
        ("PeerLinkRequestError", "not_found") => "This link request no longer exists.",
        ("PeerLinkRequestError", "already_answered") => "This link request was already answered.",
        ("PeerLinkRequestError", "record_failed") => "Could not update the link request.",
        ("AgentFeedbackRequestError", "load_failed") => "Could not load the feedback report.",
        ("AgentFeedbackRequestError", "not_found") => "This feedback report no longer exists.",
        ("AgentFeedbackRequestError", "already_answered") => {
            "This feedback report was already answered."
        }
        ("AgentFeedbackRequestError", "feedback_off") => {
            "Agent feedback is off, so this report was not sent."
        }
        ("AgentFeedbackRequestError", "record_failed") => "Could not record your answer.",
        _ => return None,
    })
}

/// `secretRequestFailureMessage` and its link and feedback twins: only known server errors pass
/// their message through, so a typed value or pairing code never reaches the UI.
pub fn failure_message(error: &str, tags: &[&str], generic: &str) -> String {
    let Some(failure) = super::vcs::failure_error(error) else {
        return generic.to_owned();
    };
    let tag = failure.get("_tag").and_then(Value::as_str).unwrap_or("");
    if !tags.contains(&tag) && tag != "EnvironmentAuthorizationError" {
        return generic.to_owned();
    }
    let reason = failure.get("reason").and_then(Value::as_str).unwrap_or("");
    failure_reason(tag, reason)
        .map(str::to_owned)
        .or_else(|| {
            failure
                .get("message")
                .and_then(Value::as_str)
                .filter(|m| !m.trim().is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| generic.to_owned())
}

/// `accessConfig`: an access level's label and what it allows.
pub fn access_label(access: &str) -> (String, String) {
    match access {
        "read-only" => (
            t("Read only"),
            t("Read projects and threads. Cannot start, message or change anything."),
        ),
        "auto-accept-edits" => (t("Auto-accept edits"), t("Auto-approve edits, ask before other actions.")),
        "auto" => (
            t_ctx("Auto", "permission mode, provider approves routine actions"),
            t("Supported providers approve routine actions; others still ask."),
        ),
        "full-access" => (t("Full access"), t("Allow commands and edits without prompts.")),
        _ => (
            t_ctx("Supervised", "permission mode, agent asks before acting"),
            t("Ask before commands and file changes."),
        ),
    }
}

pub const ACCESS_LEVELS: [&str; 5] =
    ["read-only", "approval-required", "auto-accept-edits", "auto", "full-access"];

/// The http(s) origin of an address, which is what the server links.
fn origin_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.origin().ascii_serialization())
}

/// `linkDestination`.
pub fn link_destination(address: &str) -> String {
    origin_of(address).unwrap_or_else(|| address.trim().to_owned())
}

/// `linkRequestTargetName`.
pub fn link_target_name(item: &TurnItem) -> String {
    field(item, "url").map_or_else(|| t("a machine"), link_destination)
}

/// `linkRequestDisplay`.
pub fn link_display(item: &TurnItem) -> Display {
    match field(item, "linkStatus").unwrap_or("pending") {
        "pending" if item.local => Display::Pending,
        "pending" => Display::Elsewhere(t("Waiting for an answer in the original thread")),
        "linked" => {
            let target = field(item, "linkedLabel")
                .map(str::to_owned)
                .or_else(|| field(item, "url").map(link_destination));
            let access = field(item, "linkedAccess").map(|a| access_label(a).0);
            let label = match (target, access) {
                (None, None) => t("Linked a machine"),
                (Some(target), None) => t_with("Linked {target}", &[("target", &target)]),
                (None, Some(access)) => t_with("Linked a machine · {access}", &[("access", &access)]),
                (Some(target), Some(access)) => {
                    t_with("Linked {target} · {access}", &[("target", &target), ("access", &access)])
                }
            };
            Display::Answered {
                outcome: Outcome::Done,
                label,
            }
        }
        "declined" => Display::Answered {
            outcome: Outcome::Ended,
            label: t("Declined"),
        },
        "failed" => Display::Answered {
            outcome: Outcome::Failed,
            label: match field(item, "failure") {
                Some(failure) => t_with("Could not link: {failure}", &[("failure", failure)]),
                None => t("Could not link: the other environment refused"),
            },
        },
        _ => Display::Answered {
            outcome: Outcome::Ended,
            label: t("Request ended"),
        },
    }
}

/// `hintRank`: how well a machine's name matches the agent's hint (often the user's own words),
/// `None` when it does not.
pub fn hint_rank(label: &str, hint: &str) -> Option<u8> {
    let words = |text: &str| {
        let joined = text
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        format!(" {joined} ")
    };
    let name = label.trim().to_lowercase();
    let lowered = hint.trim().to_lowercase();
    let wanted = ["my ", "our ", "the "]
        .iter()
        .find_map(|p| lowered.strip_prefix(p).map(str::trim_start))
        .unwrap_or(&lowered);
    if name == wanted {
        Some(0)
    } else if name.starts_with(wanted) {
        Some(1)
    } else if name.contains(wanted) {
        Some(2)
    } else if words(wanted).contains(&words(&name)) {
        Some(3)
    } else {
        None
    }
}

/// `linkRequestDefaultAccess`.
pub fn link_default_access(item: &TurnItem) -> String {
    field(item, "requestedAccess").unwrap_or("approval-required").to_owned()
}

/// What a link answer links to: a machine this environment already links to, or an address.
pub enum LinkAnswer<'a> {
    Existing(&'a str),
    Address {
        url: &'a str,
        access: &'a str,
        code: &'a str,
    },
    Decline,
}

/// `linkRequestAnswerInput`: `None` for a link with a blank address or code.
pub fn link_answer(item: &TurnItem, answer: LinkAnswer) -> Option<Value> {
    let answer = match answer {
        LinkAnswer::Decline => json!({"type": "decline"}),
        LinkAnswer::Existing(environment) => {
            json!({"type": "use-existing", "environmentId": environment})
        }
        LinkAnswer::Address { url, access, code } => {
            let (url, code) = (url.trim(), code.trim());
            if url.is_empty() || code.is_empty() {
                return None;
            }
            json!({"type": "link", "urls": [url], "access": access, "pairingCode": code})
        }
    };
    Some(json!({"threadId": item.raw.get("threadId"), "turnItemId": item.id, "answer": answer}))
}

/// `handoffRequestDisplay`.
pub fn handoff_display(item: &TurnItem) -> Display {
    match field(item, "handoffStatus").unwrap_or("pending") {
        "pending" if item.local => Display::Pending,
        "pending" => Display::Elsewhere(t("Waiting in the original thread")),
        "accepted" => Display::Answered {
            outcome: Outcome::Done,
            label: match field(item, "acceptedLabel") {
                Some(machine) => t_with("Accepted for {machine}", &[("machine", machine)]),
                None => t("Accepted"),
            },
        },
        "declined" => Display::Answered {
            outcome: Outcome::Ended,
            label: t("Declined"),
        },
        _ => Display::Answered {
            outcome: Outcome::Ended,
            label: t("Closed"),
        },
    }
}

/// `feedbackRequestDisplay`.
pub fn feedback_display(item: &TurnItem) -> Display {
    match field(item, "feedbackStatus").unwrap_or("pending") {
        "pending" if item.local => Display::Pending,
        "pending" => Display::Elsewhere(t("Waiting in the original thread")),
        "sent" => Display::Answered {
            outcome: Outcome::Done,
            label: t("Sent"),
        },
        "declined" => Display::Answered {
            outcome: Outcome::Ended,
            label: t("Not sent"),
        },
        _ => Display::Answered {
            outcome: Outcome::Ended,
            label: t("Closed without sending"),
        },
    }
}

/// `feedbackCardPreview`: exactly what Send sends.
pub fn feedback_preview(item: &TurnItem, include_conversation: bool) -> Value {
    let mut preview = item.raw.get("preview").cloned().unwrap_or(Value::Null);
    if include_conversation
        && let (Some(trace), Some(object)) =
            (item.raw.get("conversationTrace"), preview.as_object_mut())
    {
        object.insert("trace".into(), trace.clone());
    }
    preview
}

/// `feedbackPreviewFields`: the report's fields in reading order, empty ones left out.
pub fn feedback_fields(preview: &Value) -> Vec<(String, String)> {
    let text = |key: &str| preview.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
    let kind = match preview.get("kind").and_then(Value::as_str) {
        Some("bug") => t("Bug"),
        Some("confusing") => t("Confusing"),
        Some("missing_capability") => t("Missing capability"),
        Some("wrong_docs") => t("Wrong docs"),
        _ => t("Other"),
    };
    [
        (t("Kind"), kind),
        (t("About"), text("subject")),
        (t("Expected"), text("expected")),
        (t("Happened"), text("actual")),
        (t("Did instead"), text("workaround")),
    ]
    .into_iter()
    .filter(|(_, value)| !value.is_empty())
    .collect()
}

/// `feedbackTraceLines`: one line per outline entry, and its message text.
pub fn feedback_trace_lines(trace: &Value) -> Vec<(String, Option<String>)> {
    let seconds = |ms: i64| {
        if ms < 10_000 {
            format!("{:.1} s", ms as f64 / 1000.)
        } else {
            format!("{:.0} s", ms as f64 / 1000.)
        }
    };
    trace
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|entry| {
            let s = |key: &str| entry.get(key).and_then(Value::as_str);
            let what = if s("type") == Some("tool") {
                [
                    Some(s("tool").unwrap_or("tool").to_owned()),
                    s("outcome").map(str::to_owned),
                    entry.get("durationMs").and_then(Value::as_i64).map(seconds),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
            } else {
                let speaker = if s("type") == Some("user") { t("You") } else { t("Agent") };
                let count = entry.get("length").and_then(Value::as_i64).unwrap_or(0);
                t_with(
                    "{count, plural, one {{speaker} · {count} character} other {{speaker} · {count} characters}}",
                    &[("speaker", &speaker), ("count", &crate::i18n::number(count))],
                )
            };
            let turn = entry.get("turn").and_then(Value::as_i64).unwrap_or(0);
            let line = t_with("Turn {turn} · {what}", &[("turn", &crate::i18n::number(turn)), ("what", &what)]);
            (line, s("text").map(str::to_owned))
        })
        .collect()
}

/// The turns the outline holds message text for, counted back to the oldest such turn.
fn text_span(trace: &Value) -> i64 {
    let turns = trace.get("turns").and_then(Value::as_i64).unwrap_or(0);
    let oldest = trace
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|e| e.get("text").is_some())
        .filter_map(|e| e.get("turn").and_then(Value::as_i64))
        .min();
    oldest.map_or(0, |oldest| turns - oldest + 1)
}

/// `feedbackTraceSummary`.
pub fn feedback_trace_summary(trace: &Value) -> String {
    let turns = trace.get("turns").and_then(Value::as_i64).unwrap_or(0);
    let text_turns = text_span(trace);
    let truncated = if trace.get("truncated").and_then(Value::as_bool) == Some(true) { "yes" } else { "no" };
    t_with(
        "Outline of {turns, plural, one {{turns} recent turn} other {{turns} recent turns}}, {textTurns, plural, =0 {no message text} one {message text of the last turn} other {message text of the last {textTurns} turns}}{truncated, select, yes {, shortened to fit} other {}}",
        &[
            ("turns", &crate::i18n::number(turns)),
            ("textTurns", &crate::i18n::number(text_turns)),
            ("truncated", truncated),
        ],
    )
}

/// `feedbackConversationHint`.
pub fn feedback_conversation_hint(trace: &Value) -> String {
    t_with(
        "Adds the text of your messages and the agent's replies in the last {textTurns, plural, one {turn} other {{textTurns} turns}}.",
        &[("textTurns", &crate::i18n::number(text_span(trace)))],
    )
}

/// `ApprovalTextPart`: a run of text, or the names of characters a screen would not draw.
#[derive(Clone, Debug, PartialEq)]
pub struct TextPart {
    pub text: String,
    pub named: bool,
}

/// `APPROVAL_TEXT_LIMIT` in UTF-8 bytes rather than UTF-16 units.
const LIMIT: usize = 100_000;
const TAIL: usize = 4_000;
const NAMED_RUNS: usize = 2_000;
const TAIL_NAMED_RUNS: usize = 200;

/// Control, format and separator characters, which draw as nothing or reorder text.
fn undrawn(c: char) -> bool {
    matches!(c, '\0'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
        || matches!(
            c,
            '\u{ad}'
                | '\u{34f}'
                | '\u{61c}'
                | '\u{115f}'
                | '\u{1160}'
                | '\u{17b4}'
                | '\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

fn emoji_like(c: char) -> bool {
    matches!(c as u32, 0x1f000..=0x1faff | 0x2600..=0x27bf | 0x2300..=0x23ff | 0x2b00..=0x2bff)
}

/// A joiner or presentation selector that is part of an emoji.
fn inside_emoji(chars: &[char], index: usize) -> bool {
    let c = chars[index];
    let before = index.checked_sub(1).map(|i| chars[i]);
    let after = chars.get(index + 1).copied();
    match c {
        '\u{fe0f}' | '\u{fe0e}' => {
            before.is_some_and(emoji_like)
                || (c == '\u{fe0f}'
                    && before.is_some_and(|b| b.is_ascii_digit() || b == '#' || b == '*')
                    && after == Some('\u{20e3}'))
        }
        '\u{200d}' => after.is_some_and(emoji_like) && before.is_some_and(|b| emoji_like(b) || b == '\u{fe0f}' || ('\u{1f3fb}'..='\u{1f3ff}').contains(&b)),
        _ => false,
    }
}

fn name(c: char) -> String {
    match c {
        '\r' => "\\r".into(),
        '\u{8}' => "\\b".into(),
        '\u{1b}' => "\\e".into(),
        _ => format!("U+{:04X}", c as u32),
    }
}

/// Parts of `text`, at most `runs` runs of named characters, each with the bytes it covers.
fn scan(text: &str, runs: usize) -> (Vec<(TextPart, usize)>, usize) {
    let chars: Vec<char> = text.chars().collect();
    let mut parts: Vec<(TextPart, usize)> = Vec::new();
    let (mut plain, mut plain_len) = (String::new(), 0);
    let (mut names, mut names_len) = (String::new(), 0);
    let mut count = 0;
    let mut consumed = 0;
    for (index, c) in chars.iter().enumerate() {
        let hidden = undrawn(*c) && *c != '\n' && *c != '\t' && !inside_emoji(&chars, index);
        if hidden {
            if names.is_empty() {
                if count == runs {
                    break;
                }
                count += 1;
                if !plain.is_empty() {
                    let text = std::mem::take(&mut plain);
                    parts.push((TextPart { text, named: false }, std::mem::take(&mut plain_len)));
                }
            }
            names.push_str(&name(*c));
            names_len += c.len_utf8();
        } else {
            if !names.is_empty() {
                let text = std::mem::take(&mut names);
                parts.push((TextPart { text, named: true }, std::mem::take(&mut names_len)));
            }
            plain.push(*c);
            plain_len += c.len_utf8();
        }
        consumed += c.len_utf8();
    }
    if !names.is_empty() {
        parts.push((TextPart { text: names, named: true }, names_len));
    }
    if !plain.is_empty() {
        parts.push((TextPart { text: plain, named: false }, plain_len));
    }
    (parts, consumed)
}

/// `approvalTextParts`: the text with undrawn characters named, cut in the middle when it is
/// too long to show; returns the beginning, the end, and how much is left out between them.
pub fn approval_text(text: &str) -> (Vec<TextPart>, Vec<TextPart>, usize) {
    let floor = |at: usize| {
        let mut at = at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let parts = |list: Vec<(TextPart, usize)>| list.into_iter().map(|(p, _)| p).collect::<Vec<_>>();
    let head_end = if text.len() > LIMIT { floor(LIMIT - TAIL) } else { text.len() };
    let (head, stop) = scan(&text[..head_end], NAMED_RUNS);
    if stop == text.len() {
        return (parts(head), Vec::new(), 0);
    }
    let mut tail_start = stop.max(text.len().saturating_sub(TAIL));
    while !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    let (mut tail, _) = scan(&text[tail_start..], usize::MAX);
    // Past its runs the end keeps the last of them.
    let named: Vec<usize> = tail
        .iter()
        .enumerate()
        .filter(|(_, (p, _))| p.named)
        .map(|(i, _)| i)
        .collect();
    if named.len() > TAIL_NAMED_RUNS {
        let first = named[named.len() - TAIL_NAMED_RUNS - 1] + 1;
        tail_start += tail[..first].iter().map(|(_, len)| len).sum::<usize>();
        tail.drain(..first);
    }
    if tail_start == stop {
        let mut all = parts(head);
        all.extend(parts(tail));
        return (all, Vec::new(), 0);
    }
    let hidden = text[stop..tail_start].encode_utf16().count();
    (parts(head), parts(tail), hidden)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(raw: Value) -> TurnItem {
        TurnItem::parse(raw, true).unwrap()
    }

    #[test]
    fn secret_cards_read_their_status() {
        let pending = item(json!({"id": "s", "type": "secret_request", "secretStatus": "pending", "label": "API key", "reason": "Get it at https://example.com/keys."}));
        assert_eq!(secret_display(&pending), Display::Pending);
        assert_eq!(
            secret_link(&pending),
            Some(("https://example.com/keys".into(), "example.com".into()))
        );
        assert_eq!(secret_inputs(&pending)[0].placeholder, "Paste the secret");
        assert!(secret_answer(&pending, Some(&[(String::new(), " ".into())])).is_none());
        let answer = secret_answer(&pending, Some(&[(String::new(), " sk-1 ".into())])).unwrap();
        assert_eq!(answer["answer"], json!({"type": "save", "secret": "sk-1"}));
        let inherited = TurnItem::parse(pending.raw.clone(), false).unwrap();
        assert!(matches!(secret_display(&inherited), Display::Elsewhere(_)));
    }

    #[test]
    fn link_cards_read_their_outcome() {
        let linked = item(json!({"id": "l", "type": "link_request", "linkStatus": "linked", "url": "https://box.ts.net/path", "linkedAccess": "auto"}));
        assert_eq!(
            link_display(&linked),
            Display::Answered { outcome: Outcome::Done, label: "Linked https://box.ts.net · Auto".into() }
        );
    }

    #[test]
    fn failures_pass_only_known_errors() {
        let error = r#"rpc failure: {"_tag":"Fail","error":{"_tag":"SecretRequestError","reason":"already_answered"}}"#;
        assert_eq!(
            failure_message(error, &["SecretRequestError"], "generic"),
            "This secret request was already answered."
        );
        assert_eq!(failure_message("rpc failure: oops sk-123", &["SecretRequestError"], "generic"), "generic");
    }

    #[test]
    fn approval_text_names_undrawn_characters() {
        let (parts, tail, hidden) = approval_text("rm -rf /\u{202e}x\r");
        assert_eq!(hidden, 0);
        assert!(tail.is_empty());
        assert_eq!(
            parts,
            vec![
                TextPart { text: "rm -rf /".into(), named: false },
                TextPart { text: "U+202E".into(), named: true },
                TextPart { text: "x".into(), named: false },
                TextPart { text: "\\r".into(), named: true },
            ]
        );
        let long = "a".repeat(LIMIT + 10);
        let (_, tail, hidden) = approval_text(&long);
        assert_eq!(hidden, LIMIT + 10 - (LIMIT - TAIL) - TAIL);
        assert_eq!(tail[0].text.len(), TAIL);
    }

    #[test]
    fn feedback_summary_counts_text_turns() {
        let trace = json!({"turns": 4, "truncated": true, "entries": [{"turn": 3, "type": "user", "length": 12, "text": "hi"}, {"turn": 4, "type": "tool", "tool": "Read", "outcome": "ok", "durationMs": 1200}]});
        assert_eq!(
            feedback_trace_summary(&trace),
            "Outline of 4 recent turns, message text of the last 2 turns, shortened to fit"
        );
        assert_eq!(feedback_trace_lines(&trace)[1].0, "Turn 4 · Read · ok · 1.2 s");
    }
}
