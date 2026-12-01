//! `WorkflowDefinitionEditor.tsx`: the files that define the server's workflows, the list of them
//! or one in an editor. A file the folder does not have yet is a new one, made once it is saved.

use super::parts::{self, Look, Size};
use super::{PageState, WorkflowsView};
use crate::environment::EnvId;
use crate::i18n::{t, t_with};
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::model::workflows::{self as model, DefinitionFiles, DiskChange, Problem, StaleChange};
use crate::ui::dialog;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::input::{Diagnostic, DiagnosticSeverity};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState, Position};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::json;
use std::rc::Rc;

/// A pick from the open file's context menu, dispatched once the menu has closed.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = t3, no_json)]
pub struct WorkflowFileMenu {
    reveal: bool,
    path: String,
}

struct FileMenuHandler;

impl Global for FileMenuHandler {}

const NEW_FILE: &str = r#"const { workflow, step, agent, ask, stop } = T3;

workflow(
  "my-workflow",
  { version: 1, payload: Schema.Struct({}) },
  Effect.fn(function* () {
    // yield* agent("first", { project: "/path/to/project", brief: "What to do." });
  }),
);
"#;

/// What the last delete said, on the page it belongs to: the file, or the list once it is gone.
struct Refusal {
    at: Option<String>,
    problems: Vec<Problem>,
    deleted: bool,
}

/// One file open in the editor (`Surface`).
struct Surface {
    env: EnvId,
    file: String,
    editor: Entity<EditorState>,
    /// What the draft started from. The file on disk moving past it is someone else's edit.
    baseline: String,
    /// The file as this editor last took note of it.
    seen: String,
    /// The disk text that changed under the person's edits, until they settle it.
    stale: Option<StaleChange>,
    changes: u64,
    /// The editor's text once the person has typed; `None` while it holds the file.
    edited: Option<String>,
    problems: Vec<Problem>,
    /// The last save wrote the file, so its problems are why it does not run.
    written: bool,
    failure: Option<String>,
    /// The text a save in flight is writing, so its own echo from disk is told apart.
    saving: Option<String>,
    saved_once: bool,
    deleting: bool,
    /// Set once the file is deleted, so leaving it does not ask about a draft.
    released: bool,
    seen_revision: u64,
    /// The text last put in the editor by the page itself, which is not an edit.
    loading: Option<String>,
    /// The file to put in the editor at the next render.
    reload: Option<String>,
    _subscription: Subscription,
}

impl Surface {
    fn dirty(&self) -> bool {
        self.edited
            .as_ref()
            .is_some_and(|edited| *edited != self.baseline)
    }
}

/// `WorkflowDefinitionEditor`'s own state.
pub(super) struct DefsUi {
    /// The environment the editor is of; another starts it over.
    env: Option<EnvId>,
    naming: Option<Entity<InputState>>,
    refusal: Option<Refusal>,
    surface: Option<Surface>,
    _naming_subscription: Option<Subscription>,
}

impl DefsUi {
    pub(super) fn new(_: &mut Window, _: &mut Context<WorkflowsView>) -> Self {
        Self {
            env: None,
            naming: None,
            refusal: None,
            surface: None,
            _naming_subscription: None,
        }
    }

    /// The server's files were read again: the open file follows its version on disk.
    pub(super) fn files_changed(
        &mut self,
        env: &EnvId,
        files: Option<Rc<DefinitionFiles>>,
        cx: &mut Context<WorkflowsView>,
    ) {
        let Some(files) = files else { return };
        let Some(surface) = self.surface.as_mut().filter(|s| &s.env == env) else {
            return;
        };
        let on_disk = files.files.iter().find(|f| f.name == surface.file);
        let source = on_disk.map(|f| f.source.clone()).unwrap_or_default();
        if source != surface.seen {
            surface.seen = source.clone();
            match model::disk_change(
                &source,
                &surface.baseline,
                surface.dirty(),
                surface.saving.as_deref(),
            ) {
                DiskChange::Stale => {
                    surface.changes += 1;
                    surface.stale = Some(StaleChange {
                        source: source.clone(),
                        seen: surface.changes,
                    });
                }
                DiskChange::Settle => surface.stale = None,
                // With nothing of the person's own in the editor, it follows the file.
                DiskChange::Follow => adopt(surface, &source, cx),
                DiskChange::Ignore => {}
            }
        }
        // Why a saved file did not run is old news once the server loads it cleanly.
        if files.revision != surface.seen_revision {
            surface.seen_revision = files.revision;
            if surface.written && on_disk.is_none_or(|f| f.problems.is_empty()) {
                surface.problems.clear();
                set_markers(surface, cx);
            }
        }
    }
}

/// Takes the file as it is on disk and drops the person's edits; the editor reloads on the next
/// render, which has the window it needs.
fn adopt(surface: &mut Surface, source: &str, cx: &mut Context<WorkflowsView>) {
    surface.baseline = source.to_owned();
    surface.edited = None;
    surface.problems.clear();
    surface.stale = None;
    surface.reload = Some(source.to_owned());
    cx.notify();
}

/// A problem that names a line, as a squiggle under that line.
fn set_markers(surface: &Surface, cx: &mut Context<WorkflowsView>) {
    let problems = surface.problems.clone();
    surface.editor.update(cx, |state, cx| {
        let text = state.value().to_string();
        let lines: Vec<&str> = text.split('\n').collect();
        if let Some(set) = state.diagnostics_mut() {
            set.clear();
            for problem in &problems {
                let Some(line) = problem.line.filter(|l| *l > 0) else {
                    continue;
                };
                let row = (line - 1) as usize;
                let width = lines.get(row).map(|l| l.chars().count()).unwrap_or(0) as u32;
                set.push(
                    Diagnostic::new(
                        Position::new(row as u32, 0)..Position::new(row as u32, width),
                        problem.message.clone(),
                    )
                    .with_severity(DiagnosticSeverity::Error)
                    .with_source("workflows"),
                );
            }
        }
        cx.notify();
    });
}

impl WorkflowsView {
    fn surface_for(&self, env: &EnvId, file: &str) -> Option<&Surface> {
        self.defs
            .surface
            .as_ref()
            .filter(|s| &s.env == env && s.file == file)
    }

    /// Leaving with an unsaved draft asks first (`useBlocker`).
    pub(super) fn leave_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let dirty = self
            .defs
            .surface
            .as_ref()
            .is_some_and(|s| s.dirty() && !s.released);
        if !dirty {
            then(self, cx);
            return;
        }
        let view = cx.entity().downgrade();
        let then = Rc::new(then);
        crate::ui::pull_request::parts::open_confirm(
            dialog::Confirm {
                title: t("Leave without saving? Your changes to this file are lost.").into(),
                description: None,
                destructive: true,
                on_confirm: Rc::new(move |_, cx| {
                    let then = then.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.defs.surface = None;
                        then(this, cx);
                    });
                }),
            },
            window,
            cx,
        );
    }

    /// A right click on the open file's name: its path, and its folder on this machine.
    pub(super) fn file_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = self.page_state(cx);
        let Some(env) = page.file_env else { return };
        let Some(file) = self.search.file.clone() else {
            return;
        };
        let Some(directory) = self
            .definitions
            .get(&env)
            .and_then(|s| s.files.clone())
            .map(|f| f.directory.clone())
        else {
            return;
        };
        if !cx.has_global::<FileMenuHandler>() {
            cx.set_global(FileMenuHandler);
            (**cx).on_action(|action: &WorkflowFileMenu, cx: &mut App| {
                if action.reveal {
                    cx.reveal_path(std::path::Path::new(&action.path));
                } else {
                    cx.write_to_clipboard(ClipboardItem::new_string(action.path.clone()));
                }
            });
        }
        let path = format!("{directory}/{file}");
        let mut items = vec![MenuItem::action(
            t("Copy path"),
            WorkflowFileMenu {
                reveal: false,
                path: path.clone(),
            },
        )];
        // Only a file on this machine has a folder to open here.
        if env.is_primary() && crate::backend::http_base().is_some() {
            let reveal = if cfg!(target_os = "macos") {
                t("Reveal in Finder")
            } else if cfg!(target_os = "windows") {
                t("Reveal in File Explorer")
            } else {
                t("Reveal in Files")
            };
            items.push(MenuItem::action(
                reveal,
                WorkflowFileMenu { reveal: true, path },
            ));
        }
        NativeMenu::from(Menu::new("").items(items)).show(position, window, cx);
    }

    fn can_change(&self, env: &EnvId) -> bool {
        self.session(env).may("terminal:operate")
    }

    fn save_now(&mut self, page: &PageState, cx: &mut Context<Self>) {
        let offline = page.away.is_some();
        let Some(env) = page.file_env.clone() else {
            return;
        };
        let can = self.can_change(&env);
        let Some(surface) = self.defs.surface.as_mut() else {
            return;
        };
        if !surface.dirty() || surface.saving.is_some() || surface.deleting || offline || !can {
            return;
        }
        let Some(edited) = surface.edited.clone() else {
            return;
        };
        // Saving over a change on disk that was already shown is a choice. One that lands while
        // this save is out is not, and stays shown.
        let overwrote = surface.stale.clone();
        surface.saving = Some(edited.clone());
        surface.failure = None;
        let name = surface.file.clone();
        self.change_definition(
            &env,
            "workflows.saveDefinition",
            json!({"name": name, "source": edited}),
            move |this, result, cx| {
                let Some(surface) = this.defs.surface.as_mut().filter(|s| s.file == name) else {
                    return;
                };
                surface.saving = None;
                match result {
                    Err(error) => surface.failure = Some(error),
                    Ok(result) => {
                        surface.problems = result.problems;
                        surface.written = result.changed;
                        if result.changed {
                            surface.baseline = edited.clone();
                            surface.stale =
                                model::stale_after_save(surface.stale.take(), overwrote.as_ref());
                            surface.saved_once = true;
                        }
                        set_markers(surface, cx);
                    }
                }
            },
            cx,
        );
        cx.notify();
    }

    fn delete_now(&mut self, page: &PageState, window: &mut Window, cx: &mut Context<Self>) {
        let Some(env) = page.file_env.clone() else {
            return;
        };
        let Some(surface) = self.defs.surface.as_ref() else {
            return;
        };
        if surface.deleting || surface.saving.is_some() {
            return;
        }
        // The dialog holds the window, so a save cannot slip in while it asks.
        let target = surface.file.clone();
        let view = cx.entity().downgrade();
        let page = page.clone();
        let on_confirm = {
            let target = target.clone();
            Rc::new(move |_: &mut Window, cx: &mut App| {
                let (env, target, page) = (env.clone(), target.clone(), page.clone());
                let _ = view.update(cx, |this, cx| {
                    if let Some(surface) = this.defs.surface.as_mut() {
                        surface.deleting = true;
                    }
                    this.remove_file(&env, &target, cx, move |this, gone, cx| {
                        if let Some(surface) = this.defs.surface.as_mut() {
                            surface.deleting = false;
                            surface.released |= gone;
                        }
                        if gone {
                            this.open_definitions(&page, None, cx);
                        }
                    });
                });
            })
        };
        crate::ui::pull_request::parts::open_confirm(
            dialog::Confirm {
                title: t_with(
                    "Delete {file}? The workflows it defines can no longer be started.",
                    &[("file", &target)],
                )
                .into(),
                description: None,
                destructive: true,
                on_confirm,
            },
            window,
            cx,
        );
    }

    /// `removeFile`: deletes `target`, saying on its page what the server answered.
    fn remove_file(
        &mut self,
        env: &EnvId,
        target: &str,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
    ) {
        let target = target.to_owned();
        self.change_definition(
            env,
            "workflows.deleteDefinition",
            json!({"name": target}),
            move |this, result, cx| match result {
                Err(error) => {
                    this.defs.refusal = Some(Refusal {
                        at: Some(target),
                        problems: vec![Problem {
                            message: error,
                            line: None,
                        }],
                        deleted: false,
                    });
                    done(this, false, cx);
                }
                Ok(result) => {
                    let changed = result.changed;
                    this.defs.refusal = (!result.problems.is_empty()).then(|| Refusal {
                        at: (!changed).then(|| target.clone()),
                        problems: result.problems,
                        deleted: changed,
                    });
                    done(this, changed, cx);
                }
            },
            cx,
        );
    }

    /// The file's status and actions, in the page's header.
    pub(super) fn render_file_actions(
        &mut self,
        page: &PageState,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let offline = page.away.is_some();
        let (Some(env), Some(file)) = (page.file_env.clone(), self.search.file.clone()) else {
            return div().into_any_element();
        };
        let can = self.can_change(&env);
        let files = self.definitions.get(&env).and_then(|s| s.files.clone());
        let on_disk = files
            .as_ref()
            .is_some_and(|f| f.files.iter().any(|candidate| candidate.name == file));
        let deletable = files.as_ref().is_some_and(|f| !f.single) && on_disk;
        let Some(surface) = self.surface_for(&env, &file) else {
            return div().into_any_element();
        };
        let (dirty, saving, deleting) =
            (surface.dirty(), surface.saving.is_some(), surface.deleting);
        let status = if offline {
            Some(t("Not connected"))
        } else if saving {
            Some(t("Checking…"))
        } else if dirty {
            Some(t("Unsaved changes"))
        } else if surface.saved_once && surface.problems.is_empty() {
            Some(t("Saved and running"))
        } else {
            None
        };
        let status = if can || offline {
            status
        } else {
            Some(t("Read-only"))
        };
        let mut row = h_flex().gap_2().children(status.map(|s| {
            div()
                .flex_none()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(s)
        }));
        if can && deletable {
            let enabled = !saving && !deleting && !offline;
            let page = page.clone();
            row = row.child(
                parts::button(
                    "workflows-file-delete",
                    None,
                    t_jsx_ctx("Delete", "verb, delete the workflow file"),
                    Look::Ghost,
                    Size::Sm,
                    enabled,
                    cx,
                )
                .when(enabled, |b| {
                    b.on_click(
                        cx.listener(move |this, _, window, cx| this.delete_now(&page, window, cx)),
                    )
                }),
            );
        }
        if can {
            let enabled = dirty && !saving && !deleting && !offline;
            let page = page.clone();
            row = row.child(
                parts::button(
                    "workflows-file-save",
                    None,
                    t_jsx_ctx("Save", "verb, save the workflow file"),
                    Look::Default,
                    Size::Sm,
                    enabled,
                    cx,
                )
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| this.save_now(&page, cx)))
                }),
            );
        }
        row.into_any_element()
    }

    fn begin_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("release.ts"));
        let page = self.page_state(cx);
        self.defs._naming_subscription = Some(cx.subscribe_in(
            &input,
            window,
            move |this, state, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let wanted = state.read(cx).value().trim().to_owned();
                    this.create_file(&page, wanted, cx);
                }
            },
        ));
        input.update(cx, |state, cx| state.focus(window, cx));
        self.defs.naming = Some(input);
        cx.notify();
    }

    /// `begin`: opens the named file, which exists once it is saved.
    fn create_file(&mut self, page: &PageState, wanted: String, cx: &mut Context<Self>) {
        if wanted.is_empty() {
            return;
        }
        self.defs.naming = None;
        self.defs._naming_subscription = None;
        let named = [".ts", ".mts", ".js", ".mjs"]
            .iter()
            .any(|ext| wanted.ends_with(ext));
        let file = if named {
            wanted
        } else {
            format!("{wanted}.ts")
        };
        self.defs.refusal = None;
        self.open_definitions(page, Some(file), cx);
    }

    pub(super) fn render_definitions(
        &mut self,
        page: &PageState,
        env: &EnvId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        if self.defs.env.as_ref() != Some(env) {
            self.defs = DefsUi::new(window, cx);
            self.defs.env = Some(env.clone());
        }
        self.ensure_definitions(env, cx);
        self.ensure_session(env, cx);
        let slot = self.definitions.get(env);
        let files = slot.and_then(|s| s.files.clone());
        let error = slot.and_then(|s| s.error.clone());
        // Data already read stays on screen through a failed refresh or a dropped connection.
        let Some(files) = files else {
            if let Some(away) = &page.away {
                return parts::empty(
                    t_with("{name} is not connected", &[("name", away)]),
                    vec![(t("Its workflows show again when it reconnects. Pick another environment to see its runs."), None)],
                    window,
                    cx,
                );
            }
            if let Some(error) = error {
                return parts::empty(
                    t("Could not read the workflow files"),
                    vec![(error, None)],
                    window,
                    cx,
                );
            }
            return parts::status(t_jsx("Loading the workflow files…"), cx);
        };
        let file = self.search.file.clone();
        let refused = self.defs.refusal.as_ref().filter(|r| r.at == file);
        let mut between: Vec<AnyElement> = Vec::new();
        if let Some(away) = &page.away {
            between.push(
                div()
                    .flex_none()
                    .border_b_1()
                    .border_color(theme.border)
                    .px_4()
                    .py_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(t_with(
                        "{name} is not connected. What you write here stays, and saves once it is back.",
                        &[("name", away)],
                    ))
                    .into_any_element(),
            );
        }
        if let (Some(error), None) = (&error, &page.away) {
            between.push(parts::problem_list(
                "workflows-read",
                t("Could not read the workflow files"),
                &[Problem {
                    message: error.clone(),
                    line: None,
                }],
                cx,
            ));
        }
        if !files.problems.is_empty() || refused.is_some() {
            let (title, problems) = match refused {
                Some(refused) if refused.deleted => (
                    t("Deleted, but what runs has not caught up yet."),
                    refused.problems.clone(),
                ),
                Some(refused) => (
                    t("Not deleted. Nothing changed on the server."),
                    refused.problems.clone(),
                ),
                None => (
                    t("These files do not fit together. What ran before keeps running."),
                    files.problems.clone(),
                ),
            };
            between.push(parts::problem_list(
                "workflows-between",
                title,
                &problems,
                cx,
            ));
        }
        match file {
            Some(file) => {
                let surface = self.render_surface(page, env, &files, &file, window, cx);
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .children(between)
                    .child(surface)
                    .into_any_element()
            }
            None => {
                self.defs.surface = None;
                let list = self.render_file_list(page, env, &files, cx);
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .children(between)
                    .child(list)
                    .into_any_element()
            }
        }
    }

    fn render_file_list(
        &mut self,
        page: &PageState,
        env: &EnvId,
        files: &DefinitionFiles,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let can = self.can_change(env);
        let (text, code) = crate::ui::pages::rich_ranges(
            "Every file in <code>{2}</code> defines workflows. A change to one is picked up without a restart.",
            &["", &files.directory],
        );
        let code = code.into_iter().next().unwrap_or(0..0);
        let run = |len: usize, family: SharedString, color: Hsla| TextRun {
            len,
            font: font(family),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = [
            run(code.start, theme.font_family.clone(), theme.muted_foreground),
            run(code.len(), theme.mono_font_family.clone(), theme.foreground),
            run(text.len() - code.end, theme.font_family.clone(), theme.muted_foreground),
        ];
        let intro = StyledText::new(text).with_runs(runs.into_iter().filter(|r| r.len > 0).collect());
        let control: Option<AnyElement> = if files.single || !can {
            None
        } else if let Some(input) = self.defs.naming.clone() {
            let page_for = page.clone();
            let field = {
                let frame = div()
                    .w(px(200.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.input)
                    .bg(dialog::control_fill(cx))
                    .shadow(dialog::control_shadow());
                crate::ui::widgets::input_focus_ring(frame, &input.read(cx).focus_handle(cx), cx)
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .h(px(26.))
                            .px(px(9.))
                            .py_0()
                            .text_size(px(14.)),
                    )
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            this.defs.naming = None;
                            this.defs._naming_subscription = None;
                            cx.notify();
                        }
                    }))
            };
            let input_for = input.clone();
            Some(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .child(field)
                    .child(
                        parts::button(
                            "workflows-file-create",
                            None,
                            t_jsx_ctx("Create", "verb, create the workflow file"),
                            Look::Outline,
                            Size::Sm,
                            true,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let wanted = input_for.read(cx).value().trim().to_owned();
                            this.create_file(&page_for, wanted, cx);
                        })),
                    )
                    .into_any_element(),
            )
        } else {
            Some(
                parts::button(
                    "workflows-new-file",
                    Some(lucide(Lucide::Plus)),
                    t_jsx("New file"),
                    Look::Outline,
                    Size::Sm,
                    true,
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.begin_naming(window, cx)))
                .into_any_element(),
            )
        };
        let list: AnyElement = if files.files.is_empty() {
            div()
                .rounded(px(8.))
                .border_1()
                .border_dashed()
                .border_color(theme.border)
                .p_6()
                .text_center()
                .tw_sm()
                .text_color(theme.muted_foreground)
                .child(t_jsx("No workflows yet. Make the first file here, or ask an agent to write one in that folder."))
                .into_any_element()
        } else {
            let hover = theme.accent.opacity(0.5);
            v_flex()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .children(files.files.iter().enumerate().map(|(index, candidate)| {
                    let page = page.clone();
                    let name = candidate.name.clone();
                    let defines = if candidate.workflows.is_empty() {
                        t("Defines no workflows")
                    } else {
                        candidate
                            .workflows
                            .iter()
                            .map(|tag| match tag.rsplit_once('@') {
                                Some((name, version))
                                    if !version.is_empty()
                                        && version.chars().all(|c| c.is_ascii_digit()) =>
                                {
                                    name
                                }
                                _ => tag.as_str(),
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    h_flex()
                        .id(SharedString::from(format!("workflows-file-{index}")))
                        .w_full()
                        .gap_3()
                        .px_3()
                        .py(px(10.))
                        .when(index > 0, |d| d.border_t_1().border_color(theme.border))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .child(
                            parts::file_code_icon()
                                .size(px(16.))
                                .flex_none()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(theme.mono_font_family.clone())
                                        .tw_sm()
                                        .child(candidate.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .tw_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(defines),
                                ),
                        )
                        .when(!candidate.problems.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .tw_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(extra.error_foreground)
                                    .child(t_jsx("Does not load")),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.defs.refusal = None;
                            this.open_definitions(&page, Some(name.clone()), cx);
                        }))
                }))
                .into_any_element()
        };
        div()
            .id("workflows-definitions")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(768.))
                    .mx_auto()
                    .gap_3()
                    .p_6()
                    .child(
                        h_flex()
                            .items_start()
                            .gap_3()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(intro),
                            )
                            .children(control),
                    )
                    .child(list),
            )
            .into_any_element()
    }

    fn render_surface(
        &mut self,
        page: &PageState,
        env: &EnvId,
        files: &DefinitionFiles,
        file: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let shown = files.files.iter().find(|f| f.name == file);
        let source = shown.map(|f| f.source.clone()).unwrap_or_default();
        if self.surface_for(env, file).is_none() {
            // A file that is not on disk yet starts as the template.
            let draft = shown.is_none().then(|| NEW_FILE.to_owned());
            let text = draft.clone().unwrap_or_else(|| source.clone());
            let editor = cx.new(|cx| {
                let mut state = EditorState::new(window, cx).language("typescript");
                state.set_value(text.clone(), window, cx);
                state
            });
            let subscription = cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
                if let InputEvent::Change = event
                    && let Some(surface) = this.defs.surface.as_mut()
                {
                    let text = editor.read(cx).value().to_string();
                    if surface.loading.as_deref() == Some(text.as_str()) {
                        surface.loading = None;
                        return;
                    }
                    surface.edited = Some(text);
                    cx.notify();
                }
            });
            self.defs.surface = Some(Surface {
                env: env.clone(),
                file: file.to_owned(),
                editor,
                baseline: source.clone(),
                seen: source.clone(),
                stale: None,
                changes: 0,
                edited: draft,
                problems: Vec::new(),
                written: false,
                failure: None,
                saving: None,
                saved_once: false,
                deleting: false,
                released: false,
                seen_revision: files.revision,
                loading: None,
                reload: None,
                _subscription: subscription,
            });
        }
        let on_disk: Vec<Problem> = shown.map(|f| f.problems.clone()).unwrap_or_default();
        if let Some(surface) = self.defs.surface.as_mut()
            && let Some(text) = surface.reload.take()
        {
            surface.loading = Some(text.clone());
            surface
                .editor
                .update(cx, |state, cx| state.set_value(text, window, cx));
            set_markers(surface, cx);
        }
        let surface = self.defs.surface.as_ref().unwrap();
        let can = self.can_change(env);
        let editable = can || surface.dirty();
        let mut column = v_flex().flex_1().min_h_0();
        if let Some(stale) = surface.stale.clone() {
            let saving = surface.saving.is_some();
            column = column.child(
                h_flex()
                    .flex_none()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .px_4()
                    .py_2()
                    .tw_xs()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_color(theme.muted_foreground)
                            .child(t_jsx("The file changed on disk while you were editing. Saving replaces that change.")),
                    )
                    .child(
                        parts::button("workflows-file-reload", None, t_jsx("Load the file and drop my changes"), Look::Outline, Size::Xs, !saving, cx)
                            .when(!saving, |b| {
                                b.on_click(cx.listener(move |this, _, _, cx| {
                                    let _ = &stale;
                                    if let Some(surface) = this.defs.surface.as_mut() {
                                        let source = surface.seen.clone();
                                        adopt(surface, &source, cx);
                                    }
                                }))
                            }),
                    ),
            );
        }
        if !on_disk.is_empty() && surface.problems.is_empty() {
            column = column.child(parts::problem_list(
                "workflows-on-disk",
                t("The file on disk does not load. The last version that did keeps running."),
                &on_disk,
                cx,
            ));
        }
        if !surface.problems.is_empty() {
            column = column.child(parts::problem_list(
                "workflows-save",
                if surface.written {
                    t("Saved, but it does not run yet.")
                } else {
                    t("Not saved. Nothing changed on the server.")
                },
                &surface.problems,
                cx,
            ));
        }
        if let Some(failure) = &surface.failure {
            column = column.child(parts::problem_list(
                "workflows-save-failure",
                t("Could not save"),
                &[Problem {
                    message: failure.clone(),
                    line: None,
                }],
                cx,
            ));
        }
        let page_for = page.clone();
        column
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .font_family(theme.mono_font_family.clone())
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "s" && event.keystroke.modifiers.secondary(cx) {
                            cx.stop_propagation();
                            this.save_now(&page_for, cx);
                        }
                    }))
                    .child(
                        Editor::new(&surface.editor)
                            .appearance(false)
                            .bordered(false)
                            .readonly(!editable)
                            .h_full()
                            .text_size(px(13.)),
                    ),
            )
            .into_any_element()
    }
}
