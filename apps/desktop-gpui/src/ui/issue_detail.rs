//! One issue's detail panel (`issue/IssueDetailPanel.tsx`): the scope and key with the state
//! menu, thread link and refresh; the title, who opened it and when; Labels and Assignees; then
//! the Description, Linked pull requests and Activity sections; and the comment composer
//! (`IssueCommentComposer.tsx`) floating at the bottom. It shows in the Issues page's panel and
//! beside a thread.

use crate::model::issue_detail::{self as model, Detail, Reference, TimelineItem};
use crate::model::issues::IssueState;
use crate::state::{Stores, Toast};
use crate::ui::dialog::Variant;
use crate::ui::pages::{Menus, Tone, menu_layer, menu_panel, tone};
use crate::ui::pull_request::parts;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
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

    fn load(&mut self, reference: &Reference, refresh: bool, cx: &mut Context<Self>) {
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
                    Stores::get(cx).show_toast(Toast::error("The state could not be changed").error_description(error), cx);
                }
                this.load(&reference, true, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn comment(&mut self, reference: &Reference, body: String, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut Context<Self>) {
        let stores = Stores::get(cx);
        // `audience` defaults to an internal note where the tracker has customers; the native
        // composer has no audience menu yet, so such comments go out as internal notes too.
        let input = reference.with(json!({"body": body}));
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
                        let toast = Toast::error("The comment could not be posted").error_description(error);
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
    _subscriptions: Vec<Subscription>,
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
        let comment = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 12).placeholder("Leave a comment"));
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
        let body = self.comment.read(cx).value().to_string();
        if body.trim().is_empty() || self.slot(cx).is_some_and(|s| s.commenting) {
            return;
        }
        let reference = self.reference.clone();
        let comment = self.comment.clone();
        let handle = window.window_handle();
        self.store.update(cx, |store, cx| {
            store.comment(
                &reference,
                body,
                move |ok, cx| {
                    if ok {
                        let _ = handle.update(cx, |_, window, cx| {
                            comment.update(cx, |state, cx| state.set_value("", window, cx))
                        });
                    }
                },
                cx,
            )
        });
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

    fn meta_row(icon: Lucide, label: &'static str, value: impl IntoElement, cx: &App) -> Div {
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
        let mut panel = menu_panel(240., cx).child(crate::ui::popup::label("Link issue to a thread", cx));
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
            "Unlink from this thread"
        } else if self.thread_id.is_some() {
            "Link to this thread"
        } else {
            "Link to thread"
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
        .tooltip(tip("Refresh issue"))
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
            .tooltip(tip(format!("Open {} on {}", detail.display_key, model::provider_name(&detail.tracker))))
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
        let mut meta = vec![author.into_any_element(), div().child(format!("opened {}", crate::ui::pages::ago(&detail.created_at))).into_any_element()];
        if let Some(closed) = &detail.closed_at {
            meta.push(div().child(format!("closed {}", crate::ui::pages::ago(closed))).into_any_element());
        }
        if !detail.writable {
            meta.push(div().child("Read-only").into_any_element());
        }
        let labels: AnyElement = if detail.labels.is_empty() {
            div().text_color(theme.muted_foreground).child("None").into_any_element()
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
            div().text_color(theme.muted_foreground).child("None").into_any_element()
        } else {
            let mut row = h_flex().flex_wrap().gap(px(6.));
            for (index, actor) in detail.assignees.iter().enumerate() {
                row = row.child(parts::actor_label(format!("issue-assignee-{index}"), Some(actor), None, false, window, cx));
            }
            row.into_any_element()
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
                    .child(div().font_weight(FontWeight::MEDIUM).child("Could not refresh this issue"))
                    .child(div().text_color(theme.muted_foreground).child(error))
            }))
            .child(
                div()
                    .mt_1()
                    .min_h(px(24.))
                    .tw(16., 22.)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(detail.title.clone()),
            )
            .child(parts::meta_line(meta, cx).mt_2().min_h(px(20.)).tw_xs().text_color(theme.muted_foreground))
            .child(
                v_flex()
                    .mt_4()
                    .gap_2()
                    .child(Self::meta_row(Lucide::Tag, "Labels", labels, cx))
                    .child(Self::meta_row(Lucide::Users, "Assignees", assignees, cx)),
            );
        let body_text = if detail.body.trim().is_empty() { "_No description provided._".to_owned() } else { detail.body.clone() };
        let description_body = (!self.closed_sections.contains("description")).then(|| {
            v_flex()
                .gap_2()
                .child(div().tw_sm().child(crate::ui::markdown::markdown(format!("issue-body:{}", detail.url), &body_text)))
                .children(detail.reactions.as_deref().and_then(|r| parts::reactions(r, cx)).map(|r| r.ml_0()))
                .into_any_element()
        });
        let description = self.section("description", "Description".into(), None, description_body, cx);
        let linked = (!detail.linked_pull_requests.is_empty()).then(|| {
            let accent = theme.accent;
            let rows = v_flex().gap_1().children(detail.linked_pull_requests.iter().enumerate().map(|(index, link)| {
                let (icon, color) = parts::state_glyph(crate::model::change_request::state_key(&link.state, link.is_draft), cx);
                let mut meta = Vec::new();
                if link.closes_issue {
                    meta.push(div().child("Closes this issue").into_any_element());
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
            self.section("linked", "Linked pull requests".into(), None, body, cx)
        });
        let timeline = detail.timeline(&older);
        let activity_body = (!self.closed_sections.contains("activity")).then(|| {
            let mut list = v_flex().gap_3();
            if cursor.is_some() {
                list = list.child(
                    parts::sm_button("issue-older", if loading_older { "Loading…" } else { "Load older comments" }, Variant::Outline, !loading_older, cx)
                        .self_start()
                        .on_click(cx.listener(|this, _, _, cx| {
                            let reference = this.reference.clone();
                            this.store.update(cx, |store, cx| store.load_older(&reference, cx));
                        })),
                );
            }
            if timeline.is_empty() {
                list = list.child(div().tw_sm().text_color(theme.muted_foreground).child("Nothing has happened here yet."));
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
                                    .child("Internal note")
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
                            .children(comment.reactions.as_deref().and_then(|r| parts::reactions(r, cx)).map(|r| r.ml_0()))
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
        let activity_title = if detail.comment_count > 0 { format!("Activity ({})", detail.comment_count) } else { "Activity".into() };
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
        let blocked = (!detail.can_comment()).then_some(if !detail.writable {
            "This issue is outside every project's own scope, so it is read-only here."
        } else {
            "You cannot comment here."
        });
        let commenting = self.slot(cx).is_some_and(|s| s.commenting);
        let empty = self.comment.read(cx).value().trim().is_empty();
        let disabled = empty || commenting || blocked.is_some();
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
            .tooltip(tip(if commenting { "Posting comment" } else { "Comment" }))
            .child(if commenting {
                lucide(Lucide::LoaderCircle).size(px(16.)).text_color(glyph).into_any_element()
            } else {
                lucide(Lucide::ArrowUp).size(px(16.)).text_color(glyph).into_any_element()
            })
            .when(!disabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))));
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
                    .border_1()
                    .border_color(extra.composer_outline)
                    .when(!theme.is_dark(), |s| s.shadow_xs())
                    .child(
                        div()
                            .px(px(10.))
                            .pt_3()
                            .pb_1()
                            .tw_sm()
                            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                let keys = &event.keystroke;
                                if keys.key == "enter" && (keys.modifiers.platform || keys.modifiers.control) && !keys.modifiers.shift {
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
                                    .disabled(blocked.is_some() || commenting),
                            ),
                    )
                    .child(h_flex().justify_end().gap_2().px(px(10.)).pb(px(10.)).child(send)),
            )
            .into_any_element()
    }
}

impl Render for IssueDetailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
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
                    crate::ui::pages::unavailable("Could not load this issue", error, Some((false, retry)), Lucide::CircleDot, window, cx)
                }
                None => ghost(&self.reference, cx),
            },
        };
        let menus = detail.and_then(|detail| {
            let open = self.menus.open.clone()?;
            let target = self.menus.anchors.get(&open)?;
            let panel = match open.as_ref() {
                "issue-state" => self.render_state_menu(&detail, cx),
                "issue-link" => self.render_link_picker(&detail, cx),
                _ => return None,
            };
            let view = cx.entity().downgrade();
            Some(menu_layer(
                target,
                true,
                panel,
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.menus.close();
                        cx.notify();
                    });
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
