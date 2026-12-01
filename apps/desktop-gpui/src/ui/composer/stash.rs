//! The prompt stash: `promptStashStore.ts`, `useComposerStash.ts`, `ComposerStashBadge.tsx` and
//! `ComposerStashMenu.tsx`. One list for the whole app, newest first, kept in a file beside the
//! preferences as the web keeps it in localStorage.

use super::ComposerView;
use super::notices::OVERLAP;
use crate::i18n::{t, t_ctx, t_with};
use crate::model::prompt;
use crate::state::ToastKind;
use crate::i18n::t_jsx;
use crate::theme;
use crate::ui::widgets::{Typography, icon_button, lucide, tip};
use base64::Engine as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

/// `MAX_STASH_ENTRIES`.
const MAX_ENTRIES: usize = 100;
/// The images of one entry share this many base64 characters (`dataUrl` budget).
const IMAGE_BUDGET: usize = 2_700_000;
/// The menu's list caps at `min(24rem, 40dvh)`.
const LIST_MAX_HEIGHT: f32 = 384.;

gpui_kit::actions!(composer, [StashPrompt]);

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct StashFile {
    name: String,
    path: Option<PathBuf>,
    /// An image's bytes, base64.
    data: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Entry {
    id: String,
    created_at: String,
    prompt: String,
    files: Vec<StashFile>,
    dropped_image_names: Vec<String>,
    /// Thread records the prompt's chips point at.
    records: Vec<Value>,
    /// The response the prompt replied to, and the route it was stashed on.
    reply: Option<Value>,
    reply_route: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    version: u32,
    entries: Vec<Entry>,
}

/// The stash, read once from disk.
pub(crate) struct Stash(Vec<Entry>);

impl Global for Stash {}

fn path() -> Option<PathBuf> {
    let dir = match std::env::var_os("T3CODE_GPUI_PREFS_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => dirs::config_dir()?.join("t3code-gpui"),
    };
    Some(dir.join("prompt-stash.json"))
}

pub(super) fn entries(cx: &mut App) -> &mut Vec<Entry> {
    if cx.try_global::<Stash>().is_none() {
        let entries = path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<File>(&bytes).ok())
            .map(|f| f.entries)
            .unwrap_or_default();
        cx.set_global(Stash(entries));
    }
    &mut cx.global_mut::<Stash>().0
}

/// Writes the stash, saying whether it reached the disk.
fn save(cx: &mut App) -> bool {
    let file = File {
        version: 2,
        entries: entries(cx).clone(),
    };
    let Some(path) = path() else { return false };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    serde_json::to_vec(&file)
        .ok()
        .is_some_and(|bytes| std::fs::write(path, bytes).is_ok())
}

pub(crate) fn count(cx: &App) -> usize {
    cx.try_global::<Stash>().map_or(0, |s| s.0.len())
}

/// `stashSnippet`: the prompt as plain text, collapsed, at most 90 characters.
fn snippet(entry: &Entry) -> String {
    let text = prompt::labeled_text(&entry.prompt);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !text.is_empty() {
        return if text.chars().count() > 90 {
            format!("{}…", text.chars().take(90).collect::<String>().trim_end())
        } else {
            text
        };
    }
    let images = entry.files.iter().filter(|f| f.data.is_some()).count();
    let files = entry.files.len() - images;
    let count = |source, n: usize| t_with(source, &[("count", &crate::i18n::number(n))]);
    match (images, files) {
        (0, 0) => t("(empty)"),
        (n, 0) => count("{count, plural, one {({count} image)} other {({count} images)}}", n),
        (0, n) => count("{count, plural, one {({count} file)} other {({count} files)}}", n),
        (i, f) => count("{count, plural, one {({count} attachment)} other {({count} attachments)}}", i + f),
    }
}

impl ComposerView {
    /// `composer.stash`: stash the draft, or with nothing to stash open the menu (or restore
    /// the only entry). An open question owns the composer, so the key only toggles the menu.
    pub(crate) fn stash_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_question(cx) {
            self.toggle_stash_menu(cx);
            return;
        }
        if self.project_selection_required(cx) {
            return;
        }
        let text = self.input.read(cx).value().to_string();
        let files = self.stashable_attachments();
        if text.trim().is_empty() && files.is_empty() {
            if entries(cx).len() == 1 {
                self.restore_stash(0, window, cx);
            } else {
                self.toggle_stash_menu(cx);
            }
            return;
        }
        if self
            .route_attachments()
            .iter()
            .any(|a| matches!(a.upload, super::attachments::Upload::Pending { .. }))
        {
            self.stores.notify_error(t("Wait for file uploads before stashing this prompt"), cx);
            return;
        }
        if self
            .route_attachments()
            .iter()
            .any(|a| matches!(a.upload, super::attachments::Upload::Failed(_)))
        {
            self.stores
                .notify_error(t("Attach dropped files again or remove them before stashing"), cx);
            return;
        }
        if entries(cx).len() >= MAX_ENTRIES {
            self.stores.toast(
                ToastKind::Warning,
                t("Stash is full"),
                Some(
                    t_with(
                        "The stash holds {max} prompts. Restore or delete one to make room; the composer was left as-is.",
                        &[("max", &crate::i18n::number(MAX_ENTRIES))],
                    )
                    .into(),
                ),
                Some(5),
                cx,
            );
            return;
        }
        let mut budget = IMAGE_BUDGET;
        let mut stashed = Vec::new();
        let mut dropped = Vec::new();
        for (name, path, bytes) in files {
            match (path, bytes) {
                (_, Some(bytes)) => {
                    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    if data.len() > budget {
                        dropped.push(name);
                    } else {
                        budget -= data.len();
                        stashed.push(StashFile { name, path: None, data: Some(data) });
                    }
                }
                (path, None) => stashed.push(StashFile { name, path, data: None }),
            }
        }
        // A trailing chip keeps its space, so a restored prompt can be typed after.
        let trimmed = text.trim();
        let prompt = if text.trim_end().len() < text.len() && trimmed.ends_with(')') {
            format!("{trimmed} ")
        } else {
            trimmed.to_owned()
        };
        let ids = prompt::context_ids(&prompt);
        let records = self
            .thread_contexts
            .get(&self.route_key)
            .map(|records| {
                records
                    .iter()
                    .filter(|r| {
                        r.get("contextId")
                            .and_then(Value::as_str)
                            .is_some_and(|id| ids.iter().any(|i| i == id))
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let reply = self.replies.get(&self.route_key).cloned();
        let entry = Entry {
            id: crate::client::new_id(),
            created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            prompt,
            files: stashed,
            dropped_image_names: dropped,
            records,
            reply_route: reply.is_some().then(|| self.route_key.clone()),
            reply,
        };
        entries(cx).insert(0, entry);
        let durable = save(cx);
        self.take_attachments(window, cx);
        self.clear_draft_context();
        self.clear_input(window, cx);
        self.stash_pulse += 1;
        if !durable {
            self.stores.toast(
                ToastKind::Warning,
                t("Stashed prompt will not survive a reload"),
                Some("The stash file could not be written, so this stash is kept in memory only for this session.".into()),
                Some(5),
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn toggle_stash_menu(&mut self, cx: &mut Context<Self>) {
        self.stash_menu = !self.stash_menu && self.menu.is_none();
        self.stash_highlight = 0;
        cx.notify();
    }

    /// Takes the entry back into the composer, after anything typed since.
    fn restore_stash(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= entries(cx).len() {
            return;
        }
        let entry = entries(cx).remove(index);
        self.stash_menu = false;
        if !save(cx) {
            self.stores.toast(
                ToastKind::Warning,
                t("Restored prompt may reappear in the stash"),
                Some("The stash file could not be updated, so this entry could still be there after a reload.".into()),
                Some(5),
                cx,
            );
        }
        let current = self.input.read(cx).value().to_string();
        let next = if current.trim().is_empty() {
            entry.prompt.clone()
        } else {
            format!("{}\n\n{}", current.trim_end(), entry.prompt)
        };
        let records = self.thread_contexts.entry(self.route_key.clone()).or_default();
        for record in entry.records {
            let id = record.get("contextId").cloned();
            if !records.iter().any(|r| r.get("contextId") == id.as_ref()) {
                records.push(record);
            }
        }
        // The reply comes back only where it was stashed, and only over no other reply.
        if let Some(reply) = entry.reply
            && entry.reply_route.as_deref() == Some(self.route_key.as_str())
            && !self.replies.contains_key(&self.route_key)
        {
            self.replies.insert(self.route_key.clone(), reply);
        }
        let files: Vec<super::attachments::Stashed> = entry
            .files
            .into_iter()
            .map(|f| {
                let bytes = f.data.and_then(|d| {
                    base64::engine::general_purpose::STANDARD
                        .decode(d)
                        .ok()
                        .map(Arc::<[u8]>::from)
                });
                (f.name, f.path, bytes)
            })
            .collect();
        let missing: Vec<String> = files
            .iter()
            .filter(|(_, path, bytes)| bytes.is_none() && path.as_ref().is_none_or(|p| !p.exists()))
            .map(|(name, ..)| name.clone())
            .collect();
        self.set_prompt(next, window, cx);
        self.restore_stashed(files, window, cx);
        let mut reasons = Vec::new();
        if !entry.dropped_image_names.is_empty() {
            reasons.push(t_with(
                "{names} exceeded the stash size limit when this prompt was saved.",
                &[("names", &entry.dropped_image_names.join(", "))],
            ));
        }
        if !missing.is_empty() {
            reasons.push(format!("{} could not be restored.", missing.join(", ")));
        }
        if !reasons.is_empty() {
            self.stores.toast(
                ToastKind::Warning,
                t("Some attachments were not restored"),
                Some(reasons.join(" ").into()),
                Some(5),
                cx,
            );
        }
        self.focus(window, cx);
        cx.notify();
    }

    fn delete_stash(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= entries(cx).len() {
            return;
        }
        entries(cx).remove(index);
        if !save(cx) {
            self.stores.toast(
                ToastKind::Warning,
                t("Stash entry may come back"),
                Some("The stash file could not be updated, so this prompt could reappear after a reload.".into()),
                Some(5),
                cx,
            );
        }
        let left = entries(cx).len();
        if left == 0 {
            self.stash_menu = false;
        }
        self.stash_highlight = self.stash_highlight.min(left.saturating_sub(1));
        cx.notify();
    }

    /// The open menu's keys: Escape closes, arrows move, Enter restores, Mod+Backspace deletes.
    pub(super) fn stash_menu_key(
        &mut self,
        key: &str,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.stash_menu || self.menu.is_some() {
            return false;
        }
        let count = entries(cx).len();
        match key {
            "escape" => {
                self.stash_menu = false;
                cx.notify();
            }
            "up" | "down" if count > 0 => {
                self.stash_highlight = if key == "down" {
                    (self.stash_highlight + 1) % count
                } else {
                    (self.stash_highlight + count - 1) % count
                };
                cx.notify();
            }
            "enter" if count > 0 => self.restore_stash(self.stash_highlight, window, cx),
            "backspace" if (modifiers.platform || modifiers.control) && count > 0 => {
                self.delete_stash(self.stash_highlight, cx)
            }
            _ => return false,
        }
        true
    }

    /// `ComposerStashBadge`: "Stash" and the count, tucked under the composer to the right of the
    /// notices; it brightens once after each stash.
    pub(super) fn render_stash_badge(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = count(cx);
        if count == 0 {
            return None;
        }
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let open = self.stash_menu;
        let muted = theme.muted_foreground;
        let foreground = theme.foreground;
        let primary = theme.primary;
        let hover = theme.foreground.opacity(0.05);
        let pulse = self.stash_pulse;
        let row = h_flex()
            .id("stash-badge")
            .min_h_6()
            .gap_1()
            .rounded(px(12.))
            .text_color(if open { foreground } else { muted })
            .when(!open, |r| {
                r.cursor_pointer()
                    .hover(move |r| r.bg(hover).text_color(foreground))
            })
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_stash_menu(cx)))
            .child(
                h_flex()
                    .size_6()
                    .flex_none()
                    .justify_center()
                    .child(lucide(Lucide::Bookmark).size(px(12.)).text_color(muted)),
            )
            .child(div().child(t_ctx("Stash", "noun, saved prompts set aside for later")))
            .child({
                let number = div()
                    .min_w_6()
                    .flex()
                    .justify_center()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(count.to_string());
                // One pulse per stash: the count holds the primary color, then snaps back.
                if pulse > 0 {
                    number
                        .with_animation(
                            ("stash-pulse", pulse as usize),
                            Animation::new(std::time::Duration::from_millis(1200)),
                            move |d, delta| d.text_color(if delta < 1. { primary } else { muted }),
                        )
                        .into_any_element()
                } else {
                    number.into_any_element()
                }
            });
        Some(
            v_flex()
                .flex_none()
                .ml_auto()
                .px(px(3.))
                .pt(px(4.))
                .pb(px(5. + OVERLAP))
                .rounded_t(px(16.))
                .border_1()
                .border_color(extra.composer_outline)
                .tw_xs()
                .map(|s| super::super::popup::composer_glass(s, cx))
                .when(!theme.is_dark(), |s| s.shadow_xs())
                .child(row)
                .into_any_element(),
        )
    }

    /// `ComposerStashMenu`, in the command menu's place above the composer.
    pub(super) fn render_stash_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.stash_menu || self.menu.is_some() {
            return None;
        }
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let muted = theme.muted_foreground;
        let list: Vec<Entry> = cx.try_global::<Stash>().map(|s| s.0.clone()).unwrap_or_default();
        let now = chrono::Utc::now();
        let header = h_flex()
            .id("stash-close")
            .min_h_6()
            .gap_1()
            .rounded(px(12.))
            .cursor_pointer()
            .tooltip(tip(t("Close stash")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.stash_menu = false;
                cx.notify();
            }))
            .child(
                h_flex()
                    .size_6()
                    .flex_none()
                    .justify_center()
                    .child(lucide(Lucide::Bookmark).size(px(12.)).text_color(muted)),
            )
            .child(div().flex_1().text_color(muted).child(t_ctx("Stash", "noun, saved prompts set aside for later")))
            .child(
                div()
                    .min_w_6()
                    .flex()
                    .justify_center()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(list.len().to_string()),
            )
            .child(
                h_flex()
                    .size_6()
                    .justify_center()
                    .child(lucide(Lucide::ChevronDown).size(px(14.)).text_color(muted)),
            );
        let body = if list.is_empty() {
            let shortcut = if cfg!(target_os = "macos") { "⌘S" } else { "Ctrl+S" };
            div()
                .px_2()
                .py_1()
                .text_color(muted)
                .child(format!(
                    "{} {}",
                    t_jsx("Nothing stashed yet."),
                    crate::i18n::t_text("Press {1} with a prompt in the composer to stash it.", &[shortcut], None)
                ))
                .into_any_element()
        } else {
            let accent = theme.accent;
            let rows = list.iter().enumerate().map(|(index, entry)| {
                let highlighted = index == self.stash_highlight;
                let images = entry.files.iter().filter(|f| f.data.is_some()).count();
                let files = entry.files.len() - images;
                let dropped = entry.dropped_image_names.len();
                h_flex()
                    .id(SharedString::from(format!("stash-{}", entry.id)))
                    .min_h_5()
                    .gap_1()
                    .rounded(px(4.))
                    .when(highlighted, |r| r.bg(accent).text_color(theme.accent_foreground))
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.stash_highlight != index {
                            this.stash_highlight = index;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.restore_stash(index, window, cx)))
                    .child(
                        h_flex()
                            .size_6()
                            .flex_none()
                            .justify_center()
                            .child(lucide(Lucide::FileText).size(px(12.)).text_color(muted)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.foreground.opacity(0.8))
                            .child(snippet(entry)),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_1()
                            .when(dropped > 0, |h| {
                                h.child(div().text_color(extra.warning_foreground).child(t_with(
                                    "{count, plural, one {{count} image dropped} other {{count} images dropped}}",
                                    &[("count", &crate::i18n::number(dropped))],
                                )))
                            })
                            .when(files + images > 0, |h| {
                                h.child(
                                    h_flex()
                                        .gap_1()
                                        .text_color(muted)
                                        .child(lucide(Lucide::File).size(px(12.)).text_color(muted))
                                        .child((files + images).to_string()),
                                )
                            })
                            .child(
                                div()
                                    .text_color(muted)
                                    .child(crate::model::shell::relative_time(&entry.created_at, now)),
                            )
                            .child(
                                icon_button(
                                    SharedString::from(format!("stash-delete-{}", entry.id)),
                                    Lucide::X,
                                    24.,
                                    14.,
                                    cx,
                                )
                                .tooltip(tip(t("Delete stashed prompt")))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete_stash(index, cx)
                                })),
                            ),
                    )
                    .into_any_element()
            });
            v_flex()
                .id("stash-list")
                .max_h(px(LIST_MAX_HEIGHT))
                .overflow_y_scroll()
                .gap(px(1.))
                .children(rows)
                .into_any_element()
        };
        let surface = v_flex()
            .id("stash-menu")
            .occlude()
            .mx(px(22.))
            .mb(px(-OVERLAP))
            .px(px(3.))
            .pt_1()
            .pb(px(4. + OVERLAP))
            .rounded_t(px(16.))
            .border_1()
            .border_color(extra.composer_outline)
            .tw_xs()
            .map(|s| super::super::popup::composer_glass(s, cx))
            .when(!theme.is_dark(), |s| s.shadow_xs())
            .text_color(theme.foreground)
            .child(header)
            .child(body);
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_full()
                .child(surface)
                .into_any_element(),
        )
    }
}
