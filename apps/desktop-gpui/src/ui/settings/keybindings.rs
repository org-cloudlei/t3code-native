//! Settings → Keybindings (`apps/web/src/components/settings/KeybindingsSettings.tsx`): every
//! resolved binding by group, recording a new chord, editing its `when` clause in the builder,
//! resetting, unassigning and removing, adding a binding, and conflict warnings. Saves go
//! through `server.upsertKeybinding` / `server.removeKeybinding`; the rows follow the
//! `keybindingsUpdated` the server publishes after.

use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::kit;
use crate::model::keybinding_rows::{
    self as logic, Op, Row, Source, add_to_group, add_to_root, build_group, condition_parts,
    conflict_labels, edit_at, group_children, parse_when_draft, recorded_keybinding, remove_label,
    set_condition_name, set_condition_negated, unknown_variables, variable_options,
    when_expression,
};
use crate::model::keybindings::{Shortcut, When, key_parts, parse_when};
use crate::state::Stores;
use crate::ui::keys::{self, MAC};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;

/// The new keybinding row's id among the drafts.
const NEW: &str = "new";

/// `KeybindingRowDraftState`.
#[derive(Clone, Debug)]
struct Draft {
    key: String,
    when: Option<When>,
    when_valid: bool,
    /// A chord was taken since the field got focus; it shows the chord, not "Press shortcut".
    captured: bool,
}

impl Draft {
    fn of(row: &Row) -> Self {
        Self {
            key: row.key.clone(),
            when: row.rule.when.clone(),
            when_valid: true,
            captured: false,
        }
    }

    fn empty() -> Self {
        Self {
            key: String::new(),
            when: None,
            when_valid: true,
            captured: false,
        }
    }

    fn when_text(&self) -> String {
        when_expression(self.when.as_ref())
    }
}

/// The command picker of the new keybinding row.
struct Adding {
    command: Option<String>,
    search: Entity<InputState>,
    highlighted: usize,
    /// Each new row's picker is its own popover, so it opens by default every time.
    session: u64,
    _search: Subscription,
}

/// The open `when` builder: whose draft it edits, and its expression field.
struct WhenEditor {
    target: String,
    input: Entity<InputState>,
    error: Option<&'static str>,
    _input: Subscription,
}

pub struct KeybindingsPane {
    stores: Stores,
    pub search: Entity<InputState>,
    query: String,
    rows: Rc<Vec<Row>>,
    built_for: Option<(usize, String)>,
    drafts: HashMap<String, Draft>,
    adding: Option<Adding>,
    sessions: u64,
    /// Each shortcut field's focus, by row id; a focused one takes every keystroke.
    captures: HashMap<String, (FocusHandle, Subscription)>,
    saving: Option<String>,
    when: Option<WhenEditor>,
    menu_open: Option<String>,
    /// Where the keyboard goes when a field lets go of it (the Settings modal).
    settings_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl KeybindingsPane {
    pub fn new(settings_focus: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stores = Stores::get(cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search keybindings"));
        let view = cx.entity().downgrade();
        let subscriptions = vec![
            cx.subscribe(&search, |this, state, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.query = state.read(cx).value().to_string();
                    cx.notify();
                }
            }),
            cx.observe(&stores.config, |_, _, cx| cx.notify()),
            // `data-keybinding-capture`: a focused shortcut field takes keys before the keymap.
            cx.intercept_keystrokes(move |event, window, cx| {
                let taken = view
                    .update(cx, |this, cx| this.capture(&event.keystroke, window, cx))
                    .unwrap_or(false);
                if taken {
                    cx.stop_propagation();
                }
            }),
        ];
        Self {
            stores,
            search,
            query: String::new(),
            rows: Rc::new(Vec::new()),
            built_for: None,
            drafts: HashMap::new(),
            adding: None,
            sessions: 0,
            captures: HashMap::new(),
            saving: None,
            when: None,
            menu_open: None,
            settings_focus,
            _subscriptions: subscriptions,
        }
    }

    /// `useKeybindingCatalog`: rows rebuilt only when the rules or the send preference change.
    fn sync_rows(&mut self, cx: &App) {
        let rules = keys::rules(cx);
        let send = super::client_value(&self.stores.prefs.read(cx).prefs, "sendShortcut")
            .as_str()
            .unwrap_or("enter")
            .to_owned();
        let key = (Rc::as_ptr(&rules) as usize, send.clone());
        if self.built_for.as_ref() == Some(&key) {
            return;
        }
        self.rows = Rc::new(logic::build_rows(&rules, MAC, &send));
        self.built_for = Some(key);
        // A saved or removed row is gone; its draft with it.
        let rows = self.rows.clone();
        self.drafts
            .retain(|id, _| id == NEW || rows.iter().any(|row| row.id == *id));
    }

    fn row(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|row| row.id == id)
    }

    fn draft(&self, id: &str) -> Draft {
        match (self.drafts.get(id), self.row(id)) {
            (Some(draft), _) => draft.clone(),
            (None, Some(row)) => Draft::of(row),
            (None, None) => Draft::empty(),
        }
    }

    fn draft_mut(&mut self, id: &str) -> &mut Draft {
        let initial = self.draft(id);
        self.drafts.entry(id.to_owned()).or_insert(initial)
    }

    fn capture_focus(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        if let Some((focus, _)) = self.captures.get(id) {
            return focus.clone();
        }
        let focus = cx.focus_handle();
        let target = id.to_owned();
        let subscription = cx.on_focus(&focus, window, move |this, _, cx| {
            this.draft_mut(&target).captured = false;
            cx.notify();
        });
        self.captures
            .insert(id.to_owned(), (focus.clone(), subscription));
        focus
    }

    fn recording(&self, id: &str, window: &Window) -> bool {
        self.captures
            .get(id)
            .is_some_and(|(focus, _)| focus.is_focused(window))
            && !self.draft(id).captured
    }

    /// `captureKeybinding`: a bare Escape restores the row and lets go, Tab moves on unless
    /// recording, and any other chord becomes the draft.
    fn capture(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(target) = self
            .captures
            .iter()
            .find(|(_, (focus, _))| focus.is_focused(window))
            .map(|(id, _)| id.clone())
        else {
            return false;
        };
        let recording = !self.draft(&target).captured;
        if keystroke.key == "tab" && !recording {
            return false;
        }
        if keystroke.key == "escape" && !keystroke.modifiers.modified() {
            if target == NEW {
                let draft = self.draft_mut(NEW);
                draft.key.clear();
                draft.captured = true;
            } else if let Some(row) = self.row(&target).cloned() {
                let draft = self.draft_mut(&target);
                draft.key = row.key.clone();
                draft.captured = true;
                if row.is_unassigned && draft.when_text() == row.default_when {
                    draft.when = parse_when(&row.when);
                }
            }
            self.settings_focus.focus(window, cx);
            cx.notify();
            return true;
        }
        if let Some(next) = recorded_keybinding(keystroke, MAC) {
            self.set_key(&target, next);
            self.draft_mut(&target).captured = true;
            cx.notify();
        }
        true
    }

    /// `setKeyDraft`: giving an unassigned row a shortcut brings back its default condition.
    fn set_key(&mut self, target: &str, key: String) {
        let row = self.row(target).cloned();
        let draft = self.draft_mut(target);
        draft.key = key;
        if let Some(row) = row
            && row.is_unassigned
            && draft.when_text() == "false"
        {
            draft.when = parse_when(&row.default_when);
        }
    }

    fn start_recording(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.capture_focus(id, window, cx);
        self.draft_mut(id).captured = false;
        focus.focus(window, cx);
        cx.notify();
    }

    fn set_when(
        &mut self,
        target: &str,
        when: Option<When>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.draft_mut(target);
        draft.when = when.clone();
        draft.when_valid = true;
        if let Some(editor) = self.when.as_mut().filter(|e| e.target == target) {
            editor.error = None;
            let text = when_expression(when.as_ref());
            editor
                .input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        cx.notify();
    }

    fn open_when(&mut self, target: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.draft(target).when_text();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("Always"))
                .default_value(text)
        });
        let owner = target.to_owned();
        let subscription = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let text = input.read(cx).value().to_string();
            let parsed = parse_when_draft(&text);
            if let Some(editor) = this.when.as_mut() {
                editor.error = parsed.as_ref().err().copied();
            }
            let draft = this.draft_mut(&owner);
            draft.when_valid = parsed.is_ok();
            if let Ok(when) = parsed {
                draft.when = when;
            }
            cx.notify();
        });
        self.when = Some(WhenEditor {
            target: target.to_owned(),
            input,
            error: None,
            _input: subscription,
        });
        cx.notify();
    }

    /// Closing drops an unparsed draft and keeps the last valid value.
    fn close_when(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.when.take() {
            self.draft_mut(&editor.target).when_valid = true;
        }
        cx.notify();
    }

    fn start_adding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t_ctx("Search", "search field placeholder")));
        let subscription = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event
                && let Some(adding) = this.adding.as_mut()
            {
                adding.highlighted = 0;
                cx.notify();
            }
        });
        self.drafts.insert(NEW.to_owned(), Draft::empty());
        self.sessions += 1;
        self.adding = Some(Adding {
            command: None,
            search: search.clone(),
            highlighted: 0,
            session: self.sessions,
            _search: subscription,
        });
        window.on_next_frame(move |window, cx| search.update(cx, |s, cx| s.focus(window, cx)));
        cx.notify();
    }

    fn command_matches(&self, cx: &App) -> Vec<String> {
        let Some(adding) = &self.adding else {
            return Vec::new();
        };
        let query = adding.search.read(cx).value().trim().to_lowercase();
        logic::command_options(&keys::rules(cx))
            .into_iter()
            .filter(|command| {
                format!("{command} {} {}", logic::command_label(command), command_text(command))
                    .to_lowercase()
                    .contains(&query)
            })
            .collect()
    }

    /// `saveKeybinding`: one save at a time; the new row closes only on its own save.
    fn save(&mut self, input: Value, row_id: String, cx: &mut Context<Self>) {
        let Some(command) = input
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        let mut payload = json!({
            "command": command,
            "key": input.get("key").and_then(Value::as_str).unwrap_or_default().trim(),
        });
        if let Some(when) = input
            .get("when")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|w| !w.is_empty())
        {
            payload["when"] = json!(when);
        }
        if let Some(replace) = input.get("replace") {
            payload["replace"] = replace.clone();
        }
        self.saving = Some(command);
        let reply = self
            .stores
            .client
            .call_with_reply("server.upsertKeybinding", payload);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                match result {
                    Ok(Ok(_)) => {
                        this.drafts.remove(&row_id);
                        if row_id == NEW {
                            this.adding = None;
                        }
                    }
                    other => {
                        let error = match other {
                            Ok(Err(error)) => error,
                            _ => t("The keybinding was not saved."),
                        };
                        let toast = crate::state::Toast::error(t("Unable to save keybinding"))
                            .error_description(error);
                        this.stores.show_toast(toast, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, row: &Row, cx: &mut Context<Self>) {
        self.saving = Some(row.command.clone());
        let reply = self
            .stores
            .client
            .call_with_reply("server.removeKeybinding", target(row));
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                if !matches!(result, Ok(Ok(_))) {
                    let error = match result {
                        Ok(Err(error)) => error,
                        _ => t("The keybinding was not removed."),
                    };
                    let toast = crate::state::Toast::error(t("Unable to remove keybinding"))
                        .error_description(error);
                    this.stores.show_toast(toast, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save_row(&mut self, row: &Row, cx: &mut Context<Self>) {
        let draft = self.draft(&row.id);
        let when = draft.when_text();
        self.save(
            json!({
                "command": row.command,
                "key": draft.key,
                "when": when,
                "replace": target(row),
            }),
            row.id.clone(),
            cx,
        );
    }

    fn unassign(&mut self, row: &Row, cx: &mut Context<Self>) {
        if row.source != Source::Default {
            return;
        }
        self.save(
            json!({"command": row.command, "key": row.key, "when": "false", "replace": target(row)}),
            row.id.clone(),
            cx,
        );
    }

    fn reset(&mut self, row: &Row, cx: &mut Context<Self>) {
        let Some(default_key) = row.default_key.clone() else {
            return;
        };
        self.save(
            json!({
                "command": row.command,
                "key": default_key,
                "when": row.default_when,
                "replace": target(row),
            }),
            row.id.clone(),
            cx,
        );
    }
}

/// `rowKeybindingTarget`.
fn target(row: &Row) -> Value {
    let mut target = json!({"command": row.command, "key": row.key});
    if !row.when.trim().is_empty() {
        target["when"] = json!(row.when);
    }
    target
}

fn short_id(id: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

/// `Button size="sm"` (the default, primary variant).
fn primary_button(
    id: impl Into<ElementId>,
    label: String,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.primary.opacity(0.9);
    h_flex()
        .id(id.into())
        .flex_none()
        .h(px(28.))
        .px(px(9.))
        .rounded(px(8.))
        .bg(theme.primary)
        .tw_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.primary_foreground)
        .child(label)
        .map(|b| {
            if enabled {
                b.cursor_pointer().hover(move |s| s.bg(hover))
            } else {
                b.opacity(0.64)
            }
        })
}

/// `Toggle variant="outline" size="compact"`: "Not".
fn not_toggle(id: impl Into<ElementId>, pressed: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    h_flex()
        .id(id.into())
        .flex_none()
        .h(px(28.))
        .min_w(px(40.))
        .px(px(7.))
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.input)
        .bg(if pressed {
            theme.input
        } else {
            theme.background
        })
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(if pressed {
            theme.foreground
        } else {
            theme.muted_foreground
        })
        .cursor_pointer()
        .hover(move |s| s.bg(accent))
        .child(t_ctx("Not", "logical negation toggle"))
}

/// A 16px warning sign with its explanation on hover (`WarningTooltipIcon`).
fn warning(id: impl Into<ElementId>, label: String, size: f32, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let warn = theme.warning;
    div()
        .id(id.into())
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_color(warn)
        .hover(move |s| s.bg(warn.opacity(0.1)))
        .tooltip(tip(label))
        .child(lucide(Lucide::TriangleAlert).size(px(14.)))
}

/// `commandLabel` in the active locale.
fn command_text(command: &str) -> String {
    if let Some(n) = command.strip_prefix("thread.jump.") {
        return t_with("Thread: Jump: {n}", &[("n", n)]);
    }
    if let Some(n) = command.strip_prefix("modelPicker.jump.") {
        return t_with("Model Picker: Jump: {n}", &[("n", n)]);
    }
    let label = logic::command_label(command);
    match label.strip_prefix("Run Script: ") {
        Some(name) if command.starts_with("script.") => t_with("Run Script: {name}", &[("name", name)]),
        _ => t(&label),
    }
}

/// The add-condition and add-group buttons.
fn condition_button_label(group: bool) -> String {
    if group {
        t_ctx("Group", "button, adds a group of when-clause conditions")
    } else {
        t_ctx("Condition", "button, adds a when-clause condition")
    }
}

/// `KEYBINDING_SOURCE_LABELS`.
fn source_text(source: Source) -> String {
    t_ctx(source.label(), "keybinding source badge")
}

/// `KeybindingConflictWarning`.
fn conflict_warning(id: &str, labels: &[String], cx: &App) -> Option<Stateful<Div>> {
    let labels: Vec<String> = labels.iter().map(|label| t(label)).collect();
    let description = match labels.as_slice() {
        [] => return None,
        [one] => t_with("Conflicts with {command}.", &[("command", one)]),
        _ if labels.len() > 3 => t_with("Conflicts with {commands}, and more.", &[("commands", &labels[..3].join(", "))]),
        _ => t_with("Conflicts with {commands}.", &[("commands", &labels.join(", "))]),
    };
    let label = format!(
        "{description} {}",
        jsx("The most recent matching binding wins when both conditions can apply.")
    );
    Some(warning(
        SharedString::from(format!("conflict-{id}")),
        label,
        20.,
        cx,
    ))
}

/// `UnknownWhenVariableWarning`.
fn unknown_warning(id: impl Into<ElementId>, names: &[String], cx: &App) -> Option<Stateful<Div>> {
    let label = match names {
        [] => return None,
        [one] => t_with("Unknown condition: {condition}", &[("condition", one)]),
        _ => t_with("Unknown conditions: {conditions}", &[("conditions", &names.join(", "))]),
    };
    let label = format!(
        "{label}. {}",
        jsx("T3 Code does not recognize this condition yet. It can still be saved, but it may not match unless the runtime provides it.")
    );
    Some(warning(id, label, 18., cx))
}

/// `KeybindingPill`: the chord as `Kbd` chips.
fn pill(shortcut: &Shortcut, cx: &App) -> Div {
    h_flex().gap_1().children(
        key_parts(shortcut, MAC)
            .into_iter()
            .map(|part| kit::kbd(part, cx)),
    )
}

/// A change to one node of the clause; `None` removes it.
type NodeEdit = Rc<dyn Fn(&When) -> Option<When>>;

/// One node of the builder, at `path` in the draft's clause (`WhenExpressionNodeEditor`).
fn node_editor(
    pane: &Entity<KeybindingsPane>,
    target: &str,
    node: &When,
    path: Vec<usize>,
    removable: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let id = |what: &str| SharedString::from(format!("when-{what}-{}", path_key(&path)));
    let edit = {
        let (pane, target, path) = (pane.clone(), target.to_owned(), path.clone());
        Rc::new(move |f: NodeEdit, window: &mut Window, cx: &mut App| {
            pane.update(cx, |this, cx| {
                let Some(root) = this.draft(&target).when else {
                    return;
                };
                let next = edit_at(&root, &path, &*f);
                this.set_when(&target, next, window, cx);
            })
        })
    };
    let remove = removable.then(|| {
        let edit = edit.clone();
        let label = remove_label(node, path.len());
        kit::ghost_icon_button(id("remove"), Lucide::Minus, 28., 14., cx)
            .tooltip(tip(t(label)))
            .on_click(move |_, window, cx| edit(Rc::new(|_| None), window, cx))
    });
    if let Some((name, negated)) = condition_parts(node) {
        let toggle = {
            let edit = edit.clone();
            not_toggle(id("not"), negated, cx).on_click(move |_, window, cx| {
                edit(
                    Rc::new(move |n| Some(set_condition_negated(n, !negated))),
                    window,
                    cx,
                )
            })
        };
        let mut options = variable_options();
        if !options.contains(&name) {
            options.insert(0, name.clone());
        }
        let pick = {
            let edit = edit.clone();
            move |value: SharedString, window: &mut Window, cx: &mut App| {
                let value = value.to_string();
                edit(
                    Rc::new(move |n| Some(set_condition_name(n, &value))),
                    window,
                    cx,
                )
            }
        };
        let select = kit::select(
            id("variable"),
            options
                .iter()
                .map(|o| kit::choice(o.clone(), o.clone()))
                .collect(),
            name.clone(),
            pick,
        )
        .width(200.)
        .menu_width(220.);
        let unknown = (!logic::is_known_variable(&name)).then(|| vec![name.clone()]);
        return h_flex()
            .gap_2()
            .px_2()
            .py_2()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(theme.background.opacity(0.6))
            .child(toggle)
            .child(div().flex_1().min_w_0().child(select))
            .children(unknown.and_then(|names| unknown_warning(id("unknown"), &names, cx)))
            .children(remove)
            .into_any_element();
    }
    let nested = |child: AnyElement, cx: &App| {
        let line = cx.theme().border.opacity(0.7);
        div()
            .relative()
            .pl_4()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(6.))
                    .w_px()
                    .bg(line),
            )
            .child(
                div()
                    .absolute()
                    .top_4()
                    .left(px(6.))
                    .h_px()
                    .w(px(10.))
                    .bg(line),
            )
            .child(child)
    };
    let frame = |depth: usize| {
        v_flex().gap_2().p_2().rounded(px(8.)).border_1().map(|d| {
            if depth > 0 {
                d.border_color(theme.border.opacity(0.7))
                    .bg(theme.background.opacity(0.55))
            } else {
                d.border_color(theme.border.opacity(0.6))
                    .bg(theme.muted.opacity(0.1))
            }
        })
    };
    if let When::Not(inner) = node {
        let toggle = {
            let edit = edit.clone();
            not_toggle(id("not"), true, cx).on_click(move |_, window, cx| {
                edit(
                    Rc::new(|n| match n {
                        When::Not(inner) => Some((**inner).clone()),
                        other => Some(other.clone()),
                    }),
                    window,
                    cx,
                )
            })
        };
        let mut child_path = path.clone();
        child_path.push(0);
        return frame(path.len())
            .child(
                h_flex()
                    .gap_2()
                    .child(toggle)
                    .child(div().flex_1())
                    .children(remove),
            )
            .child(nested(
                node_editor(pane, target, inner, child_path, false, cx),
                cx,
            ))
            .into_any_element();
    }
    let Some((op, children)) = group_children(node) else {
        return div().into_any_element();
    };
    let set_op = {
        let edit = edit.clone();
        move |value: SharedString, window: &mut Window, cx: &mut App| {
            let op = if value == "or" { Op::Or } else { Op::And };
            edit(
                Rc::new(move |n| {
                    let (_, children) = group_children(n)?;
                    build_group(children, op)
                }),
                window,
                cx,
            )
        }
    };
    let operator = kit::select(
        id("operator"),
        vec![
            kit::choice("and", t_ctx("and", "logical operator in a when clause")),
            kit::choice("or", t_ctx("or", "logical operator in a when clause")),
        ],
        if op == Op::Or { "or" } else { "and" },
        set_op,
    )
    .width(96.);
    let add = |what: &'static str, group: bool| {
        let edit = edit.clone();
        kit::outline_button(
            id(what),
            Some(Lucide::Plus),
            condition_button_label(group),
            true,
            cx,
        )
        .on_click(move |_, window, cx| {
            edit(Rc::new(move |n| Some(add_to_group(n, group))), window, cx)
        })
    };
    let header = h_flex()
        .flex_wrap()
        .gap_2()
        .child(operator)
        .child(add("add-condition", false))
        .child(add("add-group", true))
        .child(div().flex_1())
        .children(remove);
    let rows = children.iter().enumerate().map(|(index, child)| {
        let mut child_path = path.clone();
        child_path.push(index);
        nested(node_editor(pane, target, child, child_path, true, cx), cx).into_any_element()
    });
    frame(path.len())
        .child(header)
        .child(v_flex().gap_2().children(rows))
        .into_any_element()
}

fn path_key(path: &[usize]) -> String {
    if path.is_empty() {
        return "root".into();
    }
    path.iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join("-")
}

/// `WhenExpressionBuilder`: the expression field over the visual editor.
fn builder(pane: &Entity<KeybindingsPane>, target: &str, cx: &App) -> Div {
    let theme = cx.theme().clone();
    let this = pane.read(cx);
    let draft = this.draft(target);
    let Some(editor) = this.when.as_ref().filter(|e| e.target == target) else {
        return div();
    };
    let error = editor.error;
    let unknown = if error.is_none() {
        unknown_variables(draft.when.as_ref())
    } else {
        Vec::new()
    };
    let root_add = |what: &'static str, group: bool, primary: bool| {
        let (pane, target) = (pane.clone(), target.to_owned());
        let label = condition_button_label(group);
        let button = if primary {
            primary_button(
                SharedString::from(format!("when-root-{what}")),
                label,
                error.is_none(),
                cx,
            )
            .gap(px(6.))
            .child(lucide(Lucide::Plus).size(px(14.)).mx(px(-2.)))
            .flex_row_reverse()
        } else {
            kit::outline_button(
                SharedString::from(format!("when-root-{what}")),
                Some(Lucide::Plus),
                label,
                error.is_none(),
                cx,
            )
        };
        button.when(error.is_none(), |b| {
            b.on_click(move |_, window, cx| {
                pane.update(cx, |this, cx| {
                    let value = this.draft(&target).when;
                    this.set_when(
                        &target,
                        Some(add_to_root(value.as_ref(), group)),
                        window,
                        cx,
                    );
                })
            })
        })
    };
    let field = h_flex()
        .h(px(30.))
        .rounded(px(8.))
        .border_1()
        .border_color(if error.is_some() {
            theme.danger
        } else {
            theme.input
        })
        .bg(theme.background)
        .shadow(kit::shadow_xs())
        .child(
            div().flex_1().min_w_0().child(
                Input::new(&editor.input)
                    .appearance(false)
                    .h(px(28.))
                    .px(px(9.))
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(12.)),
            ),
        )
        .children(unknown_warning("when-unknown", &unknown, cx).map(|w| div().pr_1().child(w)));
    let visual = match &draft.when {
        Some(value) => node_editor(pane, target, value, Vec::new(), true, cx),
        None => div()
            .rounded(px(6.))
            .border_1()
            .border_dashed()
            .border_color(theme.border.opacity(0.8))
            .bg(theme.muted.opacity(0.15))
            .p_3()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(root_add("empty-condition", false, true))
                    .child(root_add("empty-group", true, false)),
            )
            .into_any_element(),
    };
    v_flex()
        .w(px(544.))
        .gap_3()
        .child(
            h_flex()
                .items_start()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .tw_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(t("When")),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(root_add("condition", false, false))
                        .child(root_add("group", true, false)),
                ),
        )
        .child(
            v_flex()
                .gap(px(6.))
                .child(field)
                .children(error.map(|message| {
                    h_flex()
                        .gap(px(6.))
                        .text_size(px(11.))
                        .text_color(theme.danger)
                        .child(lucide(Lucide::CircleX).size(px(14.)))
                        .child(message)
                })),
        )
        .child(
            div()
                .relative()
                .child(
                    div()
                        .when(error.is_some(), |d| d.opacity(0.5))
                        .child(visual),
                )
                .when(error.is_some(), |d| {
                    // `inert` under the parse error: the tree waits for a valid expression.
                    d.child(
                        div()
                            .id("when-invalid")
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme.danger.opacity(0.3))
                            .bg(theme.background.opacity(0.75))
                            .p_4()
                            .tw_xs()
                            .text_color(theme.danger)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(jsx("Fix the expression above to continue editing visually.")),
                    )
                }),
        )
}

impl KeybindingsPane {
    /// `WhenClauseControl`: the clause as a ghost button opening the builder.
    fn when_control(&self, target: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let expression = self.draft(target).when_text();
        let pane = cx.entity();
        let open_target = target.to_owned();
        let trigger = h_flex()
            .id(SharedString::from(format!(
                "when-trigger-{}",
                short_id(target)
            )))
            .min_w_0()
            .h(px(20.))
            .px(px(6.))
            .gap_1()
            .rounded(px(6.))
            .font_family(theme.mono_font_family.clone())
            .text_size(px(11.))
            .line_height(px(16.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if expression.is_empty() {
                theme.muted_foreground
            } else {
                theme.foreground
            })
            .cursor_pointer()
            .hover({
                let accent = theme.accent;
                move |s| s.bg(accent)
            })
            .child(div().min_w_0().truncate().child(if expression.is_empty() {
                t("Always")
            } else {
                expression
            }))
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(14.))
                    .flex_none()
                    .text_color(theme.muted_foreground.opacity(0.6)),
            );
        let content_target = target.to_owned();
        let content_pane = pane.clone();
        Popover::new(SharedString::from(format!("when-{}", short_id(target))))
            .appearance(false)
            .anchor(Anchor::TopLeft)
            .trigger(popup::trigger(trigger))
            .on_open_change(move |open, window, cx| {
                let open = *open;
                pane.update(cx, |this, cx| {
                    if open {
                        this.open_when(&open_target, window, cx)
                    } else {
                        this.close_when(cx)
                    }
                })
            })
            .content(move |_, _, cx| {
                popup::surface(cx)
                    .p_4()
                    .child(builder(&content_pane, &content_target, cx))
            })
            .into_any_element()
    }

    /// `KeybindingKeyControl` and the new row's field: the pill, or the field that records.
    fn key_control(
        &mut self,
        id: &str,
        row: Option<&Row>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let draft = self.draft(id);
        let recording = self.recording(id, window);
        let dirty = row.is_some_and(|row| draft.key != row.key || draft.when_text() != row.when);
        let mut out = Vec::new();
        if let Some(row) = row {
            let saving = self.saving.as_deref() == Some(row.command.as_str());
            if dirty {
                let enabled = !saving && !draft.key.trim().is_empty() && draft.when_valid;
                let row = row.clone();
                out.push(
                    primary_button(
                        SharedString::from(format!("save-{}", short_id(id))),
                        if saving { t("Saving") } else { t_ctx("Save", "verb") },
                        enabled,
                        cx,
                    )
                    .when(enabled, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| this.save_row(&row, cx)))
                    })
                    .into_any_element(),
                );
            }
            let show_pill = !recording && draft.key == row.key && !row.key.is_empty() && !dirty;
            if show_pill {
                let target = id.to_owned();
                let accent = theme.accent;
                let border = theme.border.opacity(0.7);
                let content = if row.is_unassigned {
                    div()
                        .tw_sm()
                        .text_color(theme.muted_foreground)
                        .child(t("Unassigned"))
                        .into_any_element()
                } else {
                    pill(&row.rule.shortcut, cx).into_any_element()
                };
                out.push(
                    h_flex()
                        .id(SharedString::from(format!("pill-{}", short_id(id))))
                        .h(px(28.))
                        .px(px(6.))
                        .mr(px(-6.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(transparent_black())
                        .cursor_pointer()
                        .hover(move |s| s.bg(accent).border_color(border))
                        .child(content)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_recording(&target, window, cx)
                        }))
                        .into_any_element(),
                );
                return out;
            }
        }
        let focus = self.capture_focus(id, window, cx);
        let (text, placeholder) = if recording {
            (String::new(), "Press shortcut")
        } else {
            (draft.key.clone(), "Unassigned")
        };
        let target = id.to_owned();
        let frame = div()
            .id(SharedString::from(format!("capture-{}", short_id(id))))
            .key_context(crate::model::keybindings::CAPTURE)
            .w(px(178.))
            .h(px(28.))
            .px(px(9.))
            .flex()
            .items_center()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(theme.background)
            .shadow(kit::shadow_xs())
            .font_family(theme.mono_font_family.clone())
            .tw_sm()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.start_recording(&target, window, cx)
                }),
            )
            .child(if text.is_empty() {
                div()
                    .truncate()
                    .text_color(theme.muted_foreground)
                    .child(t(placeholder))
            } else {
                div().truncate().text_color(theme.foreground).child(text)
            });
        out.push(crate::ui::widgets::input_focus_ring(frame, &focus, cx).into_any_element());
        out
    }

    /// `KeybindingRowMenu`, shown on the row's hover.
    fn row_menu(
        &self,
        row: &Row,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let can_reset = row.source == Source::Custom && row.default_key.is_some();
        let can_unassign = row.source == Source::Default;
        let can_remove = row.source != Source::Default && !row.is_unassigned;
        if !(can_reset || can_unassign || can_remove) {
            return None;
        }
        let saving = self.saving.is_some();
        let open = self.menu_open.as_deref() == Some(row.id.as_str());
        let pane = cx.entity();
        let trigger = kit::ghost_icon_button(
            SharedString::from(format!("menu-{}", short_id(&row.id))),
            Lucide::Ellipsis,
            28.,
            14.,
            cx,
        );
        let menu_row = row.clone();
        let open_row = row.id.clone();
        let popover = Popover::new(SharedString::from(format!(
            "row-menu-{}",
            short_id(&row.id)
        )))
        .appearance(false)
        .anchor(Anchor::TopRight)
        .trigger(popup::trigger(trigger))
        .on_open_change({
            let pane = pane.clone();
            move |open, _, cx| {
                let open = *open;
                let id = open_row.clone();
                pane.update(cx, |this, cx| {
                    this.menu_open = open.then_some(id);
                    cx.notify();
                })
            }
        })
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let danger = cx.theme().danger;
            let item = |id: &'static str, label: String, destructive: bool, cx: &App| {
                popup::item(id, cx)
                    .when(destructive, |i| i.text_color(danger))
                    .when(saving, |i| i.opacity(0.64))
                    .child(label)
            };
            let act = |f: fn(&mut KeybindingsPane, &Row, &mut Context<KeybindingsPane>)| {
                let (pane, popover, row) = (pane.clone(), popover.clone(), menu_row.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    popover.update(cx, |p, cx| p.dismiss(window, cx));
                    if !saving {
                        pane.update(cx, |this, cx| f(this, &row, cx));
                    }
                }
            };
            popup::menu(cx)
                .when(can_reset, |m| {
                    m.child(item("reset", jsx("Reset to default"), false, cx).on_click(act(Self::reset)))
                })
                .when(can_unassign, |m| {
                    m.child(
                        item("unassign", t_ctx("Unassign", "verb, removes the key from a keyboard shortcut"), true, cx)
                            .on_click(act(Self::unassign)),
                    )
                })
                .when(can_remove, |m| {
                    m.child(
                        item("remove", t_ctx("Remove", "verb, removes a keybinding"), true, cx)
                            .on_click(act(Self::remove)),
                    )
                })
        });
        Some(
            div()
                .flex()
                .items_center()
                .when(!open, |d| {
                    d.opacity(0.).group_hover(group, |s| s.opacity(1.))
                })
                .child(popover)
                .into_any_element(),
        )
    }

    fn render_row(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let draft = self.draft(&row.id);
        let dirty = draft.key != row.key || draft.when_text() != row.when;
        let label = command_text(&row.command);
        let row_key = short_id(&row.id);
        let badge = match row.source {
            Source::Default => None,
            source => Some(
                kit::badge(source_text(source), 10., theme.foreground, theme.background)
                    .border_1()
                    .border_color(theme.input),
            ),
        };
        let title = h_flex()
            .id(SharedString::from(format!("title-{row_key}")))
            .gap_2()
            .tooltip(tip(row.command.clone()))
            .child(label.clone())
            .children(badge);
        let description = if row.is_unassigned && !dirty {
            div()
                .child(jsx("No keyboard shortcut assigned. Click Unassigned to set one."))
                .into_any_element()
        } else {
            h_flex()
                .h(px(24.))
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(12.))
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child(t("When")),
                )
                .child(self.when_control(&row.id, cx))
                .into_any_element()
        };
        let conflicts = conflict_labels(&self.rows, &row.id, &draft.key, &draft.when_text(), MAC);
        let group = SharedString::from(format!("settings-row-kb-{row_key}"));
        let menu = self.row_menu(row, group, cx);
        let key = self.key_control(&row.id, Some(row), window, cx);
        kit::row(format!("kb-{row_key}"), title)
            .desc(description)
            .control(
                h_flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(6.))
                    .children(conflict_warning(&row_key, &conflicts, cx))
                    .children(menu)
                    .children(key),
            )
            .into_any_element()
    }

    /// `NewKeybindingCommandSelect`: commands with the chords they already have.
    fn command_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(adding) = &self.adding else {
            return div().into_any_element();
        };
        let label = adding
            .command
            .as_deref()
            .map(command_text)
            .unwrap_or_else(|| t("Command"));
        let trigger = h_flex()
            .id("new-keybinding-command")
            .w(px(224.))
            .h(px(28.))
            .pl(px(9.))
            .pr(px(5.))
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(theme.background)
            .shadow(kit::shadow_xs())
            .tw_sm()
            .text_color(if adding.command.is_some() {
                theme.foreground
            } else {
                theme.muted_foreground
            })
            .cursor_pointer()
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                lucide(Lucide::ChevronsUpDown)
                    .size(px(14.))
                    .flex_none()
                    .text_color(theme.muted_foreground.opacity(0.7)),
            );
        let pane = cx.entity();
        let search = adding.search.clone();
        Popover::new(SharedString::from(format!(
            "new-keybinding-command-{}",
            adding.session
        )))
        .appearance(false)
        .anchor(Anchor::TopLeft)
        .default_open(true)
        .track_focus(&search.read(cx).focus_handle(cx))
        .trigger(popup::trigger(trigger))
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let this = pane.read(cx);
            let matches = this.command_matches(cx);
            let highlighted = this.adding.as_ref().map_or(0, |a| a.highlighted);
            let mut previews: HashMap<String, Vec<(String, String)>> = HashMap::new();
            for row in this.rows.iter() {
                for label in &row.preview_labels {
                    previews
                        .entry(row.command.clone())
                        .or_default()
                        .push((label.clone(), row.when.clone()));
                }
            }
            let theme = cx.theme().clone();
            let pick = {
                let (pane, popover) = (pane.clone(), popover.clone());
                Rc::new(move |command: String, window: &mut Window, cx: &mut App| {
                    popover.update(cx, |p, cx| p.dismiss(window, cx));
                    pane.update(cx, |this, cx| {
                        if let Some(adding) = this.adding.as_mut() {
                            adding.command = Some(command);
                        }
                        cx.notify();
                    });
                })
            };
            let step = {
                let pane = pane.clone();
                let count = matches.len();
                move |delta: isize, cx: &mut App| {
                    pane.update(cx, |this, cx| {
                        if let Some(adding) = this.adding.as_mut()
                            && count > 0
                        {
                            adding.highlighted = (adding.highlighted as isize + delta)
                                .rem_euclid(count as isize)
                                as usize;
                            cx.notify();
                        }
                    })
                }
            };
            let confirm = {
                let (pick, matches) = (pick.clone(), matches.clone());
                move |window: &mut Window, cx: &mut App| {
                    if let Some(command) = matches.get(highlighted) {
                        pick(command.clone(), window, cx)
                    }
                }
            };
            let items: Vec<AnyElement> = matches
                .iter()
                .enumerate()
                .map(|(index, command)| {
                    let pick = pick.clone();
                    let value = command.clone();
                    let chips = previews.get(command).cloned().unwrap_or_default();
                    popup::item(SharedString::from(format!("command-{command}")), cx)
                        .when(index == highlighted, |i| i.bg(theme.accent))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(command_text(command)),
                        )
                        .when(!chips.is_empty(), |i| {
                            i.child(v_flex().flex_none().items_end().gap_1().children(
                                chips.into_iter().enumerate().map(|(n, (label, when))| {
                                    div()
                                        .id(SharedString::from(format!("chip-{command}-{n}")))
                                        .when(!when.is_empty(), |d| d.tooltip(tip(when)))
                                        .child(kit::kbd(label, cx))
                                }),
                            ))
                        })
                        .on_click(move |_, window, cx| pick(value.clone(), window, cx))
                        .into_any_element()
                })
                .collect();
            let step_up = step.clone();
            popup::surface(cx)
                .w(px(384.))
                .p_1()
                .capture_action(move |_: &input::MoveUp, _, cx| {
                    cx.stop_propagation();
                    step_up(-1, cx)
                })
                .capture_action(move |_: &input::MoveDown, _, cx| {
                    cx.stop_propagation();
                    step(1, cx)
                })
                .capture_action(move |action: &input::Enter, window, cx| {
                    if !action.shift && !action.secondary {
                        cx.stop_propagation();
                        confirm(window, cx)
                    }
                })
                .child(
                    div().px_1().pb_1().child(
                        Input::new(&search)
                            .appearance(false)
                            .h(px(32.))
                            .px(px(8.))
                            .text_size(px(14.)),
                    ),
                )
                .child(div().h_px().bg(theme.border))
                .child(
                    div()
                        .id("command-list")
                        .max_h(px(288.))
                        .overflow_y_scroll()
                        .pt_1()
                        .map(|d| {
                            if items.is_empty() {
                                d.child(
                                    div()
                                        .py_6()
                                        .text_center()
                                        .tw_sm()
                                        .text_color(theme.muted_foreground)
                                        .child(t("No results found.")),
                                )
                            } else {
                                d.children(items)
                            }
                        }),
                )
        })
        .into_any_element()
    }

    /// `NewKeybindingSettingsRow`.
    fn render_new_row(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let command = self.adding.as_ref()?.command.clone();
        let theme = cx.theme().clone();
        let draft = self.draft(NEW);
        let saving = self.saving.is_some();
        let can_save = command.is_some() && !draft.key.trim().is_empty() && draft.when_valid;
        let conflicts = conflict_labels(&self.rows, NEW, &draft.key, &draft.when_text(), MAC);
        let description = h_flex()
            .h(px(24.))
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(12.))
                    .text_color(theme.muted_foreground.opacity(0.7))
                    .child(t("When")),
            )
            .child(self.when_control(NEW, cx));
        let picker = self.command_picker(cx);
        let field = self.key_control(NEW, None, window, cx);
        let save = primary_button(
            "new-keybinding-save",
            if saving { t("Saving") } else { t_ctx("Save", "verb") },
            !saving && can_save,
            cx,
        )
        .when(!saving && can_save, |b| {
            b.on_click(cx.listener(move |this, _, _, cx| {
                let draft = this.draft(NEW);
                let Some(command) = this.adding.as_ref().and_then(|a| a.command.clone()) else {
                    return;
                };
                this.save(
                    json!({"command": command, "key": draft.key, "when": draft.when_text()}),
                    NEW.to_owned(),
                    cx,
                );
            }))
        });
        let cancel = kit::ghost_icon_button("new-keybinding-cancel", Lucide::X, 28., 14., cx)
            .tooltip(tip(t("Cancel")))
            .when(!saving, |b| {
                b.on_click(cx.listener(|this, _, _, cx| {
                    this.adding = None;
                    this.drafts.remove(NEW);
                    cx.notify();
                }))
            });
        let row = kit::row("kb-new", t("New keybinding"))
            .desc(description)
            .control(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(picker)
                    .children(conflict_warning(NEW, &conflicts, cx))
                    .children(field)
                    .child(save)
                    .child(cancel),
            );
        Some(
            kit::group(
                vec![
                    div()
                        .bg(theme.muted.opacity(0.15))
                        .child(row)
                        .into_any_element(),
                ],
                cx,
            )
            .into_any_element(),
        )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let adding = self.adding.is_some();
        let has_file = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .get("keybindingsConfigPath")
            .and_then(Value::as_str)
            .is_some();
        let search = self.search.clone();
        let settings_focus = self.settings_focus.clone();
        h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(34.))
                    .pl(px(9.))
                    .gap(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.input)
                    .bg(theme.background)
                    .shadow(kit::shadow_xs())
                    // Escape clears the search, then lets the field go.
                    .capture_action(move |_: &input::Escape, window, cx| {
                        cx.stop_propagation();
                        if search.read(cx).value().is_empty() {
                            settings_focus.focus(window, cx);
                        } else {
                            search.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                    })
                    .child(
                        lucide(Lucide::Search)
                            .size(px(14.))
                            .flex_none()
                            .text_color(theme.foreground),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.search)
                                .appearance(false)
                                .h(px(32.))
                                .px_0()
                                .py_0()
                                .text_size(px(14.)),
                        ),
                    ),
            )
            .child(
                kit::outline_button(
                    "add-keybinding",
                    Some(Lucide::Plus),
                    jsx("Add keybinding"),
                    !adding,
                    cx,
                )
                .h(px(34.))
                .px(px(11.))
                .gap_2()
                .when(!adding, |b| {
                    b.on_click(cx.listener(|this, _, window, cx| this.start_adding(window, cx)))
                }),
            )
            .child(
                kit::outline_button(
                    "open-keybindings-file",
                    Some(Lucide::FileBraces),
                    "",
                    has_file,
                    cx,
                )
                .size(px(34.))
                .px_0()
                .justify_center()
                .tooltip(tip(t("Open keybindings.json")))
                .when(has_file, |b| {
                    b.on_click(
                        cx.listener(|this, _, _, cx| keys::open_keybindings_file(&this.stores, cx)),
                    )
                }),
            )
            .into_any_element()
    }
}

impl Render for KeybindingsPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_rows(cx);
        let theme = cx.theme().clone();
        let query = self.query.trim().to_lowercase();
        // `filterKeybindingRows` also matches the label and badge as shown, in the active locale.
        let rows: Vec<Row> = self
            .rows
            .iter()
            .filter(|row| {
                query.is_empty()
                    || !logic::filter_rows(std::slice::from_ref(*row), &self.query, MAC).is_empty()
                    || command_text(&row.command).to_lowercase().contains(&query)
                    || (row.source != Source::Default && source_text(row.source).to_lowercase().contains(&query))
            })
            .cloned()
            .collect();
        let mut sections = vec![
            kit::section(t("Keybindings"))
                .child(self.render_toolbar(cx))
                .into_any_element(),
        ];
        sections.extend(self.render_new_row(window, cx));
        let groups = logic::group_rows(&rows);
        if groups.is_empty() {
            sections.push(
                kit::group(
                    vec![
                        div()
                            .px_4()
                            .py_12()
                            .text_center()
                            .tw_sm()
                            .text_color(theme.muted_foreground)
                            .child(jsx("No keybindings match your search."))
                            .into_any_element(),
                    ],
                    cx,
                )
                .into_any_element(),
            );
        }
        for (_, title, members) in groups {
            let rendered: Vec<AnyElement> = members
                .iter()
                .map(|row| self.render_row(row, window, cx))
                .collect();
            let title = if title == "Other" { t_ctx(title, "keybinding group") } else { t(title) };
            sections.push(kit::section(title).children(rendered).into_any_element());
        }
        v_flex().gap_8().children(sections)
    }
}
