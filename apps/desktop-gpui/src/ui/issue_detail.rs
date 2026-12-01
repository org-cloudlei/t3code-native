//! One issue's detail panel (`issue/IssueDetailPanel.tsx`): the scope and key with the state
//! menu, thread link and refresh; the title, who opened it and when; Labels and Assignees; then
//! the Description, Linked pull requests and Activity sections; and the comment composer
//! (`IssueCommentComposer.tsx`) floating at the bottom. It shows in the Issues page's panel and
//! beside a thread.

use crate::model::issue_detail::{self as model, Candidates, Detail, Reference, TimelineItem};
use crate::model::issues::IssueState;
use crate::i18n::{t, t_text, t_with};
use crate::state::{Stores, Toast};
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::ui::dialog::Variant;
use crate::ui::pages::{Menus, Tone, menu_layer, menu_panel, tone};
use crate::ui::pull_request::editing::{self, EditorEvent, MarkdownEditor, ReactionState};
use crate::ui::pull_request::parts;
use crate::ui::pull_request::store::{call, readable_failure};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Default)]
pub struct Slot {
    pub detail: Option<Rc<Detail>>,
    pub error: Option<String>,
    pub pending: bool,
    older: Vec<model::Comment>,
    cursor: Option<String>,
    loading_older: bool,
    changing_state: bool,
    commenting: bool,
    generation: u64,
}

/// The issue reads every surface shares (`state/issues.ts`).
pub struct Issues {
    slots: HashMap<String, Slot>,
    watchers: HashSet<EntityId>,
}

struct Global(Entity<Issues>);

impl gpui_kit::Global for Global {}

pub fn store(cx: &mut App) -> Entity<Issues> {
    if let Some(global) = cx.try_global::<Global>() {
        return global.0.clone();
    }
    let entity = cx.new(|cx: &mut Context<Issues>| {
        cx.observe_self(|this, cx| {
            let watchers: Vec<EntityId> = this.watchers.iter().copied().collect();
            cx.defer(move |cx| {
                for view in watchers {
                    App::notify(cx, view);
                }
            });
        })
        .detach();
        Issues {
            slots: HashMap::new(),
            watchers: HashSet::new(),
        }
    });
    cx.set_global(Global(entity.clone()));
    entity
}

impl Issues {
    pub fn watch(&mut self, view: EntityId) {
        self.watchers.insert(view);
    }

    fn slot_mut(&mut self, reference: &Reference) -> &mut Slot {
        self.slots.entry(reference.cache_key()).or_default()
    }

    pub fn slot(&self, reference: &Reference) -> Option<&Slot> {
        self.slots.get(&reference.cache_key())
    }

    pub fn load(&mut self, reference: &Reference, refresh: bool, cx: &mut Context<Self>) {
        let stores = Stores::get(cx);
        let slot = self.slot_mut(reference);
        slot.generation += 1;
        slot.pending = true;
        let generation = slot.generation;
        let mut input = reference.to_json();
        if refresh {
            input["refresh"] = json!(true);
        }
        let reply = stores.client.call_with_reply("issues.detail", input);
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                let slot = this.slot_mut(&reference);
                if slot.generation != generation {
                    return;
                }
                slot.pending = false;
                match result.map(|v| Detail::parse(&v)) {
                    Ok(Some(detail)) => {
                        slot.error = None;
                        slot.older.clear();
                        slot.cursor = detail.comments_cursor.clone();
                        slot.detail = Some(Rc::new(detail));
                    }
                    Ok(None) => slot.error = Some("The server sent an issue this app cannot read.".into()),
                    Err(error) => slot.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn ensure(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        let slot = self.slot_mut(reference);
        if slot.detail.is_none() && !slot.pending && slot.error.is_none() {
            self.load(reference, false, cx);
        }
    }

    /// `issues.comments`: one older page past the cursor.
    fn load_older(&mut self, reference: &Reference, cx: &mut Context<Self>) {
        let stores = Stores::get(cx);
        let slot = self.slot_mut(reference);
        let Some(cursor) = slot.cursor.clone().filter(|_| !slot.loading_older) else {
            return;
        };
        slot.loading_older = true;
        let reply = stores
            .client
            .call_with_reply("issues.comments", reference.with(json!({"cursor": cursor})));
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                let slot = this.slot_mut(&reference);
                slot.loading_older = false;
                if let Ok(value) = result {
                    let comments: Vec<model::Comment> = crate::model::decode_list(value.get("comments"));
                    let mut older = comments;
                    older.append(&mut slot.older);
                    slot.older = older;
                    slot.cursor = value.get("nextCursor").and_then(Value::as_str).map(str::to_owned);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_state(&mut self, reference: &Reference, state: String, cx: &mut Context<Self>) {
        let stores = Stores::get(cx);
        self.slot_mut(reference).changing_state = true;
        let reply = stores
            .client
            .call_with_reply("issues.setState", reference.with(json!({"state": state})));
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let _ = this.update(cx, |this, cx| {
                this.slot_mut(&reference).changing_state = false;
                if let Err(error) = result {
                    Stores::get(cx).show_toast(
                        Toast::error(t("The state could not be changed")).description(readable_failure(&error, &t("The tracker refused it."))),
                        cx,
                    );
                }
                this.load(&reference, true, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn comment(&mut self, reference: &Reference, body: String, audience: Option<&str>, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut Context<Self>) {
        let stores = Stores::get(cx);
        let mut input = reference.with(json!({"body": body}));
        if let Some(audience) = audience {
            input["audience"] = json!(audience);
        }
        self.slot_mut(reference).commenting = true;
        let reply = stores.client.call_with_reply("issues.comment", input);
        let reference = reference.clone();
        cx.spawn(async move |this, cx| {
            let result = reply.recv().await.unwrap_or_else(|_| Err("The server did not answer.".into()));
            let ok = result.is_ok();
            let _ = this.update(cx, |this, cx| {
                this.slot_mut(&reference).commenting = false;
                match result {
                    Err(error) => {
                        let toast = Toast::error(t("The comment could not be posted"))
                            .description(readable_failure(&error, &t("The tracker refused it.")));
                        Stores::get(cx).show_toast(toast, cx);
                    }
                    Ok(_) => this.load(&reference, true, cx),
                }
                cx.notify();
            });
            cx.update(|cx| done(ok, cx));
        })
        .detach();
        cx.notify();
    }
}

/// `issueStatePresentation`: open and completed borrow the pull request ink for open and
/// merged; closed any other way wears a draft's grey.
pub fn state_glyph(state: &IssueState, cx: &App) -> (Icon, Hsla) {
    match model::state_key(state) {
        "open" => (lucide(Lucide::CircleDot), tone(Tone::Open, cx)),
        "not-planned" => (lucide(Lucide::CircleSlash), tone(Tone::Draft, cx)),
        _ => (lucide(Lucide::CircleCheck), tone(Tone::Merged, cx)),
    }
}

/// `IssueSurfaceIcon`.
pub fn tab_icon(surface: &crate::model::right_panel::Surface, cx: &App) -> AnyElement {
    use crate::model::right_panel::Surface;
    let Surface::Issue { project_id, tracker, host, scope, key, .. } = surface else {
        return div().into_any_element();
    };
    let reference = Reference {
        project_id: project_id.clone(),
        tracker: tracker.clone(),
        host: host.clone(),
        scope: scope.clone(),
        key: key.clone(),
    };
    let detail = cx
        .try_global::<Global>()
        .and_then(|g| g.0.read(cx).slot(&reference))
        .and_then(|s| s.detail.clone());
    match detail {
        Some(detail) => {
            let (icon, color) = state_glyph(&detail.state, cx);
            icon.size(px(12.)).text_color(color).into_any_element()
        }
        None => lucide(Lucide::CircleDot).size(px(12.)).into_any_element(),
    }
}

pub struct IssueDetailView {
    stores: Stores,
    store: Entity<Issues>,
    reference: Reference,
    panel_key: String,
    thread_id: Option<String>,
    menus: Menus,
    closed_sections: HashSet<&'static str>,
    scroll: ScrollHandle,
    comment: Entity<TextareaState>,
    /// Dictation into the comment.
    voice: Entity<crate::ui::composer::voice::VoiceField>,
    /// `audience`: internal unless the viewer picks a reply to the customer.
    audience: &'static str,
    title_editor: Option<(Entity<InputState>, Subscription)>,
    body_editor: Option<(Entity<MarkdownEditor>, Subscription)>,
    saving: bool,
    reactions: ReactionState,
    picker: Option<Picker>,
    /// The set each picker last wrote, until a newer read (`IssuePicks.written`).
    written: HashMap<PickerKind, (u64, Vec<String>)>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PickerKind {
    Labels,
    Assignees,
}

impl PickerKind {
    fn menu(self) -> &'static str {
        match self {
            PickerKind::Labels => "issue-labels",
            PickerKind::Assignees => "issue-assignees",
        }
    }
}

/// `IssueLabelPicker` / `IssueAssigneePicker`: the scope's candidates, searched, with picks
/// that become one write when the picker closes.
struct Picker {
    kind: PickerKind,
    candidates: Option<Candidates>,
    error: Option<String>,
    search: Entity<InputState>,
    /// The tracker's own search past the loaded people (`assigneeSearch`), by query.
    searched: HashMap<String, Option<Vec<model::AssigneeCandidate>>>,
    settled: String,
    _debounce: Option<Task<()>>,
    /// Labels by name, people by (id, login), each with whether it ends up picked.
    labels: Vec<(String, bool)>,
    people: Vec<(String, String, bool)>,
    _subscription: Subscription,
}

impl IssueDetailView {
    pub fn new(
        reference: Reference,
        panel_key: String,
        thread_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let stores = Stores::get(cx);
        let store = store(cx);
        let comment = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 12).placeholder(t("Leave a comment")));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&stores.shell, |_, _, cx| cx.notify()),
            cx.subscribe(&comment, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
        ];
        let reference_clone = reference.clone();
        store.update(cx, |store, cx| store.ensure(&reference_clone, cx));
        let voice = crate::ui::composer::voice::text_field(
            &comment,
            crate::ui::composer::voice::Sync {
                owner: format!("issue-comment:{panel_key}"),
                label: None,
                environment: stores.project_env(&reference.project_id, cx),
                project: None,
                disabled: true,
                presented: true,
            },
            cx,
        );
        Self {
            stores,
            store,
            reference,
            panel_key,
            thread_id,
            menus: Menus::default(),
            closed_sections: HashSet::new(),
            scroll: ScrollHandle::new(),
            comment,
            voice,
            audience: "internal",
            title_editor: None,
            body_editor: None,
            saving: false,
            reactions: ReactionState::default(),
            picker: None,
            written: HashMap::new(),
            _subscriptions: subscriptions,
        }
    }

    fn slot<'a>(&self, cx: &'a App) -> Option<&'a Slot> {
        self.store.read(cx).slot(&self.reference)
    }

    fn linked_here(&self, detail: &Detail, cx: &App) -> bool {
        let shell = &self.stores.shell.read(cx).shell;
        self.thread_id
            .as_deref()
            .and_then(|id| shell.thread(id))
            .and_then(|t| t.issues.as_ref())
            .is_some_and(|links| {
                links.iter().any(|link| {
                    link.get("key").and_then(Value::as_str) == Some(detail.key.as_str())
                        && link
                            .get("scope")
                            .and_then(Value::as_str)
                            .is_some_and(|s| s.eq_ignore_ascii_case(&detail.scope))
                })
            })
    }

    /// `thread.issue.link` / `thread.issue.unlink`.
    fn set_linked(&mut self, thread_id: &str, link: bool, detail: &Detail, cx: &mut Context<Self>) {
        let mut command = json!({
            "type": if link { "thread.issue.link" } else { "thread.issue.unlink" },
            "commandId": crate::client::new_id(),
            "threadId": thread_id,
            "tracker": detail.tracker,
            "host": self.reference.host.clone().unwrap_or_else(|| detail.host.clone()),
            "scope": detail.scope,
            "key": detail.key,
        });
        if link {
            command["projectId"] = json!(self.reference.project_id);
            command["url"] = json!(detail.url);
            command["displayKey"] = json!(detail.display_key);
            command["title"] = json!(detail.title);
            command["source"] = json!("manual");
        }
        self.stores.dispatch(command);
        self.menus.close();
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // `submitAfterDictation`: a running dictation finishes first, then the comment posts.
        if self.voice.read(cx).blocks_submission(cx) {
            let view = cx.entity().downgrade();
            let submit: crate::voice::session::Submit = Rc::new(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| this.submit(window, cx));
            });
            self.voice.update(cx, |voice, cx| voice.submit_after_dictation(submit, window, cx));
            return;
        }
        let body = self.comment.read(cx).value().to_string();
        if body.trim().is_empty() || self.slot(cx).is_some_and(|s| s.commenting) {
            return;
        }
        let reference = self.reference.clone();
        let comment = self.comment.clone();
        let handle = window.window_handle();
        let audiences = self.slot(cx).and_then(|s| s.detail.as_ref()).is_some_and(|d| d.comment_audiences == Some(true));
        // Read at send, so a send goes out with the audience shown then.
        let audience = audiences.then_some(self.audience);
        let view = cx.entity().downgrade();
        self.store.update(cx, |store, cx| {
            store.comment(
                &reference,
                body,
                audience,
                move |ok, cx| {
                    if ok {
                        let _ = handle.update(cx, |_, window, cx| {
                            comment.update(cx, |state, cx| state.set_value("", window, cx))
                        });
                        let _ = view.update(cx, |this, cx| {
                            this.audience = "internal";
                            cx.notify();
                        });
                    }
                },
                cx,
            )
        });
    }

    /// `save` (`issues.update`): the title or body; the editor closes once the tracker takes it.
    fn save(&mut self, patch: serde_json::Value, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        if let Some((editor, _)) = &self.body_editor {
            editor.update(cx, |editor, cx| editor.set_saving(true, cx));
        }
        let view = cx.entity().downgrade();
        call(
            "issues.update",
            self.reference.with(patch),
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.saving = false;
                    if let Some((editor, _)) = &this.body_editor {
                        editor.update(cx, |editor, cx| editor.set_saving(false, cx));
                    }
                    match result {
                        Err(error) => {
                            this.stores.show_toast(
                                Toast::error(t("The issue could not be updated")).description(readable_failure(&error, &t("The tracker refused it."))),
                                cx,
                            );
                        }
                        Ok(_) => {
                            this.title_editor = None;
                            this.body_editor = None;
                            let reference = this.reference.clone();
                            this.store.update(cx, |store, cx| store.load(&reference, true, cx));
                        }
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    fn open_title_editor(&mut self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |state, cx| {
            state.set_value(detail.title.clone(), window, cx);
            state.focus(window, cx);
        });
        let title = detail.title.clone();
        let subscription = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => this.submit_title(&title, input.read(cx).value().to_string(), cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        self.title_editor = Some((input, subscription));
        cx.notify();
    }

    /// The title form's submit: a changed title is saved, an unchanged one closes the form.
    fn submit_title(&mut self, current: &str, text: String, cx: &mut Context<Self>) {
        let next = text.trim().to_owned();
        if !next.is_empty() && next != current {
            self.save(json!({"title": next}), cx);
        } else {
            self.title_editor = None;
            cx.notify();
        }
    }

    fn open_body_editor(&mut self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| MarkdownEditor::new("issue-body-editor", &detail.body, None, None, true, window, cx));
        let subscription = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| match event {
            EditorEvent::Cancel => {
                this.body_editor = None;
                cx.notify();
            }
            EditorEvent::Save(body) => this.save(json!({"body": body}), cx),
        });
        self.body_editor = Some((editor, subscription));
        cx.notify();
    }

    /// `IssueReactionBar`: `issues.react`; the pill moves at once and a refusal puts it back.
    fn reaction_bar(&self, subject: Option<&str>, reactions: &[crate::model::change_request::Reaction], can_react: bool, cx: &mut Context<Self>) -> Option<Div> {
        let key = subject.unwrap_or("").to_owned();
        let shown = self.reactions.shown(&key, reactions);
        let id = format!("issue-react-{}", if key.is_empty() { "issue" } else { key.as_str() });
        let view = cx.entity().downgrade();
        let (react_key, snapshot) = (key.clone(), reactions.to_vec());
        let on_react: editing::OnReact = Rc::new(move |content, reacted, _, cx| {
            let _ = view.update(cx, |this, cx| this.react(&react_key, &snapshot, &content, reacted, cx));
        });
        let view = cx.entity().downgrade();
        let picker = key.clone();
        let on_picker: editing::OnPicker = Rc::new(move |_, cx| {
            let _ = view.update(cx, |this, cx| {
                this.reactions.picker = if this.reactions.picker.as_deref() == Some(&picker) { None } else { Some(picker.clone()) };
                cx.notify();
            });
        });
        editing::reaction_bar(&id, &shown, can_react, &self.reactions.anchors, on_react, on_picker, cx)
    }

    fn react(&mut self, subject: &str, reactions: &[crate::model::change_request::Reaction], content: &str, reacted: bool, cx: &mut Context<Self>) {
        self.reactions.picker = None;
        self.reactions.press(subject, reactions, content, reacted);
        let mut input = self.reference.with(json!({"content": content, "reacted": reacted}));
        if !subject.is_empty() {
            input["subjectId"] = json!(subject);
        }
        let (subject, content) = (subject.to_owned(), content.to_owned());
        let view = cx.entity().downgrade();
        call(
            "issues.react",
            input,
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    if result.is_err() {
                        this.reactions.refused(&subject, &content);
                        this.stores.show_toast(Toast::error(t("The reaction could not be saved")), cx);
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    fn render_reaction_picker(&self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let subject = self.reactions.picker.clone()?;
        let id = format!("issue-react-{}", if subject.is_empty() { "issue" } else { subject.as_str() });
        let target = self.reactions.anchors.get(&format!("{id}-react"))?;
        let older = self.slot(cx).map(|s| s.older.clone()).unwrap_or_default();
        let reactions = if subject.is_empty() {
            detail.reactions.clone().unwrap_or_default()
        } else {
            older
                .iter()
                .chain(&detail.comments)
                .find(|c| c.id == subject)
                .and_then(|c| c.reactions.clone())
                .unwrap_or_default()
        };
        let shown = self.reactions.shown(&subject, &reactions);
        let view = cx.entity().downgrade();
        let react_key = subject.clone();
        let on_react: editing::OnReact = Rc::new(move |content, reacted, _, cx| {
            let _ = view.update(cx, |this, cx| this.react(&react_key, &reactions, &content, reacted, cx));
        });
        let panel = editing::reaction_picker(&id, &shown, on_react, cx);
        let view = cx.entity().downgrade();
        Some(
            editing::popover_above(
                target,
                panel,
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.reactions.picker = None;
                        cx.notify();
                    });
                },
                window,
            )
            .into_any_element(),
        )
    }

    /// The picker's trigger: a ghost icon button, or an inert one saying why not.
    fn picker_trigger(&self, kind: PickerKind, allowed: bool, reason: String, cx: &mut Context<Self>) -> AnyElement {
        let (icon, label) = match kind {
            PickerKind::Labels => (Lucide::Tag, t("Change labels")),
            PickerKind::Assignees => (Lucide::UserPlus, t("Change assignees")),
        };
        let open = self.menus.is_open(kind.menu());
        let accent = cx.theme().accent;
        let button = parts::icon_xs(SharedString::from(format!("{}-trigger", kind.menu())), icon, Variant::Ghost, cx)
            .relative()
            .when(open, |b| b.bg(accent))
            .child(self.menus.anchors.recorder(kind.menu()));
        if !allowed {
            return button.opacity(0.64).cursor_not_allowed().tooltip(tip(reason)).into_any_element();
        }
        button
            .tooltip(tip(label))
            .on_click(cx.listener(move |this, _, window, cx| this.open_picker(kind, window, cx)))
            .into_any_element()
    }

    fn open_picker(&mut self, kind: PickerKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.menus.is_open(kind.menu()) {
            self.close_menus(cx);
            return;
        }
        self.close_menus(cx);
        self.menus.toggle(kind.menu());
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(match kind {
                PickerKind::Labels => t("Search labels"),
                PickerKind::Assignees => t("Search people"),
            })
        });
        search.update(cx, |state, cx| state.focus(window, cx));
        let subscription = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                this.search_people(cx);
                cx.notify();
            }
        });
        self.picker = Some(Picker {
            kind,
            candidates: None,
            error: None,
            search,
            searched: HashMap::new(),
            settled: String::new(),
            _debounce: None,
            labels: Vec::new(),
            people: Vec::new(),
            _subscription: subscription,
        });
        let view = cx.entity().downgrade();
        call(
            "issues.candidates",
            model::scope_ref(&self.reference),
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    let Some(picker) = this.picker.as_mut().filter(|p| p.kind == kind) else { return };
                    match result {
                        Ok(value) => picker.candidates = Some(serde_json::from_value(value).unwrap_or_default()),
                        Err(error) => picker.error = Some(error),
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    /// The tracker's own people search, once the typing settles (`useDebouncedValue(250)`).
    fn search_people(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.as_mut().filter(|p| p.kind == PickerKind::Assignees) else { return };
        if picker.candidates.as_ref().is_none_or(|c| c.assignee_search != Some(true)) {
            return;
        }
        let query = picker.search.read(cx).value().trim().to_owned();
        let scope = model::scope_ref(&self.reference);
        picker._debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let _ = this.update(cx, |this, cx| {
                let Some(picker) = this.picker.as_mut() else { return };
                picker.settled = query.clone();
                if query.is_empty() || picker.searched.contains_key(&query) {
                    cx.notify();
                    return;
                }
                picker.searched.insert(query.clone(), None);
                let mut input = scope;
                input["query"] = json!(query);
                let view = cx.entity().downgrade();
                call(
                    "issues.candidates",
                    input,
                    move |result, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if let Some(picker) = this.picker.as_mut() {
                                let found = result.ok().and_then(|v| serde_json::from_value::<Candidates>(v).ok()).map(|c| c.assignees);
                                picker.searched.insert(query, Some(found.unwrap_or_default()));
                            }
                            cx.notify();
                        });
                    },
                    cx,
                );
                cx.notify();
            });
        }));
    }

    /// Closes the open menu; a closing picker writes the whole set it ends with.
    fn close_menus(&mut self, cx: &mut Context<Self>) {
        self.menus.close();
        let Some(picker) = self.picker.take() else {
            cx.notify();
            return;
        };
        let Some(detail) = self.slot(cx).and_then(|s| s.detail.clone()) else { return };
        let generation = self.slot(cx).map_or(0, |s| s.generation);
        let written = self.written.get(&picker.kind).filter(|(g, _)| *g == generation).map(|(_, w)| w.clone());
        let (field, set) = match picker.kind {
            PickerKind::Labels => ("labels", detail.labels_after(&picker.labels, written.as_deref())),
            PickerKind::Assignees => ("assignees", detail.assignees_after(&picker.people, written.as_deref())),
        };
        let Some(set) = set else {
            cx.notify();
            return;
        };
        self.written.insert(picker.kind, (generation, set.clone()));
        let kind = picker.kind;
        let view = cx.entity().downgrade();
        call(
            "issues.update",
            self.reference.with(json!({field: set})),
            move |result, cx| {
                let _ = view.update(cx, |this, cx| {
                    match result {
                        Ok(_) => {
                            let reference = this.reference.clone();
                            this.store.update(cx, |store, cx| store.load(&reference, true, cx));
                        }
                        Err(error) => {
                            this.written.remove(&kind);
                            this.stores.show_toast(
                                Toast::error(if kind == PickerKind::Labels { t("Could not change labels") } else { t("Could not change assignees") })
                                    .description(readable_failure(&error, &t("The tracker refused it."))),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            },
            cx,
        );
        cx.notify();
    }

    /// `PullRequestCandidatePicker`'s panel for an issue's labels or assignees.
    fn render_picker(&self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let mut panel = menu_panel(288., cx).w(px(288.)).p_0();
        let Some(picker) = &self.picker else { return panel };
        let kind = picker.kind;
        panel = panel.child(
            div()
                .px_2()
                .py(px(6.))
                .border_b_1()
                .border_color(theme.border)
                .tw_sm()
                .child(Input::new(&picker.search).appearance(false).cleanable(false)),
        );
        let query = picker.search.read(cx).value().trim().to_string();
        let needle = query.to_lowercase();
        let mut list = v_flex().p_1();
        let empty = |text: String| div().p_2().tw_xs().text_color(theme.muted_foreground).child(text);
        match (&picker.candidates, &picker.error) {
            (_, Some(error)) => {
                let label = if kind == PickerKind::Labels { t("The labels could not be read.") } else { t("The people could not be read.") };
                list = list.child(empty(format!("{label} {error}")));
            }
            (None, None) => {
                let bar = theme.muted_foreground.opacity(0.15);
                list = list.children((0..4).map(|_| {
                    h_flex()
                        .h(px(28.))
                        .px_2()
                        .gap_2()
                        .child(div().size(px(16.)).rounded_full().bg(bar))
                        .child(div().w(px(120.)).h(px(10.)).rounded(px(4.)).bg(bar))
                }));
            }
            (Some(candidates), None) => {
                match kind {
                    PickerKind::Labels => {
                        let shown: Vec<&model::LabelCandidate> = candidates
                            .labels
                            .iter()
                            .filter(|l| {
                                needle.is_empty()
                                    || l.name.to_lowercase().contains(&needle)
                                    || l.description.as_deref().unwrap_or("").to_lowercase().contains(&needle)
                            })
                            .collect();
                        if shown.is_empty() {
                            list = list.child(empty(if query.is_empty() { t("This tracker has no labels.") } else { t("No label matches that.") }));
                        }
                        for (index, label) in shown.into_iter().enumerate() {
                            let held = detail.labels.iter().any(|l| l.name == label.name);
                            let selected = picker.labels.iter().find(|(n, _)| *n == label.name).map_or(held, |(_, on)| *on);
                            let dot = crate::model::pull_requests::label_color(label.color.as_deref());
                            let name = label.name.clone();
                            list = list.child(
                                crate::ui::pages::item(SharedString::from(format!("issue-label-{index}")), false, true, cx)
                                    .tw_xs()
                                    .child(div().size(px(8.)).flex_none().rounded_full().bg(dot.map_or(theme.muted_foreground, |c| rgb(c).into())))
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .flex_1()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(div().flex_none().child(label.name.clone()))
                                            .when_some(label.description.clone().filter(|d| !d.is_empty()), |d, desc| {
                                                d.child(div().min_w_0().truncate().text_color(theme.muted_foreground).child(format!("\u{a0}· {desc}")))
                                            }),
                                    )
                                    .when(selected, |row| row.child(lucide(Lucide::Check).size(px(14.)).flex_none()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let Some(picker) = this.picker.as_mut() else { return };
                                        let now = picker.labels.iter().find(|(n, _)| *n == name).map_or(held, |(_, on)| *on);
                                        picker.labels.retain(|(n, _)| *n != name);
                                        if !now != held {
                                            picker.labels.push((name.clone(), !now));
                                        }
                                        cx.notify();
                                    })),
                            );
                        }
                    }
                    PickerKind::Assignees => {
                        let searchable = candidates.assignee_search == Some(true);
                        let current = searchable && !query.is_empty() && picker.settled == query;
                        let searched = current.then(|| picker.searched.get(&query).cloned().flatten()).flatten().unwrap_or_default();
                        // `issueAssigneeSearchView`: the loaded people a query matches, then the
                        // ones only the tracker's search found.
                        let mut shown: Vec<model::AssigneeCandidate> = candidates
                            .assignees
                            .iter()
                            .filter(|c| {
                                searched.iter().any(|s| s.id == c.id)
                                    || format!("{} {}", c.login, c.name.as_deref().unwrap_or("")).to_lowercase().contains(&needle)
                            })
                            .cloned()
                            .collect();
                        shown.extend(searched.iter().filter(|s| !candidates.assignees.iter().any(|c| c.id == s.id)).cloned());
                        let pending = searchable && !query.is_empty() && (!current || picker.searched.get(&query).is_some_and(Option::is_none)) && shown.is_empty();
                        if pending {
                            let bar = theme.muted_foreground.opacity(0.15);
                            list = list.child(h_flex().h(px(28.)).px_2().gap_2().child(div().size(px(16.)).rounded_full().bg(bar)).child(div().w(px(120.)).h(px(10.)).rounded(px(4.)).bg(bar)));
                        } else if shown.is_empty() {
                            list = list.child(empty(if query.is_empty() { t("Nobody can be assigned here.") } else { t("Nobody matches that.") }));
                        }
                        for (index, person) in shown.into_iter().enumerate() {
                            let held = detail.assignee_held(&person.login);
                            let selected = picker.people.iter().find(|(id, _, _)| *id == person.id).map_or(held, |(_, _, on)| *on);
                            let actor = person.actor();
                            let (id, login) = (person.id.clone(), person.login.clone());
                            list = list.child(
                                crate::ui::pages::item(SharedString::from(format!("issue-assignee-pick-{index}")), false, true, cx)
                                    .tw_xs()
                                    .child(div().min_w_0().flex_1().child(parts::actor_label(format!("issue-pick-actor-{index}"), Some(&actor), None, false, window, cx)))
                                    .when(selected, |row| row.child(lucide(Lucide::Check).size(px(14.)).flex_none()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let Some(picker) = this.picker.as_mut() else { return };
                                        let now = picker.people.iter().find(|(i, _, _)| *i == id).map_or(held, |(_, _, on)| *on);
                                        picker.people.retain(|(i, _, _)| *i != id);
                                        if !now != held {
                                            picker.people.push((id.clone(), login.clone(), !now));
                                        }
                                        cx.notify();
                                    })),
                            );
                        }
                    }
                }
                if candidates.truncated {
                    list = list.child(empty(
                        if kind == PickerKind::Labels { t("More labels exist than are listed here.") } else { t("More people exist than are listed here.") },
                    ));
                }
            }
        }
        panel.child(div().id(SharedString::from(format!("{}-list", kind.menu()))).max_h(px(288.)).overflow_y_scroll().child(list))
    }

    fn render_audience_menu(&self, cx: &mut Context<Self>) -> Div {
        let mut panel = menu_panel(180., cx);
        for (value, label) in [("internal", t("Internal note")), ("public", t("Reply to customer"))] {
            let checked = self.audience == value;
            panel = panel.child(
                crate::ui::pages::item(SharedString::from(format!("issue-audience-{value}")), false, true, cx)
                    .child(crate::ui::pages::check_slot(checked, cx))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.audience = value;
                        this.menus.close();
                        cx.notify();
                    })),
            );
        }
        panel
    }

    /// The pull request a linked row or a `referenced` event names, opened beside this issue.
    fn open_pull_request(&mut self, repository: &str, number: u64, url: &str, cx: &mut Context<Self>) {
        let reference = crate::model::change_request::Reference {
            project_id: self.reference.project_id.clone(),
            host: self.reference.host.clone(),
            repository: repository.to_owned(),
            number,
        };
        if self.panel_key.is_empty() {
            cx.open_url(url);
            return;
        }
        let url = url.to_owned();
        crate::ui::right_panel::update(&self.stores, &self.panel_key, cx, |panel| {
            panel.open_pull_request(&reference, Some(&url))
        });
    }

    fn section(&self, name: &'static str, title: String, actions: Option<AnyElement>, body: Option<AnyElement>, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let open = !self.closed_sections.contains(name);
        let foreground = theme.foreground;
        v_flex()
            .child(
                h_flex()
                    .id(SharedString::from(format!("issue-section-{name}-head")))
                    .group(SharedString::from(format!("issue-section-{name}-head")))
                    .w_full()
                    .pr_4()
                    .bg(theme.background)
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("issue-section-{name}")))
                            .flex_1()
                            .min_w_0()
                            .gap(px(6.))
                            .px_4()
                            .py_3()
                            .tw_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted_foreground)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(foreground))
                            .child(title)
                            .child(
                                lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight })
                                    .size(px(14.))
                                    .text_color(theme.muted_foreground.opacity(0.6)),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.closed_sections.remove(name) {
                                    this.closed_sections.insert(name);
                                }
                                cx.notify();
                            })),
                    )
                    .children(actions),
            )
            .children(body.filter(|_| open).map(|b| div().px_4().pb_4().child(b)))
    }

    fn meta_row(icon: Lucide, label: String, value: impl IntoElement, cx: &App) -> Div {
        let theme = cx.theme();
        h_flex()
            .min_h(px(24.))
            .min_w_0()
            .gap_2()
            .tw_xs()
            .child(
                h_flex()
                    .w(px(96.))
                    .flex_none()
                    .gap(px(6.))
                    .text_color(theme.muted_foreground)
                    .child(lucide(icon).size(px(14.)))
                    .child(label),
            )
            .child(div().flex_1().min_w_0().text_color(theme.foreground).child(value))
    }

    fn render_state_menu(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let mut panel = menu_panel(160., cx);
        for state in detail.other_states() {
            let (icon, color) = state_glyph(&state, cx);
            let name = state.name.clone();
            panel = panel.child(
                parts::menu_row(
                    SharedString::from(format!("issue-state-{name}")),
                    Some(icon.size(px(14.)).text_color(color).into_any_element()),
                    state.name.clone(),
                    false,
                    true,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.menus.close();
                    let reference = this.reference.clone();
                    let name = name.clone();
                    this.store.update(cx, |store, cx| store.set_state(&reference, name, cx));
                })),
            );
        }
        panel
    }

    fn render_link_picker(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let threads = crate::ui::pull_request::project_threads(&self.stores, &self.reference.project_id, cx);
        let mut panel = menu_panel(240., cx).child(crate::ui::popup::label(t_jsx("Link issue to a thread"), cx));
        if threads.is_empty() {
            panel = panel.child(div().px_2().py_1p5().tw_xs().text_color(theme.muted_foreground).child("No threads in this project yet."));
        }
        let detail = Rc::new(detail.clone());
        for (id, title) in threads.into_iter().take(12) {
            let detail = detail.clone();
            panel = panel.child(
                parts::menu_row(SharedString::from(format!("issue-link-{id}")), Some(lucide(Lucide::MessageSquare).size(px(14.)).into_any_element()), title, false, true, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_linked(&id, true, &detail, cx))),
            );
        }
        panel
    }

    fn render_detail(&mut self, detail: &Rc<Detail>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let slot = self.slot(cx);
        let pending = slot.is_some_and(|s| s.pending);
        let error = slot.and_then(|s| s.error.clone()).filter(|_| !pending);
        let changing = slot.is_some_and(|s| s.changing_state);
        let older = slot.map(|s| s.older.clone()).unwrap_or_default();
        let cursor = slot.and_then(|s| s.cursor.clone());
        let loading_older = slot.is_some_and(|s| s.loading_older);
        let (state_icon, state_tone) = state_glyph(&detail.state, cx);
        let others = detail.other_states();
        let state_control: AnyElement = if others.is_empty() {
            h_flex()
                .flex_none()
                .gap_1()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .child(state_icon.size(px(14.)).text_color(state_tone))
                .child(detail.state.name.clone())
                .into_any_element()
        } else {
            let open = self.menus.is_open("issue-state");
            let accent = theme.accent;
            parts::xs_button("issue-state-trigger", None, "", Variant::Outline, !changing, cx)
                .relative()
                .when(open, |b| b.bg(accent))
                .child(state_icon.size(px(14.)).text_color(state_tone))
                .child(detail.state.name.clone())
                .child(lucide(Lucide::ChevronDown).size(px(12.)).text_color(theme.muted_foreground))
                .child(self.menus.anchors.recorder("issue-state"))
                .when(!changing, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| {
                        this.menus.toggle("issue-state");
                        cx.notify();
                    }))
                })
                .into_any_element()
        };
        let linked_here = self.linked_here(detail, cx);
        let link_button = parts::icon_xs(
            "issue-thread-link",
            if linked_here { Lucide::Link2Off } else { Lucide::Link2 },
            Variant::Ghost,
            cx,
        )
        .relative()
        .tooltip(tip(if linked_here {
            t("Unlink from this thread")
        } else if self.thread_id.is_some() {
            t("Link to this thread")
        } else {
            t("Link to thread")
        }))
        .child(self.menus.anchors.recorder("issue-link"))
        .on_click(cx.listener(move |this, _, _, cx| {
            let Some(detail) = this.slot(cx).and_then(|s| s.detail.clone()) else { return };
            match this.thread_id.clone() {
                Some(thread) => this.set_linked(&thread, !linked_here, &detail, cx),
                None => {
                    this.menus.toggle("issue-link");
                    cx.notify();
                }
            }
        }));
        let refresh = parts::icon_xs(
            "issue-refresh",
            if pending { Lucide::LoaderCircle } else { Lucide::RefreshCw },
            Variant::Ghost,
            cx,
        )
        .tooltip(tip(t("Refresh issue")))
        .on_click(cx.listener(|this, _, _, cx| {
            let reference = this.reference.clone();
            this.store.update(cx, |store, cx| store.load(&reference, true, cx));
        }));
        let url = detail.url.clone();
        let key_link = h_flex()
            .id("issue-key")
            .flex_none()
            .gap(px(2.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(state_tone)
            .cursor_pointer()
            .tooltip(tip(t_with(
                "Open {issue} on {provider}",
                &[("issue", &detail.display_key), ("provider", &model::provider_name(&detail.tracker))],
            )))
            .child(detail.display_key.clone())
            .child(lucide(Lucide::ExternalLink).size(px(10.)))
            .on_click(move |_, _, cx| cx.open_url(&url));
        let title_row = h_flex()
            .h(px(28.))
            .gap_1()
            .tw_xs()
            .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(detail.scope.clone()))
            .child(key_link)
            .child(div().flex_1())
            .child(state_control)
            .child(link_button)
            .child(refresh);
        let author = parts::actor_label("issue-author", detail.author.as_ref(), None, false, window, cx);
        let mut meta = vec![
            author.into_any_element(),
            div().child(t_text("opened {1}", &[&crate::ui::pages::ago(&detail.created_at)], None)).into_any_element(),
        ];
        if let Some(closed) = &detail.closed_at {
            meta.push(div().child(t_text("closed {1}", &[&crate::ui::pages::ago(closed)], None)).into_any_element());
        }
        if !detail.writable {
            meta.push(div().child(t_jsx("Read-only")).into_any_element());
        }
        let blocked = detail.blocked();
        let label_picker = detail.capabilities.labels.then(|| {
            self.picker_trigger(
                PickerKind::Labels,
                detail.can_label(),
                t(blocked.unwrap_or("Changing labels needs triage access on this tracker.")),
                cx,
            )
        });
        let assignee_picker = detail.capabilities.assignees.then(|| {
            self.picker_trigger(
                PickerKind::Assignees,
                detail.can_assign(),
                t(blocked.unwrap_or("Changing assignees needs triage access on this tracker.")),
                cx,
            )
        });
        let labels: AnyElement = if detail.labels.is_empty() {
            div().text_color(theme.muted_foreground).child(t_jsx_ctx("None", "no labels")).into_any_element()
        } else {
            h_flex()
                .flex_wrap()
                .gap_1()
                .children(detail.labels.iter().map(|label| {
                    crate::ui::pages::label_chip(&label.name, crate::model::pull_requests::label_color(label.color.as_deref()), None, cx)
                        .h(px(18.))
                        .px(px(5.))
                        .tw_xs()
                        .max_w(px(192.))
                }))
                .into_any_element()
        };
        let assignees: AnyElement = if detail.assignees.is_empty() {
            div().text_color(theme.muted_foreground).child(t_jsx_ctx("None", "no assignees")).into_any_element()
        } else {
            let mut row = h_flex().flex_wrap().gap(px(6.));
            for (index, actor) in detail.assignees.iter().enumerate() {
                row = row.child(parts::actor_label(format!("issue-assignee-{index}"), Some(actor), None, false, window, cx));
            }
            row.into_any_element()
        };
        let labels = h_flex().min_w_0().flex_wrap().gap_1().child(labels).children(label_picker);
        let assignees = h_flex().min_w_0().flex_wrap().gap(px(6.)).child(assignees).children(assignee_picker);
        let can_edit = detail.can_edit();
        let title: AnyElement = match &self.title_editor {
            Some((input, _)) => {
                let saving = self.saving;
                let current = detail.title.clone();
                h_flex()
                    .mt_1()
                    .gap_2()
                    .capture_action(cx.listener(|this, _: &input::Escape, _, cx| {
                        cx.stop_propagation();
                        this.title_editor = None;
                        cx.notify();
                    }))
                    .child(div().flex_1().min_w_0().child(editing::input_field(input, false, saving, cx)))
                    .child(
                        crate::ui::dialog::button_with("issue-title-save", None, t_jsx("Save"), Variant::Primary, !saving, cx)
                            .h(px(28.))
                            .px(px(9.))
                            .when(!saving, |b| {
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    let text = this.title_editor.as_ref().map(|(i, _)| i.read(cx).value().to_string()).unwrap_or_default();
                                    this.submit_title(&current, text, cx);
                                }))
                            }),
                    )
                    .child(
                        crate::ui::dialog::button_with("issue-title-cancel", None, t_jsx("Cancel"), Variant::Outline, !saving, cx)
                            .h(px(28.))
                            .px(px(9.))
                            .when(!saving, |b| {
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.title_editor = None;
                                    cx.notify();
                                }))
                            }),
                    )
                    .into_any_element()
            }
            None => {
                let detail_for_edit = detail.clone();
                h_flex()
                    .id("issue-title-row")
                    .group("issue-title-row")
                    .mt_1()
                    .items_start()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h(px(24.))
                            .tw(16., 22.)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(detail.title.clone()),
                    )
                    .when(can_edit, |d| {
                        d.child(
                            editing::edit_button("issue-title-edit", "issue-title-row", t("Edit title"), cx)
                                .on_click(cx.listener(move |this, _, window, cx| this.open_title_editor(&detail_for_edit, window, cx))),
                        )
                    })
                    .into_any_element()
            }
        };
        let head = v_flex()
            .px_4()
            .pb_1()
            .child(title_row)
            .children(error.map(|error| {
                v_flex()
                    .mt_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.danger.opacity(0.32))
                    .bg(theme.danger.opacity(0.04))
                    .px_3()
                    .py_2()
                    .tw_xs()
                    .child(div().font_weight(FontWeight::MEDIUM).child(t("Could not refresh this issue")))
                    .child(div().text_color(theme.muted_foreground).child(error))
            }))
            .child(title)
            .child(parts::meta_line(meta, cx).mt_2().min_h(px(20.)).tw_xs().text_color(theme.muted_foreground))
            .child(
                v_flex()
                    .mt_4()
                    .gap_2()
                    .child(Self::meta_row(Lucide::Tag, t("Labels"), labels, cx))
                    .child(Self::meta_row(Lucide::Users, t("Assignees"), assignees, cx)),
            );
        let body_text = if detail.body.trim().is_empty() { t("_No description provided._") } else { detail.body.clone() };
        let can_react = detail.can_react();
        let body_editor = self.body_editor.as_ref().map(|(e, _)| e.clone());
        let description_reactions = detail.reactions.as_deref().and_then(|r| self.reaction_bar(None, r, can_react, cx));
        let description_body = (!self.closed_sections.contains("description")).then(|| {
            v_flex()
                .gap_2()
                .child(match body_editor.clone() {
                    Some(editor) => editor.into_any_element(),
                    None => div().tw_sm().child(crate::ui::markdown::markdown(format!("issue-body:{}", detail.url), &body_text)).into_any_element(),
                })
                .children(description_reactions)
                .into_any_element()
        });
        let edit_body = (can_edit && body_editor.is_none()).then(|| {
            let detail = detail.clone();
            editing::edit_button("issue-body-edit", "issue-section-description-head", t("Edit description"), cx)
                .on_click(cx.listener(move |this, _, window, cx| this.open_body_editor(&detail, window, cx)))
                .into_any_element()
        });
        let description = self.section("description", t("Description"), edit_body, description_body, cx);
        let linked = (!detail.linked_pull_requests.is_empty()).then(|| {
            let accent = theme.accent;
            let rows = v_flex().gap_1().children(detail.linked_pull_requests.iter().enumerate().map(|(index, link)| {
                let (icon, color) = parts::state_glyph(crate::model::change_request::state_key(&link.state, link.is_draft), cx);
                let mut meta = Vec::new();
                if link.closes_issue {
                    meta.push(div().child(t_jsx("Closes this issue")).into_any_element());
                }
                let prefix = if link.repository.eq_ignore_ascii_case(&detail.scope) { String::new() } else { link.repository.clone() };
                meta.push(div().child(format!("{prefix}#{}", link.number)).into_any_element());
                let (repository, number, url) = (link.repository.clone(), link.number, link.url.clone());
                h_flex()
                    .id(("issue-linked-pr", index))
                    .w_full()
                    .gap_2()
                    .rounded(px(6.))
                    .px_2()
                    .py(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(accent))
                    .child(icon.size(px(16.)).text_color(color))
                    .child(div().min_w_0().flex_1().truncate().tw_sm().child(link.title.clone()))
                    .child(parts::meta_line(meta, cx).flex_none().tw_xs().text_color(theme.muted_foreground))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_pull_request(&repository, number, &url, cx)))
            }));
            let body = (!self.closed_sections.contains("linked")).then(|| rows.into_any_element());
            self.section("linked", t("Linked pull requests"), None, body, cx)
        });
        let timeline = detail.timeline(&older);
        let activity_body = (!self.closed_sections.contains("activity")).then(|| {
            let mut list = v_flex().gap_3();
            if cursor.is_some() {
                list = list.child(
                    parts::sm_button("issue-older", if loading_older { t_jsx("Loading…") } else { t_jsx("Load older comments") }, Variant::Outline, !loading_older, cx)
                        .self_start()
                        .on_click(cx.listener(|this, _, _, cx| {
                            let reference = this.reference.clone();
                            this.store.update(cx, |store, cx| store.load_older(&reference, cx));
                        })),
                );
            }
            if timeline.is_empty() {
                list = list.child(div().tw_sm().text_color(theme.muted_foreground).child(t_jsx("Nothing has happened here yet.")));
            }
            for item in &timeline {
                list = list.child(match item {
                    TimelineItem::Comment(comment) => {
                        let internal = comment.internal == Some(true);
                        let extra = crate::theme::extra(cx);
                        let author = parts::actor_label(format!("issue-comment-author-{}", comment.id), comment.author.as_ref(), None, false, window, cx);
                        let mut meta = vec![author.into_any_element()];
                        if internal {
                            meta.push(
                                div()
                                    .h(px(16.))
                                    .px(px(3.))
                                    .rounded(px(4.))
                                    .bg(extra.warning_foreground.opacity(0.08))
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(extra.warning_foreground)
                                    .child(t("Internal note"))
                                    .into_any_element(),
                            );
                        }
                        let when = crate::ui::pages::ago(&comment.created_at);
                        meta.push(match comment.url.clone() {
                            Some(url) => {
                                let foreground = theme.foreground;
                                div()
                                    .id(SharedString::from(format!("issue-comment-time-{}", comment.id)))
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(foreground))
                                    .child(when)
                                    .on_click(move |_, _, cx| cx.open_url(&url))
                                    .into_any_element()
                            }
                            None => div().child(when).into_any_element(),
                        });
                        v_flex()
                            .gap_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(if internal { extra.warning.opacity(0.32) } else { theme.border.opacity(0.6) })
                            .when(internal, |d| d.bg(extra.warning.opacity(0.08)))
                            .p_3()
                            .child(parts::meta_line(meta, cx).tw_xs().text_color(theme.muted_foreground))
                            .child(div().tw_sm().child(crate::ui::markdown::markdown(format!("issue-comment:{}", comment.id), &comment.body)))
                            .children(comment.reactions.as_deref().and_then(|r| self.reaction_bar(Some(&comment.id), r, can_react, cx)))
                            .into_any_element()
                    }
                    TimelineItem::Event(event) => {
                        let actor = parts::actor_label(format!("issue-event-actor-{}", event.id), event.actor.as_ref(), None, false, window, cx);
                        let sentence = model::event_sentence(event);
                        let text: AnyElement = match (&event.reference, &event.detail) {
                            (Some(source), Some(detail_text)) if sentence.contains(detail_text.as_str()) => {
                                let at = sentence.find(detail_text.as_str()).unwrap_or(0);
                                let (before, after) = (sentence[..at].to_owned(), sentence[at + detail_text.len()..].to_owned());
                                let source = source.clone();
                                let foreground = theme.foreground;
                                h_flex()
                                    .child(before)
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("issue-event-source-{}", event.id)))
                                            .cursor_pointer()
                                            .hover(move |s| s.text_color(foreground).underline())
                                            .child(detail_text.clone())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if source.kind == "pull-request" {
                                                    this.open_pull_request(&source.repository, source.number, &source.url, cx);
                                                } else {
                                                    cx.open_url(&source.url);
                                                }
                                            })),
                                    )
                                    .child(after)
                                    .into_any_element()
                            }
                            _ => div().child(sentence).into_any_element(),
                        };
                        parts::meta_line(
                            vec![actor.into_any_element(), text, div().child(crate::ui::pages::ago(&event.created_at)).into_any_element()],
                            cx,
                        )
                        .px_1()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .into_any_element()
                    }
                });
            }
            list.into_any_element()
        });
        let activity_title = if detail.comment_count > 0 {
            t_with("Activity ({count})", &[("count", &crate::i18n::number(detail.comment_count))])
        } else {
            t("Activity")
        };
        let activity = self.section("activity", activity_title, None, activity_body, cx);
        let composer = detail.capabilities.comment.then(|| self.render_composer(detail, cx));
        let view = cx.entity().downgrade();
        v_flex()
            .relative()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("issue-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .on_scroll(move |_, _, cx| {
                                let _ = view.update(cx, |_, cx| cx.notify());
                            })
                            .child(
                                v_flex()
                                    .w_full()
                                    .when(detail.capabilities.comment, |d| d.pb(px(128.)))
                                    .child(head)
                                    .child(description)
                                    .children(linked)
                                    .child(activity),
                            ),
                    )
                    .child(crate::ui::widgets::scrollbar("issue-scrollbar", &self.scroll, cx)),
            )
            .children(composer)
            .into_any_element()
    }

    /// `IssueCommentComposer`: the chat composer's glass card at the panel's foot.
    fn render_composer(&self, detail: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let blocked = (!detail.can_comment()).then(|| {
            if !detail.writable {
                t("This issue is outside every project's own scope, so it is read-only here.")
            } else {
                t("You cannot comment here.")
            }
        });
        let commenting = self.slot(cx).is_some_and(|s| s.commenting);
        let locked = blocked.is_some() || commenting;
        let project = self
            .stores
            .shell
            .read(cx)
            .shell
            .project(&self.reference.project_id)
            .map(|p| (p.id.clone(), p.title.clone()));
        let voice_sync = crate::ui::composer::voice::Sync {
            owner: format!("issue-comment:{}", self.panel_key),
            label: None,
            environment: self.stores.project_env(&self.reference.project_id, cx),
            project,
            disabled: locked,
            presented: true,
        };
        self.voice.update(cx, |voice, cx| voice.sync(voice_sync, cx));
        let dictating = self.voice.read(cx).blocks_submission(cx);
        let preparing = self.voice.read(cx).preparing(cx);
        let voice_preview = crate::ui::composer::voice::text_field_preview(&self.voice, cx);
        let empty = self.comment.read(cx).value().trim().is_empty() && !dictating;
        let disabled = empty || commenting || blocked.is_some() || preparing;
        let (fill, glyph) = if disabled {
            (theme.foreground.opacity(0.12), theme.muted_foreground)
        } else {
            (theme.primary, theme.primary_foreground)
        };
        let send = div()
            .id("issue-comment-send")
            .size(px(32.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(fill)
            .when(!disabled, |b| b.cursor_pointer().shadow_xs())
            .tooltip(tip(if commenting { t("Posting comment") } else { crate::i18n::t_ctx("Comment", "verb, posts the comment") }))
            .child(if commenting {
                lucide(Lucide::LoaderCircle).size(px(16.)).text_color(glyph).into_any_element()
            } else {
                lucide(Lucide::ArrowUp).size(px(16.)).text_color(glyph).into_any_element()
            })
            .when(!disabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))));
        // Each comment is an internal note unless the viewer picks a reply to the customer.
        let audiences = detail.comment_audiences == Some(true);
        let internal = audiences && self.audience == "internal";
        let audience = audiences.then(|| {
            let open = self.menus.is_open("issue-audience");
            parts::xs_button(
                "issue-audience-trigger",
                None,
                if self.audience == "internal" { t("Internal note") } else { t("Reply to customer") },
                Variant::Ghost,
                !locked,
                cx,
            )
            .mr_auto()
            .relative()
            .when(open, |b| b.bg(theme.accent))
            .child(lucide(Lucide::ChevronDown).size(px(12.)).text_color(theme.muted_foreground))
            .child(self.menus.anchors.recorder("issue-audience"))
            .when(!locked, |b| {
                b.on_click(cx.listener(|this, _, _, cx| {
                    this.menus.toggle("issue-audience");
                    cx.notify();
                }))
            })
        });
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .px_3()
            .pb_5()
            .child(
                v_flex()
                    .w_full()
                    .rounded(px(16.))
                    .map(|s| crate::ui::popup::composer_glass(s, cx))
                    // `bg-warning-surface` while the comment is an internal note.
                    .when(internal, |s| s.bg(extra.warning.opacity(0.08)))
                    .border_1()
                    .border_color(extra.composer_outline)
                    .when(!theme.is_dark(), |s| s.shadow_xs())
                    .child(
                        div()
                            .px(px(10.))
                            .pt_3()
                            .pb_1()
                            .tw_sm()
                            // The field binds Enter as an action, which dispatches before key-down.
                            .capture_action(cx.listener(|this, action: &input::Enter, window, cx| {
                                if action.secondary && !action.shift {
                                    cx.stop_propagation();
                                    this.submit(window, cx);
                                }
                            }))
                            .child(
                                Textarea::new(&self.comment)
                                    .appearance(false)
                                    .xsmall()
                                    .tw_sm()
                                    .w_full()
                                    .when(audiences, |t| t.min_h(px(56.)))
                                    .disabled(locked)
                                    .readonly(dictating),
                            ),
                    )
                    .children(voice_preview.map(|preview| div().px(px(10.)).child(preview)))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .px(px(10.))
                            .pb(px(10.))
                            .children(audience)
                            .child(self.voice.clone())
                            .child(send),
                    ),
            )
            .into_any_element()
    }
}

impl Render for IssueDetailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let placeholder = t("Leave a comment");
        if self.comment.read(cx).presentation().placeholder().as_ref() != placeholder {
            self.comment.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
        }
        let slot = self.slot(cx);
        let detail = slot.and_then(|s| s.detail.clone());
        let body = match detail.clone() {
            Some(detail) => self.render_detail(&detail, window, cx),
            None => match slot.and_then(|s| s.error.clone()).filter(|_| !slot.is_some_and(|s| s.pending)) {
                Some(error) => {
                    let view = cx.entity().downgrade();
                    let retry: crate::ui::dialog::Handler = Rc::new(move |_, cx| {
                        let _ = view.update(cx, |this, cx| {
                            let reference = this.reference.clone();
                            this.store.update(cx, |store, cx| store.load(&reference, true, cx));
                        });
                    });
                    crate::ui::pages::unavailable(t("Could not load this issue"), error, Some((false, retry)), Lucide::CircleDot, window, cx)
                }
                None => ghost(&self.reference, cx),
            },
        };
        let picker = detail.as_ref().and_then(|detail| self.render_reaction_picker(detail, window, cx));
        let menus = detail.and_then(|detail| {
            let open = self.menus.open.clone()?;
            let target = self.menus.anchors.get(&open)?;
            let (panel, align_end) = match open.as_ref() {
                "issue-state" => (self.render_state_menu(&detail, cx), true),
                "issue-link" => (self.render_link_picker(&detail, cx), true),
                "issue-labels" | "issue-assignees" => (self.render_picker(&detail, window, cx), false),
                "issue-audience" => (self.render_audience_menu(cx), false),
                _ => return None,
            };
            let view = cx.entity().downgrade();
            Some(menu_layer(
                target,
                align_end,
                panel,
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.close_menus(cx));
                },
                window,
            ))
        });
        div()
            .id("issue-detail")
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(body)
            .children(menus)
            .children(picker)
    }
}

/// `IssueDetailGhost`.
fn ghost(reference: &Reference, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let bar = theme.muted_foreground.opacity(0.15);
    let ghost = move |w: Length, h: f32| div().w(w).h(px(h)).rounded(px(4.)).bg(bar);
    v_flex()
        .px_4()
        .gap_2()
        .child(
            h_flex()
                .h(px(28.))
                .gap_1()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(div().font_weight(FontWeight::MEDIUM).child(reference.scope.clone()))
                .child(reference.title()),
        )
        .child(ghost(relative(0.6).into(), 22.))
        .child(ghost(relative(0.35).into(), 16.))
        .child(div().mt_4().child(ghost(relative(0.5).into(), 16.)))
        .child(ghost(relative(0.4).into(), 16.))
        .child(div().mt_4().child(ghost(relative(0.9).into(), 12.)))
        .child(ghost(relative(0.7).into(), 12.))
        .into_any_element()
}
