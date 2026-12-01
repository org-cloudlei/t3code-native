//! `InlineAudioPreview`: an audio file in chat markdown as a file chip that plays in place, its
//! progress filling the chip, the time beside the name. A sound loads when its chip first draws;
//! chips repaint only while one plays.

use crate::i18n::t_with;
use super::store::Source;
use crate::ui::composer::chip::{accent, file_accent, ink};
use crate::ui::right_panel::preview::audio::{Player, Report};
use crate::ui::right_panel::preview::fetch;
use crate::ui::widgets::{lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const MAX_AUDIO: u64 = 256 * 1024 * 1024;

/// Previews the chip's file in the panel.
pub type OpenFile = Rc<dyn Fn(&mut App)>;

enum Sound {
    Loading,
    Failed,
    Ready(Player),
}

#[derive(Default)]
struct Sounds {
    sounds: HashMap<Source, Sound>,
    /// Views that drew a chip, repainted when a sound changes.
    views: HashSet<EntityId>,
    ticker: Option<Task<()>>,
    _reports: Vec<Task<()>>,
}

struct Global_(Entity<Sounds>);

impl Global for Global_ {}

fn store(cx: &mut App) -> Entity<Sounds> {
    if let Some(global) = cx.try_global::<Global_>() {
        return global.0.clone();
    }
    let store = cx.new(|_| Sounds::default());
    cx.set_global(Global_(store.clone()));
    store
}

impl Sounds {
    fn repaint(&self, cx: &mut Context<Self>) {
        for view in &self.views {
            App::notify(cx, *view);
        }
    }

    fn load(&mut self, source: Source, cx: &mut Context<Self>) {
        self.sounds.insert(source.clone(), Sound::Loading);
        let reply = match &source {
            Source::Asset(resource) => match serde_json::from_str(resource) {
                Ok(resource) => fetch::bytes(resource, MAX_AUDIO, cx),
                Err(_) => {
                    self.sounds.insert(source, Sound::Failed);
                    return;
                }
            },
            Source::Url(url) => fetch::web_bytes(url.clone(), MAX_AUDIO, cx),
        };
        let task = cx.spawn(async move |this, cx| {
            let opened = match reply.recv().await {
                Ok(Ok(bytes)) => cx.background_executor().spawn(async move { Player::open(bytes) }).await.ok(),
                _ => None,
            };
            let events = this
                .update(cx, |this, cx| {
                    let events = match opened {
                        Some((player, events)) => {
                            this.sounds.insert(source.clone(), Sound::Ready(player));
                            Some(events)
                        }
                        None => {
                            this.sounds.insert(source.clone(), Sound::Failed);
                            None
                        }
                    };
                    this.repaint(cx);
                    events
                })
                .ok()
                .flatten();
            let Some(events) = events else { return };
            while let Ok(report) = events.recv().await {
                let alive = this
                    .update(cx, |this, cx| {
                        match report {
                            Report::Ended => {
                                if let Some(Sound::Ready(player)) = this.sounds.get_mut(&source) {
                                    player.ended();
                                }
                            }
                            Report::Failed => {
                                this.sounds.insert(source.clone(), Sound::Failed);
                            }
                        }
                        this.sync_ticker(cx);
                        this.repaint(cx);
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        });
        self._reports.push(task);
    }

    fn toggle(&mut self, source: &Source, cx: &mut Context<Self>) {
        match self.sounds.get_mut(source) {
            Some(Sound::Ready(player)) => player.toggle(),
            Some(Sound::Failed) => self.load(source.clone(), cx),
            _ => return,
        }
        self.sync_ticker(cx);
        self.repaint(cx);
    }

    /// The `timeupdate` ticks run only while something plays.
    fn sync_ticker(&mut self, cx: &mut Context<Self>) {
        let playing = self
            .sounds
            .values()
            .any(|sound| matches!(sound, Sound::Ready(player) if player.playing()));
        if !playing {
            self.ticker = None;
        } else if self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                    if this.update(cx, |this, cx| this.repaint(cx)).is_err() {
                        return;
                    }
                }
            }));
        }
    }
}

/// `middleTruncateAttachmentName` at its 36 characters: the start, an ellipsis, the last 14.
fn middle_truncate(name: &str) -> String {
    const MAX: usize = 36;
    let characters: Vec<char> = name.chars().collect();
    if characters.len() <= MAX {
        return name.to_owned();
    }
    let available = MAX - 1;
    let suffix = (available - 1).min(if available >= 18 { 14 } else { available.div_ceil(2) });
    let prefix = available - suffix;
    let head: String = characters[..prefix].iter().collect();
    let tail: String = characters[characters.len() - suffix..].iter().collect();
    format!("{head}…{tail}")
}

/// `audioTime`.
fn time(seconds: f64) -> String {
    crate::ui::right_panel::preview::audio::audio_time(seconds)
}

/// `filePreviewKind(file) === "audio"`: an audio type, or a generic type on an audio name.
fn is_audio(name: &str, mime: &str) -> bool {
    let mime = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let generic = mime.is_empty()
        || matches!(mime.as_str(), "application/octet-stream" | "binary/octet-stream" | "text/plain");
    mime.starts_with("audio/")
        || (generic && crate::model::file_preview::kind(name) == crate::model::file_preview::Kind::Audio)
}

/// A sent message's `userAudio`: its downloadable file attachments that play as audio, by id,
/// name and type.
pub fn of_message(item: &serde_json::Value) -> Vec<(String, String, String)> {
    use serde_json::Value;
    let Some(attachments) = item.get("attachments").and_then(Value::as_array) else {
        return Vec::new();
    };
    attachments
        .iter()
        .filter_map(|attachment| {
            let text = |key: &str| attachment.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
            let (id, name, mime) = (text("id"), text("name"), text("mimeType"));
            (text("type") == "file"
                && attachment.get("downloadable") != Some(&Value::Bool(false))
                && !id.is_empty()
                && is_audio(&name, &mime))
            .then_some((id, name, mime))
        })
        .collect()
}

/// `TimelineUserMessageRow`'s audio: a chip per sound (`flex max-w-full flex-col gap-1`, with
/// `mb-2` above the message's words), or bubble-shaped chips when the message is only sound.
pub fn message_audio(item: &serde_json::Value, alone: bool, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let files = of_message(item);
    if files.is_empty() {
        return None;
    }
    let chips: Vec<AnyElement> = files
        .into_iter()
        .map(|(id, name, mime)| {
            let source = Source::asset(serde_json::json!({
                "_tag": "attachment",
                "attachmentId": id,
                "fileName": name,
                "mimeType": mime,
                "disposition": "inline",
            }));
            let chip = chip_shaped(&name, source, None, alone, window, cx);
            if alone {
                div()
                    .w(px(256.))
                    .rounded(px(16.))
                    .bg(crate::theme::extra(cx).message_surface)
                    .px_3()
                    .py_2()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .child(chip)
                    .into_any_element()
            } else {
                chip
            }
        })
        .collect();
    Some(
        div()
            .flex()
            .flex_col()
            .max_w_full()
            .gap_1()
            .when(!alone, |d| d.mb_2())
            .children(chips)
            .into_any_element(),
    )
}

/// The chip for `source`; `open` previews the file in the panel, when it is a workspace file.
pub fn chip(name: &str, source: Source, open: Option<OpenFile>, window: &mut Window, cx: &mut App) -> AnyElement {
    chip_shaped(name, source, open, false, window, cx)
}

/// The chip inline or as its `bubble` shape, whose name fills the row (`gap-2`, `flex-1`).
fn chip_shaped(
    name: &str,
    source: Source,
    open: Option<OpenFile>,
    bubble: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let store = store(cx);
    let view = window.current_view();
    let state = store.read(cx).sounds.get(&source).map(|sound| match sound {
        Sound::Loading => None,
        Sound::Failed => Some(Err(())),
        Sound::Ready(player) => Some(Ok((player.playing(), player.elapsed().as_secs_f64(), player.total.map(|t| t.as_secs_f64())))),
    });
    {
        let store = store.clone();
        let source = source.clone();
        let missing = state.is_none();
        window.defer(cx, move |_, cx| {
            store.update(cx, |this, cx| {
                this.views.insert(view);
                if missing && !this.sounds.contains_key(&source) {
                    this.load(source, cx);
                }
            })
        });
    }
    let failed = matches!(state, Some(Some(Err(()))));
    let ready = match state {
        Some(Some(Ok(ready))) => Some(ready),
        _ => None,
    };
    let kind = file_accent(name);
    let size = 14.;
    let color = if failed { cx.theme().danger } else { ink(kind, cx) };
    let fill = accent(kind, cx).opacity(0.17);
    let (icon, label) = match (failed, ready) {
        (true, _) if open.is_some() => (Lucide::TriangleAlert, t_with("Audio unavailable. Open {name}", &[("name", name)])),
        (true, _) => (Lucide::TriangleAlert, t_with("Audio unavailable. Retry {name}", &[("name", name)])),
        (false, None) => (Lucide::LoaderCircle, t_with("Loading {name}", &[("name", name)])),
        (false, Some((true, ..))) => (Lucide::Pause, t_with("Pause {name}", &[("name", name)])),
        (false, Some((false, ..))) => (Lucide::Play, t_with("Play {name}", &[("name", name)])),
    };
    let progress = ready.map_or(0., |(_, elapsed, total)| match total {
        Some(total) if total > 0. => (elapsed / total).min(1.) as f32,
        _ => 0.,
    });
    let clock = if failed {
        crate::i18n::t("Unavailable")
    } else {
        match ready {
            None => "...".to_owned(),
            Some((playing, elapsed, Some(total))) if total > 0. => {
                if elapsed > 0. || playing {
                    format!("{} / {}", time(elapsed), time(total))
                } else {
                    time(total)
                }
            }
            Some((_, elapsed, _)) => time(elapsed),
        }
    };
    let action_store = store.clone();
    let action_source = source.clone();
    let action_open = open.clone();
    let hover = fill;
    let name_label = middle_truncate(name);
    div()
        .id(SharedString::from(format!("audio-chip-{source:?}")))
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .max_w_full()
        .when(bubble, |d| d.w_full())
        .gap(px(if bubble { 8. } else { (size * 0.2f32).floor() }))
        .rounded(px(2.))
        .overflow_hidden()
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .tooltip(tip(if failed {
            crate::i18n::t("Audio unavailable. Open the file or retry playback.")
        } else {
            name.to_owned()
        }))
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(relative(progress))
                .bg(fill),
        )
        .child(
            div()
                .id("audio-chip-action")
                .debug_selector(move || label.clone())
                .size(px(size))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(2.))
                .when(ready.is_some() || failed, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
                .child(lucide(icon).size(px(size * 0.85)).text_color(color))
                .on_click(move |_, _, cx| {
                    if failed && let Some(open) = &action_open {
                        open(cx);
                        return;
                    }
                    action_store.update(cx, |this, cx| this.toggle(&action_source, cx));
                }),
        )
        .child(
            div()
                .id("audio-chip-label")
                .min_w_0()
                .map(|d| if bubble { d.flex_1() } else { d.max_w(px(288.)) })
                .truncate()
                .when_some(open, |d, open| d.cursor_pointer().on_click(move |_, _, cx| open(cx)))
                .child(name_label),
        )
        .child(div().flex_none().text_size(px(10.)).line_height(px(14.)).child(clock))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::middle_truncate;

    #[test]
    fn sent_audio_is_the_playable_files() {
        let item = serde_json::json!({"attachments": [
            {"type": "file", "id": "a", "name": "memo.m4a", "mimeType": "audio/mp4"},
            {"type": "file", "id": "b", "name": "take.mp3", "mimeType": "application/octet-stream"},
            {"type": "file", "id": "c", "name": "notes.txt", "mimeType": "text/plain"},
            {"type": "file", "id": "d", "name": "gone.wav", "mimeType": "audio/wav", "downloadable": false},
            {"type": "image", "id": "e", "name": "a.png", "mimeType": "image/png"},
        ]});
        let ids: Vec<String> = super::of_message(&item).into_iter().map(|(id, ..)| id).collect();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn long_names_keep_their_start_and_extension() {
        assert_eq!(middle_truncate("voice.m4a"), "voice.m4a");
        assert_eq!(
            middle_truncate("a-very-long-recording-name-from-the-meeting-room.mp3"),
            "a-very-long-recording…eting-room.mp3"
        );
    }
}
