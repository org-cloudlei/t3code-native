//! What the update button says and does (`apps/web/src/components/desktopUpdate.logic.ts`).

use super::machine::{ErrorContext, State, Status};
use super::semver::channel_of;
use crate::i18n::{t, t_ctx, t_with};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonAction {
    Download,
    Install,
    None,
}

/// `DesktopUpdateActionResult`.
#[derive(Clone, Debug)]
pub struct ActionResult {
    pub accepted: bool,
    pub completed: bool,
    pub state: State,
}

/// `channelSwitchLabel`.
pub fn channel_label(channel: &str) -> String {
    t_ctx(if channel == "nightly" { "Nightly" } else { "Stable" }, "release track")
}

/// The download RPC can beat the updater's downloaded event; fall back to the requested version.
pub fn downloaded_version(state: &State) -> Option<&str> {
    state.downloaded_version.as_deref().or(state.available_version.as_deref())
}

fn release_repository() -> &'static str {
    let segment = |s: &str| s != "." && s != ".." && !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    let configured = option_env!("T3CODE_DESKTOP_UPDATE_REPOSITORY").unwrap_or("").trim();
    let mut parts = configured.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(owner), Some(name), None) if segment(owner) && segment(name) => configured,
        _ => env!("T3_RELEASE_REPOSITORY"),
    }
}

/// `getDesktopUpdateReleaseUrl`.
pub fn release_url(version: Option<&str>) -> Option<String> {
    let version = version?.trim();
    if version.is_empty() {
        return None;
    }
    let encoded: String = url::form_urlencoded::byte_serialize(version.as_bytes()).collect::<String>().replace('+', "%20");
    Some(format!("https://github.com/{}/releases/tag/v{encoded}", release_repository()))
}

/// `resolveDesktopUpdateButtonAction`.
pub fn button_action(state: &State) -> ButtonAction {
    let installable_error = state.status == Status::Error
        && matches!(state.error_context, None | Some(ErrorContext::Install));
    if state.downloaded_version.is_some() && (state.status == Status::Downloaded || installable_error) {
        return ButtonAction::Install;
    }
    if state.status == Status::Available {
        return ButtonAction::Download;
    }
    if state.status == Status::Error && state.error_context == Some(ErrorContext::Download) && state.available_version.is_some() {
        return ButtonAction::Download;
    }
    ButtonAction::None
}

/// `isDesktopUpdateButtonDisabled`.
pub fn is_button_disabled(state: Option<&State>) -> bool {
    state.is_some_and(|s| s.status == Status::Downloading)
}

/// `desktopTrackMismatchText`.
pub fn track_mismatch_text(build: &str, saved: &str) -> String {
    t_with(
        "This {build, select, nightly {Nightly} other {Stable}} build can't update from the {saved, select, nightly {Nightly} other {Stable}} track on its own. Switch the update track back to {build, select, nightly {Nightly} other {Stable}}, or use Review beside Update track to retry the switch to {saved, select, nightly {Nightly} other {Stable}}.",
        &[("build", build), ("saved", saved)],
    )
}

/// `getDesktopUpdateButtonTooltip`.
pub fn button_tooltip(state: &State) -> String {
    let offered = matches!(state.status, Status::Available | Status::Downloaded);
    if let Some(version) = state.not_applied_version.as_deref()
        && offered
        && downloaded_version(state) == Some(version)
    {
        return t_with("Update {version} did not apply. Click to retry.", &[("version", version)]);
    }
    if matches!(state.status, Status::Available | Status::Error)
        && state.error_context == Some(ErrorContext::Download)
        && let Some(version) = state.available_version.as_deref()
    {
        return t_with("Download failed for {version}. Click to retry.", &[("version", version)]);
    }
    match state.status {
        Status::Available => match state.available_version.as_deref() {
            None => t("Update available ready to download"),
            Some(version) => t_with("Update {version} ready to download", &[("version", version)]),
        },
        Status::Downloading => match state.download_percent {
            Some(percent) => t_with("Downloading update ({percent}%)", &[("percent", &(percent.floor() as i64).to_string())]),
            None => t("Downloading update"),
        },
        Status::Downloaded => {
            if state.error_context == Some(ErrorContext::Install)
                && let Some(version) = state.downloaded_version.as_deref()
            {
                return t_with("Install failed for {version}. Click to retry.", &[("version", version)]);
            }
            match downloaded_version(state) {
                None => t("Update ready downloaded. Click to restart and install."),
                Some(version) => t_with("Update {version} downloaded. Click to restart and install.", &[("version", version)]),
            }
        }
        Status::Error => {
            if let Some(version) = state.downloaded_version.as_deref() {
                if state.error_context == Some(ErrorContext::Install) {
                    return t_with("Install failed for {version}. Click to retry.", &[("version", version)]);
                }
                return t_with("Update {version} downloaded. Click to restart and install.", &[("version", version)]);
            }
            if let Some(build) = state.track_mismatch.as_deref() {
                return track_mismatch_text(build, &state.channel);
            }
            state.message.clone().unwrap_or_else(|| t("Update failed"))
        }
        // The updater discards every release of the other track, so "up to date" would be false.
        Status::UpToDate if channel_of(&state.current_version) != state.channel => t_with(
            "This {build} build ignores {track} releases. Review the update track in Settings to finish the switch.",
            &[
                ("build", &channel_label(channel_of(&state.current_version))),
                ("track", &channel_label(&state.channel)),
            ],
        ),
        _ => t("Up to date"),
    }
}

/// `getDesktopUpdateInstallConfirmationMessage`.
pub fn install_confirmation(state: &State) -> String {
    match downloaded_version(state) {
        Some(version) => t_with(
            "Install update {version} and restart T3 Code?\n\nAny running tasks will be interrupted. Make sure you're ready before continuing.",
            &[("version", version)],
        ),
        None => t("Install update and restart T3 Code?\n\nAny running tasks will be interrupted. Make sure you're ready before continuing."),
    }
}

/// `getDesktopUpdateActionError`.
pub fn action_error(result: &ActionResult) -> Option<String> {
    if !result.accepted || result.completed {
        return None;
    }
    let message = result.state.message.as_deref()?.trim();
    (!message.is_empty()).then(|| message.to_owned())
}

/// `canCheckForUpdate`.
pub fn can_check(state: Option<&State>) -> bool {
    state.is_some_and(|s| s.enabled && !matches!(s.status, Status::Checking | Status::Downloading | Status::Disabled))
}

/// `getDesktopUpdateDisabledReason`.
pub fn disabled_reason(state: Option<&State>) -> Option<String> {
    let state = state?;
    if state.enabled && state.status != Status::Disabled {
        return None;
    }
    Some(
        state
            .message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map_or_else(|| t("Automatic updates are not available in this build."), str::to_owned),
    )
}

/// `getDesktopUpdateIdleTooltip`: the title, and why updates are off.
pub fn idle_tooltip(state: Option<&State>) -> (String, Option<String>) {
    match disabled_reason(state) {
        Some(reason) => (t("Updates unavailable"), Some(reason)),
        None => (t("Check for updates"), None),
    }
}

/// `resolveConfirmDialogCopy`: a confirmation's question line, and the rest as its description.
pub fn confirm_copy(message: &str) -> (String, Option<String>) {
    let message = message.trim();
    let is_question = |line: &str| line.trim().ends_with(['?', '？']);
    let lines: Vec<&str> = message.split('\n').collect();
    if let Some(index) = lines.iter().position(|line| is_question(line)) {
        let description = lines
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .map(|(_, line)| *line)
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned();
        return (lines[index].trim().to_owned(), (!description.is_empty()).then_some(description));
    }
    if let Some(at) = message.find(['?', '？']) {
        let end = at + message[at..].chars().next().map_or(1, char::len_utf8);
        let rest = message[end..].trim();
        return (message[..end].trim().to_owned(), (!rest.is_empty()).then(|| rest.to_owned()));
    }
    let description = if message.is_empty() { t("This action requires your confirmation.") } else { message.to_owned() };
    (t("Confirm action"), Some(description))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> State {
        State { enabled: true, status: Status::Idle, ..State::initial("1.0.0", "x64", "x64", "latest") }
    }

    #[test]
    fn keeps_retry_action_available_after_a_download_error() {
        let state = State {
            status: Status::Error,
            available_version: Some("1.1.0".into()),
            message: Some("network timeout".into()),
            error_context: Some(ErrorContext::Download),
            can_retry: true,
            ..base()
        };
        assert_eq!(button_action(&state), ButtonAction::Download);
        assert!(button_tooltip(&state).contains("Click to retry"));
    }

    #[test]
    fn shows_the_download_failure_after_returning_to_available() {
        let state = State {
            status: Status::Available,
            available_version: Some("1.1.0".into()),
            message: Some("network timeout".into()),
            error_context: Some(ErrorContext::Download),
            can_retry: true,
            ..base()
        };
        assert_eq!(button_action(&state), ButtonAction::Download);
        assert_eq!(button_tooltip(&state), "Download failed for 1.1.0. Click to retry.");
        let not_applied = State { not_applied_version: Some("1.1.0".into()), ..state };
        assert_eq!(button_tooltip(&not_applied), "Update 1.1.0 did not apply. Click to retry.");
    }

    #[test]
    fn shows_the_install_failure_after_the_desktop_returns_to_downloaded() {
        let state = State {
            status: Status::Downloaded,
            available_version: Some("1.1.0".into()),
            downloaded_version: Some("1.1.0".into()),
            message: Some("Desktop updater install operation reported an error.".into()),
            error_context: Some(ErrorContext::Install),
            can_retry: true,
            ..base()
        };
        assert_eq!(button_action(&state), ButtonAction::Install);
        assert_eq!(button_tooltip(&state), "Install failed for 1.1.0. Click to retry.");
    }

    #[test]
    fn never_calls_a_build_on_the_other_track_up_to_date() {
        let state = State {
            status: Status::UpToDate,
            channel: "nightly".into(),
            current_version: "0.1.5".into(),
            checked_at: Some("2026-11-18T00:00:00.000Z".into()),
            ..base()
        };
        assert_ne!(button_tooltip(&state), "Up to date");
        let on_track = State { current_version: "0.1.6-nightly.20261118.1".into(), ..state };
        assert_eq!(button_tooltip(&on_track), "Up to date");
    }

    #[test]
    fn prefers_a_newly_available_release_over_a_stale_downloaded_version() {
        let state = State {
            status: Status::Available,
            available_version: Some("1.2.0".into()),
            downloaded_version: Some("1.1.0".into()),
            ..base()
        };
        assert_eq!(button_action(&state), ButtonAction::Download);
    }

    #[test]
    fn hides_the_install_action_while_checking_for_a_newer_release() {
        let state = State {
            status: Status::Checking,
            available_version: Some("1.1.0".into()),
            downloaded_version: Some("1.1.0".into()),
            download_percent: Some(100.),
            ..base()
        };
        assert_eq!(button_action(&state), ButtonAction::None);
    }

    #[test]
    fn links_release_notes_and_checks_after_a_download() {
        assert_eq!(release_url(Some("1.2.3")).as_deref(), Some("https://github.com/pingdotgg/t3code/releases/tag/v1.2.3"));
        assert_eq!(release_url(Some("  ")), None);
        let downloaded = State {
            status: Status::Downloaded,
            available_version: Some("1.1.0".into()),
            downloaded_version: Some("1.1.0".into()),
            ..base()
        };
        assert!(can_check(Some(&downloaded)));
        assert!(!can_check(Some(&State { status: Status::Downloading, ..downloaded.clone() })));
        assert!(!can_check(None));
    }

    #[test]
    fn explains_why_updates_are_off_and_what_an_action_failure_said() {
        let off = State::initial("1.0.0", "x64", "x64", "latest");
        assert_eq!(disabled_reason(Some(&off)).as_deref(), Some("Automatic updates are not available in this build."));
        let reason = State { message: Some("no feed".into()), ..off };
        assert_eq!(idle_tooltip(Some(&reason)), ("Updates unavailable".into(), Some("no feed".into())));
        assert_eq!(idle_tooltip(Some(&base())).0, "Check for updates");
        let failed = ActionResult { accepted: true, completed: false, state: State { message: Some(" broke ".into()), ..base() } };
        assert_eq!(action_error(&failed).as_deref(), Some("broke"));
        assert_eq!(action_error(&ActionResult { completed: true, ..failed }), None);
    }

    #[test]
    fn splits_a_confirmation_into_its_question_and_detail() {
        let message = install_confirmation(&State { downloaded_version: Some("1.1.0".into()), ..base() });
        assert_eq!(
            confirm_copy(&message),
            (
                "Install update 1.1.0 and restart T3 Code?".into(),
                Some("Any running tasks will be interrupted. Make sure you're ready before continuing.".into())
            )
        );
        assert_eq!(confirm_copy("Delete it? For good."), ("Delete it?".into(), Some("For good.".into())));
    }
}
