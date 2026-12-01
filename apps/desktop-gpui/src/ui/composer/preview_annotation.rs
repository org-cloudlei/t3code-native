//! `addPreviewAnnotation` and `addImage`: a browser annotation joins its thread's draft as a
//! chip, with its screenshot as an image; `onSendAnnotation` then sends the draft.

use super::{ComposerView, route_key};
use crate::model::browser::annotation;
use crate::model::prompt;
use crate::state::Route;
use gpui_kit::*;
use serde_json::Value;

impl ComposerView {
    pub fn attach_preview_annotation(
        &mut self,
        thread_id: &str,
        payload: &Value,
        screenshot: Option<Vec<u8>>,
        send: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let record = annotation::context_record(payload);
        let Some((context_id, kind, label)) = prompt::record_reference(&record) else {
            return;
        };
        let key = route_key(&Route::Thread(thread_id.to_owned()));
        let records = self.thread_contexts.entry(key.clone()).or_default();
        records.retain(|r| r.get("contextId").and_then(Value::as_str) != Some(context_id.as_str()));
        records.push(record);
        let reference = prompt::context_reference(&kind, &context_id, &label);
        if key != self.route_key {
            let draft = self.drafts.entry(key).or_default();
            if !prompt::context_ids(draft).contains(&context_id) {
                if !draft.is_empty() && !draft.ends_with(char::is_whitespace) {
                    draft.push(' ');
                }
                draft.push_str(&reference);
                draft.push(' ');
            }
            cx.notify();
            return;
        }
        let prompt_text = self.input.read(cx).value().to_string();
        if !prompt::context_ids(&prompt_text).contains(&context_id) {
            self.insert_at_end(&format!("{reference} "), window, cx);
        }
        if let Some(png) = screenshot {
            let id = payload.get("id").and_then(Value::as_str).unwrap_or("annotation");
            self.attach_bytes(format!("preview-annotation-{id}.png"), png, window, cx);
        }
        if send {
            self.submit(false, window, cx);
        } else {
            self.focus(window, cx);
        }
        cx.notify();
    }
}
