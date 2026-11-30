//! `SavedViewsMenu`: named list scopes kept on this device, shared by the pull request and
//! issue pages (`pullRequestSavedViews.ts`, `issueSavedViews.ts`).

use super::{item, menu_panel};
use crate::model::page_prefs::{self, SAVED_VIEW_NAME_MAX_LENGTH, SavedView, saved_view_name_error};
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::{Serialize, de::DeserializeOwned};
use std::rc::Rc;

/// Which page's copy the menu and dialog use.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    PullRequest,
    Issue,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::PullRequest => "Saved pull request views",
            Self::Issue => "Saved issue views",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::PullRequest => "PRs Requesting My Review",
            Self::Issue => "Issues Assigned to Me",
        }
    }
}

pub struct Editor {
    pub id: Option<String>,
    pub input: Entity<InputState>,
}

pub struct SavedViews<P> {
    key: &'static str,
    pub kind: Kind,
    pub list: Vec<SavedView<P>>,
    pub selected: Option<String>,
    pub editor: Option<Editor>,
}

impl<P: Clone + Serialize + DeserializeOwned> SavedViews<P> {
    pub fn load(key: &'static str, kind: Kind) -> Self {
        Self {
            key,
            kind,
            list: page_prefs::read(key).unwrap_or_default(),
            selected: None,
            editor: None,
        }
    }

    /// The view picked last, else the one the list scope matches; and whether the scope has
    /// moved off it since.
    pub fn current(&mut self, prefs: &P, same: impl Fn(&P, &P) -> bool) -> Option<(SavedView<P>, bool)> {
        let view = self
            .list
            .iter()
            .find(|v| Some(&v.id) == self.selected.as_ref())
            .or_else(|| self.list.iter().find(|v| same(&v.preferences, prefs)))
            .cloned()?;
        self.selected = Some(view.id.clone());
        let modified = !same(&view.preferences, prefs);
        Some((view, modified))
    }

    fn persist(&self) {
        page_prefs::write(self.key, &self.list);
    }

    pub fn open_editor(&mut self, id: Option<String>, name: String, window: &mut Window, cx: &mut App) {
        let placeholder = self.kind.placeholder();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(name)
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        self.editor = Some(Editor { id, input });
    }

    pub fn name_error(&self, cx: &App) -> Option<&'static str> {
        let editor = self.editor.as_ref()?;
        let name = editor.input.read(cx).value().to_string();
        saved_view_name_error(&name, &self.list, editor.id.as_deref())
    }

    /// `saveName`: renames the edited view, or saves the scope as a new one.
    pub fn save(&mut self, prefs: &P, cx: &App) -> bool {
        if self.name_error(cx).is_some() {
            return false;
        }
        let Some(editor) = self.editor.take() else {
            return false;
        };
        let name: String = editor
            .input
            .read(cx)
            .value()
            .trim()
            .chars()
            .take(SAVED_VIEW_NAME_MAX_LENGTH)
            .collect();
        let id = match &editor.id {
            Some(id) => {
                if let Some(view) = self.list.iter_mut().find(|v| v.id == *id) {
                    view.name = name;
                }
                id.clone()
            }
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                self.list.push(SavedView {
                    id: id.clone(),
                    name,
                    preferences: prefs.clone(),
                });
                id
            }
        };
        self.persist();
        self.selected = Some(id);
        true
    }

    pub fn update_selected(&mut self, prefs: &P) {
        if let Some(view) = self
            .list
            .iter_mut()
            .find(|v| Some(&v.id) == self.selected.as_ref())
        {
            view.preferences = prefs.clone();
            self.persist();
        }
    }

    pub fn delete_selected(&mut self) {
        self.list.retain(|v| Some(&v.id) != self.selected.as_ref());
        self.selected = None;
        self.persist();
    }
}

/// The trigger: a bookmark, the view's name (or "Views"), `*` once the scope moved off it.
pub fn trigger(id: &'static str, name: Option<&str>, modified: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    dialog::button(id, Some(Lucide::Bookmark), "", Variant::Outline, cx)
        .child(
            div()
                .max_w(px(160.))
                .truncate()
                .child(name.unwrap_or("Views").to_owned()),
        )
        .when(modified, |d| d.child("*"))
        .child(
            lucide(Lucide::ChevronDown)
                .size(px(12.))
                .mx(px(-2.))
                .flex_none()
                .text_color(theme.muted_foreground),
        )
}

/// Applies the saved view at an index.
pub type Apply = Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub struct MenuActions {
    pub apply: Apply,
    pub save: dialog::Handler,
    pub update: dialog::Handler,
    pub rename: dialog::Handler,
    pub delete: dialog::Handler,
}

/// The menu: the saved views, then save, update, rename and delete for the selected one.
pub fn menu<P>(
    views: &[SavedView<P>],
    selected: Option<&str>,
    modified: bool,
    actions: MenuActions,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground.opacity(0.8);
    let icon = move |icon: Lucide| lucide(icon).size(px(16.)).mx(px(-2.)).flex_none().text_color(muted);
    let actions = Rc::new(actions);
    let row = |id: &'static str, cx: &App| item(id, false, true, cx);
    let mut panel = menu_panel(160., cx).max_w(px(320.));
    for (index, view) in views.iter().enumerate() {
        let actions = actions.clone();
        let checked = selected == Some(view.id.as_str()) && !modified;
        panel = panel.child(
            item(SharedString::from(format!("view-{index}")), false, true, cx)
                .child(icon(if checked { Lucide::Check } else { Lucide::Bookmark }))
                .child(div().min_w_0().truncate().child(view.name.clone()))
                .on_click(move |_, window, cx| (actions.apply)(index, window, cx)),
        );
    }
    if !views.is_empty() {
        panel = panel.child(popup::separator(cx));
    }
    let save = actions.clone();
    panel = panel.child(
        row("view-save", cx)
            .child(icon(Lucide::Plus))
            .child("Save current view…")
            .on_click(move |_, window, cx| (save.save)(window, cx)),
    );
    if selected.is_some() {
        if modified {
            let update = actions.clone();
            panel = panel.child(
                row("view-update", cx)
                    .child("Update saved view")
                    .on_click(move |_, window, cx| (update.update)(window, cx)),
            );
        }
        let rename = actions.clone();
        let delete = actions.clone();
        let destructive = crate::theme::extra(cx).error_foreground;
        panel = panel
            .child(
                row("view-rename", cx)
                    .child("Rename view…")
                    .on_click(move |_, window, cx| (rename.rename)(window, cx)),
            )
            .child(
                row("view-delete", cx)
                    .text_color(destructive)
                    .child("Delete view")
                    .on_click(move |_, window, cx| (delete.delete)(window, cx)),
            );
    }
    panel
}

/// The name dialog: `Save PR view` / `Rename PR view` (or the issue page's), a name field and
/// Cancel / Save.
pub fn dialog(
    kind: Kind,
    editor: &Editor,
    error: Option<&'static str>,
    on_cancel: dialog::Handler,
    on_save: dialog::Handler,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let title = match (kind, editor.id.is_some()) {
        (Kind::PullRequest, true) => "Rename PR view",
        (Kind::PullRequest, false) => "Save PR view",
        (Kind::Issue, true) => "Rename issue view",
        (Kind::Issue, false) => "Save issue view",
    };
    let has_text = !editor.input.read(cx).value().is_empty();
    let cancel = on_cancel.clone();
    let save = on_save.clone();
    let keys_cancel = on_cancel.clone();
    let field = div()
        .w_full()
        .rounded(px(8.))
        .border_1()
        .border_color(if error.is_some() && has_text {
            theme.danger.opacity(0.36)
        } else {
            theme.input
        })
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow());
    dialog::overlay("saved-view-dialog", cx)
        .on_click(move |_, window, cx| cancel(window, cx))
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                keys_cancel(window, cx);
            }
        })
        .child(
            dialog::popup("saved-view-popup", 512., cx)
                .child(dialog::header(
                    title,
                    Some("Save your search, filters, and sort order on this device.".into()),
                    cx,
                ))
                .child(
                    v_flex()
                        .px_6()
                        .pb_6()
                        .gap_2()
                        .child(
                            div()
                                .tw_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child("View name"),
                        )
                        .child(
                            crate::ui::widgets::input_focus_ring(
                                field,
                                &editor.input.read(cx).focus_handle(cx),
                                cx,
                            )
                            .child(
                                Input::new(&editor.input)
                                    .appearance(false)
                                    .h(px(30.))
                                    .px(px(11.))
                                    .text_size(px(14.)),
                            ),
                        )
                        .when_some(error.filter(|_| has_text), |d, error| {
                            d.child(
                                div()
                                    .tw_sm()
                                    .text_color(crate::theme::extra(cx).error_foreground)
                                    .child(error),
                            )
                        }),
                )
                .child(
                    dialog::footer(cx)
                        .child(
                            dialog::button("saved-view-cancel", None, "Cancel", Variant::Outline, cx)
                                .on_click(move |_, window, cx| on_cancel(window, cx)),
                        )
                        .child(
                            dialog::button("saved-view-save", None, "Save", Variant::Primary, cx)
                                .when(error.is_some(), |d| d.opacity(0.64).cursor_default())
                                .on_click(move |_, window, cx| save(window, cx)),
                        ),
                ),
        )
        .into_any_element()
}
