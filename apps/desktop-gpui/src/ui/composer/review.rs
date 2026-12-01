//! Review comments other surfaces hand the composer (`composerDraftStore`'s `addReviewComment`
//! and `removeReviewComment`): a chip at the caret, its record beside the draft.

use super::{ComposerView, route_key};
use crate::model::pr_review::ReviewContext;
use crate::model::prompt::{self, TokenKind};
use crate::state::Route;
use gpui_kit::*;
use serde_json::Value;
use std::collections::HashSet;

fn record_id(record: &Value) -> Option<&str> {
    record.get("contextId").and_then(Value::as_str)
}

/// `removeInlineContextReference`: every chip of `context_id`, with a space beside it.
pub fn remove_reference(text: &str, context_id: &str) -> String {
    let mut result = text.to_owned();
    let mut last_cut = None;
    let occurrences: Vec<(usize, usize)> = prompt::context_references(text)
        .into_iter()
        .filter(|t| matches!(&t.kind, TokenKind::Context { context_id: id, .. } if id == context_id))
        .map(|t| (t.start, t.end))
        .collect();
    for (mut start, mut end) in occurrences.into_iter().rev() {
        if result.as_bytes().get(end) == Some(&b' ') {
            end += 1;
        } else if start > 0 && result.as_bytes().get(start - 1) == Some(&b' ') {
            start -= 1;
        }
        result.replace_range(start..end, "");
        last_cut = Some(start);
    }
    if last_cut.is_some_and(|cut| cut >= result.len()) {
        result.truncate(result.trim_end().len());
    }
    result
}

impl ComposerView {
    /// `addReviewComment`: the comment's chip at the caret of `route`'s draft (after its text
    /// when another draft shows), once; adding it again only replaces its record.
    pub fn add_review_comment(&mut self, route: &Route, comment: &ReviewContext, window: &mut Window, cx: &mut Context<Self>) {
        let key = route_key(route);
        let context_id = comment.context_id();
        let records = self.thread_contexts.entry(key.clone()).or_default();
        let present = records.iter().any(|r| record_id(r) == Some(context_id.as_str()));
        records.retain(|r| record_id(r) != Some(context_id.as_str()));
        records.push(comment.record());
        if present {
            cx.notify();
            return;
        }
        let reference = format!("{} ", comment.reference());
        if key == self.route_key {
            let (value, cursor) = {
                let state = self.input.read(cx);
                (state.value().to_string(), state.cursor().min(state.value().len()))
            };
            // `ensureLeadingBoundary`.
            let lead = if cursor > 0 && !value[..cursor].ends_with(char::is_whitespace) { " " } else { "" };
            let text = format!("{lead}{reference}");
            let end = super::search::replacement_end(&value, cursor, &text);
            self.replace_range(cursor, end, &text, window, cx);
        } else {
            let draft = self.drafts.entry(key).or_default();
            if !draft.is_empty() && !draft.ends_with(char::is_whitespace) {
                draft.push(' ');
            }
            draft.push_str(&reference);
        }
        cx.notify();
    }

    /// A comment already in `route`'s draft takes a newer record (its lines moved).
    pub fn refresh_review_comment(&mut self, route: &Route, comment: &ReviewContext, cx: &mut Context<Self>) {
        let context_id = comment.context_id();
        let Some(records) = self.thread_contexts.get_mut(&route_key(route)) else { return };
        if let Some(record) = records.iter_mut().find(|r| record_id(r) == Some(context_id.as_str())) {
            *record = comment.record();
            cx.notify();
        }
    }

    /// `removeReviewComment`: the record and its chips leave `route`'s draft.
    pub fn remove_review_comment(&mut self, route: &Route, comment_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let key = route_key(route);
        let context_id = prompt::kind_scoped_id("review-comment", comment_id);
        let Some(records) = self.thread_contexts.get_mut(&key) else { return };
        let before = records.len();
        records.retain(|r| record_id(r) != Some(context_id.as_str()));
        if records.len() == before {
            return;
        }
        if key == self.route_key {
            let value = self.input.read(cx).value().to_string();
            let next = remove_reference(&value, &context_id);
            if next != value {
                self.set_prompt(next, window, cx);
            }
        } else if let Some(draft) = self.drafts.get_mut(&key) {
            *draft = remove_reference(draft, &context_id);
        }
        cx.notify();
    }

    /// Which of `ids` still have their chip in `route`'s prompt (`promptCommentIds`).
    pub fn review_comment_ids<'a>(&self, route: &Route, ids: impl IntoIterator<Item = &'a str>, cx: &App) -> HashSet<String> {
        let key = route_key(route);
        let prompt = if key == self.route_key {
            self.input.read(cx).value().to_string()
        } else {
            self.drafts.get(&key).cloned().unwrap_or_default()
        };
        let referenced = prompt::context_ids(&prompt);
        let records = self.thread_contexts.get(&key);
        ids.into_iter()
            .filter(|id| {
                let context_id = prompt::kind_scoped_id("review-comment", id);
                referenced.contains(&context_id)
                    && records.is_some_and(|r| r.iter().any(|r| record_id(r) == Some(context_id.as_str())))
            })
            .map(str::to_owned)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::remove_reference;

    #[test]
    fn a_removed_chip_takes_its_space_with_it() {
        let chip = "[a.ts L1](t3-context://v1/review-comment/review-comment_x)";
        assert_eq!(remove_reference(&format!("see {chip} now"), "review-comment_x"), "see now");
        assert_eq!(remove_reference(&format!("see {chip}"), "review-comment_x"), "see");
        assert_eq!(remove_reference(&format!("{chip} {chip} ok"), "review-comment_x"), "ok");
        assert_eq!(remove_reference("nothing here", "review-comment_x"), "nothing here");
    }
}
