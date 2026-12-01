//! The Niri and Hyprland shortcut step (`CaptureShortcutConfig.tsx`): record the keys, review the
//! exact change to the user's config, save it with a backup, or set it up by hand.

use super::SnapShotPane;
use crate::i18n::{t, t_jsx, t_with};
use crate::model::keybindings::{Shortcut, parse_shortcut};
use crate::snapshot::runtime;
use crate::snapshot::shortcut::SnapShotShortcut;
use crate::snapshot::state::{Backend, ConfigApplied, ConfigPreview, ConfigRequest, State};
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Working {
    Reading,
    Writing,
}

#[derive(Default)]
pub(super) struct Config {
    preview: Option<ConfigPreview>,
    result: Option<ConfigApplied>,
    pub(super) error: Option<(String, Option<String>)>,
    working: Option<Working>,
    keys: Option<String>,
    custom: Option<PathBuf>,
    pub(super) advanced: bool,
    copied: bool,
    /// The shortcut field recording belongs to this step.
    field: bool,
}

/// `shortcutToKeybindingInput` with Mod as Ctrl.
fn keybinding_input(shortcut: &Shortcut) -> String {
    let mut parts = Vec::new();
    if shortcut.meta {
        parts.push("meta".to_owned());
    }
    if shortcut.ctrl || shortcut.modifier {
        parts.push("ctrl".into());
    }
    if shortcut.alt {
        parts.push("alt".into());
    }
    if shortcut.shift {
        parts.push("shift".into());
    }
    parts.push(match shortcut.key.as_str() {
        " " => "space".into(),
        key => key.to_owned(),
    });
    parts.join("+")
}

fn default_shortcut() -> Shortcut {
    Shortcut {
        key: "2".into(),
        ctrl: true,
        shift: true,
        ..Shortcut::default()
    }
}

impl Config {
    pub(super) fn new(_: &mut App) -> Self {
        Config::default()
    }

    pub(super) fn reset(&mut self) {
        *self = Config::default();
    }

    pub(super) fn recording_field(&self) -> bool {
        self.field
    }

    pub(super) fn record(&mut self, shortcut: SnapShotShortcut, cx: &mut App) {
        self.field = false;
        if let SnapShotShortcut::Chord(chord) = shortcut {
            self.keys = Some(keybinding_input(&chord));
            self.preview = None;
            self.error = None;
        }
        let _ = cx;
    }

    fn shortcut(&self) -> SnapShotShortcut {
        let keys = self
            .keys
            .clone()
            .or_else(|| self.preview.as_ref().map(|p| p.shortcut.clone()))
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty());
        let chord = keys
            .and_then(|k| parse_shortcut(&k.to_lowercase().replace("super", "meta")))
            .unwrap_or_else(default_shortcut);
        SnapShotShortcut::Chord(chord)
    }
}

/// A unified diff of the change, three lines of context around each hunk.
fn diff_lines(before: &str, after: &str) -> Vec<(char, String)> {
    let diff = similar::TextDiff::from_lines(before, after);
    let mut lines = Vec::new();
    for group in diff.grouped_ops(3) {
        for op in group {
            for change in diff.iter_changes(&op) {
                let sign = match change.tag() {
                    similar::ChangeTag::Delete => '-',
                    similar::ChangeTag::Insert => '+',
                    similar::ChangeTag::Equal => ' ',
                };
                lines.push((sign, change.value().trim_end_matches(['\n', '\r']).to_owned()));
            }
        }
    }
    lines
}

impl SnapShotPane {
    fn config_read(&mut self, choose: bool, install: bool, cx: &mut Context<Self>) {
        if self.config.working.is_some() || self.recorder.recording {
            return;
        }
        if choose {
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = paths.await else { return };
                let Some(path) = paths.into_iter().next() else { return };
                let _ = this.update(cx, |this, cx| {
                    this.config.custom = Some(path);
                    this.config_read(false, install, cx);
                });
            })
            .detach();
            return;
        }
        self.config.working = Some(Working::Reading);
        self.config.error = None;
        self.config.preview = None;
        self.config.result = None;
        self.set_config_busy(true);
        let service = self.store.read(cx).service.clone();
        let request = ConfigRequest {
            install,
            shortcut: self.config.keys.clone().map(|k| k.trim().to_owned()).filter(|k| !k.is_empty()),
        };
        let selected = self.config.custom.clone();
        cx.spawn(async move |this, cx| {
            let previewed = runtime::spawn(async move { service.preview_config(request, selected).await }).await;
            let _ = this.update(cx, |this, cx| {
                match previewed {
                    Ok(preview) => this.config.preview = Some(preview),
                    Err(detail) => {
                        this.config.error =
                            Some((t("Couldn't prepare the changes. Check Advanced for help."), Some(detail)))
                    }
                }
                this.config.working = None;
                this.set_config_busy(false);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn config_apply(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.config.preview.clone() else { return };
        if self.config.working.is_some() || self.recorder.recording {
            return;
        }
        self.config.working = Some(Working::Writing);
        self.config.error = None;
        self.set_config_busy(true);
        let service = self.store.read(cx).service.clone();
        let id = preview.id.clone();
        cx.spawn(async move |this, cx| {
            let applied = runtime::spawn(async move {
                let applied = service.apply_config(&id).await;
                (applied, service.state().await)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                let (applied, state) = applied;
                this.store.update(cx, |store, cx| {
                    store.state = Some(state);
                    cx.notify();
                });
                this.config.working = None;
                this.set_config_busy(false);
                match applied {
                    Ok(applied) => {
                        let complete = applied.warning.is_none() && preview.install;
                        this.config.result = Some(applied);
                        if complete {
                            this.stores.show_toast(
                                crate::model::toast::Toast::new(Some(crate::model::toast::ToastKind::Success), t("Shortcut saved"))
                                    .description(t_with("Use {shortcut} from another app.", &[("shortcut", &preview.shortcut)])),
                                cx,
                            );
                            this.close_setup(true, cx);
                        }
                    }
                    Err(detail) => {
                        this.config.error =
                            Some((t("Couldn't save your shortcut. Review the changes and try again."), Some(detail)));
                        this.config.preview = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_config_busy(&mut self, busy: bool) {
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.config_busy = busy;
        }
    }

    pub(super) fn render_config(&mut self, state: &State, disabled: bool, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let busy = disabled || self.config.working.is_some();
        let action_busy = busy || self.recorder.recording;
        let niri = state.linux_backend == Some(Backend::Niri);
        let desktop = if niri { "Niri" } else { "Hyprland" };
        let preview = self.config.preview.clone();
        let result = self.config.result.clone();
        let changed = preview.as_ref().is_some_and(|p| p.before != p.after);
        let xs = |id: &'static str, label: String, variant: Variant, enabled: bool, cx: &App| {
            dialog::button_with(id, None, label, variant, enabled, cx).h(px(28.)).px(px(9.))
        };
        let mut body: Vec<AnyElement> = Vec::new();
        if result.is_none() {
            let input = self.render_recorder(
                "snap-shot-config-shortcut",
                &self.config.shortcut(),
                None,
                false,
                !busy,
                |this, window, cx| {
                    this.config.field = true;
                    this.start_recording(window, cx)
                },
                cx,
            );
            body.push(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .child(div().child(t_jsx("Shortcut")))
                    .child(input)
                    .into_any_element(),
            );
        }
        if self.recorder.recording {
            body.push(div().tw_xs().text_color(muted).child(t_jsx("Press your shortcut. Esc cancels.")).into_any_element());
        }
        if let Some(result) = &result {
            body.push(
                div()
                    .child(if result.warning.is_some() {
                        t("Saved, but the shortcut needs attention. Check Advanced for help.")
                    } else if preview.as_ref().is_some_and(|p| !p.install) {
                        t("Shortcut removed.")
                    } else {
                        t_with(
                            "Use {shortcut} from another app to capture a window.",
                            &[("shortcut", preview.as_ref().map_or("", |p| p.shortcut.as_str()))],
                        )
                    })
                    .into_any_element(),
            );
        } else if let Some(preview) = &preview {
            body.push(
                div()
                    .text_color(muted)
                    .child(match (changed, preview.install) {
                        (true, false) => t("Review the change below to remove your shortcut."),
                        (true, true) => t("Review the change below, then save your shortcut."),
                        (false, false) => t("There's no capture shortcut to remove."),
                        (false, true) => t("This shortcut is already set up."),
                    })
                    .into_any_element(),
            );
            if changed {
                let (added, removed) = (crate::theme::extra(cx).success_foreground, theme.danger);
                body.push(
                    v_flex()
                        .id("snap-shot-config-diff")
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.border)
                        .tw_xs()
                        .font_family(theme.mono_font_family.clone())
                        .children(diff_lines(&preview.before, &preview.after).into_iter().map(|(sign, line)| {
                            let row = div().px_2().whitespace_normal().child(format!("{sign} {line}"));
                            match sign {
                                '+' => row.bg(added.opacity(0.12)).text_color(added),
                                '-' => row.bg(removed.opacity(0.12)).text_color(removed),
                                _ => row.text_color(muted),
                            }
                        }))
                        .into_any_element(),
                );
                body.push(div().tw_xs().text_color(muted).child(t_jsx("Only these changes will be saved. We'll keep a backup.")).into_any_element());
            }
            let mut buttons: Vec<AnyElement> = Vec::new();
            if changed || preview.install {
                let enabled = !action_busy && !(preview.install && state.shortcut_action_registered == Some(false));
                let label = if self.config.working == Some(Working::Writing) {
                    t("Saving…")
                } else if changed {
                    if preview.install { t("Save shortcut") } else { t("Remove shortcut") }
                } else {
                    t("Done")
                };
                buttons.push(
                    xs("snap-shot-config-save", label, Variant::Primary, enabled, cx)
                        .when(enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.config_apply(cx))))
                        .into_any_element(),
                );
            }
            buttons.push(
                xs("snap-shot-config-cancel", t_jsx("Cancel"), Variant::Ghost, !action_busy, cx)
                    .when(!action_busy, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.config.preview = None;
                            cx.notify();
                        }))
                    })
                    .into_any_element(),
            );
            body.push(h_flex().gap_2().children(buttons).into_any_element());
        } else {
            body.push(
                div()
                    .text_color(muted)
                    .child(t_jsx("Allow T3 Code to read your desktop settings. You'll review any changes here before saving."))
                    .into_any_element(),
            );
            let label = if self.config.working == Some(Working::Reading) {
                t("Preparing changes…")
            } else {
                t("Review changes")
            };
            body.push(
                h_flex()
                    .child(
                        xs("snap-shot-config-review", label, Variant::Primary, !action_busy, cx)
                            .when(!action_busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.config_read(false, true, cx)))),
                    )
                    .into_any_element(),
            );
        }
        if let Some((message, _)) = &self.config.error {
            body.push(div().text_color(theme.danger).child(message.clone()).into_any_element());
        }
        if state.shortcut_action_registered == Some(false) && state.shortcut_message.is_some() {
            body.push(
                div()
                    .text_color(muted)
                    .child(if state.shortcut_pending == Some(true) {
                        t("Connecting to your desktop…")
                    } else {
                        t("Restart T3 Code to finish connecting your shortcut.")
                    })
                    .into_any_element(),
            );
        }
        let open = self.config.advanced;
        let mut advanced: Vec<AnyElement> = Vec::new();
        let detail = self
            .config
            .error
            .as_ref()
            .and_then(|(_, detail)| detail.clone())
            .or_else(|| result.as_ref().and_then(|r| r.warning.clone()));
        if let Some(detail) = detail {
            advanced.push(
                v_flex()
                    .gap_1()
                    .child(div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(t_jsx("Troubleshooting")))
                    .child(div().child(detail))
                    .into_any_element(),
            );
        }
        let path = preview
            .as_ref()
            .map(|p| p.path.clone())
            .or_else(|| state.shortcut_config_path.clone())
            .unwrap_or_else(|| if niri { "~/.config/niri/config.kdl".into() } else { "~/.config/hypr/hyprland.conf".into() });
        advanced.push(
            v_flex()
                .gap_1()
                .child(div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(t_jsx("Settings file")))
                .child(div().font_family(theme.mono_font_family.clone()).child(path))
                .when(niri, |v| v.child(div().child(t_jsx("T3 Code also reads any files included by this file."))))
                .when_some(preview.as_ref().filter(|p| p.resolved_path != p.path), |v, preview| {
                    v.child(div().child(crate::i18n::t_fill(
                        "Linked to {1}. The link will be kept.",
                        &[("1", preview.resolved_path.as_str())],
                    )))
                })
                .into_any_element(),
        );
        let small = |id: &'static str, label: String, variant: Variant, enabled: bool, cx: &App| {
            dialog::button_with(id, None, label, variant, enabled, cx).h(px(28.)).px(px(9.)).tw_sm()
        };
        advanced.push(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(
                    small("snap-shot-config-choose", t_jsx("Choose a different file…"), Variant::Outline, !action_busy, cx)
                        .when(!action_busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.config_read(true, true, cx)))),
                )
                .child(
                    small("snap-shot-config-remove", t_jsx("Remove shortcut…"), Variant::Ghost, !action_busy, cx)
                        .when(!action_busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.config_read(false, false, cx)))),
                )
                .when(result.is_some(), |row| {
                    row.child(
                        small("snap-shot-config-again", t_jsx("Review changes"), Variant::Outline, !action_busy, cx)
                            .when(!action_busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.config_read(false, true, cx)))),
                    )
                })
                .into_any_element(),
        );
        advanced.push(
            div()
                .child(if niri {
                    t("Use your desktop's shortcut settings file. A custom --config or NIRI_CONFIG can change its location.")
                } else {
                    t("Use your desktop's shortcut settings file. On Omarchy, use your own bindings file, not its defaults.")
                })
                .into_any_element(),
        );
        if let Some(backup) = result.as_ref().and_then(|r| r.backup_path.clone()) {
            advanced.push(div().child(t_with("Backup: {path}", &[("path", &backup)])).into_any_element());
        }
        advanced.push(div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(t_jsx("Manual setup")).into_any_element());
        advanced.push(
            div()
                .child(if niri {
                    t_with(
                        "Paste this inside {block} in your Niri config, then save. Change the keys if needed.",
                        &[("block", "binds { … }")],
                    )
                } else {
                    t("Add this binding to your Hyprland config, then save. Change the keys if needed.")
                })
                .into_any_element(),
        );
        let binding = state.shortcut_binding.clone();
        advanced.push(
            div()
                .id("snap-shot-config-binding")
                .max_h(px(160.))
                .overflow_y_scroll()
                .p_3()
                .rounded(px(12.))
                .bg(theme.muted.opacity(0.5))
                .font_family(theme.mono_font_family.clone())
                .child(binding.clone().unwrap_or_default())
                .into_any_element(),
        );
        let copy_enabled = !action_busy && binding.is_some();
        advanced.push(
            h_flex()
                .child(
                    small(
                        "snap-shot-config-copy",
                        if self.config.copied { t("Copied") } else { t("Copy shortcut") },
                        Variant::Outline,
                        copy_enabled,
                        cx,
                    )
                    .when(copy_enabled, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(binding) = &binding {
                                cx.write_to_clipboard(ClipboardItem::new_string(binding.clone()));
                                this.config.copied = true;
                                cx.spawn(async move |this, cx| {
                                    cx.background_executor().timer(Duration::from_secs(2)).await;
                                    let _ = this.update(cx, |this, cx| {
                                        this.config.copied = false;
                                        cx.notify();
                                    });
                                })
                                .detach();
                                cx.notify();
                            }
                        }))
                    }),
                )
                .into_any_element(),
        );
        advanced.push(
            div()
                .child(crate::i18n::t_fill(
                    "Turn capture off in T3 Code to stop it. Remove the shortcut from {1} to free up the keys.",
                    &[("1", desktop)],
                ))
                .into_any_element(),
        );
        if state.shortcut_action_registered == Some(false) {
            advanced.push(div().child(state.shortcut_message.clone().unwrap_or_default()).into_any_element());
        }
        let done_enabled = !action_busy && state.shortcut_action_registered != Some(false);
        advanced.push(
            h_flex()
                .child(
                    small("snap-shot-config-added", t_jsx("I've added the shortcut"), Variant::Outline, done_enabled, cx)
                        .when(done_enabled, |b| b.on_click(cx.listener(|this, _, _, cx| this.close_setup(true, cx)))),
                )
                .into_any_element(),
        );
        body.push(
            v_flex()
                .tw_xs()
                .text_color(muted)
                .child(
                    h_flex()
                        .id("snap-shot-config-advanced")
                        .gap_1()
                        .cursor_pointer()
                        .child(lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).size(px(12.)))
                        .child(t_jsx("Advanced"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.config.advanced = !this.config.advanced;
                            cx.notify();
                        })),
                )
                .when(open, |v| v.child(v_flex().mt_3().gap_3().children(advanced)))
                .into_any_element(),
        );
        v_flex().gap_4().tw_sm().children(body).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, SnapShotShortcut, diff_lines, keybinding_input, parse_shortcut};

    #[test]
    fn records_chords_as_config_keys() {
        let chord = parse_shortcut("mod+shift+y").unwrap();
        assert_eq!(keybinding_input(&chord), "ctrl+shift+y");
        let config = Config {
            keys: Some("Alt+Super+C".into()),
            ..Config::default()
        };
        assert_eq!(
            config.shortcut(),
            SnapShotShortcut::Chord(parse_shortcut("alt+meta+c").unwrap())
        );
    }

    #[test]
    fn diffs_only_the_changed_region() {
        let before = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let after = "a\nb\nc\nd\ne\nf\ng\nX\nh\n";
        let lines = diff_lines(before, after);
        assert!(lines.contains(&('+', "X".into())));
        assert!(!lines.iter().any(|(_, line)| line == "a"));
    }
}
