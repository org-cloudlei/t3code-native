//! What the pull request, issue and usage pages remember on this device. The web keeps each in
//! its own local-storage key (`t3.pullRequests.preferences`, `t3.issues.savedViews`, …); this
//! client keeps the same values under the same keys in one `pages.json` beside the preferences.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::path::PathBuf;

pub const PULL_REQUEST_PREFERENCES: &str = "t3.pullRequests.preferences";
pub const PULL_REQUEST_VIEWS: &str = "t3.pullRequests.savedViews";
pub const ISSUE_PREFERENCES: &str = "t3.issues.preferences";
pub const ISSUE_VIEWS: &str = "t3.issues.savedViews";
pub const USAGE_PREFERENCES: &str = "t3code:usage-page-preferences:v1";

fn path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("T3CODE_GPUI_PREFS_DIR") {
        return Some(PathBuf::from(dir).join("pages.json"));
    }
    Some(dirs::config_dir()?.join("t3code-gpui").join("pages.json"))
}

fn load_all() -> Map<String, Value> {
    path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The stored value, or `None` when it is missing or no longer decodes (the web falls back to
/// its defaults the same way).
pub fn read<T: DeserializeOwned>(key: &str) -> Option<T> {
    serde_json::from_value(load_all().remove(key)?).ok()
}

/// Rewrites one key; the others stay as another page last wrote them.
pub fn write<T: Serialize>(key: &str, value: &T) {
    let Some(path) = path() else { return };
    let Ok(value) = serde_json::to_value(value) else {
        return;
    };
    let mut all = load_all();
    all.insert(key.to_owned(), value);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&all) {
        let _ = std::fs::write(path, bytes);
    }
}

/// `SavedView`: a named list scope kept on this device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedView<P> {
    pub id: String,
    pub name: String,
    pub preferences: P,
}

pub const SAVED_VIEW_NAME_MAX_LENGTH: usize = 80;

/// `savedViewNameError`: names are required, bounded and unique on the page.
pub fn saved_view_name_error<P>(
    name: &str,
    views: &[SavedView<P>],
    editing: Option<&str>,
) -> Option<&'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Some("Enter a name for this view.");
    }
    if name.chars().count() > SAVED_VIEW_NAME_MAX_LENGTH {
        return Some("Use 80 characters or fewer.");
    }
    views
        .iter()
        .any(|view| {
            Some(view.id.as_str()) != editing && view.name.to_lowercase() == name.to_lowercase()
        })
        .then_some("A view with this name already exists.")
}

#[cfg(test)]
mod tests {
    use super::{SavedView, saved_view_name_error};

    #[test]
    fn view_names_are_required_and_unique() {
        let views = vec![SavedView {
            id: "a".into(),
            name: "Mine".into(),
            preferences: (),
        }];
        assert_eq!(saved_view_name_error("  ", &views, None), Some("Enter a name for this view."));
        assert!(saved_view_name_error("mine", &views, None).is_some());
        assert_eq!(saved_view_name_error("mine", &views, Some("a")), None);
        assert_eq!(saved_view_name_error("Other", &views, None), None);
    }
}
