//! The device preference pages: General, Chat, Diffs & pull requests, Keybindings,
//! Voice and SnapShots (`SettingsPanels.tsx`, `ThemeSettings.tsx`, `KeybindingsSettings.tsx`,
//! `VoiceSettingsPanel.tsx`, `SnapShotSettings.tsx`).

use super::kit::{self, Row, choice};
use super::{SettingsView, client_default, set_client};
use crate::prefs::Prefs;
use crate::theme;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// `SUPPORTED_LOCALES` with their `nativeLanguageName`s.
const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("fr", "Français"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("pl", "Polski"),
    ("pt-BR", "Português (Brasil)"),
    ("ru", "Русский"),
    ("sv", "Svenska"),
    ("zh", "中文（简体）"),
];

impl SettingsView {
    fn pref_toggle(
        &self,
        id: &'static str,
        title: &'static str,
        description: &'static str,
        read: fn(&Prefs) -> bool,
        write: fn(&mut Prefs, bool),
        cx: &App,
    ) -> Row {
        let prefs = &self.stores.prefs.read(cx).prefs;
        let checked = read(prefs);
        let default = read(&Prefs::default());
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        kit::row(id, title)
            .desc(description)
            .reset(checked != default, move |_, cx| {
                reset
                    .prefs
                    .update(cx, |store, cx| store.update(|p| write(p, default), cx))
            })
            .control(kit::switch(
                id,
                checked,
                true,
                move |checked, _, cx| {
                    toggle
                        .prefs
                        .update(cx, |store, cx| store.update(|p| write(p, checked), cx))
                },
                cx,
            ))
    }

    pub(super) fn render_general(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let grouping = self.client("sidebarProjectGroupingMode", cx);
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        let project_grouping = kit::row("project-grouping", "Project grouping")
            .desc("Combine matching repositories across environments.")
            .reset(
                grouping != client_default("sidebarProjectGroupingMode"),
                move |_, cx| {
                    set_client(
                        &reset,
                        "sidebarProjectGroupingMode",
                        client_default("sidebarProjectGroupingMode"),
                        cx,
                    )
                },
            )
            .control(kit::switch(
                "project-grouping",
                grouping != json!("separate"),
                true,
                move |checked, _, cx| {
                    let mode = if checked { "repository" } else { "separate" };
                    set_client(&toggle, "sidebarProjectGroupingMode", json!(mode), cx)
                },
                cx,
            ));
        let language = self.client("language", cx);
        let mut languages = vec![choice("system", "System default")];
        languages.extend(LANGUAGES.iter().map(|(id, name)| choice(*id, *name)));
        vec![
            kit::section("Notifications")
                .child(self.client_choice(
                    "thread-notifications",
                    "Thread notifications",
                    "System alerts when a thread finishes, fails, or needs input or approval. Applies to this device while T3 Code is open.",
                    "notificationMode",
                    vec![
                        choice("off", "Off"),
                        choice("notifications", "Notifications only"),
                        choice("sound", "Sound only"),
                        choice("notifications-and-sound", "Notifications with sound"),
                    ],
                    cx,
                ).control_width(224.))
                .child(self.client_toggle(
                    "in-app-notifications",
                    "In-app notifications",
                    "Show a toast when another thread finishes, fails, or needs input or approval while this app has focus.",
                    "inAppNotificationsEnabled",
                    cx,
                ))
                .into_any_element(),
            kit::section("Sidebar")
                .child(project_grouping)
                .child(self.client_choice(
                    "project-order",
                    "Project order",
                    "Order of projects in the sidebar project picker and command palette.",
                    "sidebarProjectSortOrder",
                    vec![
                        choice("updated_at", "Last user message"),
                        choice("created_at", "Created at"),
                        choice("manual", "Manual"),
                    ],
                    cx,
                ).control_width(176.))
                .child(self.pref_toggle(
                    "working-shelf",
                    "Working section",
                    "Fold working and monitoring threads into a Working section. They return to the top of the inbox when they need you. The boring sidebar in Labs has no Working section.",
                    |p| p.working_shelf,
                    |p, v| p.working_shelf = v,
                    cx,
                ))
                .into_any_element(),
            kit::section("Confirmations")
                .child(self.pref_toggle(
                    "unpin-confirmation",
                    "Unpin confirmation",
                    "Ask before unpinning a thread from the pinned section.",
                    |p| p.confirm_thread_unpin,
                    |p, v| p.confirm_thread_unpin = v,
                    cx,
                ))
                .child(self.pref_toggle(
                    "archive-confirmation",
                    "Archive confirmation",
                    "Require a second click on the inline archive action before a thread is archived.",
                    |p| p.confirm_thread_archive,
                    |p, v| p.confirm_thread_archive = v,
                    cx,
                ))
                .child(self.pref_toggle(
                    "delete-confirmation",
                    "Delete confirmation",
                    "Ask before deleting a thread and its chat history.",
                    |p| p.confirm_thread_delete,
                    |p, v| p.confirm_thread_delete = v,
                    cx,
                ))
                .child(self.client_toggle(
                    "terminal-close-confirmation",
                    "Terminal close confirmation",
                    "Ask before closing terminals and stopping their running processes.",
                    "confirmTerminalClose",
                    cx,
                ))
                .into_any_element(),
            kit::section("Display")
                .child(self.client_choice(
                    "language",
                    "Language",
                    "System default follows your browser or OS language.",
                    "language",
                    languages,
                    cx,
                ).control_label(if LANGUAGES.iter().any(|(id, _)| language == json!(id)) {
                    None
                } else {
                    Some("System default")
                }))
                .child(self.client_choice(
                    "time-format",
                    "Time format",
                    "System default follows your browser or OS clock preference.",
                    "timestampFormat",
                    vec![
                        choice("locale", "System default"),
                        choice("12-hour", "12-hour"),
                        choice("24-hour", "24-hour"),
                    ],
                    cx,
                ))
                .into_any_element(),
        ]
    }

    pub(super) fn render_chat(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let modifier = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        let send = self.client("sendShortcut", cx);
        let follow_up = match send.as_str() {
            Some("mod-enter-multiline") => format!(
                "Queue follow-ups while the agent runs or steer the current run. Press {modifier} + Enter for single-line prompts or {modifier} + Shift + Enter for multiline prompts to do the opposite for one message."
            ),
            Some("mod-enter") => format!(
                "Queue follow-ups while the agent runs or steer the current run. Press {modifier} + Shift + Enter to do the opposite for one message."
            ),
            _ => format!(
                "Queue follow-ups while the agent runs or steer the current run. Press {modifier} + Enter to do the opposite for one message."
            ),
        };
        let behavior = self.stores.prefs.read(cx).prefs.follow_up_behavior.clone();
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        let follow_up_row = kit::row("follow-up-behavior", "Follow-up behavior")
            .desc(follow_up)
            .reset(
                behavior != Prefs::default().follow_up_behavior,
                move |_, cx| {
                    reset.prefs.update(cx, |store, cx| {
                        store.update(
                            |p| p.follow_up_behavior = Prefs::default().follow_up_behavior,
                            cx,
                        )
                    })
                },
            )
            .control(
                kit::select(
                    "follow-up-behavior",
                    vec![choice("queue", "Queue"), choice("steer", "Steer")],
                    behavior,
                    move |value, _, cx| {
                        pick.prefs.update(cx, |store, cx| {
                            store.update(|p| p.follow_up_behavior = value.to_string(), cx)
                        })
                    },
                )
                .auto_width(),
            );
        let side_target = if self.client("sideThreadOpenTarget", cx) == json!("main") {
            format!(
                "Where a click opens a subagent, a side chat, or a thread on a linked environment. {modifier}-click or middle-click opens it in the side panel instead."
            )
        } else {
            format!(
                "Where a click opens a subagent, a side chat, or a thread on a linked environment. {modifier}-click or middle-click opens it in the main view instead."
            )
        };
        let skills = self
            .client_toggle(
                "skills-in-slash-menu",
                "Show skills in slash menu",
                "Also include skills in the / command menu. Skills always appear when you type $.",
                "showSkillsInSlashMenu",
                cx,
            )
            .into_any_element();
        let send_row = self
            .client_choice(
                "send-shortcut",
                "Send shortcut",
                "Choose when Enter sends a prompt or inserts a new line",
                "sendShortcut",
                vec![
                    choice("enter", "Enter"),
                    choice(
                        "mod-enter-multiline",
                        format!("{modifier} + Enter for multiline prompts"),
                    ),
                    choice("mod-enter", format!("{modifier} + Enter always")),
                ],
                cx,
            )
            .select_check()
            .control_auto_width();
        vec![
            kit::section("Composer")
                .child(self.client_toggle(
                    "composer-rich-text",
                    "Rich text composer",
                    "Show formatted Markdown as you type.",
                    "composerRichTextEnabled",
                    cx,
                ))
                .child(send_row)
                .child(self.fold("chat-composer", vec![skills], cx))
                .into_any_element(),
            kit::section("Follow-ups").child(follow_up_row).into_any_element(),
            kit::section("Subagents and side chats")
                .child(self.client_choice(
                    "side-thread-open-target",
                    "Open subagents and side chats in",
                    side_target,
                    "sideThreadOpenTarget",
                    vec![choice("panel", "Side panel"), choice("main", "Main view")],
                    cx,
                ).control_auto_width())
                .into_any_element(),
            kit::section("Activity")
                .child(self.client_choice(
                    "tool-call-visibility",
                    "Tool calls in chat",
                    "Hide the commands, edits, and searches agents run. Hide successful keeps failures. Zen shows only final answers. Approvals, questions, and errors always show.",
                    "toolCallVisibility",
                    vec![
                        choice("showAll", "Show all"),
                        choice("hideSuccessful", "Hide successful"),
                        choice("hideAll", "Hide all"),
                        choice("zen", "Zen"),
                    ],
                    cx,
                ))
                .into_any_element(),
            kit::section("Screen reader")
                .child(self.client_choice(
                    "screen-reader-announcements",
                    "Screen reader announcements",
                    "What a screen reader hears from the open thread: a turn starting, needing you, and ending. Status and messages adds what the agent writes before its last message. Everything adds each step.",
                    "screenReaderAnnouncements",
                    vec![
                        choice("status", "Status only"),
                        choice("messages", "Status and messages"),
                        choice("everything", "Everything"),
                    ],
                    cx,
                ).control_width(192.))
                .child(self.client_toggle(
                    "screen-reader-window-title",
                    "Screen reader window title",
                    "Start the window title with the thread's status, like Needs approval, and its name, so screen readers read them first when you switch apps. Taskbars, shared screens, and time trackers see it too.",
                    "screenReaderWindowTitle",
                    cx,
                ))
                .into_any_element(),
        ]
    }

    pub(super) fn render_diffs(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let collapsed = self.client("diffFilesCollapsed", cx) == json!(true);
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        let file_state = kit::row("default-diff-file-state", "Default diff file state")
            .desc("Start with files expanded or collapsed when opening diffs or a pull request's Code tab.")
            .reset(!collapsed, move |_, cx| {
                set_client(&reset, "diffFilesCollapsed", json!(true), cx)
            })
            .control(kit::select(
                "default-diff-file-state",
                vec![choice("expanded", "Expanded"), choice("collapsed", "Collapsed")],
                if collapsed { "collapsed" } else { "expanded" },
                move |value, _, cx| {
                    set_client(&pick, "diffFilesCollapsed", json!(value.as_ref() == "collapsed"), cx)
                },
            ));
        let blue_orange = self.client("diffColorScheme", cx) == json!("blue-orange");
        let (deletion, addition) = if blue_orange {
            (rgb(0xff8904), rgb(0x2b7fff))
        } else {
            (rgb(0xfb2c36), rgb(0x00c950))
        };
        let dot = |color: Rgba| div().size(px(8.)).rounded_full().bg(color);
        let dots = h_flex()
            .flex_none()
            .gap_1()
            .when(blue_orange, |d| d.flex_row_reverse())
            .child(dot(deletion))
            .child(dot(addition));
        let colors = self
            .client_choice(
                "diff-color-scheme",
                "Diff colors",
                "Choose colors for additions and deletions, including change counts.",
                "diffColorScheme",
                vec![
                    choice("red-green", "Red & green (default)"),
                    choice("blue-orange", "Blue & orange"),
                ],
                cx,
            )
            .control_leading(dots)
            .control_label(Some(if blue_orange {
                "Blue & orange"
            } else {
                "Red & green"
            }));
        vec![
            kit::section("Diffs")
                .child(self.client_choice(
                    "diff-layout",
                    "Diff layout",
                    "Show diffs stacked or side by side. The toggle in the diff toolbar changes this too.",
                    "diffLayout",
                    vec![choice("stacked", "Stacked"), choice("split", "Side by side")],
                    cx,
                ))
                .child(self.client_toggle(
                    "hide-whitespace-changes",
                    "Hide whitespace changes",
                    "Set whether the diff panel ignores whitespace-only edits by default.",
                    "diffIgnoreWhitespace",
                    cx,
                ))
                .child(file_state)
                .child(colors)
                .into_any_element(),
            kit::section("Pull requests")
                .child(self.client_toggle(
                    "proactive-panels",
                    "Open pull requests and changes panels proactively",
                    "Open linked pull requests first. Otherwise, open Changes for edits to at least 3 files or 50 lines.",
                    "proactivePanelsEnabled",
                    cx,
                ))
                .child(self.client_toggle(
                    "pull-request-links-open-in-app",
                    "Open pull requests in T3 Code",
                    "Clicking a pull request link opens it in T3 Code. Turn off to open pull request links like any other link, on your git host.",
                    "pullRequestLinksOpenInApp",
                    cx,
                ))
                .into_any_element(),
        ]
    }

    /// `KeybindingsSettingsPanel` (`settings/keybindings.rs`).
    pub(super) fn render_keybindings(&mut self, _: &mut Context<Self>) -> Vec<AnyElement> {
        vec![self.keybindings.clone().into_any_element()]
    }

    pub(super) fn render_voice(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let no_audio = "Microphone access is not available in the native desktop client yet.";
        let saved = self.client("voiceMicrophones", cx);
        let mut microphones: Vec<String> = saved
            .as_array()
            .map(|list| {
                list.iter()
                    .map(|m| match m.get("kind").and_then(Value::as_str) {
                        Some("device") => m
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or("Saved microphone")
                            .to_owned(),
                        _ => "System default".to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !microphones.iter().any(|m| m == "System default") {
            microphones.insert(0, "System default".to_owned());
        }
        let count = microphones.len();
        let list = v_flex()
            .mt_3()
            .mb_2()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .children(microphones.into_iter().enumerate().map(|(index, name)| {
                let arrow = |icon: Lucide, enabled: bool| {
                    div()
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .text_color(theme.muted_foreground)
                        .when(!enabled, |d| d.opacity(0.64))
                        .child(lucide(icon).size(px(14.)))
                };
                h_flex()
                    .h(px(36.))
                    .pl_3()
                    .pr_2()
                    .gap_2()
                    .when(index > 0, |d| d.border_t_1().border_color(theme.border))
                    .child(
                        div()
                            .w(px(16.))
                            .text_center()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child((index + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .tw_sm()
                            .text_color(theme.foreground)
                            .child(name),
                    )
                    .child(
                        lucide(Lucide::GripVertical)
                            .size(px(14.))
                            .text_color(theme.muted_foreground.opacity(0.7)),
                    )
                    .child(
                        h_flex()
                            .gap_0p5()
                            .child(arrow(Lucide::ArrowUp, index > 0))
                            .child(arrow(Lucide::ArrowDown, index + 1 < count))
                            .child(div().size(px(24.))),
                    )
            }));
        let microphone = kit::row("voice-microphone", "Microphone")
            .desc("Voice input uses the first connected microphone in this list.")
            .control(
                div()
                    .opacity(0.64)
                    .child(kit::outline_icon_button(
                        "refresh-microphones",
                        Lucide::RefreshCw,
                        16.,
                        None,
                        cx,
                    ))
                    .id("refresh-microphones-tip")
                    .tooltip(tip(no_audio)),
            )
            .child(list);
        let record = kit::row("microphone-test", "Test microphone")
            .desc("Record ten seconds and play it back. The audio stays on this device.")
            .control(
                kit::outline_button("record-microphone", Some(Lucide::Mic), "Record", false, cx)
                    .tooltip(tip(no_audio)),
            );
        let mode = self.client("voiceShortcutMode", cx);
        let hint = match mode.as_str() {
            Some("hold") => "Record while held",
            Some("toggle") => "Tap to start, tap to stop",
            _ => "Tap to toggle, hold to talk",
        };
        let shortcut = self.client_choice(
            "dictation-shortcut-mode",
            "Dictation shortcut",
            format!("{hint}."),
            "voiceShortcutMode",
            vec![
                choice("auto", "Auto").hint("Tap to toggle, hold to talk"),
                choice("hold", "Hold").hint("Record while held"),
                choice("toggle", "Toggle").hint("Tap to start, tap to stop"),
            ],
            cx,
        );
        let destination = kit::row("voice-transcription-destination", "Transcribe with")
            .desc("Where your speech is turned into text.")
            .control(
                div()
                    .id("transcribe-with")
                    .tooltip(tip(
                        "Dictation is not available in the native desktop client yet.",
                    ))
                    .child(
                        kit::select(
                            "transcribe-with",
                            vec![choice("off", "Off")],
                            "off",
                            |_, _, _| {},
                        )
                        .leading(
                            lucide(Lucide::MicOff)
                                .size(px(16.))
                                .text_color(theme.muted_foreground),
                        )
                        .enabled(false),
                    ),
            );
        vec![
            kit::section("Input")
                .child(microphone)
                .child(record)
                .child(shortcut)
                .into_any_element(),
            kit::section("Transcription")
                .child(destination)
                .child(self.client_toggle(
                    "speech-silence-filtering",
                    "Silence filtering",
                    "Skip silence and background noise before transcribing.",
                    "speechSilenceFiltering",
                    cx,
                ))
                .child(self.client_toggle(
                    "remove-filler-words",
                    "Remove filler words",
                    "Drop “um” and “uh” from transcripts.",
                    "speechRemoveFillerWords",
                    cx,
                ))
                .into_any_element(),
        ]
    }

    /// `SnapShotSettings` without a capture backend: `SettingsUnavailableGroup`'s notice over the
    /// switch, as the web shows it where the desktop bridge offers no snapshots.
    pub(super) fn render_snapshots(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let enabled = self.client("snapShotEnabled", cx) == json!(true);
        let notice = h_flex()
            .items_start()
            .gap_2()
            .px_4()
            .py_2()
            .tw_xs()
            .line_height(px(19.5))
            .text_color(theme.muted_foreground)
            .child(
                lucide(Lucide::Info)
                    .size(px(14.))
                    .mt(px(2.))
                    .flex_none()
                    .text_color(extra.warning),
            )
            .child(div().child("SnapShots are not available in the native desktop client yet."));
        let row = kit::row("snap-shot-enabled", div().opacity(0.64).child("SnapShots"))
            .desc(div().opacity(0.64).child("Capture a window and attach it to your current draft."))
            .control(
                h_flex()
                    .gap_2()
                    .when(enabled, |d| {
                        d.child(kit::outline_button_xs("snap-shot-setup", None, "Continue setup", false, cx))
                    })
                    .child(kit::switch("snap-shot-enabled", enabled, false, |_, _, _| {}, cx)),
            );
        vec![
            kit::section("SnapShots")
                .child(
                    v_flex()
                        .py_1p5()
                        .bg(theme.muted.opacity(0.2))
                        .child(notice)
                        .child(row),
                )
                .into_any_element(),
        ]
    }
}
