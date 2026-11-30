//! Client preferences (`ClientSettingsSchema` in `packages/contracts/src/settings.ts`). The web
//! keeps them per device in local storage; this client keeps them in a JSON file.

use crate::model::terminal::DrawerState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemePreference {
    System,
    Light,
    Dark,
}

/// `t3code:theme-halves:v1`: palettes picked for one appearance only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeHalves {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark: Option<String>,
}

impl ThemeHalves {
    pub fn is_empty(&self) -> bool {
        self.light.is_none() && self.dark.is_none()
    }

    pub fn slot(&mut self, dark: bool) -> &mut Option<String> {
        if dark {
            &mut self.dark
        } else {
            &mut self.light
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    /// The appearance mode (`t3code:theme-appearance-mode`).
    pub theme: ThemePreference,
    /// The palette both appearances use when it names one (`t3code:theme`); `None` is the
    /// stock T3 Code theme.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme_palette: Option<String>,
    #[serde(skip_serializing_if = "ThemeHalves::is_empty")]
    pub theme_halves: ThemeHalves,
    /// `"steer"` or `"queue"`: what Enter does while a run works.
    pub follow_up_behavior: String,
    pub confirm_thread_delete: bool,
    pub confirm_thread_archive: bool,
    pub confirm_thread_unpin: bool,
    /// `sidebarWorkingShelfEnabled`.
    pub working_shelf: bool,
    pub sidebar_width: Option<f32>,
    /// The terminal drawer by thread (the web's `t3code:terminal-state:v1`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub terminal_drawers: BTreeMap<String, DrawerState>,
    /// The right panel by thread (the web's `t3code:right-panel-state:v2` and panel widths).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub right_panels: BTreeMap<String, crate::model::right_panel::PanelState>,
    /// `sidebarProjectScopeKeys`: the projects the sidebar is filtered to; empty shows all.
    pub sidebar_project_scope: Vec<String>,
    /// `projectExpandedById`: project folders the user opened or closed; unlisted ones are open.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub project_expanded: BTreeMap<String, bool>,
    /// Host pressure notices hidden on this device (`t3code:host-pressure-dismissals`).
    #[serde(default)]
    pub host_pressure_dismissals: Vec<crate::model::host_pressure::Dismissal>,
    /// The editor "Open in" uses (`t3code:last-editor` in the web's local storage).
    pub last_editor: Option<String>,
    /// Themes made, imported or duplicated on this device (`t3code:themes:v1`), in the web's
    /// stored form; `theme::custom` reads and writes them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub custom_themes: Vec<serde_json::Value>,
    /// The other `ClientSettings`, by their web key. Settings reads them through
    /// `ui::settings::client_value`, which supplies the web defaults.
    #[serde(flatten)]
    pub client: serde_json::Map<String, serde_json::Value>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            theme_palette: None,
            theme_halves: ThemeHalves::default(),
            follow_up_behavior: "steer".into(),
            confirm_thread_delete: true,
            confirm_thread_archive: false,
            confirm_thread_unpin: false,
            working_shelf: true,
            sidebar_width: None,
            terminal_drawers: BTreeMap::new(),
            right_panels: BTreeMap::new(),
            sidebar_project_scope: Vec::new(),
            project_expanded: BTreeMap::new(),
            host_pressure_dismissals: Vec::new(),
            last_editor: None,
            custom_themes: Vec::new(),
            client: serde_json::Map::new(),
        }
    }
}

fn path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("T3CODE_GPUI_PREFS_DIR") {
        return Some(PathBuf::from(dir).join("preferences.json"));
    }
    Some(
        dirs::config_dir()?
            .join("t3code-gpui")
            .join("preferences.json"),
    )
}

impl Prefs {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(path, bytes);
        }
    }

    pub fn steers(&self) -> bool {
        self.follow_up_behavior != "queue"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults() {
        let prefs: Prefs = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(prefs.theme, ThemePreference::Dark);
        assert!(prefs.steers());
        assert!(prefs.confirm_thread_delete);
    }

    #[test]
    fn theme_palettes_round_trip_and_stay_out_of_the_client_map() {
        let prefs: Prefs = serde_json::from_str(
            r#"{"theme":"dark","themePalette":"grove","themeHalves":{"light":"t3-chat"}}"#,
        )
        .unwrap();
        assert_eq!(prefs.theme_palette.as_deref(), Some("grove"));
        assert_eq!(prefs.theme_halves.light.as_deref(), Some("t3-chat"));
        assert!(prefs.client.is_empty());
        let saved = serde_json::to_value(Prefs::default()).unwrap();
        assert!(saved.get("themePalette").is_none() && saved.get("themeHalves").is_none());
    }

    #[test]
    fn unmodelled_client_settings_round_trip() {
        let prefs: Prefs =
            serde_json::from_str(r#"{"theme":"light","diffLayout":"split"}"#).unwrap();
        assert_eq!(prefs.client["diffLayout"], "split");
        let saved = serde_json::to_value(&prefs).unwrap();
        assert_eq!(saved["diffLayout"], "split");
        assert_eq!(saved["theme"], "light");
    }
}
