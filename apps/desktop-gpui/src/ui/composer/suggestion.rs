//! The placeholder (`ComposerPromptEditorTiptap`'s own span in `text-placeholder`) and the
//! provider's predicted next prompt it can show (`usePromptSuggestion.ts`).

use super::ComposerView;
use crate::model::thread::Run;
use crate::state::Route;
use crate::theme;
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::*;
use crate::i18n::t;
use serde_json::Value;
use std::collections::HashSet;

/// `DEFAULT_COMPOSER_PLACEHOLDER`.
pub(super) const DEFAULT: &str = "Ask anything. @ files, $ skills, / commands";

/// Suggestions Escape dismissed, by the run that produced them, for every composer.
#[derive(Default)]
struct Dismissed(HashSet<String>);

impl Global for Dismissed {}

/// The subscription the composer holds: its stream key and thread.
pub(super) type Subscribed = Option<(String, String)>;

fn stream_key(thread_id: &str) -> String {
    format!("prompt-suggestion:{thread_id}")
}

/// `runRanAfter`: the later end, then the later ordinal.
fn ran_after(run: &Run, other: &Run) -> bool {
    let end = |r: &Run| r.completed_ms().unwrap_or(i64::MAX);
    if end(run) == end(other) {
        run.ordinal > other.ordinal
    } else {
        end(run) > end(other)
    }
}

fn never_started(run: &Run) -> bool {
    run.raw.get("startedAt").is_none_or(Value::is_null)
}

/// `latestExecutedRun`: queued runs and runs cancelled before they started never ran.
pub(super) fn latest_executed(runs: &[Run]) -> Option<&Run> {
    let mut latest: Option<&Run> = None;
    for run in runs {
        if run.status == "queued" || (run.status == "cancelled" && never_started(run)) {
            continue;
        }
        if latest.is_none_or(|l| ran_after(run, l)) {
            latest = Some(run);
        }
    }
    latest
}

/// `offeredPromptSuggestion`: the suggestion while the run that produced it is the thread's
/// latest completed run, skipping queued runs a steer cancelled before they started.
pub(super) fn offered(
    suggestion: &Value,
    latest: Option<(&str, &str, bool)>,
    runs: &[Run],
) -> Option<String> {
    let run_id = suggestion.get("runId").and_then(Value::as_str)?;
    let text = suggestion.get("text").and_then(Value::as_str)?;
    let (latest_id, latest_status, latest_started) = latest?;
    let announced = if latest_status != "cancelled" || latest_started {
        Some((latest_id, latest_status))
    } else {
        latest_executed(runs).map(|r| (r.id.as_str(), r.status.as_str()))
    };
    let skipped_unseen = announced.is_none_or(|(id, _)| id != latest_id)
        && !runs
            .iter()
            .any(|r| r.id == latest_id && r.status == "cancelled" && never_started(r));
    match announced {
        Some((id, "completed")) if !skipped_unseen && id == run_id => Some(text.to_owned()),
        _ => None,
    }
}

impl ComposerView {
    /// Subscribes to the routed thread's suggestion while suggestions are on and it has run.
    pub(super) fn sync_suggestion(&mut self, cx: &mut Context<Self>) {
        let config = &self.stores.view_config(cx).read(cx).config;
        // Older servers decode the missing setting as false, so true also proves the method exists.
        let enabled = config
            .settings
            .get("promptSuggestionsEnabled")
            .and_then(Value::as_bool)
            == Some(true);
        let wanted = match self.route(cx) {
            Route::Thread(id)
                if enabled
                    && self
                        .stores
                        .shell
                        .read(cx)
                        .shell
                        .thread(&id)
                        .is_some_and(|t| t.latest_run_id.is_some()) =>
            {
                Some((stream_key(&id), id))
            }
            _ => None,
        };
        if wanted == self.suggestion_stream {
            return;
        }
        if let Some((key, _)) = self.suggestion_stream.take() {
            self.stores.client.unsubscribe(key.clone());
            self.stores.streams.update(cx, |store, _| {
                store.items.remove(&key);
            });
        }
        if let Some((key, thread_id)) = &wanted {
            self.stores.client.subscribe(
                key.clone(),
                "orchestration.subscribePromptSuggestion",
                serde_json::json!({"threadId": thread_id}),
            );
        }
        self.suggestion_stream = wanted;
        self.suggestion = None;
        cx.notify();
    }

    /// The streamed suggestion changed: keep it and repaint only then.
    pub(super) fn read_suggestion(&mut self, cx: &mut Context<Self>) {
        let Some((key, _)) = &self.suggestion_stream else {
            return;
        };
        let value = self.stores.streams.read(cx).items.get(key).cloned();
        if value != self.suggestion {
            self.suggestion = value;
            cx.notify();
        }
    }

    /// The suggestion's run and text, unless Escape dismissed it.
    fn suggestion_for_thread(&self, cx: &App) -> Option<(String, String)> {
        let (_, thread_id) = self.suggestion_stream.as_ref()?;
        let suggestion = self.suggestion.as_ref()?;
        let shell = &self.stores.shell.read(cx).shell;
        let thread = shell.thread(thread_id)?;
        let latest = thread.latest_run_id.as_deref().map(|id| {
            (
                id,
                if thread.status == "idle" {
                    "completed"
                } else {
                    thread.status.as_str()
                },
                thread.latest_run_started_at.is_some(),
            )
        });
        let runs = &self.thread.read(cx).detail.runs;
        let text = offered(suggestion, latest, runs)?;
        let run_id = suggestion.get("runId")?.as_str()?.to_owned();
        let dismissed = cx
            .try_global::<Dismissed>()
            .is_some_and(|d| d.0.contains(&run_id));
        (!dismissed).then_some((run_id, text))
    }

    /// `offeredPromptSuggestion`: only where the default placeholder would show.
    pub(super) fn offered_suggestion(&self, cx: &App) -> Option<String> {
        let working = self.thread.read(cx).detail.active_run().is_some();
        let clear = !working
            && !self.sending
            && self.fresh_session_armed(cx).is_none()
            && self.route_attachments().is_empty()
            && self
                .thread_contexts
                .get(&self.route_key)
                .is_none_or(Vec::is_empty)
            && self.approval(cx).is_none()
            && !self.has_question(cx)
            && !self.project_selection_required(cx)
            && !self.provider_unavailable(cx)
            && !self.voice.read(cx).blocks_submission(cx);
        clear
            .then(|| self.suggestion_for_thread(cx))
            .flatten()
            .map(|(_, text)| text)
    }

    /// Tab, or the hint, fills an empty composer with the suggestion.
    pub(super) fn accept_suggestion(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.input.read(cx).value().is_empty() {
            return false;
        }
        let Some(text) = self.offered_suggestion(cx) else {
            return false;
        };
        self.replace_range(0, 0, &text, window, cx);
        cx.notify();
        true
    }

    /// Escape on an empty composer dismisses the suggestion, so Tab moves focus again.
    pub(super) fn dismiss_suggestion(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.input.read(cx).value().is_empty() || self.offered_suggestion(cx).is_none() {
            return false;
        }
        let Some((run_id, _)) = self.suggestion_for_thread(cx) else {
            return false;
        };
        cx.default_global::<Dismissed>().0.insert(run_id);
        cx.notify();
        true
    }

    /// The editor's placeholder, in the web's order of precedence, and whether it is the
    /// suggestion (which carries the Tab hint).
    pub(super) fn placeholder_text(&self, cx: &App) -> (SharedString, bool) {
        if let Some(approval) = self.approval(cx) {
            return (
                if approval.supports_feedback() && approval.is_live() {
                    t("Send feedback to decline this request")
                } else {
                    t("Send a message to decline and redirect the agent")
                }
                .into(),
                false,
            );
        }
        if let Some((_, questions, _)) = self.question_state(cx).filter(|_| self.has_question(cx)) {
            let question = questions.get(self.question_index.min(questions.len().saturating_sub(1)));
            let custom = question
                .and_then(|q| q.get("allowCustomAnswer"))
                .and_then(Value::as_bool)
                != Some(false);
            let no_options = question
                .and_then(|q| q.get("options"))
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty);
            return (
                if !custom {
                    t("Choose an option above")
                } else if no_options {
                    t("Type your answer")
                } else {
                    t("Type your own answer, or leave this blank to use the selected option")
                }
                .into(),
                false,
            );
        }
        if self.project_selection_required(cx) {
            return (t("Choose a project above to start a thread").into(), false);
        }
        if self.provider_unavailable(cx) {
            return (t("Enable a provider in Settings to send a message").into(), false);
        }
        match self.offered_suggestion(cx) {
            Some(text) => (text.into(), true),
            None => (t(DEFAULT).into(), false),
        }
    }

    /// The placeholder over the empty editor at its text origin, in the editor's font and
    /// leading. Only the Tab hint takes the pointer, so clicks reach the editor.
    pub(super) fn render_placeholder(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let empty = self.input.read(cx).value().is_empty()
            && self.route_attachments().is_empty()
            && self
                .thread_contexts
                .get(&self.route_key)
                .is_none_or(Vec::is_empty);
        if !empty {
            return None;
        }
        let (text, suggestion) = self.placeholder_text(cx);
        let theme = cx.theme().clone();
        let color = theme::extra(cx).placeholder;
        let hint = suggestion.then(|| {
            let border = theme.foreground.opacity(0.15);
            let hover = theme.foreground;
            // `ml-2 align-[1px]`, an outline `Kbd` that brightens on hover.
            h_flex()
                .h(px(22.75))
                .ml_2()
                .pb(px(1.))
                .child(
                    h_flex()
                        .id("suggestion-accept")
                        .h_5()
                        .min_w_5()
                        .px(px(5.))
                        .gap_1()
                        .justify_center()
                        .rounded(px(4.))
                        .border_1()
                        .border_b_2()
                        .border_color(border)
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .cursor_pointer()
                        .hover(move |k| k.text_color(hover))
                        .child("⇥ Tab")
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.accept_suggestion(window, cx) {
                                this.focus(window, cx);
                            }
                        })),
                )
        });
        Some(
            h_flex()
                .absolute()
                .top_0()
                .left(px(4.))
                .right(px(4.))
                .flex_wrap()
                .items_start()
                .text_color(color)
                .child(div().min_w_0().child(text))
                .children(hint)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::offered;
    use crate::model::thread::Run;
    use serde_json::{Value, json};

    fn run(id: &str, ordinal: i64, status: &str, started: bool) -> Run {
        let raw = json!({
            "id": id, "ordinal": ordinal, "status": status,
            "startedAt": if started { json!("2026-06-20T00:00:00Z") } else { Value::Null },
            "completedAt": "2026-06-20T00:00:00Z",
        });
        let mut detail = crate::model::thread::ThreadDetail::default();
        detail.apply(&json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
            "thread": {}, "visibleTurnItems": [], "runs": [raw], "runtimeRequests": []}}));
        detail.runs.remove(0)
    }

    #[test]
    fn offers_the_finished_turns_suggestion_after_a_steer() {
        let suggestion = json!({"runId": "run-1", "text": "run the tests"});
        let turn = run("run-1", 1, "completed", true);
        let steered = run("run-2", 2, "cancelled", false);
        let runs = vec![turn.clone(), steered];
        assert_eq!(
            offered(&suggestion, Some(("run-2", "cancelled", false)), &runs).as_deref(),
            Some("run the tests")
        );
        // A later run that did start replaces the earlier turn's suggestion.
        let stopped = run("run-2", 2, "cancelled", true);
        assert_eq!(
            offered(&suggestion, Some(("run-2", "cancelled", true)), &[turn.clone(), stopped]),
            None
        );
        // Detail that has not caught up with the shell yet offers nothing.
        assert_eq!(
            offered(&suggestion, Some(("run-2", "cancelled", false)), std::slice::from_ref(&turn)),
            None
        );
        assert_eq!(offered(&suggestion, Some(("run-1", "running", true)), &[turn]), None);
    }
}
