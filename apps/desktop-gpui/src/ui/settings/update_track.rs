//! About's version and update track rows (`AboutVersionSection` in `SettingsPanels.tsx`,
//! `UpdateTrackSwitchDialog.tsx`, `updateTrackSwitch.logic.ts`) over this app's updater
//! (`crate::update`). Picking Stable or Nightly looks up the track's latest release in the
//! environment's npm registry (`server.getNpmRelease`), then confirms the switch: it saves the
//! track, and when this app's updater runs, reinstalls the app on it. Moving other machines'
//! servers is the update-everything flow.

use super::panes::{PaneDialog, sm_outline};
use super::{SettingsView, kit};
use crate::i18n::{t, t_with};
use crate::model::toast::Toast;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::kit::jsx;
use crate::ui::widgets::{Typography, tip};
use crate::update::logic::{self, ButtonAction};
use crate::update::machine::{State, Status};
use crate::update::semver::{accepts_track_switch_release, channel_of};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

pub(super) use crate::update::logic::channel_label;

const APP_VERSION: &str = env!("T3_APP_VERSION");

/// The track a switch looked up: `None` while it reads, then the release (or none) or why not;
/// whether its confirmation is checking the feed; and the updater the pane redraws with.
#[derive(Default)]
pub(super) struct TrackSwitch {
    pub release: Option<Result<Option<Value>, String>>,
    checking: bool,
    action_pending: bool,
    watching: Option<Subscription>,
}

fn toast_error(stores: &crate::state::Stores, title: String, description: String, cx: &mut App) {
    stores.show_toast(Toast::error(title).description(description).stacked(), cx);
}

/// `showDesktopUpdateDownloadedToast`.
fn downloaded_toast(stores: &crate::state::Stores, state: &State, cx: &mut App) {
    let mut toast = Toast::success(t("Update downloaded")).description(jsx("Restart the app from the update button to install it."));
    if let Some(url) = logic::release_url(logic::downloaded_version(state)) {
        toast = toast.action(jsx("Read more"), move |_, _, cx| cx.open_url(&url));
    }
    stores.show_toast(toast, cx);
}

/// `localSwitchBlockReason` for the server this app hosts (`None` with Local environment off):
/// whether it is connected, and its database migration, which the target must support.
fn local_switch_block_reason(release: &Value, channel: &str, hosted: Option<(bool, Option<u64>)>) -> Option<String> {
    let release_version = release.get("version").and_then(Value::as_str).unwrap_or_default();
    let (connected, hosted) = hosted?;
    if channel_of(APP_VERSION) == channel {
        return None;
    }
    if !connected {
        return Some(t("This app cannot switch: its server is not connected, so its database cannot be checked."));
    }
    let from = channel_label(channel_of(APP_VERSION));
    let to = channel_label(channel);
    let target = release.get("databaseMigration").and_then(Value::as_u64);
    let reason = match (hosted, target) {
        (None, _) => t_with(
            "This app cannot switch: its server predates database checks; update it on {from} first.",
            &[("from", &from)],
        ),
        (Some(_), None) => t_with(
            "This app cannot switch: {version} predates database checks; wait for a newer {to} release.",
            &[("version", release_version), ("to", &to)],
        ),
        (Some(current), Some(target)) if current > target => t_with(
            "This app cannot switch: its database has changes {version} does not support yet; stay on {from} until {to} has them.",
            &[("version", release_version), ("from", &from), ("to", &to)],
        ),
        _ => return None,
    };
    Some(reason)
}

impl SettingsView {
    fn updater_state(&mut self, cx: &mut Context<Self>) -> Option<State> {
        let updater = crate::update::global(cx)?;
        if self.track_switch.watching.is_none() {
            self.track_switch.watching = Some(cx.observe(&updater, |_, _, cx| cx.notify()));
        }
        Some(updater.read(cx).state().clone())
    }

    /// The saved track, else the one this build is on.
    pub(super) fn update_channel(&self, cx: &App) -> String {
        crate::update::global(cx)
            .map(|updater| updater.read(cx).state().channel.clone())
            .or_else(|| crate::exposure::Settings::load().update_channel)
            .unwrap_or_else(|| channel_of(APP_VERSION).to_owned())
    }

    /// The version row's description and button (`AboutVersionSection`).
    pub(super) fn render_version_row(&mut self, title: impl IntoElement, cx: &mut Context<Self>) -> AnyElement {
        let state = self.updater_state(cx);
        let action = state.as_ref().map_or(ButtonAction::None, logic::button_action);
        let app_off_track = state.as_ref().is_some_and(|s| s.enabled && channel_of(APP_VERSION) != s.channel);
        let disabled = match action {
            ButtonAction::None => !logic::can_check(state.as_ref()),
            _ => logic::is_button_disabled(state.as_ref()),
        } || self.track_switch.action_pending;
        let label = match action {
            ButtonAction::Download => t("Download"),
            ButtonAction::Install => t("Install"),
            ButtonAction::None => match state.as_ref().map(|s| s.status) {
                Some(Status::Checking) => t("Checking…"),
                Some(Status::Downloading) => t("Downloading…"),
                Some(Status::UpToDate) if !app_off_track => t("Up to Date"),
                _ => t("Check for Updates"),
            },
        };
        let description = if action == ButtonAction::None {
            logic::disabled_reason(state.as_ref()).unwrap_or_else(|| t("Current version of the application."))
        } else {
            t("Update available.")
        };
        let mut button = sm_outline("about-check-updates", label, !disabled, cx);
        if let Some(state) = state.as_ref() {
            button = button.tooltip(tip(logic::button_tooltip(state)));
        }
        if !disabled {
            button = button.on_click(cx.listener(move |this, _, window, cx| this.run_update_action(action, window, cx)));
        }
        kit::row("app-version", title).desc(super::panes::pretty(description)).control(button).into_any_element()
    }

    fn run_update_action(&mut self, action: ButtonAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(updater) = crate::update::global(cx) else { return };
        let stores = self.stores.clone();
        match action {
            ButtonAction::Download => {
                let download = updater.update(cx, |updater, cx| updater.download(true, cx));
                cx.spawn(async move |_, cx| {
                    let result = download.await;
                    if let Some(error) = logic::action_error(&result) {
                        cx.update(|cx| toast_error(&stores, t("Could not download update"), error, cx));
                    }
                })
                .detach();
            }
            ButtonAction::Install => {
                let state = updater.read(cx).state().clone();
                let (title, description) = logic::confirm_copy(&logic::install_confirmation(&state));
                let view = cx.entity().downgrade();
                self.panes.dialog = Some(PaneDialog::Confirm(dialog::Confirm {
                    title: title.into(),
                    description: description.map(Into::into),
                    destructive: false,
                    on_confirm: std::rc::Rc::new(move |_, cx| {
                        let _ = view.update(cx, |this, cx| this.install_update(None, false, cx));
                    }),
                }));
                self.panes.dialog_focus.focus(window, cx);
            }
            ButtonAction::None => {
                self.check_provider_updates(cx);
                let check = updater.update(cx, |updater, cx| updater.check(false, cx));
                cx.spawn(async move |_, cx| {
                    let (checked, state) = check.await;
                    if !checked {
                        let description = state.message.unwrap_or_else(|| t("Automatic updates are not available in this build."));
                        cx.update(|cx| toast_error(&stores, t("Could not check for updates"), description, cx));
                    }
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// `useCheckProviderUpdates`: refreshes the providers along with the app's own check.
    fn check_provider_updates(&mut self, cx: &mut Context<Self>) {
        let reply = self.stores.client.call_with_reply("server.refreshProviders", json!({"refreshModels": true}));
        let stores = self.stores.clone();
        let label = self.stores.config.read(cx).config.environment_label();
        cx.spawn(async move |_, cx| {
            if let Ok(Err(error)) = reply.recv().await {
                let line = format!("{label}: {error}");
                cx.update(|cx| toast_error(&stores, t("Could not check provider updates"), line, cx));
            }
        })
        .detach();
    }

    /// `installDesktopUpdate` (About) and `installLocalUpdate` (a track switch, which also says
    /// when the install was refused): quits to install, or says why it could not.
    fn install_update(&mut self, expected: Option<String>, toast_refusal: bool, cx: &mut Context<Self>) {
        let Some(updater) = crate::update::global(cx) else { return };
        self.track_switch.action_pending = true;
        let install = updater.update(cx, |updater, cx| updater.install(expected, cx));
        let stores = self.stores.clone();
        cx.spawn(async move |this, cx| {
            let result = install.await;
            cx.update(|cx| {
                if !result.accepted && toast_refusal {
                    downloaded_toast(&stores, &result.state, cx);
                } else if let Some(error) = logic::action_error(&result) {
                    toast_error(&stores, t("Could not install update"), error, cx);
                }
            });
            let _ = this.update(cx, |this, cx| {
                this.track_switch.action_pending = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn start_track_switch(&mut self, channel: String, window: &mut Window, cx: &mut Context<Self>) {
        self.track_switch.release = None;
        self.track_switch.checking = false;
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

    /// `SwitchPlan.run`: saves the track (`prepareLocalTrackSwitch`), then downloads and installs
    /// the build the database check covers when this app moves.
    fn confirm_track_switch(&mut self, channel: &str, version: String, reinstall: bool, window: &mut Window, cx: &mut Context<Self>) {
        let label = channel_label(channel);
        let stores = self.stores.clone();
        let fail = move |description: String, cx: &mut App| {
            toast_error(&stores, t_with("Could not switch to {label}", &[("label", &label)]), description, cx);
        };
        let Some(updater) = crate::update::global(cx) else {
            let mut settings = crate::exposure::Settings::load();
            settings.update_channel = Some(channel.to_owned());
            let failed = settings.save().is_err();
            self.close_pane_dialog(window, cx);
            if failed {
                fail(t("The update track did not change."), cx);
            }
            return;
        };
        self.track_switch.checking = true;
        cx.notify();
        let switch = updater.update(cx, |updater, cx| updater.set_channel(channel.to_owned(), reinstall.then(|| version.clone()), cx));
        let channel = channel.to_owned();
        let stores = self.stores.clone();
        cx.spawn_in(window, async move |this, cx| {
            let switched = switch.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.track_switch.checking = false;
                this.close_pane_dialog(window, cx);
            });
            let local = match switched {
                Err(message) => {
                    cx.update(|_, cx| fail(message, cx)).ok();
                    return;
                }
                Ok(_) if !reinstall => return,
                Ok(local) => local,
            };
            let found = local.downloaded_version.clone().or_else(|| local.available_version.clone());
            let acceptable = local.is_offered() && found.as_deref().is_some_and(|f| accepts_track_switch_release(f, &channel, &version));
            if !acceptable {
                let message = match found {
                    Some(found) => t_with(
                        "This app found {found}, which is older than {version}. Try again in a few minutes.",
                        &[("found", &found), ("version", &version)],
                    ),
                    None => local.message.clone().unwrap_or_else(|| {
                        t_with("This app found no build of {version} to install.", &[("version", &version)])
                    }),
                };
                cx.update(|_, cx| fail(message, cx)).ok();
                return;
            }
            if local.status == Status::Available {
                let Ok(download) = cx.update(|_, cx| updater.update(cx, |updater, cx| updater.download(true, cx))) else { return };
                let result = download.await;
                if let Some(error) = logic::action_error(&result) {
                    cx.update(|_, cx| toast_error(&stores, t("Could not download update"), error, cx)).ok();
                    return;
                }
                if !result.completed {
                    return;
                }
            }
            // Install only a build the database check covers, pinned so nothing replaces it.
            let Ok(downloaded) = cx.update(|_, cx| updater.read(cx).state().downloaded_version.clone()) else { return };
            match downloaded {
                Some(downloaded) if accepts_track_switch_release(&downloaded, &channel, &version) => {
                    let _ = this.update(cx, |this, cx| this.install_update(Some(downloaded), true, cx));
                }
                other => {
                    let description = match other {
                        None => t_with("This app downloaded nothing, not {version} or newer.", &[("version", &version)]),
                        Some(downloaded) => t_with(
                            "This app downloaded {downloaded}, not {version} or newer.",
                            &[("downloaded", &downloaded), ("version", &version)],
                        ),
                    };
                    cx.update(|_, cx| toast_error(&stores, t("Could not install update"), description, cx)).ok();
                }
            }
        })
        .detach();
    }

    /// `UpdateTrackSwitchDialog`, and its `SwitchPlan` once the release is known.
    pub(super) fn render_track_switch(&mut self, channel: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let label = channel_label(channel);
        let checking = self.track_switch.checking;
        let cancel = dialog::button("track-cancel", None, t("Cancel"), Variant::Outline, cx)
            .when(!checking, |b| b.on_click(cx.listener(|this, _, window, cx| this.close_pane_dialog(window, cx))));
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
        let state = self.updater_state(cx);
        let crosses_local = channel_of(APP_VERSION) != channel;
        // `localUpdaterStaysPut`: with its updater off this app stays where it is.
        let updates_off = state.as_ref().is_none_or(|s| !s.enabled);
        let switches_local = crosses_local && !updates_off;
        let saved = state.as_ref().map(|s| s.channel.clone()).or_else(|| crate::exposure::Settings::load().update_channel);
        // `nothingToMove`: other machines' servers are the update-everything flow, so none moves here.
        let all_on_track = !crosses_local;
        let (note, idle_disabled) = if switches_local {
            (None, None)
        } else if saved.as_deref() == Some(channel) {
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
        let hosted = self.stores.environments.read(cx).local_running.then(|| {
            let raw = &self.stores.config.read(cx).config.raw;
            (!raw.is_null(), raw.pointer("/environment/databaseMigration").and_then(Value::as_u64))
        });
        let local_blocked = local_switch_block_reason(&release, channel, hosted);
        let disabled = if switches_local && local_blocked.is_some() { local_blocked } else { idle_disabled };
        let mut notes: Vec<String> = note.into_iter().collect();
        if crosses_local && updates_off {
            notes.push(t("This app's updates are off here, so reinstall it yourself to switch."));
        }
        if switches_local && cfg!(target_os = "macos") {
            notes.push(t("If T3 Code does not reopen after it restarts, open it again."));
        }
        let target = channel.to_owned();
        let enabled = disabled.is_none() && !checking;
        let confirm_label = if checking { t("Checking…") } else { t_with("Switch to {label}", &[("label", &label)]) };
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
                                    .child(version.clone()),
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
                            confirm_label,
                            Variant::Primary,
                            enabled,
                            cx,
                        )
                        .when(enabled, |b| {
                            b.on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_track_switch(&target, version.clone(), switches_local, window, cx)
                            }))
                        }),
                    ),
            )
            .into_any_element()
    }

    /// The About row: the track select, disabled while a switch is open. Off its track, the row
    /// says this app still runs the other one and offers Review.
    pub(super) fn render_update_track_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.update_channel(cx);
        let state = self.updater_state(cx);
        let app_off_track = state.as_ref().is_some_and(|s| s.enabled && channel_of(APP_VERSION) != current);
        let switching = matches!(self.panes.dialog, Some(PaneDialog::UpdateTrack(_)));
        let view = cx.entity().downgrade();
        let selected = current.clone();
        let description = if app_off_track {
            let other = channel_label(if current == "nightly" { "latest" } else { "nightly" });
            let review_channel = current.clone();
            h_flex()
                .flex_wrap()
                .gap_1()
                .child(t_with(
                    "{count, plural, one {{count} machine still runs {track}.} other {{count} machines still run {track}.}}",
                    &[("count", "1"), ("track", &other)],
                ))
                .child(
                    div()
                        .id("update-track-review")
                        .h(px(24.))
                        .px(px(7.))
                        .flex()
                        .items_center()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_track_switch(review_channel.clone(), window, cx)
                        }))
                        .child(jsx("Review")),
                )
                .into_any_element()
        } else {
            super::panes::pretty(t(
                "Switches this app and every connected machine whose database the target release supports.",
            ))
            .into_any_element()
        };
        kit::row("update-track", t("Update track"))
            .desc(description)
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
    use super::local_switch_block_reason;
    use serde_json::json;

    #[test]
    fn a_hosted_database_must_allow_a_track_crossing() {
        let other = if super::channel_of(super::APP_VERSION) == "nightly" { "latest" } else { "nightly" };
        let release = json!({"version": "0.1.20", "databaseMigration": 40});
        assert_eq!(local_switch_block_reason(&release, other, None), None);
        assert_eq!(local_switch_block_reason(&release, other, Some((true, Some(40)))), None);
        assert!(local_switch_block_reason(&release, other, Some((true, Some(41)))).is_some_and(|r| r.contains("does not support yet")));
        assert!(local_switch_block_reason(&release, other, Some((true, None))).is_some_and(|r| r.contains("predates database checks")));
        assert!(local_switch_block_reason(&json!({"version": "0.1.20"}), other, Some((true, Some(3)))).is_some_and(|r| r.contains("0.1.20 predates")));
        assert!(local_switch_block_reason(&release, other, Some((false, Some(3)))).is_some_and(|r| r.contains("not connected")));
        let same = super::channel_of(super::APP_VERSION);
        assert_eq!(local_switch_block_reason(&release, same, Some((false, Some(99)))), None);
    }
}
