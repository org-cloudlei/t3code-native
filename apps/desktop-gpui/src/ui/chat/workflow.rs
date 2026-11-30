//! A workflow coordinator's thread opens with its script (`resolveWorkflowOpening`). The plan
//! it shows lives on the parent's coordinator row, so the parent's detail is followed while
//! this thread opens with a script.

use super::ChatView;
use crate::model::subagent_workflow::{self as workflow, Opening};
use crate::model::timeline::Row;
use crate::state::ThreadStore;
use gpui_kit::*;

/// The parent thread followed for the opening, and whether this view opened its stream.
pub(super) struct OpeningParent {
    thread_id: String,
    store: Entity<ThreadStore>,
    owned: bool,
    _observe: Subscription,
}

impl ChatView {
    /// Follows the parent `workflowOpeningParentThreadId` names, and stops following the last.
    pub(super) fn sync_opening_parent(&mut self, cx: &mut Context<Self>) {
        let detail = &self.thread.read(cx).detail;
        let parent = workflow::opening_parent(&detail.thread, detail.first_user_message.as_ref());
        if self.opening_parent.as_ref().map(|p| &p.thread_id) == parent.as_ref() {
            return;
        }
        if let Some(old) = self.opening_parent.take()
            && old.owned
        {
            self.stores.release_side_thread(&old.thread_id, cx);
        }
        let Some(parent) = parent else { return };
        // The routed thread, or a side chat already open, is followed as it is.
        let routed = self.stores.thread.read(cx).thread_id.as_deref() == Some(parent.as_str());
        let held = self.stores.side_threads.read(cx).holds(&parent);
        let store = if routed {
            self.stores.thread.clone()
        } else {
            self.stores.open_side_thread(&parent, cx)
        };
        let observe = cx.observe(&store, |this, _, cx| this.opening_changed(cx));
        self.opening_parent = Some(OpeningParent {
            thread_id: parent,
            store,
            owned: !routed && !held,
            _observe: observe,
        });
    }

    /// A closed view stops following the parent it opened.
    pub(super) fn release_opening_parent(&mut self, cx: &mut App) {
        if let Some(parent) = self.opening_parent.take()
            && parent.owned
        {
            crate::state::Stores::get(cx).release_side_thread(&parent.thread_id, cx);
        }
    }

    /// The opening this thread's first message stands for, with the parent's plan when loaded.
    pub(super) fn workflow_opening(&self, cx: &App) -> Option<Opening> {
        let detail = &self.thread.read(cx).detail;
        let first = detail.first_user_message.as_ref()?;
        let parent = self.opening_parent.as_ref().map(|p| p.store.read(cx).detail.clone());
        let subagents = parent.as_ref().filter(|d| d.loaded).map(|d| d.entities.subagents.as_slice());
        workflow::opening(&detail.thread, Some(first), subagents)
    }

    /// The parent's subagents moved: the opening's row says so.
    fn opening_changed(&mut self, cx: &mut Context<Self>) {
        let Some(message) = self.workflow_opening(cx).map(|o| o.message_id) else {
            return;
        };
        let detail = self.thread.read(cx).detail.clone();
        let row = self.rows.iter().position(|row| {
            matches!(row, Row::User { item, .. }
                if detail.items.get(*item).and_then(|t| t.str("messageId")) == Some(message.as_str()))
        });
        if let Some(row) = row {
            self.list.splice(row..row + 1, 1);
            cx.notify();
        }
    }
}
