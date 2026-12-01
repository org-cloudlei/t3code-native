//! The theme library's dialogs: "Add a theme" (`ThemeImportDialog.tsx`) and removing device
//! themes (`ThemeLibrary`'s `AlertDialog`). They open in the window's dialog layer.

use crate::i18n::{t, t_with};
use crate::state::{Stores, Toast};
use crate::i18n::t_jsx;
use crate::theme::custom::{self, CustomTheme};
use crate::theme::{self, Appearance};
use crate::ui::details::overlay;
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{self, InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;

/// `MAX_THEME_FILE_BYTES`: a theme file is a few KB, so a large one is never read.
const MAX_FILE_BYTES: u64 = 256 * 1024;

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024. * 1024.))
    }
}

fn oversized(bytes: u64) -> Option<String> {
    (bytes > MAX_FILE_BYTES).then(|| {
        t_with(
            "That file is {size}. Theme files are only a few KB, so this one was not read (limit {limit}).",
            &[("size", &format_bytes(bytes)), ("limit", &format_bytes(MAX_FILE_BYTES))],
        )
    })
}

/// `isVsCodeThemeFile`.
fn is_vscode_theme(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    if object.get("version").and_then(Value::as_u64) == Some(custom::FILE_VERSION) {
        return false;
    }
    let workbench = object
        .get("colors")
        .and_then(Value::as_object)
        .is_some_and(|colors| colors.keys().any(|key| key.contains('.')));
    workbench || object.get("tokenColors").is_some_and(Value::is_array)
}

/// `parseThemeImport` for T3 Code theme files.
fn parse_import(source: &str) -> Result<CustomTheme, String> {
    let value: Value =
        serde_json::from_str(source).map_err(|_| t("That theme file is not valid JSON."))?;
    if is_vscode_theme(&value) {
        return Err(
            "Importing VS Code themes is not available in the native desktop client yet.".into(),
        );
    }
    custom::parse_file(&value)
}

/// `humanizeThemeName`.
fn humanize(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains(char::is_whitespace) || !trimmed.contains(['-', '_', '.']) {
        return trimmed.to_owned();
    }
    trimmed
        .split(['-', '_', '.'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<String>>()
        .join(" ")
}

/// `numberedThemeName`: the suffix still fits the 48-character name limit.
fn numbered(label: &str, suffix: &str) -> String {
    let room = 48usize.saturating_sub(suffix.chars().count());
    let base: String = label.chars().take(room).collect();
    format!("{}{suffix}", base.trim_end())
}

fn taken(id: &str, cx: &App) -> bool {
    theme::applied(cx).custom.iter().any(|t| t.id() == id)
}

fn with_prefs<R>(cx: &mut App, f: impl FnOnce(&mut crate::prefs::Prefs) -> R) -> R {
    let stores = Stores::get(cx);
    let mut out = None;
    stores
        .prefs
        .update(cx, |store, cx| store.update(|prefs| out = Some(f(prefs)), cx));
    out.expect("the update ran")
}

/// `onImported`: a single-appearance theme takes that half, any other becomes the theme.
fn select_imported(theme: &CustomTheme, cx: &mut App) {
    let stores = Stores::get(cx);
    let modes = theme.modes();
    let (description, half) = match modes.as_slice() {
        [mode] => (
            if mode.is_dark() {
                t("It’s now your dark theme.")
            } else {
                t("It’s now your light theme.")
            },
            Some(*mode),
        ),
        _ => (t("It’s now active."), None),
    };
    match half {
        Some(mode) => theme::assign_half(mode, Some(theme.id().to_owned()), cx),
        None => theme::set_theme(Some(theme.id().to_owned()), cx),
    }
    stores.show_toast(
        Toast::success(t_with("{label} added", &[("label", theme.label())])).description(description),
        cx,
    );
}

/// `onImportedMany`.
fn announce_many(themes: &[CustomTheme], updated: bool, cx: &mut App) {
    let Some(first) = themes.first() else {
        return;
    };
    let count = crate::i18n::number(themes.len());
    let args = [("count", count.as_str()), ("label", first.label())];
    let title = if updated {
        t_with("{count, plural, =1 {{label} updated} other {{count} themes updated}}", &args)
    } else {
        t_with("{count, plural, =1 {{label} added} other {{count} themes added}}", &args)
    };
    let labels: Vec<&str> = themes.iter().map(|t| t.label()).collect();
    Stores::get(cx).show_toast(Toast::success(title).description(labels.join(", ")), cx);
}

pub fn open_import(window: &mut Window, cx: &mut App) {
    let dialog = cx.new(|cx| ImportDialog::new(window, cx));
    let focus = dialog.read(cx).focus.clone();
    overlay::open(dialog.into(), &focus, window, cx);
}

pub struct ImportDialog {
    focus: FocusHandle,
    json: Entity<TextareaState>,
    json_text: String,
    file_name: Option<String>,
    error: Option<String>,
    reading: bool,
    conflicts: Option<Vec<CustomTheme>>,
    _subscriptions: Vec<Subscription>,
}

impl ImportDialog {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let json = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(
                "{\n  \"version\": 1,\n  \"name\": \"Aurora\",\n  \"appearance\": \"light\",\n  \"colors\": { ... }\n}",
            )
        });
        let subscriptions = vec![cx.subscribe(&json, |this, state, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                this.json_text = state.read(cx).value().to_string();
                this.error = None;
                cx.notify();
            }
        })];
        Self {
            focus: cx.focus_handle(),
            json,
            json_text: String::new(),
            file_name: None,
            error: None,
            reading: false,
            conflicts: None,
            _subscriptions: subscriptions,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut App) {
        overlay::close(window, cx);
    }

    fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t("Choose files").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| this.read_files(paths, window, cx));
        })
        .detach();
    }

    /// `readThemeFiles`: one file fills the editor; several install at once.
    fn read_files(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        match paths.as_slice() {
            [] => {}
            [path] => {
                let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                if let Some(error) = oversized(size) {
                    self.error = Some(error);
                } else {
                    match std::fs::read_to_string(path) {
                        Ok(text) => {
                            self.json_text = text.clone();
                            self.json
                                .update(cx, |state, cx| state.set_value(text, window, cx));
                            self.file_name = path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned());
                            self.error = None;
                        }
                        Err(_) => {
                            self.error = Some(t("Could not read that file. Paste the JSON below instead."))
                        }
                    }
                }
            }
            many => self.install_batch(many.to_vec(), window, cx),
        }
        cx.notify();
    }

    /// `installThemeBatch`.
    fn install_batch(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let mut failures = Vec::new();
        let mut parsed = Vec::new();
        for path in &paths {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            if let Some(error) = oversized(size) {
                failures.push(format!("{name}: {error}"));
                continue;
            }
            match std::fs::read_to_string(path)
                .map_err(|_| t("not a theme file"))
                .and_then(|text| parse_import(&text))
            {
                Ok(theme) => parsed.push(theme),
                Err(error) => failures.push(format!("{name}: {error}")),
            }
        }
        let mut installed = Vec::new();
        let mut conflicting = Vec::new();
        for theme in parsed {
            if taken(theme.id(), cx) {
                conflicting.push(theme);
                continue;
            }
            let label = theme.label().to_owned();
            match with_prefs(cx, |prefs| custom::install(prefs, theme)) {
                Ok(theme) => installed.push(theme),
                Err(error) => failures.push(format!("{label}: {error}")),
            }
        }
        if !installed.is_empty() {
            announce_many(&installed, false, cx);
        }
        self.error = (!failures.is_empty()).then(|| failures.join("; "));
        if !conflicting.is_empty() {
            self.conflicts = Some(conflicting);
        } else if !installed.is_empty() && failures.is_empty() {
            self.close(window, cx);
        }
    }

    /// `handleSubmit`.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(error) = oversized(self.json_text.len() as u64) {
            self.error = Some(error);
            cx.notify();
            return;
        }
        match parse_import(&self.json_text) {
            Err(error) => self.error = Some(error),
            Ok(theme) if taken(theme.id(), cx) => {
                self.error = None;
                self.conflicts = Some(vec![theme]);
            }
            Ok(theme) => match with_prefs(cx, |prefs| custom::install(prefs, theme)) {
                Ok(theme) => {
                    select_imported(&theme, cx);
                    self.close(window, cx);
                }
                Err(error) => self.error = Some(error),
            },
        }
        cx.notify();
    }

    /// `versionedCopy`: the file's name when it differs, else "(1)", "(2)"…
    fn versioned_copy(&self, theme: &CustomTheme, preferred: Option<&str>, cx: &App) -> Result<CustomTheme, String> {
        if let Some(preferred) = preferred {
            let name: String = preferred.chars().take(48).collect();
            let name = name.trim_end();
            if !name.is_empty() && name.to_lowercase() != theme.label().to_lowercase() {
                let candidate = custom::rename(theme, name)?;
                if !taken(candidate.id(), cx) {
                    return Ok(candidate);
                }
            }
        }
        for copy in 1..100 {
            let candidate = custom::rename(theme, &numbered(theme.label(), &format!(" ({copy})")))?;
            if !taken(candidate.id(), cx) {
                return Ok(candidate);
            }
        }
        Err(t_with("Too many copies of \"{label}\".", &[("label", theme.label())]))
    }

    /// `resolveConflicts`.
    fn resolve(&mut self, update: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conflicts) = self.conflicts.take() else {
            return;
        };
        let preferred = (conflicts.len() == 1)
            .then_some(self.file_name.as_deref())
            .flatten()
            .map(|name| {
                let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
                humanize(stem)
            });
        let mut resolved = Vec::new();
        let mut failures = Vec::new();
        for theme in conflicts {
            let label = theme.label().to_owned();
            let result = if update {
                let existing = theme::applied(cx)
                    .custom
                    .iter()
                    .find(|t| t.id() == theme.id())
                    .and_then(|t| t.collection.clone());
                let mut theme = theme;
                if existing.is_some() {
                    theme.collection = existing;
                }
                with_prefs(cx, |prefs| custom::update(prefs, theme))
            } else {
                self.versioned_copy(&theme, preferred.as_deref(), cx)
                    .and_then(|copy| with_prefs(cx, |prefs| custom::install(prefs, copy)))
            };
            match result {
                Ok(theme) => resolved.push(theme),
                Err(error) => failures.push(format!("{label}: {error}")),
            }
        }
        if !resolved.is_empty() {
            announce_many(&resolved, update, cx);
        }
        if !failures.is_empty() {
            let mut all: Vec<String> = self.error.iter().cloned().collect();
            all.extend(failures);
            self.error = Some(all.join("; "));
        } else if self.error.is_none() {
            self.close(window, cx);
        }
        cx.notify();
    }
}

fn sm_button(
    id: &'static str,
    icon: Option<Lucide>,
    label: impl Into<SharedString>,
    variant: Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    dialog::button_with(id, icon, label, variant, enabled, cx)
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
}

impl Render for ImportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let body: AnyElement = if let Some(conflicts) = &self.conflicts {
            let labels: Vec<&str> = conflicts.iter().map(|t| t.label()).collect();
            v_flex()
                .gap_3()
                .child(
                    v_flex()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(theme.border.opacity(0.7))
                        .bg(theme.muted.opacity(0.2))
                        .p_3()
                        .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(t_jsx("Already installed")))
                        .child(div().mt_1().tw_xs().text_color(muted).child(labels.join(", "))),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            sm_button("theme-update-existing", None, t_jsx("Update existing"), Variant::Primary, true, cx)
                                .on_click(cx.listener(|this, _, window, cx| this.resolve(true, window, cx))),
                        )
                        .child(
                            sm_button("theme-keep-both", None, t_jsx("Keep both"), Variant::Outline, true, cx)
                                .on_click(cx.listener(|this, _, window, cx| this.resolve(false, window, cx))),
                        )
                        .child(
                            sm_button("theme-conflict-back", None, t_jsx("Back"), Variant::Ghost, true, cx)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.conflicts = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            sm_button("theme-conflict-cancel", None, t_jsx("Cancel"), Variant::Ghost, true, cx)
                                .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                        ),
                )
                .into_any_element()
        } else {
            let ring = theme.ring;
            let accent = theme.accent;
            let drop_zone = h_flex()
                .id("theme-file-drop")
                .flex_wrap()
                .justify_between()
                .gap_3()
                .rounded(px(12.))
                .border_1()
                .border_dashed()
                .border_color(theme.border.opacity(0.8))
                .bg(theme.muted.opacity(0.2))
                .px_3()
                .py_3()
                .drag_over::<ExternalPaths>(move |style, _, _, _| {
                    style.border_color(ring).bg(accent.opacity(0.2))
                })
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    this.read_files(paths.paths().to_vec(), window, cx)
                }))
                .child(
                    v_flex()
                        .min_w_0()
                        .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(t_jsx("Theme file")))
                        .child(
                            div().truncate().tw_xs().text_color(muted).child(
                                self.file_name
                                    .clone()
                                    .unwrap_or_else(|| t("Drop T3 Code or VS Code .json files")),
                            ),
                        ),
                )
                .child(
                    sm_button(
                        "theme-choose-files",
                        Some(Lucide::Download),
                        if self.reading { t("Reading…") } else { t("Choose files") },
                        Variant::Outline,
                        !self.reading,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx))),
                );
            let frame = div()
                .relative()
                .overflow_hidden()
                .rounded(px(12.))
                .border_1()
                .border_color(theme.input)
                .bg(theme.background)
                .shadow(dialog::control_shadow());
            let editor = crate::ui::widgets::input_focus_ring(
                frame,
                &self.json.read(cx).focus_handle(cx),
                cx,
            )
            .child(
                div()
                    .min_h(px(176.))
                    .h(px(176.))
                    .px(px(8.))
                    .py(px(10.))
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .child(Textarea::new(&self.json).appearance(false).xsmall().h_full().aria_label(t("Theme JSON"))),
            );
            let can_add = !self.json_text.trim().is_empty() && !self.reading;
            v_flex()
                .gap_4()
                .child(drop_zone)
                .child(
                    v_flex()
                        .gap_2()
                        .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(t_jsx("Theme JSON")))
                        .child(editor),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            dialog::button("theme-import-cancel", None, t_jsx("Cancel"), Variant::Ghost, cx)
                                .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                        )
                        .child(
                            dialog::button_with(
                                "theme-import-add",
                                Some(Lucide::Plus),
                                t_jsx("Add theme"),
                                Variant::Primary,
                                can_add,
                                cx,
                            )
                            .when(can_add, |b| {
                                b.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                            }),
                        ),
                )
                .into_any_element()
        };
        let divider = h_flex()
            .gap_3()
            .child(div().h_px().flex_1().bg(theme.border))
            .child(
                div()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(muted)
                    .child(crate::ui::tracked::tracked(t_jsx("or import a file").to_uppercase(), 0.05)),
            )
            .child(div().h_px().flex_1().bg(theme.border));
        let search = v_flex()
            .gap_2()
            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child("Find a theme"))
            .child(
                div()
                    .tw_xs()
                    .text_color(muted)
                    .child("Searching Open VSX themes is not available in the native desktop client yet."),
            );
        let error = self.error.clone().map(|error| {
            let extra = theme::extra(cx);
            h_flex()
                .gap_2()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.danger.opacity(0.32))
                .bg(theme.danger.opacity(0.04))
                .px_3()
                .py_2()
                .tw_sm()
                .text_color(extra.error_foreground)
                .child(lucide(Lucide::CircleAlert).size(px(16.)).flex_none())
                .child(div().flex_1().min_w_0().child(error))
        });
        let _ = window;
        dialog::overlay("theme-import-dialog", cx)
            .track_focus(&self.focus)
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                this.close(window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(window, cx);
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
            .child(
                dialog::popup("theme-import-popup", 768., cx)
                    .overflow_hidden()
                    .child(dialog::header(t_jsx("Add a theme"), None, cx))
                    .child(dialog::close_button("theme-import-close", cx).on_click(cx.listener(
                        |this, _, window, cx| this.close(window, cx),
                    )))
                    .child(
                        v_flex()
                            .id("theme-import-body")
                            .overflow_y_scroll()
                            .px_6()
                            .pb_6()
                            .gap_4()
                            .child(search)
                            .child(divider)
                            .child(body)
                            .children(error),
                    ),
            )
    }
}

pub fn open_remove(theme: CustomTheme, collection: Vec<CustomTheme>, window: &mut Window, cx: &mut App) {
    let dialog = cx.new(|cx| RemoveDialog {
        focus: cx.focus_handle(),
        ids: if collection.len() > 1 {
            HashSet::new()
        } else {
            HashSet::from([theme.id().to_owned()])
        },
        theme,
        collection,
    });
    let focus = dialog.read(cx).focus.clone();
    overlay::open(dialog.into(), &focus, window, cx);
}

pub struct RemoveDialog {
    focus: FocusHandle,
    theme: CustomTheme,
    collection: Vec<CustomTheme>,
    ids: HashSet<String>,
}

impl RemoveDialog {
    /// `handleConfirmRemoveTheme`.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ids.is_empty() {
            return;
        }
        let removed: Vec<String> = self.ids.iter().cloned().collect();
        let picked = theme::picked(cx);
        let removes_base = picked.base.as_ref().is_some_and(|base| self.ids.contains(base));
        let stored = Stores::get(cx).prefs.read(cx).prefs.theme_halves.clone();
        if removes_base {
            theme::set_theme(None, cx);
        }
        for (mode, half) in [(Appearance::Light, stored.light), (Appearance::Dark, stored.dark)] {
            let Some(half) = half else {
                continue;
            };
            if self.ids.contains(&half) {
                theme::set_half(mode, None, cx);
            } else if removes_base {
                theme::set_half(mode, Some(half), cx);
            }
        }
        with_prefs(cx, |prefs| custom::remove(prefs, &removed));
        theme::apply_preference(cx);
        overlay::close(window, cx);
    }
}

impl Render for RemoveDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let collection = self.collection.len() > 1;
        let collection_label = self
            .theme
            .collection
            .as_ref()
            .map(|c| c.label.clone())
            .unwrap_or_else(|| self.theme.label().to_owned());
        let (title, description) = if collection {
            (
                t_with(
                    "Remove themes from “{removeDialogCollectionLabel}”?",
                    &[("removeDialogCollectionLabel", &collection_label)],
                ),
                t("Select the variants you want to remove. You can restore them by importing the extension again."),
            )
        } else {
            (
                t_with("Remove “{label}”?", &[("label", self.theme.label())]),
                t("You can bring it back anytime by importing its JSON file."),
            )
        };
        let grid = collection.then(|| {
            let cells: Vec<AnyElement> = self
                .collection
                .iter()
                .map(|variant| {
                    let id = variant.id().to_owned();
                    let checked = self.ids.contains(&id);
                    let card = theme::Card::of(&variant.definition);
                    let toggle_id = id.clone();
                    v_flex()
                        .id(SharedString::from(format!("remove-theme-{id}")))
                        .relative()
                        .flex_1()
                        .min_h(px(112.))
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .rounded(px(8.))
                        .border_1()
                        .p_3()
                        .cursor_pointer()
                        .map(|d| {
                            if checked {
                                d.border_color(theme.ring).bg(theme.accent.opacity(0.2))
                            } else {
                                d.border_color(theme.border.opacity(0.7))
                                    .bg(theme.muted.opacity(0.25))
                            }
                        })
                        .child(
                            div()
                                .absolute()
                                .right_2()
                                .top_2()
                                .size(px(16.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .border_1()
                                .map(|d| {
                                    if checked {
                                        d.border_color(theme.primary).bg(theme.primary).child(
                                            lucide(Lucide::Check)
                                                .size(px(12.))
                                                .text_color(theme.primary_foreground),
                                        )
                                    } else {
                                        d.border_color(theme.input).bg(theme.background)
                                    }
                                }),
                        )
                        .child(h_flex().min_h(px(48.)).gap_1().children(card.previews.iter().map(
                            |(mode, preview)| {
                                div()
                                    .size(px(44.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(crate::ui::theme_swatch::circle(preview, *mode, 42., false, cx))
                            },
                        )))
                        .child(
                            div()
                                .max_w_full()
                                .truncate()
                                .tw_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(variant.label().to_owned()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.ids.remove(&toggle_id) {
                                this.ids.insert(toggle_id.clone());
                            }
                            cx.notify();
                        }))
                        .into_any_element()
                })
                .collect();
            let mut grid = v_flex().gap_2().px_6().pb_6();
            let mut cells = cells.into_iter().peekable();
            while cells.peek().is_some() {
                let row: Vec<AnyElement> = cells.by_ref().take(2).collect();
                let missing = 2 - row.len();
                grid = grid.child(
                    h_flex()
                        .gap_2()
                        .children(row)
                        .children((0..missing).map(|_| div().flex_1())),
                );
            }
            div()
                .id("remove-theme-grid")
                .max_h(px(288.))
                .overflow_y_scroll()
                .child(grid)
        });
        let count = self.ids.len();
        let confirm_label: SharedString = if collection {
            if count > 0 {
                t_with("Remove selected ({count})", &[("count", &crate::i18n::number(count))]).into()
            } else {
                t("Remove selected").into()
            }
        } else {
            t("Remove theme").into()
        };
        dialog::overlay("remove-theme-dialog", cx)
            .track_focus(&self.focus)
            .on_key_down(|event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    overlay::close(window, cx);
                }
            })
            .on_click(|_, window, cx| overlay::close(window, cx))
            .child(
                dialog::popup("remove-theme-popup", 512., cx)
                    .child(dialog::header(title, Some(description.into()), cx))
                    .children(grid)
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button("remove-theme-cancel", None, t_jsx("Cancel"), Variant::Outline, cx)
                                    .on_click(|_, window, cx| overlay::close(window, cx)),
                            )
                            .child(
                                dialog::button_with(
                                    "remove-theme-confirm",
                                    None,
                                    confirm_label,
                                    Variant::Destructive,
                                    count > 0,
                                    cx,
                                )
                                .when(count > 0, |b| {
                                    b.on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx)))
                                }),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{humanize, is_vscode_theme, numbered, parse_import};
    use serde_json::json;

    #[test]
    fn imports_check_their_format() {
        assert!(is_vscode_theme(&json!({"colors": {"editor.background": "#000"}})));
        assert!(!is_vscode_theme(&json!({"version": 1, "colors": {"editor.background": "#000"}})));
        assert!(parse_import("{").unwrap_err().contains("not valid JSON"));
        let theme = parse_import(r##"{"version":1,"name":"Dusk","appearance":"dark","colors":{"canvas":"#101010"}}"##).unwrap();
        assert_eq!(theme.id(), "dusk");
    }

    #[test]
    fn names_follow_the_web() {
        assert_eq!(humanize("tokyo-night_storm"), "Tokyo Night Storm");
        assert_eq!(humanize("Already Nice"), "Already Nice");
        assert_eq!(numbered("Aurora", " (2)"), "Aurora (2)");
        assert_eq!(numbered(&"x".repeat(60), " (1)").chars().count(), 48);
    }
}
