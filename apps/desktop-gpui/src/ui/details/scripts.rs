//! `ProjectScriptsControl.tsx` in the card: run the primary script, the scripts menu, and the
//! add/edit dialog (`projectScriptEditor.tsx`), saved through server settings
//! (`useProjectScriptEditing.ts`).

use crate::i18n::{t, t_ctx, t_with};
use crate::i18n::{t_jsx, t_jsx_ctx};
use super::overlay;
use crate::state::{Route, Stores, ToastKind};
use crate::ui::dialog::{self, Variant};
use crate::ui::popup;
use crate::ui::widgets::{Typography, kbd, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

/// `MAX_SCRIPT_ID_LENGTH`.
const MAX_ID: usize = 24;

/// The icons a script can take, in the picker's order.
const ICONS: [(&str, &str); 6] = [
    ("play", "Play"),
    ("test", "Test"),
    ("lint", "Lint"),
    ("configure", "Configure"),
    ("build", "Build"),
    ("debug", "Debug"),
];

thread_local! {
    /// `lastInvokedScriptByProjectId`.
    static LAST_RUN: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// `ScriptIcon`.
pub fn script_icon(name: Option<&str>) -> Lucide {
    match name {
        Some("test") => Lucide::FlaskConical,
        Some("lint") => Lucide::ListChecks,
        Some("configure") => Lucide::Wrench,
        Some("build") => Lucide::Hammer,
        Some("debug") => Lucide::Bug,
        _ => Lucide::Play,
    }
}

fn flag(script: &Value, key: &str) -> bool {
    script.get(key).and_then(Value::as_bool) == Some(true)
}

fn text<'a>(script: &'a Value, key: &str) -> &'a str {
    script.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `primaryProjectScript`: the first plain script, else the first that does not run on settle.
pub fn primary_script(scripts: &[Value]) -> Option<&Value> {
    scripts
        .iter()
        .find(|s| !flag(s, "runOnWorktreeCreate") && !flag(s, "runOnSettle"))
        .or_else(|| scripts.iter().find(|s| !flag(s, "runOnSettle")))
}

/// `resolveProjectScripts`: the project's settings override, else the legacy override, else
/// the project's own scripts, else the defaults.
pub fn resolve_scripts(settings: &Value, project_id: &str, own: &[Value]) -> Vec<Value> {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    if let Some(scripts) = settings
        .pointer(&format!("/projectSettingsOverrides/{project_id}/defaultProjectScripts"))
        .filter(|v| v.is_array())
    {
        return list(scripts);
    }
    let defaults = settings
        .get("defaultProjectScripts")
        .map(list)
        .unwrap_or_default();
    if settings.get("projectSettingsFolded").and_then(Value::as_bool) == Some(true) {
        return defaults;
    }
    match settings.pointer(&format!("/projectScriptOverrides/{project_id}")) {
        Some(Value::Null) => defaults,
        Some(legacy) if legacy.is_array() => list(legacy),
        _ if !own.is_empty() => own.to_vec(),
        _ => defaults,
    }
}

/// `projectScriptMenuLabel`.
fn menu_label(script: &Value) -> String {
    let name = text(script, "name");
    match (flag(script, "runOnWorktreeCreate"), flag(script, "runOnSettle")) {
        (true, true) => t_with("{name} (setup, on settle)", &[("name", name)]),
        (true, false) => t_with("{name} (setup)", &[("name", name)]),
        (false, true) => t_with("{name} (on settle)", &[("name", name)]),
        _ => name.to_owned(),
    }
}

/// `normalizeScriptId`.
fn normalize_id(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    let cleaned = out.trim_matches('-').to_owned();
    if cleaned.is_empty() {
        return "script".into();
    }
    if cleaned.len() <= MAX_ID {
        return cleaned;
    }
    let cut = cleaned[..MAX_ID].trim_end_matches('-').to_owned();
    if cut.is_empty() { "script".into() } else { cut }
}

/// `nextProjectScriptId`: the name's id, numbered past the ones taken.
pub fn next_id(name: &str, taken: &[String]) -> String {
    let base = normalize_id(name);
    if !taken.contains(&base) {
        return base;
    }
    for suffix in 2..10_000 {
        let candidate = format!("{base}-{suffix}");
        let candidate = if candidate.len() <= MAX_ID {
            candidate
        } else {
            let keep = MAX_ID.saturating_sub(suffix.to_string().len() + 1).max(1);
            format!("{}-{suffix}", &base[..keep.min(base.len())])
        };
        if !taken.contains(&candidate) {
            return candidate;
        }
    }
    base
}

/// The editor's fields (`NewProjectScriptInput`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptInput {
    pub name: String,
    pub command: String,
    pub icon: String,
    pub run_on_worktree_create: bool,
    pub wait_for_setup: bool,
    pub run_on_settle: bool,
    pub stop_on_settle: bool,
    pub preview_url: Option<String>,
    pub auto_open_preview: bool,
}

/// `buildProjectScript`.
pub fn build_script(id: &str, input: &ScriptInput) -> Value {
    let mut script = json!({
        "id": id,
        "name": input.name,
        "command": input.command,
        "icon": input.icon,
        "runOnWorktreeCreate": input.run_on_worktree_create,
    });
    if input.run_on_worktree_create && input.wait_for_setup {
        script["async"] = json!(false);
    }
    if input.run_on_settle {
        script["runOnSettle"] = json!(true);
    }
    if input.stop_on_settle {
        script["stopOnSettle"] = json!(true);
    }
    if let Some(url) = &input.preview_url {
        script["previewUrl"] = json!(url);
        script["autoOpenPreview"] = json!(input.auto_open_preview);
    }
    script
}

/// `releaseClaimedRoles`: only one script sets up worktrees, and one runs on settle.
fn release_roles(script: &Value, saved: &ScriptInput) -> Value {
    let mut script = script.clone();
    if saved.run_on_worktree_create && flag(&script, "runOnWorktreeCreate") {
        script["runOnWorktreeCreate"] = json!(false);
    }
    if saved.run_on_settle && flag(&script, "runOnSettle") {
        script["runOnSettle"] = json!(false);
    }
    script
}

/// `script.<id>.run`.
fn command_for(id: &str) -> String {
    format!("script.{id}.run")
}

/// `keybindingValueForCommand`: the last binding for the command, as `mod+shift+k`.
fn keybinding_for(keybindings: &Value, command: &str) -> Option<String> {
    let binding = keybindings
        .as_array()?
        .iter()
        .rev()
        .find(|b| b.get("command").and_then(Value::as_str) == Some(command))?;
    let shortcut = binding.get("shortcut")?;
    let on = |key: &str| shortcut.get(key).and_then(Value::as_bool) == Some(true);
    let mut parts = Vec::new();
    for (key, part) in [
        ("modKey", "mod"),
        ("ctrlKey", "ctrl"),
        ("metaKey", "meta"),
        ("altKey", "alt"),
        ("shiftKey", "shift"),
    ] {
        if on(key) {
            parts.push(part.to_owned());
        }
    }
    let key = shortcut.get("key")?.as_str()?;
    parts.push(match key {
        " " => "space".into(),
        "escape" => "esc".into(),
        other => other.to_owned(),
    });
    Some(parts.join("+"))
}

/// `keybindingFromKeyboardEvent`, as Settings → Keybindings records.
fn keybinding_from(keystroke: &Keystroke) -> Option<String> {
    crate::model::keybinding_rows::recorded_keybinding(keystroke, cfg!(target_os = "macos"))
}

/// The open thread's or draft's project and its resolved scripts.
fn project_scripts(stores: &Stores, cx: &App) -> Option<(String, String, Vec<Value>)> {
    let shell = &stores.shell.read(cx).shell;
    let project = match stores.nav.read(cx).view() {
        Route::Thread(id) => shell.project(&shell.thread(id)?.project_id)?,
        Route::Draft { .. } => shell.project(&super::workspace::draft_project(stores, cx)?)?,
        Route::Settings | Route::Page(_) => return None,
    };
    let settings = &stores.view_config(cx).read(cx).config.settings;
    let scripts = resolve_scripts(settings, &project.id, &project.scripts);
    Some((project.id.clone(), project.workspace_root.clone(), scripts))
}

/// What the editor `ScriptEditor::open` was given edits: with `DEFAULT_SCRIPTS` for its project,
/// the `defaultProjectScripts` setting (Settings > Projects with all projects chosen), else a
/// project's own list.
pub const DEFAULT_SCRIPTS: &str = "";

fn editor_scripts(stores: &Stores, project_id: &str, cx: &App) -> Option<Vec<Value>> {
    if project_id == DEFAULT_SCRIPTS {
        let config = &stores.config.read(cx).config;
        return Some(
            config
                .settings
                .get("defaultProjectScripts")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        );
    }
    let shell = &stores.shell.read(cx).shell;
    let project = shell.project(project_id)?;
    let settings = &stores.view_config(cx).read(cx).config.settings;
    Some(resolve_scripts(settings, &project.id, &project.scripts))
}

/// Writes the project's script list, the way the server accepts it.
fn save_scripts(
    stores: &Stores,
    project_id: &str,
    next: Vec<Value>,
    cx: &App,
) -> async_channel::Receiver<Result<Value, String>> {
    if project_id == DEFAULT_SCRIPTS {
        return stores.client.call_with_reply(
            "server.updateSettings",
            json!({"patch": {"defaultProjectScripts": next}}),
        );
    }
    let config = &stores.view_config(cx).read(cx).config;
    let patch = if config.capability("projectSettingsOverrides") {
        let mut entry = config
            .settings
            .pointer(&format!("/projectSettingsOverrides/{project_id}"))
            .cloned()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        entry["defaultProjectScripts"] = json!(next);
        json!({"projectSettingsOverrides": {project_id: entry}})
    } else {
        json!({"projectScriptOverrides": {project_id: next}})
    };
    stores
        .client
        .call_with_reply("server.updateSettings", json!({"patch": patch}))
}

/// `persistProjectScripts`' shortcut half: replace, add or drop the script's binding.
fn save_keybinding(stores: &Stores, command: &str, previous: Option<String>, next: Option<String>) {
    if previous == next {
        return;
    }
    match (next, previous) {
        (Some(key), Some(previous)) => stores.client.call(
            "server.upsertKeybinding",
            json!({"key": key, "command": command, "replace": {"key": previous, "command": command}}),
        ),
        (Some(key), None) => stores.client.call(
            "server.upsertKeybinding",
            json!({"key": key, "command": command}),
        ),
        (None, Some(previous)) => stores.client.call(
            "server.removeKeybinding",
            json!({"key": previous, "command": command}),
        ),
        (None, None) => {}
    }
}

/// `runProjectScript` in the thread's worktree or project folder.
fn run(stores: &Stores, project_id: &str, script: &Value, cx: &mut App) {
    let Route::Thread(thread_id) = stores.nav.read(cx).view().clone() else {
        return;
    };
    let shell = &stores.shell.read(cx).shell;
    let Some(thread) = shell.thread(&thread_id) else {
        return;
    };
    let Some(project) = shell.project(&thread.project_id) else {
        return;
    };
    let worktree = thread.worktree_path.clone();
    let cwd = worktree
        .clone()
        .unwrap_or_else(|| project.workspace_root.clone());
    let mut env = json!({"T3CODE_PROJECT_ROOT": project.workspace_root});
    if let Some(worktree) = &worktree {
        env["T3CODE_WORKTREE_PATH"] = json!(worktree);
    }
    let mut open = json!({"cwd": cwd, "env": env, "worktreePath": worktree});
    if flag(script, "stopOnSettle") {
        open["stopOnSettle"] = json!(true);
    }
    LAST_RUN.with(|last| {
        last.borrow_mut()
            .insert(project_id.to_owned(), text(script, "id").to_owned())
    });
    let name = text(script, "name").to_owned();
    crate::ui::terminal::run_in_new_terminal(
        stores,
        &thread_id,
        open,
        format!(" {}\r", text(script, "command")),
        t_with("Failed to run script \"{name}\".", &[("name", &name)]),
        cx,
    );
}

/// `script.<id>.run`: the open project's script; `false` when there is none to run here.
pub fn run_by_id(stores: &Stores, script_id: &str, cx: &mut App) -> bool {
    if !can_run(stores, cx) {
        return false;
    }
    let Some((project_id, _, scripts)) = project_scripts(stores, cx) else {
        return false;
    };
    let Some(script) = scripts.into_iter().find(|s| text(s, "id") == script_id) else {
        return false;
    };
    run(stores, &project_id, &script, cx);
    true
}

/// Scripts run in a thread's terminal; a draft has none yet.
fn can_run(stores: &Stores, cx: &App) -> bool {
    matches!(stores.nav.read(cx).view(), Route::Thread(_))
}

/// The scripts row: run the primary script with its menu beside it, "Actions" when no script
/// is a plain one, or "Add project script".
pub fn render_row(
    stores: &Stores,
    width: f32,
    menu_open: bool,
    on_menu_open: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    let (project_id, _, scripts) = project_scripts(stores, cx)?;
    let fill = super::fill(cx);
    let preferred = LAST_RUN.with(|last| last.borrow().get(&project_id).cloned());
    let primary = preferred
        .and_then(|id| scripts.iter().find(|s| text(s, "id") == id))
        .or_else(|| primary_script(&scripts))
        .cloned();
    if scripts.is_empty() {
        let stores = stores.clone();
        return Some(
            super::row("details-add-script", cx)
                .cursor_pointer()
                .hover(move |s| s.bg(fill))
                .tooltip(tip(t("Add project script")))
                .on_click(move |_, window, cx| {
                    ScriptEditor::open(&stores, &project_id, None, window, cx)
                })
                .child(lucide(Lucide::Plus).size(px(14.)).flex_none())
                .child(super::label(t("Add project script")).ml(px(2.)))
                .into_any_element(),
        );
    }
    let runnable = can_run(stores, cx);
    let primary_row = match &primary {
        Some(script) => {
            let name = text(script, "name").to_owned();
            let row = super::row("details-script", cx)
                .child(super::icon(
                    script_icon(script.get("icon").and_then(Value::as_str)),
                    16.,
                    cx,
                ))
                .child(super::label(name.clone()));
            if runnable {
                let (stores, project_id, script) =
                    (stores.clone(), project_id.clone(), script.clone());
                row.cursor_pointer()
                    .hover(move |s| s.bg(fill))
                    .tooltip(tip(t_with("Run {name}", &[("name", &name)])))
                    .on_click(move |_, _, cx| run(&stores, &project_id, &script, cx))
            } else {
                row.opacity(0.64).tooltip(tip(t_with("Run {name}", &[("name", &name)])))
            }
        }
        None => super::row("details-script", cx)
            .cursor_pointer()
            .hover(move |s| s.bg(fill))
            .child(super::icon(Lucide::Wrench, 16., cx))
            .child(super::label(t_jsx_ctx("Actions", "project actions menu"))),
    };
    let menu = {
        let (stores, project_id) = (stores.clone(), project_id.clone());
        let tooltip = if primary.is_some() {
            t("Script actions")
        } else {
            t("Choose project action")
        };
        Popover::new("details-scripts-menu")
            .appearance(false)
            .anchor(Anchor::TopRight)
            .trigger(super::Chevron::new(
                super::chevron("details-script-actions", cx)
                    .cursor_pointer()
                    .hover(move |s| s.bg(fill)),
                tooltip,
            ))
            .on_open_change(move |open, window, cx| on_menu_open(*open, window, cx))
            .content(move |_, _, cx| {
                render_menu(&stores, &project_id, &scripts, width, cx.entity(), cx)
            })
    };
    Some(
        super::split("details-scripts-group", primary_row, menu, menu_open, true, cx)
            .into_any_element(),
    )
}

/// The scripts menu: each script with its shortcut and an edit button on hover, then
/// "Add project script".
fn render_menu(
    stores: &Stores,
    project_id: &str,
    scripts: &[Value],
    width: f32,
    popover: Entity<PopoverState>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let runnable = can_run(stores, cx);
    let mut menu = popup::menu(cx).w(px(width));
    for (index, script) in scripts.iter().enumerate() {
        let id = text(script, "id").to_owned();
        let group = SharedString::from(format!("script-item-{index}"));
        let shortcut = crate::ui::keys::label(&command_for(&id), cx);
        let edit = {
            let (stores, project_id, popover, id) =
                (stores.clone(), project_id.to_owned(), popover.clone(), id.clone());
            let accent = theme.accent;
            div()
                .id(("script-edit", index))
                .absolute()
                .right_0()
                .top_0()
                .size_6()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .invisible()
                .group_hover(group.clone(), |s| s.visible())
                .hover(move |s| s.bg(accent))
                .tooltip(tip(t_with("Edit {name}", &[("name", text(script, "name"))])))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                    ScriptEditor::open(&stores, &project_id, Some(id.clone()), window, cx);
                })
                .child(
                    lucide(Lucide::Settings)
                        .size(px(14.))
                        .text_color(theme.muted_foreground),
                )
        };
        let trailing = div()
            .relative()
            .ml_auto()
            .h_6()
            .min_w_6()
            .flex()
            .items_center()
            .justify_end()
            .children(shortcut.map(|label| {
                div()
                    .group_hover(group.clone(), |s| s.opacity(0.))
                    .child(kbd(label, cx))
            }))
            .child(edit);
        let row = super::menu_item(
            ("script-item", index),
            script_icon(script.get("icon").and_then(Value::as_str)),
            menu_label(script),
            runnable,
            cx,
        )
        .group(group)
        .child(trailing);
        let row = if runnable {
            let (stores, project_id, popover, script) =
                (stores.clone(), project_id.to_owned(), popover.clone(), script.clone());
            row.on_click(move |_, window, cx| {
                popover.update(cx, |state, cx| state.dismiss(window, cx));
                run(&stores, &project_id, &script, cx);
            })
        } else {
            row
        };
        menu = menu.child(row);
    }
    let (stores, project_id) = (stores.clone(), project_id.to_owned());
    menu.child(
        super::menu_item("script-add", Lucide::Plus, t("Add project script"), true, cx).on_click(
            move |_, window, cx| {
                popover.update(cx, |state, cx| state.dismiss(window, cx));
                ScriptEditor::open(&stores, &project_id, None, window, cx);
            },
        ),
    )
}

// ---------------------------------------------------------------------------------------------
// The editor
// ---------------------------------------------------------------------------------------------

pub struct ScriptEditor {
    stores: Stores,
    project_id: String,
    script_id: Option<String>,
    initial_keybinding: Option<String>,
    focus: FocusHandle,
    keybinding_focus: FocusHandle,
    name: Entity<InputState>,
    command: Entity<TextareaState>,
    preview: Entity<InputState>,
    icon: String,
    keybinding: Option<String>,
    run_on_worktree_create: bool,
    wait_for_setup: bool,
    run_on_settle: bool,
    stop_on_settle: bool,
    auto_open_preview: bool,
    saving: bool,
    confirm_delete: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl ScriptEditor {
    pub fn open(
        stores: &Stores,
        project_id: &str,
        script_id: Option<String>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let script = script_id.as_ref().and_then(|id| {
            editor_scripts(stores, project_id, cx)?
                .into_iter()
                .find(|s| text(s, "id") == id)
        });
        let keybinding = script_id
            .as_ref()
            .and_then(|id| keybinding_for(&stores.config.read(cx).config.keybindings, &command_for(id)));
        let editor = cx.new(|cx| {
            let initial = |key: &str| script.as_ref().map(|s| text(s, key).to_owned()).unwrap_or_default();
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(t_ctx("Test", "example action name"))
                    .default_value(initial("name"))
            });
            let command = cx.new(|cx| {
                let mut state = TextareaState::new(window, cx)
                    .auto_grow(3, 10)
                    .placeholder("bun test");
                state.set_value(initial("command"), window, cx);
                state
            });
            let preview = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("http://localhost:5173")
                    .default_value(initial("previewUrl"))
            });
            let subscriptions = vec![
                cx.subscribe(&name, |this: &mut Self, _, _: &InputEvent, cx| {
                    this.error = None;
                    cx.notify()
                }),
                cx.subscribe(&preview, |_, _, _: &InputEvent, cx| cx.notify()),
            ];
            let s = script.as_ref();
            let get = |key: &str| s.is_some_and(|s| flag(s, key));
            Self {
                stores: stores.clone(),
                project_id: project_id.to_owned(),
                script_id: script_id.clone(),
                initial_keybinding: keybinding.clone(),
                focus: cx.focus_handle(),
                keybinding_focus: cx.focus_handle(),
                name,
                command,
                preview,
                icon: s
                    .and_then(|s| s.get("icon").and_then(Value::as_str))
                    .unwrap_or("play")
                    .to_owned(),
                keybinding,
                run_on_worktree_create: get("runOnWorktreeCreate"),
                wait_for_setup: get("runOnWorktreeCreate")
                    && s.and_then(|s| s.get("async")).and_then(Value::as_bool) == Some(false),
                run_on_settle: get("runOnSettle"),
                stop_on_settle: get("stopOnSettle"),
                auto_open_preview: get("autoOpenPreview"),
                saving: false,
                confirm_delete: false,
                error: None,
                scroll: ScrollHandle::new(),
                _subscriptions: subscriptions,
            }
        });
        let name_focus = editor.read(cx).name.read(cx).focus_handle(cx);
        overlay::open(editor.into(), &name_focus, window, cx);
    }

    fn input(&self, cx: &App) -> ScriptInput {
        let preview = self.preview.read(cx).value().trim().to_owned();
        let has_preview = !preview.is_empty();
        ScriptInput {
            name: self.name.read(cx).value().trim().to_owned(),
            command: self.command.read(cx).value().trim().to_owned(),
            icon: self.icon.clone(),
            run_on_worktree_create: self.run_on_worktree_create,
            wait_for_setup: self.run_on_worktree_create && self.wait_for_setup,
            run_on_settle: self.run_on_settle,
            stop_on_settle: self.stop_on_settle,
            preview_url: has_preview.then_some(preview),
            auto_open_preview: has_preview && self.auto_open_preview,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let input = self.input(cx);
        if input.name.is_empty() {
            self.error = Some(t("Name is required."));
            cx.notify();
            return;
        }
        if input.command.is_empty() {
            self.error = Some(t("Command is required."));
            cx.notify();
            return;
        }
        let Some(scripts) = editor_scripts(&self.stores, &self.project_id, cx) else {
            return;
        };
        let (id, next) = match &self.script_id {
            Some(id) => {
                let updated = build_script(id, &input);
                let next = scripts
                    .iter()
                    .map(|s| {
                        if text(s, "id") == id {
                            updated.clone()
                        } else {
                            release_roles(s, &input)
                        }
                    })
                    .collect::<Vec<_>>();
                (id.clone(), next)
            }
            None => {
                let taken: Vec<String> = scripts.iter().map(|s| text(s, "id").to_owned()).collect();
                let id = next_id(&input.name, &taken);
                let mut next: Vec<Value> = scripts.iter().map(|s| release_roles(s, &input)).collect();
                next.push(build_script(&id, &input));
                (id, next)
            }
        };
        self.saving = true;
        self.error = None;
        cx.notify();
        let reply = save_scripts(&self.stores, &self.project_id, next, cx);
        let keybinding = self.keybinding.clone();
        let previous = self.initial_keybinding.clone();
        let _ = window;
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(_)) => {
                        save_keybinding(&this.stores, &command_for(&id), previous, keybinding);
                        overlay::close(window, cx);
                    }
                    Ok(Err(error)) => {
                        this.error = Some(crate::model::vcs::error_message(&error));
                        cx.notify();
                    }
                    Err(_) => {
                        this.error = Some(t("Failed to save action."));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(id), Some(scripts)) = (
            self.script_id.clone(),
            editor_scripts(&self.stores, &self.project_id, cx),
        ) else {
            return;
        };
        let name = scripts
            .iter()
            .find(|s| text(s, "id") == id)
            .map_or(t_ctx("Unknown", "fallback name of a deleted action").to_owned(), |s| text(s, "name").to_owned());
        let next = scripts.into_iter().filter(|s| text(s, "id") != id).collect();
        let reply = save_scripts(&self.stores, &self.project_id, next, cx);
        let stores = self.stores.clone();
        let previous = self.initial_keybinding.clone();
        overlay::close(window, cx);
        cx.spawn(async move |_, cx| {
            let result = reply.recv().await;
            cx.update(|cx| match result {
                Ok(Ok(_)) => {
                    save_keybinding(&stores, &command_for(&id), previous, None);
                    stores.toast(
                        ToastKind::Success,
                        t_with("Deleted action \"{name}\"", &[("name", &name)]),
                        None,
                        Some(5),
                        cx,
                    );
                }
                Ok(Err(error)) => stores.toast(
                    ToastKind::Error,
                    t("Could not delete action"),
                    Some(crate::model::vcs::error_message(&error).into()),
                    Some(5),
                    cx,
                ),
                Err(_) => {}
            });
        })
        .detach();
    }

    fn capture_keybinding(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let m = &keystroke.modifiers;
        let modified = m.shift || m.alt || m.control || m.platform;
        if keystroke.key == "tab" || (keystroke.key == "escape" && !modified) {
            return;
        }
        cx.stop_propagation();
        if matches!(keystroke.key.as_str(), "backspace" | "delete") && !modified {
            self.keybinding = None;
        } else if let Some(next) = keybinding_from(keystroke) {
            self.keybinding = Some(next);
        }
        cx.notify();
    }

    fn switch_row(
        &self,
        id: &'static str,
        label: String,
        checked: bool,
        enabled: bool,
        toggle: fn(&mut Self),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let dark = theme.is_dark();
        h_flex()
            .id(id)
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .rounded(px(6.))
            .border_1()
            .border_color(if dark {
                transparent_black()
            } else {
                theme.border.opacity(0.7)
            })
            .when(dark, |r| r.bg(white().opacity(0.035)))
            .tw_sm()
            .when(!enabled, |r| r.opacity(0.6))
            .child(div().child(label))
            .child(super::switch(checked, enabled, cx))
            .when(enabled, |r| {
                r.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    toggle(this);
                    cx.notify();
                }))
            })
    }
}

impl Render for ScriptEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let editing = self.script_id.is_some();
        let has_preview = !self.preview.read(cx).value().trim().is_empty();
        let label = |text: String| div().tw(14., 16.).font_weight(FontWeight::MEDIUM).child(text);
        let hint = |text: String| div().tw_xs().text_color(theme.muted_foreground).child(text);
        let icon = self.icon.clone();
        let view = cx.entity().downgrade();
        let icon_picker = Popover::new("script-icon-picker")
            .appearance(false)
            .anchor(Anchor::TopLeft)
            .trigger(popup::trigger(
                dialog::button("script-icon", Some(script_icon(Some(&icon))), "", Variant::Outline, cx)
                    .size(px(36.))
                    .px_0()
                    .tooltip(tip(t("Choose icon"))),
            ))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let theme = cx.theme().clone();
                let mut grid = h_flex().flex_wrap().gap_2().w(px(3. * 88. + 2. * 8.));
                for (id, name) in ICONS {
                    let selected = id == icon;
                    let (view, popover) = (view.clone(), popover.clone());
                    let hover = theme.accent.opacity(0.6);
                    grid = grid.child(
                        v_flex()
                            .id(SharedString::from(format!("script-icon-{id}")))
                            .w(px(88.))
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_2()
                            .rounded(px(6.))
                            .border_1()
                            .tw_xs()
                            .cursor_pointer()
                            .map(|b| {
                                if selected {
                                    b.border_color(theme.primary.opacity(0.7))
                                        .bg(theme.primary.opacity(0.1))
                                } else {
                                    b.border_color(theme.border.opacity(0.7)).hover(move |s| s.bg(hover))
                                }
                            })
                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.icon = id.to_owned();
                                    cx.notify();
                                });
                                popover.update(cx, |state, cx| state.dismiss(window, cx));
                            })
                            .child(lucide(script_icon(Some(id))).size_4())
                            .child(t(name)),
                    );
                }
                popup::surface(cx).rounded(px(12.)).p_4().child(grid)
            });
        let keybinding_focused = self.keybinding_focus.is_focused(window);
        let keybinding_field = super::field_frame(cx)
            .id("script-keybinding")
            .h(px(32.))
            .px(px(11.))
            .track_focus(&self.keybinding_focus)
            .key_context(crate::model::keybindings::CAPTURE)
            .when(keybinding_focused, |f| f.border_color(theme.ring))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.capture_keybinding(event, cx)))
            .on_click(cx.listener(|this, _, window, cx| this.keybinding_focus.focus(window, cx)))
            .child(match &self.keybinding {
                Some(key) => div().tw_sm().child(key.clone()),
                None => div().tw_sm().text_color(theme.muted_foreground).child(t("Press shortcut")),
            });
        let field = |content: AnyElement| v_flex().gap(px(6.)).child(content);
        let form = v_flex()
            .gap_4()
            .when(self.saving, |f| f.opacity(0.64))
            .child(
                field(label(t_jsx("Name")).into_any_element()).child(
                    h_flex()
                        .gap_2()
                        .child(icon_picker)
                        .child(
                            super::field_frame(cx)
                                .flex_1()
                                .h(px(32.))
                                .px(px(11.))
                                .child(Input::new(&self.name).appearance(false).p_0().tw_sm()),
                        ),
                ),
            )
            .child(
                field(label(t_jsx("Keybinding")).into_any_element())
                    .child(keybinding_field)
                    .child(hint(
                        crate::i18n::t_fill(
                            "Press a shortcut. Use <code>Backspace</code> to clear. Shortcuts are environment-wide. Projects using the same action share its shortcut.",
                            &[],
                        ),
                    )),
            )
            .child(
                field(label(t_jsx("Command")).into_any_element()).child(
                    // The textarea keeps 4px of its own padding inside the frame's.
                    super::field_frame(cx)
                        .min_h(px(70.))
                        .px(px(7.))
                        .py(px(5.))
                        .child(Textarea::new(&self.command).appearance(false).xsmall().tw_sm().w_full()),
                ),
            )
            .child(
                field(label(t_jsx("Preview URL (optional)")).into_any_element())
                    .child(
                        super::field_frame(cx)
                            .h(px(32.))
                            .px(px(11.))
                            .child(Input::new(&self.preview).appearance(false).p_0().tw_sm()),
                    )
                    .child(hint(t_jsx("Open this URL in the in-app preview when this action runs."))),
            )
            .child(self.switch_row(
                "script-worktree-create",
                t_jsx("Run automatically on worktree creation"),
                self.run_on_worktree_create,
                true,
                |this| this.run_on_worktree_create = !this.run_on_worktree_create,
                cx,
            ))
            .child(self.switch_row(
                "script-wait",
                t_jsx("Wait for it to finish before the agent starts"),
                self.wait_for_setup,
                self.run_on_worktree_create,
                |this| this.wait_for_setup = !this.wait_for_setup,
                cx,
            ))
            .child(self.switch_row(
                "script-settle",
                t_jsx("Run in the thread's worktree when the thread settles"),
                self.run_on_settle,
                true,
                |this| this.run_on_settle = !this.run_on_settle,
                cx,
            ))
            .child(self.switch_row(
                "script-stop",
                t_jsx("Stop this action when the thread settles"),
                self.stop_on_settle,
                true,
                |this| this.stop_on_settle = !this.stop_on_settle,
                cx,
            ))
            .child(self.switch_row(
                "script-preview",
                t_jsx("Open preview automatically when this action runs"),
                self.auto_open_preview,
                has_preview,
                |this| this.auto_open_preview = !this.auto_open_preview,
                cx,
            ))
            .children(
                self.error
                    .clone()
                    .map(|error| div().tw_sm().text_color(theme.danger).child(error)),
            );
        let footer = h_flex()
            .justify_end()
            .gap_2()
            .px_6()
            .py_4()
            .when(editing, |f| {
                f.child(
                    dialog::button_with(
                        "script-delete",
                        None,
                        t_jsx_ctx("Delete", "verb, delete the action"),
                        Variant::DestructiveOutline,
                        !self.saving,
                        cx,
                    )
                    .mr_auto()
                    .when(!self.saving, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_delete = true;
                            cx.notify();
                        }))
                    }),
                )
            })
            .child(
                dialog::button("script-cancel", None, t_jsx("Cancel"), Variant::Outline, cx)
                    .on_click(|_, window, cx| overlay::close(window, cx)),
            )
            .child(
                dialog::button_with(
                    "script-save",
                    None,
                    if self.saving {
                        t_jsx("Saving…")
                    } else if editing {
                        t_jsx("Save changes")
                    } else {
                        t_jsx("Save action")
                    },
                    Variant::Primary,
                    !self.saving,
                    cx,
                )
                .when(!self.saving, |b| {
                    b.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                }),
            );
        let delete_name = self.name.read(cx).value().to_string();
        let confirm = self.confirm_delete.then(|| {
            dialog::overlay("script-delete-confirm", cx)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.confirm_delete = false;
                    cx.notify();
                }))
                .child(
                    dialog::popup("script-delete-popup", 512., cx)
                        .child(dialog::header(
                            crate::i18n::t_text("Delete action \"{1}\"?", &[&delete_name], None),
                            Some(t_jsx("This action cannot be undone.").into()),
                            cx,
                        ))
                        .child(
                            dialog::footer(cx)
                                .child(
                                    dialog::button("script-delete-cancel", None, t_jsx("Cancel"), Variant::Outline, cx)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_delete = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    dialog::button(
                                        "script-delete-confirm-button",
                                        None,
                                        t_jsx("Delete action"),
                                        Variant::Destructive,
                                        cx,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
                                ),
                        ),
                )
        });
        dialog::overlay("script-editor", cx)
            // The fields bind Escape as an action, which runs before key-down listeners.
            .capture_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, window, cx| {
                cx.stop_propagation();
                if this.confirm_delete {
                    this.confirm_delete = false;
                    cx.notify();
                } else {
                    overlay::close(window, cx);
                }
            }))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if this.confirm_delete {
                        this.confirm_delete = false;
                        cx.notify();
                    } else {
                        overlay::close(window, cx);
                    }
                }
            }))
            // A stray click outside would discard the unsaved draft (`disablePointerDismissal`).
            .child(
                dialog::popup("script-editor-popup", 512., cx)
                    .child(
                        dialog::header(
                            if editing { t_jsx("Edit Action") } else { t_jsx("Add Action") },
                            Some(
                                t_jsx("Actions are project-scoped commands you can run from the top bar or keybindings.")
                                    .into(),
                            ),
                            cx,
                        )
                        .pb_3(),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("script-editor-panel")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .px_6()
                                    .pt_1()
                                    .pb_1()
                                    .child(form),
                            )
                            .child(crate::ui::widgets::scrollbar(
                                "script-editor-scrollbar",
                                &self.scroll,
                                cx,
                            )),
                    )
                    .child(footer)
                    .child(
                        dialog::close_button("script-editor-close", cx)
                            .on_click(|_, window, cx| overlay::close(window, cx)),
                    ),
            )
            .children(confirm)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ScriptInput, build_script, keybinding_for, menu_label, next_id, release_roles,
        resolve_scripts,
    };
    use serde_json::json;

    #[test]
    fn ids_come_from_names_and_skip_taken_ones() {
        assert_eq!(next_id("Run Tests!", &[]), "run-tests");
        assert_eq!(next_id("Run Tests", &["run-tests".into()]), "run-tests-2");
        assert_eq!(next_id("  ", &[]), "script");
        assert!(next_id("a very long script name that keeps going", &[]).len() <= 24);
    }

    #[test]
    fn scripts_resolve_through_settings_overrides() {
        let own = vec![json!({"id": "own"})];
        let settings = json!({"defaultProjectScripts": [{"id": "default"}],
            "projectSettingsOverrides": {}, "projectScriptOverrides": {}});
        assert_eq!(resolve_scripts(&settings, "p", &own)[0]["id"], "own");
        assert_eq!(resolve_scripts(&settings, "p", &[])[0]["id"], "default");
        let overridden = json!({"projectSettingsOverrides": {"p": {"defaultProjectScripts": []}}});
        assert!(resolve_scripts(&overridden, "p", &own).is_empty());
        let legacy = json!({"projectScriptOverrides": {"p": null}, "defaultProjectScripts": [{"id": "d"}]});
        assert_eq!(resolve_scripts(&legacy, "p", &own)[0]["id"], "d");
    }

    #[test]
    fn built_scripts_carry_only_the_roles_they_claim() {
        let input = ScriptInput {
            name: "Setup".into(),
            command: "bun i".into(),
            icon: "configure".into(),
            run_on_worktree_create: true,
            wait_for_setup: true,
            ..ScriptInput::default()
        };
        let script = build_script("setup", &input);
        assert_eq!(script["async"], json!(false));
        assert!(script.get("runOnSettle").is_none());
        let other = json!({"id": "old", "runOnWorktreeCreate": true});
        assert_eq!(release_roles(&other, &input)["runOnWorktreeCreate"], json!(false));
        assert_eq!(menu_label(&script), "Setup (setup)");
    }

    #[test]
    fn shortcuts_read_back_as_typed() {
        let keybindings = json!([{"command": "script.test.run",
            "shortcut": {"key": "t", "modKey": true, "shiftKey": true}}]);
        assert_eq!(keybinding_for(&keybindings, "script.test.run").as_deref(), Some("mod+shift+t"));
    }
}
