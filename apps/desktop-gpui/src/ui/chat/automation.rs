//! Messages a scheduled task sent (`resolveUserMessagePresentation`'s automation attribution):
//! the timeline folds them behind `FoldedMessageHeader`, titled by their task
//! (`useScheduledTaskTitle`), with a link to it.

use crate::model::str_field;
use crate::state::Stores;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::*;
use serde_json::Value;

/// The scheduled tasks stream the timeline keeps while a thread shows an automation's message.
pub const STREAM: &str = "chat-automations";

/// What an automation's message shows: its text without a legacy prefix, and its task.
#[derive(Clone, Debug, PartialEq)]
pub struct Automation {
    pub text: String,
    pub task_id: Option<String>,
}

/// `LEGACY_AUTOMATION_PREFIX`: `[Triggered by schedule task: …]` and a blank line.
fn legacy_prefix(text: &str) -> Option<usize> {
    let rest = text.strip_prefix("[Triggered by schedule task: ")?;
    let close = rest.find([']', '\r', '\n'])?;
    if !rest[close..].starts_with(']') || close == 0 {
        return None;
    }
    let after = &rest[close + 1..];
    let after = after.strip_prefix("\r\n").or_else(|| after.strip_prefix('\n'))?;
    let after = after.strip_prefix("\r\n").or_else(|| after.strip_prefix('\n'))?;
    Some(text.len() - after.len())
}

/// `LEGACY_AUTOMATION_MESSAGE_ID`: `scheduled-task-message:<task>:<n>:scheduled|manual`.
fn legacy_task_id(id: &str) -> Option<&str> {
    let rest = id.strip_prefix("scheduled-task-message:")?;
    let rest = rest.strip_suffix(":scheduled").or_else(|| rest.strip_suffix(":manual"))?;
    let (task, number) = rest.rsplit_once(':')?;
    (!task.is_empty() && !number.is_empty() && number.chars().all(|c| c.is_ascii_digit())).then_some(task)
}

/// `resolveUserMessagePresentation` when it says `automation`; a guest's message never is.
pub fn presentation(message: &Value) -> Option<Automation> {
    if message.pointer("/context/guest").is_some() {
        return None;
    }
    let text = str_field(message, "text").unwrap_or_default();
    if let Some(task) = str_field(message, "scheduledTaskId") {
        return Some(Automation { text: text.to_owned(), task_id: Some(task.to_owned()) });
    }
    let prefix = legacy_prefix(text)?;
    let task = str_field(message, "messageId").or_else(|| str_field(message, "id")).and_then(legacy_task_id);
    (task.is_some() || str_field(message, "createdBy") == Some("agent"))
        .then(|| Automation { text: text[prefix..].to_owned(), task_id: task.map(str::to_owned) })
}

/// `useScheduledTaskTitle`, from whichever scheduled tasks list this client holds.
pub fn task_title(stores: &Stores, task_id: &str, cx: &App) -> Option<String> {
    let streams = &stores.streams.read(cx).items;
    [STREAM, crate::ui::details::automations::STREAM, crate::ui::settings::scheduled::STREAM_KEY]
        .iter()
        .filter_map(|key| streams.get(*key)?.get("tasks")?.as_array())
        .flatten()
        .find(|task| str_field(task, "id") == Some(task_id))
        .and_then(|task| str_field(task, "title"))
        .map(str::to_owned)
}

/// The fold's summary: the task's title, else the text's first line.
pub fn summary(stores: &Stores, automation: &Automation, cx: &App) -> String {
    automation
        .task_id
        .as_deref()
        .and_then(|id| task_title(stores, id, cx))
        .unwrap_or_else(|| automation.text.trim().lines().next().unwrap_or_default().to_owned())
}

/// `FoldedMessageHeader` for an automation: its icon and label, the summary, and the chevron.
pub fn folded_header(id: impl Into<ElementId>, summary: String, expanded: bool, cx: &App) -> Stateful<Div> {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .id(id.into())
        .w_full()
        .min_w_0()
        .gap_1p5()
        .rounded(px(16.))
        .px_3()
        .py_2()
        .tw_sm()
        .cursor_pointer()
        .child(lucide(Lucide::CalendarClock).size(px(16.)).flex_none().text_color(muted))
        .child(div().flex_none().text_color(muted).child(crate::i18n::t("Automation")))
        .child(div().flex_1().min_w_0().truncate().child(crate::ui::text::nfc(&summary).into_owned()))
        .child(
            lucide(if expanded { Lucide::ChevronUp } else { Lucide::ChevronDown })
                .size(px(14.))
                .flex_none()
                .text_color(muted),
        )
}

#[cfg(test)]
mod tests {
    use super::{Automation, presentation};
    use serde_json::json;

    #[test]
    fn scheduled_messages_and_legacy_prefixed_ones_are_automations() {
        assert_eq!(
            presentation(&json!({"text": "Check CI", "scheduledTaskId": "task-1"})),
            Some(Automation { text: "Check CI".into(), task_id: Some("task-1".into()) })
        );
        let legacy = "[Triggered by schedule task: Nightly]\n\nRun the checks";
        assert_eq!(
            presentation(&json!({"text": legacy, "messageId": "scheduled-task-message:task-2:3:manual"})),
            Some(Automation { text: "Run the checks".into(), task_id: Some("task-2".into()) })
        );
        assert_eq!(
            presentation(&json!({"text": legacy, "createdBy": "agent"})),
            Some(Automation { text: "Run the checks".into(), task_id: None })
        );
        assert_eq!(presentation(&json!({"text": legacy})), None);
        assert_eq!(presentation(&json!({"text": "hi", "createdBy": "agent"})), None);
        assert_eq!(
            presentation(&json!({"text": "x", "scheduledTaskId": "t", "context": {"guest": {"name": "G", "text": "x"}}})),
            None
        );
    }
}
