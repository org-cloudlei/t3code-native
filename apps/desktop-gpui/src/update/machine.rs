//! `DesktopUpdateState` and its transitions (`apps/desktop/src/updates/updateMachine.ts`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Disabled,
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Downloaded,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorContext {
    Check,
    Download,
    Install,
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub enabled: bool,
    pub status: Status,
    pub channel: String,
    pub current_version: String,
    pub host_arch: String,
    pub app_arch: String,
    pub available_version: Option<String>,
    pub downloaded_version: Option<String>,
    pub download_percent: Option<f64>,
    pub checked_at: Option<String>,
    pub message: Option<String>,
    pub error_context: Option<ErrorContext>,
    pub can_retry: bool,
    /// The last install's target, when this launch is still the version it left.
    pub not_applied_version: Option<String>,
    /// The track this build is on, when a check found it cannot update from the saved one.
    pub track_mismatch: Option<String>,
}

impl State {
    /// `createInitialDesktopUpdateState`.
    pub fn initial(current_version: &str, host_arch: &str, app_arch: &str, channel: &str) -> Self {
        Self {
            enabled: false,
            status: Status::Disabled,
            channel: channel.to_owned(),
            current_version: current_version.to_owned(),
            host_arch: host_arch.to_owned(),
            app_arch: app_arch.to_owned(),
            available_version: None,
            downloaded_version: None,
            download_percent: None,
            checked_at: None,
            message: None,
            error_context: None,
            can_retry: false,
            not_applied_version: None,
            track_mismatch: None,
        }
    }

    /// A mismatch describes only the check that found it.
    fn next(&self) -> Self {
        Self { track_mismatch: None, ..self.clone() }
    }

    pub fn on_check_start(&self, checked_at: &str) -> Self {
        let downloaded = self.downloaded_version.is_some();
        Self {
            status: Status::Checking,
            checked_at: Some(checked_at.to_owned()),
            message: None,
            download_percent: downloaded.then_some(100.),
            error_context: None,
            can_retry: false,
            ..self.next()
        }
    }

    pub fn on_check_failure(&self, message: &str, checked_at: &str, track_mismatch: Option<&str>) -> Self {
        if self.downloaded_version.is_some() {
            return Self {
                status: Status::Downloaded,
                message: None,
                checked_at: Some(checked_at.to_owned()),
                download_percent: Some(100.),
                error_context: None,
                can_retry: true,
                ..self.next()
            };
        }
        Self {
            status: Status::Error,
            message: Some(message.to_owned()),
            checked_at: Some(checked_at.to_owned()),
            download_percent: None,
            error_context: Some(ErrorContext::Check),
            can_retry: true,
            track_mismatch: track_mismatch.map(str::to_owned),
            ..self.clone()
        }
    }

    pub fn on_update_available(&self, version: &str, checked_at: &str) -> Self {
        let is_downloaded = self.downloaded_version.as_deref() == Some(version);
        Self {
            status: if is_downloaded { Status::Downloaded } else { Status::Available },
            available_version: Some(version.to_owned()),
            downloaded_version: is_downloaded.then(|| version.to_owned()),
            download_percent: is_downloaded.then_some(100.),
            checked_at: Some(checked_at.to_owned()),
            message: None,
            error_context: None,
            can_retry: is_downloaded,
            ..self.next()
        }
    }

    pub fn on_no_update(&self, checked_at: &str) -> Self {
        if self.downloaded_version.is_some() {
            return Self {
                status: Status::Downloaded,
                available_version: self.downloaded_version.clone(),
                download_percent: Some(100.),
                checked_at: Some(checked_at.to_owned()),
                message: None,
                error_context: None,
                can_retry: true,
                ..self.next()
            };
        }
        Self {
            status: Status::UpToDate,
            available_version: None,
            downloaded_version: None,
            download_percent: None,
            checked_at: Some(checked_at.to_owned()),
            message: None,
            error_context: None,
            can_retry: false,
            ..self.next()
        }
    }

    pub fn on_download_start(&self) -> Self {
        Self {
            status: Status::Downloading,
            download_percent: Some(0.),
            message: None,
            error_context: None,
            can_retry: false,
            ..self.next()
        }
    }

    pub fn on_download_failure(&self, message: &str) -> Self {
        let available = self.available_version.is_some();
        Self {
            status: if available { Status::Available } else { Status::Error },
            message: Some(message.to_owned()),
            download_percent: None,
            error_context: Some(ErrorContext::Download),
            can_retry: available,
            ..self.next()
        }
    }

    pub fn on_download_progress(&self, percent: f64) -> Self {
        Self {
            status: Status::Downloading,
            download_percent: Some(percent),
            message: None,
            error_context: None,
            can_retry: false,
            ..self.next()
        }
    }

    pub fn on_download_complete(&self, version: &str) -> Self {
        Self {
            status: Status::Downloaded,
            available_version: Some(version.to_owned()),
            downloaded_version: Some(version.to_owned()),
            download_percent: Some(100.),
            message: None,
            error_context: None,
            can_retry: true,
            ..self.next()
        }
    }

    pub fn on_download_lost(&self) -> Self {
        if self.downloaded_version.is_none() {
            return self.clone();
        }
        Self {
            status: Status::Available,
            available_version: self.downloaded_version.clone(),
            downloaded_version: None,
            download_percent: None,
            message: None,
            error_context: None,
            can_retry: false,
            ..self.next()
        }
    }

    pub fn on_install_failure(&self, message: &str) -> Self {
        Self {
            status: Status::Downloaded,
            message: Some(message.to_owned()),
            error_context: Some(ErrorContext::Install),
            can_retry: true,
            ..self.next()
        }
    }

    /// An update is on offer: found, or downloaded and waiting for a restart.
    pub fn is_offered(&self) -> bool {
        matches!(self.status, Status::Available | Status::Downloaded)
    }

    /// `shouldBroadcastDownloadProgress`: every tenth percent, and the end.
    pub fn should_broadcast_progress(&self, next: f64) -> bool {
        if self.status != Status::Downloading {
            return true;
        }
        let Some(current) = self.download_percent else {
            return true;
        };
        (current / 10.).floor() != (next / 10.).floor() || next == 100.
    }
}

/// `DesktopUpdateInstallRecord`: what the last install started from and aimed at.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRecord {
    pub from_version: String,
    pub target_version: String,
}

/// `resolveNotAppliedInstallVersion`: still the version the install left, so it did not apply.
pub fn not_applied_install_version(record: &InstallRecord, app_version: &str) -> Option<String> {
    (record.from_version == app_version && record.target_version != app_version)
        .then(|| record.target_version.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> State {
        State { enabled: true, ..State::initial("1.0.0", "x64", "x64", "latest") }
    }

    #[test]
    fn preserves_an_already_downloaded_update_while_checking_the_feed() {
        let downloaded = State {
            status: Status::Downloaded,
            available_version: Some("1.1.0".into()),
            downloaded_version: Some("1.1.0".into()),
            download_percent: Some(100.),
            ..base()
        };
        let checking = downloaded.on_check_start("2026-03-04T00:00:00.000Z");
        let failed = checking.on_check_failure("network unavailable", "2026-03-04T00:00:01.000Z", None);
        assert_eq!(checking.status, Status::Checking);
        assert_eq!(checking.downloaded_version.as_deref(), Some("1.1.0"));
        assert_eq!(failed.status, Status::Downloaded);
        assert_eq!(failed.downloaded_version.as_deref(), Some("1.1.0"));
        assert_eq!(failed.message, None);
    }

    #[test]
    fn preserves_available_version_on_download_failure_for_retry() {
        let state = State {
            status: Status::Downloading,
            available_version: Some("1.1.0".into()),
            download_percent: Some(43.),
            ..base()
        }
        .on_download_failure("checksum mismatch");
        assert_eq!(state.status, Status::Available);
        assert_eq!(state.available_version.as_deref(), Some("1.1.0"));
        assert_eq!(state.error_context, Some(ErrorContext::Download));
        assert!(state.can_retry);
    }

    #[test]
    fn transitions_to_downloaded_and_then_preserves_install_retry_state() {
        let downloaded = State {
            status: Status::Downloading,
            available_version: Some("1.1.0".into()),
            ..base()
        }
        .on_download_complete("1.1.0");
        let failed = downloaded.on_install_failure("backend shutdown timed out");
        assert_eq!(downloaded.status, Status::Downloaded);
        assert_eq!(downloaded.downloaded_version.as_deref(), Some("1.1.0"));
        assert_eq!(failed.status, Status::Downloaded);
        assert_eq!(failed.error_context, Some(ErrorContext::Install));
        assert!(failed.can_retry);
    }

    #[test]
    fn clears_stale_available_state_when_no_update_is_available() {
        let state = State {
            status: Status::Error,
            available_version: Some("1.1.0".into()),
            message: Some("old failure".into()),
            error_context: Some(ErrorContext::Download),
            can_retry: true,
            ..base()
        }
        .on_no_update("2026-03-04T00:00:00.000Z");
        assert_eq!(state.status, Status::UpToDate);
        assert_eq!(state.available_version, None);
        assert_eq!(state.downloaded_version, None);
        assert_eq!(state.message, None);
        assert_eq!(state.error_context, None);
    }

    #[test]
    fn a_track_mismatch_lasts_one_check_and_downloads_can_be_lost() {
        let mismatched = base().on_check_failure("off track", "t1", Some("latest"));
        assert_eq!(mismatched.track_mismatch.as_deref(), Some("latest"));
        assert_eq!(mismatched.on_check_start("t2").track_mismatch, None);
        let downloaded = base().on_download_complete("1.1.0");
        let lost = downloaded.on_download_lost();
        assert_eq!((lost.status, lost.available_version.as_deref(), lost.downloaded_version), (Status::Available, Some("1.1.0"), None));
        assert_eq!(base().on_download_lost(), base());
    }

    #[test]
    fn broadcasts_progress_every_tenth_percent() {
        let downloading = base().on_download_start().on_download_progress(41.);
        assert!(!downloading.should_broadcast_progress(49.9));
        assert!(downloading.should_broadcast_progress(50.));
        assert!(downloading.on_download_progress(99.).should_broadcast_progress(100.));
        assert!(base().should_broadcast_progress(3.));
    }

    #[test]
    fn an_install_that_left_the_version_unchanged_did_not_apply() {
        let record = InstallRecord { from_version: "1.0.0".into(), target_version: "1.1.0".into() };
        assert_eq!(not_applied_install_version(&record, "1.0.0").as_deref(), Some("1.1.0"));
        assert_eq!(not_applied_install_version(&record, "1.1.0"), None);
    }
}
