//! ArrowUp and ArrowDown at the editor's edge walk the thread's sent prompts
//! (`composerPromptHistory.ts`, `navigatePromptHistory` in `composerCommandKey.ts`).

use super::ComposerView;
use crate::model::prompt;
use crate::model::thread::ThreadDetail;
use gpui_kit::*;
use serde_json::Value;

/// The recalled entry, and its text as recalled: typing over it leaves the history.
pub(super) struct Position {
    route: String,
    entry: String,
    recalled: String,
}

pub(super) struct Entry {
    id: String,
    prompt: String,
    records: Vec<Value>,
}

/// `buildComposerPromptHistoryEntries`: what the user typed, as the composer can hold it, with
/// the thread records its chips need. Repeats collapse into the latest.
pub(super) fn entries(detail: &ThreadDetail) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for item in detail.items.iter().filter(|i| i.kind == "user_message" && detail.visible(i)) {
        let raw = &item.raw;
        // Automations, agents and guests send user messages too; recall only the user's.
        let attributed = raw.pointer("/context/guest").is_some_and(|g| !g.is_null())
            || raw.get("scheduledTaskId").is_some_and(|v| !v.is_null())
            || raw.get("createdBy").and_then(Value::as_str) == Some("agent");
        if attributed {
            continue;
        }
        let records: Vec<Value> = raw
            .pointer("/context/records")
            .and_then(Value::as_array)
            .map(|records| {
                records
                    .iter()
                    .filter(|r| r.get("kind").and_then(Value::as_str) == Some("thread"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let kept: Vec<String> = records
            .iter()
            .filter_map(|r| r.get("contextId").and_then(Value::as_str).map(str::to_owned))
            .collect();
        let text = prompt::recallable_prompt(item.text(), &kept);
        if text.is_empty() {
            continue;
        }
        let referenced = prompt::context_ids(&text);
        let records = records
            .into_iter()
            .filter(|r| {
                r.get("contextId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| referenced.iter().any(|i| i == id))
            })
            .collect();
        let id = raw
            .get("messageId")
            .and_then(Value::as_str)
            .unwrap_or(&item.id)
            .to_owned();
        let entry = Entry {
            id,
            prompt: text,
            records,
        };
        match entries.last_mut() {
            Some(previous) if previous.prompt == entry.prompt => *previous = entry,
            _ => entries.push(entry),
        }
    }
    entries
}

/// `stepComposerPromptHistory`: the entry to recall, `Some(None)` to leave the history for an
/// empty draft, or `None` to let the key move the caret.
pub(super) fn step<'a>(
    entries: &'a [Entry],
    position: Option<(&str, &str)>,
    current: &str,
    backward: bool,
) -> Option<Option<&'a Entry>> {
    let active = position
        .filter(|(_, recalled)| *recalled == current)
        .and_then(|(id, recalled)| {
            entries
                .iter()
                .position(|e| e.id == id)
                .or_else(|| entries.iter().rposition(|e| e.prompt == recalled))
        });
    if backward {
        if active.is_none() && !current.is_empty() {
            return None;
        }
        let index = match active {
            None => entries.len().checked_sub(1)?,
            Some(index) => index.checked_sub(1)?,
        };
        return Some(Some(&entries[index]));
    }
    let index = active?;
    Some(entries.get(index + 1))
}

impl ComposerView {
    /// `navigatePromptHistory`, from the editor's first line up or its last line down.
    pub(super) fn navigate_history(
        &mut self,
        backward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.has_question(cx) || !self.route_attachments().is_empty() {
            return false;
        }
        let (current, cursor) = {
            let state = self.input.read(cx);
            (state.value().to_string(), state.cursor())
        };
        let position = self
            .history
            .as_ref()
            .filter(|p| p.route == self.route_key)
            .map(|p| (p.entry.clone(), p.recalled.clone()));
        if position.is_none() && !current.is_empty() {
            return false;
        }
        // The caret must be on the first line to go back and on the last to go forward.
        let cursor = cursor.min(current.len());
        let on_edge = if backward {
            !current[..cursor].contains('\n')
        } else {
            !current[cursor..].contains('\n')
        };
        if !on_edge {
            return false;
        }
        let entries = entries(&self.thread.read(cx).detail);
        let Some(target) = step(
            &entries,
            position.as_ref().map(|(id, recalled)| (id.as_str(), recalled.as_str())),
            &current,
            backward,
        ) else {
            return false;
        };
        let (prompt, records) = match target {
            Some(entry) => {
                self.history = Some(Position {
                    route: self.route_key.clone(),
                    entry: entry.id.clone(),
                    recalled: entry.prompt.clone(),
                });
                (entry.prompt.clone(), entry.records.clone())
            }
            None => {
                self.history = None;
                (String::new(), Vec::new())
            }
        };
        self.thread_contexts.insert(self.route_key.clone(), records);
        self.set_prompt(prompt, window, cx);
        self.close_menu();
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, step};

    fn entry(id: &str, prompt: &str) -> Entry {
        Entry {
            id: id.into(),
            prompt: prompt.into(),
            records: Vec::new(),
        }
    }

    #[test]
    fn walks_back_from_an_empty_draft_and_forward_out_again() {
        let entries = [entry("a", "first"), entry("b", "second")];
        let back = step(&entries, None, "", true).unwrap().unwrap();
        assert_eq!(back.prompt, "second");
        let back = step(&entries, Some(("b", "second")), "second", true).unwrap().unwrap();
        assert_eq!(back.prompt, "first");
        assert!(step(&entries, Some(("a", "first")), "first", true).is_none());
        let forward = step(&entries, Some(("a", "first")), "first", false).unwrap().unwrap();
        assert_eq!(forward.prompt, "second");
        assert!(step(&entries, Some(("b", "second")), "second", false).unwrap().is_none());
    }

    #[test]
    fn a_typed_draft_keeps_its_arrows() {
        let entries = [entry("a", "first")];
        assert!(step(&entries, None, "typing", true).is_none());
        assert!(step(&entries, Some(("a", "first")), "first edited", true).is_none());
        assert!(step(&entries, None, "", false).is_none());
    }
}
