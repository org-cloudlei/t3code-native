//! About's update track (`AboutVersionSection` in `SettingsPanels.tsx`,
//! `UpdateTrackSwitchDialog.tsx`): picking Stable or Nightly looks up the track's latest release
//! in the environment's npm registry (`server.getNpmRelease`), then confirms the switch. This
//! client has no updater of its own, so the switch saves the track (`setUpdateChannel`) and says
//! to reinstall the app; moving other machines' servers is the update-everything flow.

use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::panes::PaneDialog;
use super::{SettingsView, kit};
use crate::ui::dialog::{self, Variant};
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// `desktopUpdateChannelOf`: nightly builds are `x.y.z-nightly.YYYYMMDD.n`.
pub(super) fn channel_of(version: &str) -> &'static str {
    let Some((_, rest)) = version.split_once('-') else {
        return "latest";
    };
    let mut parts = rest.split('.');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("nightly"), Some(date), Some(n), None)
            if date.len() == 8
                && date.chars().all(|c| c.is_ascii_digit())
                && !n.is_empty()
                && n.chars().all(|c| c.is_ascii_digit())
                && !version.split_once('-').is_some_and(|(base, _)| base.contains('+')) =>
        {
            "nightly"
        }
        _ => "latest",
    }
}

/// `channelSwitchLabel`.
pub(super) fn channel_label(channel: &str) -> String {
    t_ctx(if channel == "nightly" { "Nightly" } else { "Stable" }, "release track")
}

/// The track a switch looked up: `None` while it reads, then the release (or none) or why not.
#[derive(Default)]
pub(super) struct TrackSwitch {
    pub release: Option<Result<Option<Value>, String>>,
}

impl SettingsView {
    /// The saved track, else the one this build is on.
    pub(super) fn update_channel(&self) -> String {
        crate::exposure::Settings::load()
            .update_channel
            .unwrap_or_else(|| channel_of(env!("T3_APP_VERSION")).to_owned())
    }

    pub(super) fn start_track_switch(&mut self, channel: String, window: &mut Window, cx: &mut Context<Self>) {
        self.track_switch = TrackSwitch::default();
        self.panes.dialog = Some(PaneDialog::UpdateTrack(channel.clone()));
        self.panes.dialog_focus.focus(window, cx);
        let supported = self
            .stores
            .config
            .read(cx)
            .config
            .raw
            .pointer("/environment/capabilities/npmReleaseLookup")
            == Some(&json!(true));
        if !supported {
            self.track_switch.release = Some(Err(
                "Could not check the configured npm registry: This server does not support registry lookups. Update it before switching tracks.".into(),
            ));
            cx.notify();
            return;
        }
        let reply = self
            .stores
            .client
            .call_with_reply("server.getNpmRelease", json!({"spec": channel}));
        cx.spawn(async move |this, cx| {
            let result = reply
                .recv()
                .await
                .unwrap_or_else(|_| Err("Not connected".into()));
            let _ = this.update(cx, |this, cx| {
                if !matches!(&this.panes.dialog, Some(PaneDialog::UpdateTrack(open)) if *open == channel) {
                    return;
                }
                this.track_switch.release = Some(match result {
                    Ok(Value::Null) => Ok(None),
                    Ok(release) => Ok(Some(release)),
                    Err(error) => Err(match crate::model::vcs::failure_error(&error) {
                        Some(e) if e.get("_tag").and_then(Value::as_str) == Some("ServerNpmReleaseError") => format!(
                            "Could not check the configured npm registry: {}",
                            e.get("reason").and_then(Value::as_str).unwrap_or_default()
                        ),
                        _ => "Could not check this environment's npm registry. Check the connection and registry settings.".into(),
                    }),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_track_switch(&mut self, channel: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut settings = crate::exposure::Settings::load();
        settings.update_channel = Some(channel.to_owned());
        let failed = settings.save().is_err();
        self.close_pane_dialog(window, cx);
        if failed {
            self.stores.show_toast(
                crate::model::toast::Toast::error(t_with(
                    "Could not switch to {label}",
                    &[("label", &channel_label(channel))],
                ))
                .description(t("The update track did not change."))
                .stacked(),
                cx,
            );
        }
        cx.notify();
    }

    /// `UpdateTrackSwitchDialog`, and its `SwitchPlan` once the release is known.
    pub(super) fn render_track_switch(&mut self, channel: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let label = channel_label(channel);
        let cancel = dialog::button("track-cancel", None, t("Cancel"), Variant::Outline, cx)
            .on_click(cx.listener(|this, _, window, cx| this.close_pane_dialog(window, cx)));
        let release = match &self.track_switch.release {
            Some(Ok(Some(release))) => release.clone(),
            other => {
                let description = match other {
                    Some(Err(error)) => error.clone(),
                    Some(Ok(None)) => t_with(
                        "Could not find the latest {label} release in this environment's npm registry.",
                        &[("label", &label)],
                    ),
                    _ => t("Checking releases…"),
                };
                return dialog::popup("track-switch", 512., cx)
                    .child(dialog::header(
                        crate::i18n::t_text("Switch to {1}", &[&label], None),
                        Some(description.into()),
                        cx,
                    ))
                    .child(dialog::footer(cx).child(cancel))
                    .into_any_element();
            }
        };
        let version = release
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let crosses_local = channel_of(env!("T3_APP_VERSION")) != channel;
        let saved = crate::exposure::Settings::load().update_channel;
        // No machine moves from here: this app's updates are off and other servers' switches
        // are the update-everything flow, so confirming saves the track.
        let all_on_track = !crosses_local;
        let (note, disabled) = if saved.as_deref() == Some(channel) {
            (
                None,
                Some(if all_on_track {
                    t_with("Every connected machine is already on {label}.", &[("label", &label)])
                } else {
                    t_with("No machine can switch to {label} now.", &[("label", &label)])
                }),
            )
        } else if all_on_track {
            (
                Some(t_with(
                    "Every connected machine is already on {label}. This only saves the track.",
                    &[("label", &label)],
                )),
                None,
            )
        } else {
            (
                Some(t_with(
                    "No machine can switch to {label} now. This only saves the track.",
                    &[("label", &label)],
                )),
                None,
            )
        };
        let mut notes: Vec<String> = note.into_iter().collect();
        if crosses_local {
            notes.push(t("This app's updates are off here, so reinstall it yourself to switch."));
        }
        let target = channel.to_owned();
        let enabled = disabled.is_none();
        let header_cell = |text: String| div().tw_xs().text_color(theme.muted_foreground).child(text);
        dialog::popup("track-switch", 576., cx)
            .child(
                v_flex()
                    .gap_2()
                    .p_6()
                    .child(
                        div()
                            .tw(20., 27.5)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t_with("Switch to {label}?", &[("label", &label)])),
                    )
                    .child(
                        h_flex()
                            .tw_sm()
                            .text_color(theme.muted_foreground)
                            .child("T3 Code\u{a0}")
                            .child(
                                div()
                                    .font_family(theme.mono_font_family.clone())
                                    .tw_xs()
                                    .child(version),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .gap_3()
                    .px_6()
                    .pb_4()
                    .children(notes.into_iter().map(|note| {
                        div().tw_sm().text_color(theme.muted_foreground).child(note)
                    }))
                    .child(
                        h_flex()
                            .gap_4()
                            .border_b_1()
                            .border_color(theme.border)
                            .pb(px(6.))
                            .child(header_cell(jsx("Machine")))
                            .child(header_cell("T3 Code".into()))
                            .child(div().flex_1().child(header_cell(jsx("Providers")))),
                    ),
            )
            .child(
                dialog::footer(cx)
                    .children(disabled.map(|reason| {
                        div().flex_1().tw_sm().child(reason)
                    }))
                    .child(cancel)
                    .child(
                        dialog::button_with(
                            "track-confirm",
                            None,
                            t_with("Switch to {label}", &[("label", &label)]),
                            Variant::Primary,
                            enabled,
                            cx,
                        )
                        .when(enabled, |b| {
                            b.on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_track_switch(&target, window, cx)
                            }))
                        }),
                    ),
            )
            .into_any_element()
    }

    /// The About row: the track select, disabled while a switch is open.
    pub(super) fn render_update_track_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.update_channel();
        let switching = matches!(self.panes.dialog, Some(PaneDialog::UpdateTrack(_)));
        let view = cx.entity().downgrade();
        let selected = current.clone();
        kit::row("update-track", t("Update track"))
            .desc(super::panes::pretty(
                t("Switches this app and every connected machine whose database the target release supports."),
            ))
            .select(
                kit::select(
                    "update-track",
                    vec![kit::choice("latest", jsx("Stable")), kit::choice("nightly", jsx("Nightly"))],
                    current,
                    move |value: SharedString, window, cx| {
                        if value.as_ref() == selected {
                            return;
                        }
                        let _ = view.update(cx, |this, cx| {
                            this.start_track_switch(value.to_string(), window, cx)
                        });
                    },
                )
                .enabled(!switching),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::channel_of;

    #[test]
    fn nightly_builds_are_on_the_nightly_track() {
        assert_eq!(channel_of("0.1.13"), "latest");
        assert_eq!(channel_of("0.1.14-nightly.20261130.3"), "nightly");
        assert_eq!(channel_of("0.1.14-preview.20261130.3"), "latest");
        assert_eq!(channel_of("0.1.14-nightly.2026113.3"), "latest");
    }
}
