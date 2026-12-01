//! `PullRequestMarkdownTextarea.tsx`: a markdown textarea for pull request text that completes
//! `@login`, `#123` and GitLab's `!123` from `pullRequests.filterOptions`, in a list under (or
//! over) the field. It reports its text changing, Cmd/Ctrl+Enter and Escape to whoever holds it.

use crate::model::change_request::Actor;
use crate::model::pr_review::{self as logic, Completion, ReferenceCandidate, Support, Trigger};
use crate::state::Stores;
use crate::ui::popup;
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::json;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// `COMPLETION_SEARCH_DEBOUNCE_MS`.
const DEBOUNCE: Duration = Duration::from_millis(200);
/// `SUGGESTION_LIST_HEIGHT`: the room a full list needs, which picks the side up front.
const LIST_HEIGHT: f32 = 320.;

pub enum TextareaEvent {
    Change,
    /// Cmd/Ctrl+Enter.
    Submit,
    /// Escape with no list open.
    Cancel,
}

/// `PullRequestCompletionScope`: the repository whose users and references complete.
#[derive(Clone, Debug, PartialEq)]
pub struct Scope {
    pub project_id: String,
    pub support: Support,
}

#[derive(Clone, Default)]
struct Answer {
    authors: Vec<Actor>,
    references: Vec<ReferenceCandidate>,
    failed: bool,
}

/// How the field draws: `Textarea` at its default or `sm` size.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    Default,
    Small,
}

pub struct CompletingTextarea {
    stores: Stores,
    pub input: Entity<TextareaState>,
    scope: Option<Scope>,
    frame: Frame,
    disabled: bool,
    focused: bool,
    /// The trigger Escape dismissed, by where it starts.
    dismissed_at: Option<usize>,
    highlight: (String, usize),
    answers: HashMap<String, Option<Answer>>,
    /// The key the debounce last let through.
    settled: Option<String>,
    _debounce: Option<Task<()>>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TextareaEvent> for CompletingTextarea {}

impl CompletingTextarea {
    pub fn new(
        rows: (usize, usize),
        placeholder: impl Into<SharedString>,
        scope: Option<Scope>,
        frame: Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(rows.0, rows.1)
                .placeholder(placeholder)
        });
        let subscriptions = vec![cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                // Typing means the field has focus, whether or not a Focus event was seen.
                this.focused = true;
                this.dismissed_at = None;
                this.sync(cx);
                cx.emit(TextareaEvent::Change);
                cx.notify();
            }
            InputEvent::Focus => {
                this.focused = true;
                this.sync(cx);
                cx.notify();
            }
            InputEvent::Blur => {
                this.focused = false;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {}
        })];
        Self {
            stores: Stores::get(cx),
            input,
            scope: scope.filter(|s| s.support.any()),
            frame,
            disabled: false,
            focused: false,
            dismissed_at: None,
            highlight: (String::new(), 0),
            answers: HashMap::new(),
            settled: None,
            _debounce: None,
            bounds: Rc::default(),
            _subscriptions: subscriptions,
        }
    }

    pub fn value(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn set_value(&mut self, text: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) {
        let text: String = text.into();
        self.input.update(cx, |state, cx| state.set_value(text, window, cx));
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |state, cx| state.focus(window, cx));
    }

    /// The completion scope, once the detail that names it has been read.
    pub fn set_scope(&mut self, scope: Option<Scope>, cx: &mut Context<Self>) {
        let scope = scope.filter(|s| s.support.any());
        if self.scope != scope {
            self.scope = scope;
            self.answers.clear();
            cx.notify();
        }
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            cx.notify();
        }
    }

    /// Sets the placeholder only when it changed, so a field made earlier follows a locale switch.
    pub fn sync_placeholder(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.input.read(cx).presentation().placeholder().as_ref() != text {
            self.set_placeholder(text, window, cx);
        }
    }

    pub fn set_placeholder(&mut self, text: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |state, cx| state.set_placeholder(text, window, cx));
    }

    fn trigger(&self, cx: &App) -> Option<Trigger> {
        let scope = self.scope.as_ref()?;
        if !self.focused || self.disabled {
            return None;
        }
        let state = self.input.read(cx);
        let range = state.selected_range();
        if range.start != range.end {
            return None;
        }
        let text = state.value().to_string();
        logic::detect_trigger(&text, state.cursor(), &scope.support)
    }

    fn open_trigger(&self, cx: &App) -> Option<Trigger> {
        self.trigger(cx).filter(|t| Some(t.start) != self.dismissed_at)
    }

    fn request_key(trigger: &Trigger, query: Option<&str>) -> String {
        format!("{}:{}", trigger.sigil, query.unwrap_or(""))
    }

    /// Asks the host for the trigger's list: unsearched at once, then with the query once the
    /// typing settles (`debouncedPullRequestCompletionSearch`).
    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(trigger) = self.open_trigger(cx) else { return };
        self.fetch(&trigger, None, cx);
        let key = logic::completion_key(&trigger);
        if self.settled.as_deref() == Some(key.as_str()) {
            return;
        }
        self._debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                this.settled = Some(key.clone());
                if let Some(trigger) = this.open_trigger(cx)
                    && logic::completion_key(&trigger) == key
                    && !trigger.query.is_empty()
                {
                    let query = trigger.query.clone();
                    this.fetch(&trigger, Some(&query), cx);
                }
                cx.notify();
            });
        }));
    }

    fn fetch(&mut self, trigger: &Trigger, query: Option<&str>, cx: &mut Context<Self>) {
        let Some(scope) = &self.scope else { return };
        let key = Self::request_key(trigger, query);
        if self.answers.contains_key(&key) {
            return;
        }
        self.answers.insert(key.clone(), None);
        let mut input = if trigger.mention {
            json!({"kind": "authors", "projectId": scope.project_id})
        } else {
            json!({"kind": "references", "projectId": scope.project_id, "sigil": trigger.sigil.to_string()})
        };
        if let Some(query) = query {
            input["query"] = json!(query);
        }
        let reply = self.stores.client.call_with_reply("pullRequests.filterOptions", input);
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                let answer = match result {
                    Ok(value) => Answer {
                        authors: crate::model::decode_list(value.get("authors")),
                        references: crate::model::decode_list(value.get("references")),
                        failed: false,
                    },
                    Err(_) => Answer { failed: true, ..Answer::default() },
                };
                this.answers.insert(key, Some(answer));
                cx.notify();
            });
        })
        .detach();
    }

    /// The list for the trigger, narrowed to what is typed now, and whether it is still coming.
    fn listing(&self, trigger: &Trigger) -> (Vec<Completion>, bool, bool) {
        let key = logic::completion_key(trigger);
        let searched = (!trigger.query.is_empty() && self.settled.as_deref() == Some(key.as_str()))
            .then(|| self.answers.get(&Self::request_key(trigger, Some(&trigger.query))))
            .flatten();
        let unsearched = self.answers.get(&Self::request_key(trigger, None));
        let answer = searched.and_then(Option::as_ref).or(unsearched.and_then(Option::as_ref));
        let pending = searched.is_some_and(Option::is_none)
            || answer.is_none()
            || (!trigger.query.is_empty() && self.settled.as_deref() != Some(key.as_str()));
        let failed = answer.is_some_and(|a| a.failed);
        let list = answer.map_or_else(Vec::new, |a| {
            logic::completions(trigger, &a.authors, &a.references, logic::COMPLETION_LIMIT)
        });
        (list, pending, failed)
    }

    fn active_index(&self, trigger: &Trigger, count: usize) -> usize {
        if self.highlight.0 == trigger.query {
            self.highlight.1.min(count.saturating_sub(1))
        } else {
            0
        }
    }

    fn select(&mut self, completion: &Completion, window: &mut Window, cx: &mut Context<Self>) {
        let Some(trigger) = self.trigger(cx) else { return };
        let text = self.value(cx);
        let (next, cursor) = logic::insert_completion(&text, &trigger, completion.token());
        self.input.update(cx, |state, cx| {
            state.set_value(next, window, cx);
            state.set_selected_range(cursor..cursor, cx);
        });
        cx.emit(TextareaEvent::Change);
        cx.notify();
    }

    /// A key the open list takes: Up/Down move, Enter/Tab pick, Escape dismisses.
    fn list_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(trigger) = self.open_trigger(cx) else { return false };
        if key == "escape" {
            self.dismissed_at = Some(trigger.start);
            cx.notify();
            return true;
        }
        let (list, _, _) = self.listing(&trigger);
        if list.is_empty() {
            return false;
        }
        let active = self.active_index(&trigger, list.len());
        match key {
            "up" | "down" => {
                let step = if key == "down" { 1 } else { list.len() - 1 };
                self.highlight = (trigger.query.clone(), (active + step) % list.len());
                cx.notify();
                true
            }
            _ => {
                let pick = list[active].clone();
                self.select(&pick, window, cx);
                true
            }
        }
    }

    fn render_row(&self, completion: &Completion, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        match completion {
            Completion::Mention { actor, .. } => {
                let mut out = vec![
                    crate::ui::avatar::avatar(&actor.login, actor.avatar_url.as_deref(), 20., window, cx).into_any_element(),
                    div().truncate().font_weight(FontWeight::MEDIUM).child(actor.login.clone()).into_any_element(),
                ];
                if let Some(name) = actor.name.as_ref().filter(|n| **n != actor.login) {
                    out.push(div().min_w_0().truncate().text_color(theme.muted_foreground).child(name.clone()).into_any_element());
                }
                out
            }
            Completion::Reference { candidate, .. } => {
                let (icon, tone) = if candidate.kind == "change-request" {
                    super::parts::state_glyph(crate::model::change_request::state_key(&candidate.state, false), cx)
                } else if candidate.state == "open" {
                    (crate::ui::widgets::lucide(Lucide::CircleDot), crate::ui::pages::tone(crate::ui::pages::Tone::Open, cx))
                } else {
                    (crate::ui::widgets::lucide(Lucide::CircleCheck), crate::ui::pages::tone(crate::ui::pages::Tone::Merged, cx))
                };
                vec![
                    icon.size(px(16.)).flex_none().text_color(tone).into_any_element(),
                    div().flex_none().font_weight(FontWeight::MEDIUM).child(candidate.reference.clone()).into_any_element(),
                    div().min_w_0().truncate().text_color(theme.muted_foreground).child(candidate.title.clone()).into_any_element(),
                ]
            }
        }
    }

    fn render_popup(&self, trigger: &Trigger, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = self.bounds.get()?;
        let theme = cx.theme().clone();
        let (list, pending, failed) = self.listing(trigger);
        let active = self.active_index(trigger, list.len());
        let below = window.viewport_size().height - target.bottom();
        let above = below < px(LIST_HEIGHT) && target.top() > below;
        let width = if trigger.mention { 256. } else { 320. };
        let body: AnyElement = if list.is_empty() {
            let text = match (trigger.mention, pending, failed) {
                (true, true, _) => crate::i18n::t("Searching users..."),
                (true, _, true) => crate::i18n::t("Couldn't search users on the host"),
                (true, _, _) => crate::i18n::t("No matching users"),
                (false, true, _) => crate::i18n::t("Searching..."),
                (false, _, true) => crate::i18n::t("Couldn't search the host"),
                (false, _, _) => crate::i18n::t("No matching issues or change requests"),
            };
            div().px_1().tw_xs().text_color(theme.muted_foreground).child(text).into_any_element()
        } else {
            let accent = theme.accent;
            let accent_fg = theme.accent_foreground;
            let query = trigger.query.clone();
            v_flex()
                .mx(px(-6.))
                .children(list.iter().enumerate().map(|(index, completion)| {
                    let pick = completion.clone();
                    let query = query.clone();
                    h_flex()
                        .id(("pr-completion", index))
                        .gap_2()
                        .rounded(px(6.))
                        .px_2()
                        .py(px(6.))
                        .tw_sm()
                        .cursor_pointer()
                        .when(index == active, |d| d.bg(accent).text_color(accent_fg))
                        .children(self.render_row(completion, window, cx))
                        .on_mouse_move(cx.listener(move |this, _, _, cx| {
                            if this.highlight != (query.clone(), index) {
                                this.highlight = (query.clone(), index);
                                cx.notify();
                            }
                        }))
                        // Keeps focus, and the caret, in the textarea.
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(move |this, _, window, cx| this.select(&pick, window, cx)))
                }))
                .into_any_element()
        };
        let (anchor, corner, offset) = if above {
            (Anchor::BottomLeft, Anchor::TopLeft, px(-4.))
        } else {
            (Anchor::TopLeft, Anchor::BottomLeft, px(4.))
        };
        Some(
            deferred(
                anchored()
                    .anchor(anchor)
                    .attach(target, corner)
                    .offset(point(px(0.), offset))
                    .child(
                        popup::surface(cx)
                            .occlude()
                            .w(px(width))
                            .py_2()
                            .px_3()
                            .gap_0()
                            .child(body),
                    ),
            )
            .with_priority(6)
            .into_any_element(),
        )
    }
}

impl Render for CompletingTextarea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        self.focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let trigger = self.open_trigger(cx);
        let popup = trigger.as_ref().and_then(|t| self.render_popup(t, window, cx));
        let bounds = self.bounds.clone();
        let field = Textarea::new(&self.input)
            .appearance(false)
            .xsmall()
            .tw_sm()
            .w_full()
            .max_h(px(256.))
            .disabled(self.disabled);
        let focus = self.input.read(cx).focus_handle(cx);
        let frame = self.frame;
        let framed: AnyElement = crate::ui::widgets::input_focus_ring(
                div()
                    .w_full()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.input)
                    .bg(if theme.is_dark() { theme.input.opacity(0.32) } else { theme.background })
                    .map(|d| if frame == Frame::Small { d.px(px(9.)).py(px(3.)) } else { d.px(px(11.)).py(px(5.)) })
                    .when(self.disabled, |d| d.opacity(0.64))
                    .child(field),
                &focus,
                cx,
            )
            .into_any_element();
        div()
            .relative()
            .w_full()
            // The field binds these keys as actions, which dispatch before key-down listeners.
            .capture_action(cx.listener(|this, action: &input::Enter, window, cx| {
                let plain = !action.shift && !action.secondary;
                if plain && this.list_key("enter", window, cx) {
                    cx.stop_propagation();
                } else if action.secondary && !action.shift {
                    cx.stop_propagation();
                    cx.emit(TextareaEvent::Submit);
                }
            }))
            .capture_action(cx.listener(|this, _: &input::MoveUp, window, cx| {
                if this.list_key("up", window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &input::MoveDown, window, cx| {
                if this.list_key("down", window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &input::IndentInline, window, cx| {
                if this.list_key("tab", window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                if !this.list_key("escape", window, cx) {
                    cx.emit(TextareaEvent::Cancel);
                }
            }))
            .child(framed)
            .child(
                canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .children(popup)
    }
}

/// A textarea in its own entity, subscribed to by `owner`.
pub fn make<T: 'static>(
    rows: (usize, usize),
    placeholder: impl Into<SharedString>,
    scope: Option<Scope>,
    frame: Frame,
    window: &mut Window,
    cx: &mut Context<T>,
    on_event: impl Fn(&mut T, &TextareaEvent, &mut Window, &mut Context<T>) + 'static,
) -> (Entity<CompletingTextarea>, Subscription) {
    let placeholder = placeholder.into();
    let entity = cx.new(|cx| CompletingTextarea::new(rows, placeholder, scope, frame, window, cx));
    let subscription = cx.subscribe_in(&entity, window, move |this, _, event, window, cx| on_event(this, event, window, cx));
    (entity, subscription)
}

/// `Value` of `Support` for a detail, as a scope.
pub fn scope_for(project_id: &str, support: Support) -> Option<Scope> {
    support.any().then(|| Scope { project_id: project_id.to_owned(), support })
}
