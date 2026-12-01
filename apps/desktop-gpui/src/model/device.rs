//! The device hub (`DeviceServiceState` in `packages/contracts/src/device.ts`) and the rules
//! `components/device/DeviceSetup.tsx` and `DevicePanel.tsx` read it with.

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformAvailability {
    pub platform: String,
    pub available: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub id: String,
    pub label: String,
    /// `local`, `ssh`, `eas` or `simlock`.
    pub kind: String,
    #[serde(default)]
    pub platforms: Vec<PlatformAvailability>,
    #[serde(default)]
    pub agent_device_installed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    pub status: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub android_discovery_incomplete: bool,
    #[serde(default)]
    pub incomplete_platforms: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub host_id: String,
    pub id: String,
    pub platform: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub booted: bool,
    #[serde(default)]
    pub physical: bool,
    /// `bootingDevices` entries name the thread that started them.
    #[serde(default)]
    pub thread_id: Option<String>,
}

impl Device {
    /// `deviceKey`.
    pub fn key(&self) -> String {
        format!("{}\u{0}{}", self.host_id, self.id)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub thread_id: String,
    pub host_id: String,
    pub device_id: String,
    pub platform: String,
}

/// `DeviceServiceState`, decoded: `easHosts` and `simlockHosts` join `hosts`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    #[serde(default)]
    pub hosts: Vec<Host>,
    #[serde(default)]
    eas_hosts: Vec<Host>,
    #[serde(default)]
    simlock_hosts: Vec<Host>,
    pub host_status: String,
    #[serde(default)]
    pub host_status_detail: Option<String>,
    #[serde(default)]
    pub host_statuses: BTreeMap<String, HostStatus>,
    #[serde(default)]
    pub devices: Vec<Device>,
    #[serde(default)]
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub booting_devices: Vec<Device>,
    #[serde(default)]
    pub onboarding_completed: bool,
    #[serde(default)]
    pub agent_access_enabled: bool,
    #[serde(default)]
    pub supports_host_retry: bool,
}

impl Default for State {
    /// `EMPTY_DEVICE_STATE`.
    fn default() -> Self {
        Self {
            hosts: Vec::new(),
            eas_hosts: Vec::new(),
            simlock_hosts: Vec::new(),
            host_status: "disabled".into(),
            host_status_detail: None,
            host_statuses: BTreeMap::new(),
            devices: Vec::new(),
            sessions: Vec::new(),
            booting_devices: Vec::new(),
            onboarding_completed: false,
            agent_access_enabled: false,
            supports_host_retry: false,
        }
    }
}

use crate::i18n::{t, t_with};

pub fn platform_name(platform: &str) -> &'static str {
    if platform == "ios" { "iOS" } else { "Android" }
}

impl State {
    pub fn parse(value: &Value) -> Option<Self> {
        let mut state: State = serde_json::from_value(value.clone()).ok()?;
        let extra = std::mem::take(&mut state.eas_hosts)
            .into_iter()
            .chain(std::mem::take(&mut state.simlock_hosts));
        state.hosts.extend(extra);
        Some(state)
    }

    pub fn enabled(&self) -> bool {
        self.host_status != "disabled"
    }

    /// `addDeviceSurface`: setup first, until it is done and the hub is on.
    pub fn needs_setup(&self) -> bool {
        !self.onboarding_completed || !self.enabled()
    }

    fn host(&self, id: &str) -> Option<&Host> {
        self.hosts.iter().find(|host| host.id == id)
    }

    pub fn host_label(&self, id: &str) -> String {
        self.host(id)
            .map_or_else(|| t("Device host"), |host| host.label.clone())
    }

    /// `deviceHubReadiness`: ready once any host is, busy while one installs or starts.
    pub fn readiness(&self) -> (bool, bool) {
        let statuses = self.host_statuses.values().map(|s| s.status.as_str());
        let ready = self.host_status == "ready" || statuses.clone().any(|s| s == "ready");
        let busy = !ready
            && std::iter::once(self.host_status.as_str())
                .chain(statuses)
                .any(|s| s == "installing" || s == "starting");
        (ready, busy)
    }

    /// `incompleteListings`.
    pub fn incomplete(status: Option<&HostStatus>) -> Vec<&'static str> {
        ["ios", "android"]
            .into_iter()
            .filter(|platform| {
                status.is_some_and(|status| {
                    status.status == "ready"
                        && (status.incomplete_platforms.iter().any(|p| p == platform)
                            || (*platform == "android" && status.android_discovery_incomplete))
                })
            })
            .collect()
    }

    pub fn android_uncertain(&self) -> bool {
        self.host_statuses
            .values()
            .any(|status| Self::incomplete(Some(status)).contains(&"android"))
    }

    pub fn local_platforms_unavailable(&self) -> bool {
        self.hosts
            .iter()
            .any(|host| host.kind == "local" && !host.platforms.iter().any(|p| p.available))
    }

    /// `platformSetupStatus`: whether a platform can open devices, and what to say about it.
    pub fn platform_status(&self, platform: &str) -> (bool, String) {
        let name = platform_name(platform);
        let has_devices = self.devices.iter().any(|d| d.platform == platform);
        if platform == "android" && !has_devices && self.android_uncertain() {
            return (
                false,
                t("The Android device list may be incomplete. Check the device host and try again."),
            );
        }
        let candidates: Vec<(&Host, &PlatformAvailability)> = self
            .hosts
            .iter()
            .flat_map(|host| {
                host.platforms
                    .iter()
                    .filter(|p| p.platform == platform)
                    .map(move |p| (host, p))
            })
            .collect();
        let supporting: Vec<&Host> = candidates
            .iter()
            .filter(|(_, p)| p.available)
            .map(|(host, _)| *host)
            .collect();
        if supporting.is_empty() {
            return (
                false,
                candidates
                    .first()
                    .and_then(|(_, p)| p.reason.clone())
                    .unwrap_or_else(|| t_with("{platform} support was not detected.", &[("platform", name)])),
            );
        }
        let ready: Vec<&&Host> = supporting
            .iter()
            .filter(|host| {
                self.host_statuses
                    .get(&host.id)
                    .is_some_and(|s| s.status == "ready")
                    || (host.kind == "local" && self.host_status == "ready")
            })
            .collect();
        if !ready.is_empty() && !has_devices {
            if ready.iter().any(|host| {
                self.host_statuses
                    .get(&host.id)
                    .is_some_and(|s| s.incomplete_platforms.iter().any(|p| p == platform))
            }) {
                return (
                    false,
                    t_with(
                        "No {platform} devices were listed because device discovery reported a problem.",
                        &[("platform", name)],
                    ),
                );
            }
            return (
                false,
                if platform == "ios" {
                    t("Xcode is installed, but no iOS Simulator is available. Install a runtime in Xcode Settings → Components.")
                } else {
                    t("The Android SDK is installed, but no Android device was found. Connect a phone with USB debugging on, or create a virtual device in Android Studio → Device Manager.")
                },
            );
        }
        let remote = supporting
            .iter()
            .all(|host| host.kind != "local")
            .then(|| supporting[0]);
        let message = match (remote, platform) {
            (Some(host), "ios") if host.kind == "eas" => t_with(
                "{host} starts iOS Simulators in the cloud with Expo Simulators.",
                &[("host", &host.label)],
            ),
            (Some(host), _) if host.kind == "eas" => t_with(
                "{host} starts Android emulators in the cloud with Expo Simulators.",
                &[("host", &host.label)],
            ),
            (Some(host), "ios") => {
                t_with("Xcode and iOS Simulator are available on {host}.", &[("host", &host.label)])
            }
            (Some(host), _) => t_with(
                "The Android SDK and Emulator are available on {host}.",
                &[("host", &host.label)],
            ),
            (None, "ios") => t("Xcode and iOS Simulator are available."),
            (None, _) => t("The Android SDK is available."),
        };
        (true, message)
    }

    /// `deviceHostDiagnostics`: warnings a ready host carries.
    pub fn diagnostics(&self) -> Vec<(String, String, Vec<&'static str>)> {
        self.hosts
            .iter()
            .filter_map(|host| {
                let status = self.host_statuses.get(&host.id);
                let detail = status
                    .and_then(|s| s.detail.clone())
                    .or_else(|| (host.kind == "local").then(|| self.host_status_detail.clone())?)?;
                let ready = status.map_or(self.host_status.as_str(), |s| s.status.as_str());
                (ready == "ready").then(|| (host.label.clone(), detail, Self::incomplete(status)))
            })
            .collect()
    }

    /// `hostDiagnostics` for one device's host, as its tools panel shows them.
    pub fn diagnostics_for(&self, host_id: &str) -> Option<String> {
        let host = self.host(host_id)?;
        let status = self.host_statuses.get(&host.id);
        let detail = status
            .and_then(|s| s.detail.clone())
            .or_else(|| (host.kind == "local").then(|| self.host_status_detail.clone()).flatten())?;
        let ready = status.map_or(self.host_status.as_str(), |s| s.status.as_str());
        (ready == "ready").then_some(detail)
    }

    /// `groupDevices`: iOS then Android, running first, then by name.
    pub fn groups(&self) -> Vec<(&'static str, Vec<&Device>)> {
        ["ios", "android"]
            .into_iter()
            .filter_map(|platform| {
                let mut devices: Vec<&Device> = self
                    .devices
                    .iter()
                    .filter(|d| d.platform == platform)
                    .collect();
                devices.sort_by(|a, b| b.booted.cmp(&a.booted).then_with(|| a.name.cmp(&b.name)));
                (!devices.is_empty()).then_some((platform, devices))
            })
            .collect()
    }

    /// The session a thread has on a device, and that device.
    pub fn session_device(&self, thread_id: &str, host_id: &str, device_id: &str) -> Option<&Device> {
        self.sessions
            .iter()
            .find(|s| s.thread_id == thread_id && s.host_id == host_id && s.device_id == device_id)?;
        self.devices
            .iter()
            .find(|d| d.host_id == host_id && d.id == device_id)
    }

    pub fn has_android_devices_or_reason(&self) -> bool {
        self.devices.iter().any(|d| d.platform == "android")
            || self
                .hosts
                .iter()
                .flat_map(|h| &h.platforms)
                .any(|p| p.platform == "android" && !p.available)
    }
}

/// `DeviceSettings`: what the host last read or set; a missing field is one it can't report.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub appearance: Option<String>,
    #[serde(default)]
    pub text_size: Option<String>,
    #[serde(default)]
    pub reduce_motion: Option<bool>,
    #[serde(default)]
    pub increase_contrast: Option<bool>,
    #[serde(default)]
    pub reduce_transparency: Option<bool>,
    #[serde(default)]
    pub show_borders: Option<bool>,
    #[serde(default)]
    pub voice_over: Option<bool>,
    #[serde(default)]
    pub liquid_glass: Option<String>,
    #[serde(default)]
    pub color_filter: Option<String>,
    #[serde(default)]
    pub network_enabled: Option<bool>,
}

impl Settings {
    /// A `setToggle` setting's value.
    pub fn toggle(&self, setting: &str) -> Option<bool> {
        match setting {
            "reduceMotion" => self.reduce_motion,
            "increaseContrast" => self.increase_contrast,
            "reduceTransparency" => self.reduce_transparency,
            "showBorders" => self.show_borders,
            "voiceOver" => self.voice_over,
            "networkEnabled" => self.network_enabled,
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct ForegroundApp {
    pub id: String,
}

/// `DeviceDetail`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub foreground_app: Option<ForegroundApp>,
}

impl Detail {
    pub fn parse(value: &Value) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }
}

/// `groupDevices` headings.
pub fn group_title(platform: &str, devices: &[&Device]) -> &'static str {
    match (platform, devices.iter().any(|d| d.physical)) {
        ("ios", true) => "iOS Devices",
        (_, true) => "Android Devices",
        ("ios", false) => "iOS Simulators",
        _ => "Android Emulators",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state(value: Value) -> State {
        State::parse(&value).unwrap()
    }

    #[test]
    fn the_empty_state_needs_setup() {
        let state = State::default();
        assert!(state.needs_setup());
        assert_eq!(state.readiness(), (false, false));
    }

    #[test]
    fn readiness_counts_remote_hosts() {
        let state = state(json!({
            "hosts": [{"id": "local", "label": "This Mac", "kind": "local", "platforms": [],
                "hubInstalled": false, "agentDeviceInstalled": false}],
            "easHosts": [{"id": "eas", "label": "Expo", "kind": "eas",
                "platforms": [{"platform": "ios", "available": true}],
                "hubInstalled": true, "agentDeviceInstalled": false}],
            "hostStatus": "idle",
            "hostStatuses": {"eas": {"status": "ready"}},
            "devices": [], "sessions": [], "onboardingCompleted": true,
            "agentAccessEnabled": false, "hubBasePath": "/api/device-hub", "revision": 1,
        }));
        assert_eq!(state.hosts.len(), 2);
        assert_eq!(state.readiness(), (true, false));
        assert!(!state.needs_setup());
        let (ready, message) = state.platform_status("ios");
        assert!(!ready);
        assert!(message.starts_with("Xcode is installed"));
        let (ready, message) = state.platform_status("android");
        assert!(!ready);
        assert_eq!(message, "Android support was not detected.");
    }

    #[test]
    fn devices_group_running_first() {
        let device = |name: &str, platform: &str, booted: bool| {
            json!({"hostId": "local", "id": name, "platform": platform, "name": name,
                "version": "18", "booted": booted, "physical": false})
        };
        let state = state(json!({
            "hosts": [], "hostStatus": "ready", "hostStatuses": {},
            "devices": [device("B", "ios", false), device("A", "ios", false),
                device("C", "ios", true), device("P", "android", false)],
            "sessions": [], "onboardingCompleted": true, "agentAccessEnabled": false,
            "hubBasePath": "", "revision": 2,
        }));
        let groups = state.groups();
        let names: Vec<&str> = groups[0].1.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["C", "A", "B"]);
        assert_eq!(group_title(groups[1].0, &groups[1].1), "Android Emulators");
    }

    #[test]
    fn details_read_what_the_host_reports() {
        let detail = Detail::parse(&json!({
            "hostId": "local", "deviceId": "phone", "readAt": "now",
            "settings": {"appearance": "dark", "reduceMotion": true, "location": null},
            "foregroundApp": {"id": "com.example", "name": "Example"},
        }))
        .unwrap();
        assert_eq!(detail.settings.appearance.as_deref(), Some("dark"));
        assert_eq!(detail.settings.toggle("reduceMotion"), Some(true));
        assert_eq!(detail.settings.toggle("voiceOver"), None);
        assert_eq!(detail.foreground_app.map(|a| a.id).as_deref(), Some("com.example"));
    }
}
