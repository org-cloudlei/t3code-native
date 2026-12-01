//! Captures waiting for the composer (`listPending`, `read`, `acknowledge` in
//! `DesktopSnapShot.ts`): `<id>.png` beside `<id>.json`, each written to a temporary name and
//! renamed, so a reader never sees half a capture.

use super::accessibility::Accessibility;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// `SnapShotSource`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub kind: String,
    pub captured_at: String,
    pub app_name: String,
    pub window_title: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub accessible_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub accessibility: Option<Accessibility>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub app_identifier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub app_icon_data_url: Option<String>,
}

/// `DesktopPendingSnapShot`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub source: Source,
}

/// `DesktopSnapShotId`: hex digits and dashes, at most 64.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn valid(pending: &Pending) -> bool {
    valid_id(&pending.id)
        && pending.mime_type == "image/png"
        && pending.source.kind == "snap-shot"
        && !pending.source.app_name.trim().is_empty()
}

#[derive(Clone, Debug)]
pub struct Store {
    pub directory: PathBuf,
}

impl Store {
    pub fn new(directory: PathBuf) -> Self {
        Store { directory }
    }

    fn file(&self, id: &str, suffix: &str) -> PathBuf {
        self.directory.join(format!("{id}{suffix}"))
    }

    pub fn temp_png(&self, id: &str) -> PathBuf {
        self.file(id, ".tmp.png")
    }

    pub fn prepare(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.directory)
    }

    pub fn persist(&self, pending: &Pending, png: &[u8], temp_ready: bool) -> Result<(), String> {
        let temp = self.temp_png(&pending.id);
        if !temp_ready {
            std::fs::write(&temp, png).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&temp, self.file(&pending.id, ".png")).map_err(|e| e.to_string())?;
        let json = serde_json::to_string(pending).map_err(|e| e.to_string())?;
        let metadata = self.file(&pending.id, ".json");
        let staged = self.file(&pending.id, ".json.tmp");
        std::fs::write(&staged, json).map_err(|e| e.to_string())?;
        std::fs::rename(&staged, metadata).map_err(|e| e.to_string())
    }

    pub fn discard(&self, id: &str) {
        for suffix in [".png", ".tmp.png", ".json", ".json.tmp"] {
            let _ = std::fs::remove_file(self.file(id, suffix));
        }
    }

    /// Oldest first; unreadable entries are skipped.
    pub fn list(&self) -> Result<Vec<Pending>, String> {
        let entries = match std::fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.to_string()),
        };
        let mut pending: Vec<Pending> = entries
            .flatten()
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.ends_with(".json") && !name.ends_with(".json.tmp")
            })
            .filter_map(|entry| std::fs::read(entry.path()).ok())
            .filter_map(|bytes| serde_json::from_slice::<Pending>(&bytes).ok())
            .filter(valid)
            .collect();
        pending.sort_by(|a, b| a.source.captured_at.cmp(&b.source.captured_at));
        Ok(pending)
    }

    /// The capture and its PNG.
    pub fn read(&self, id: &str) -> Result<(Pending, Vec<u8>), String> {
        if !valid_id(id) {
            return Err("Invalid snapshot id.".into());
        }
        let metadata = std::fs::read(self.file(id, ".json")).map_err(|e| e.to_string())?;
        let pending: Pending = serde_json::from_slice(&metadata).map_err(|e| e.to_string())?;
        if !valid(&pending) {
            return Err("Invalid snapshot.".into());
        }
        let png = std::fs::read(self.file(id, ".png")).map_err(|e| e.to_string())?;
        Ok((pending, png))
    }

    pub fn acknowledge(&self, id: &str) -> Result<(), String> {
        for suffix in [".json", ".png"] {
            match std::fs::remove_file(self.file(id, suffix)) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.to_string()),
                _ => {}
            }
        }
        Ok(())
    }
}

/// This app's own capture folder; never the Electron install's.
pub fn default_directory() -> PathBuf {
    if let Some(dir) = std::env::var_os("T3CODE_GPUI_PREFS_DIR") {
        return Path::new(&dir).join("snap-shots");
    }
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("t3code-gpui")
        .join("snap-shots")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(id: &str, at: &str) -> Pending {
        Pending {
            id: id.into(),
            name: format!("window-{at}.png"),
            mime_type: "image/png".into(),
            size_bytes: 3,
            source: Source {
                kind: "snap-shot".into(),
                captured_at: at.into(),
                app_name: "Editor".into(),
                window_title: "Notes".into(),
                accessible_text: None,
                accessibility: None,
                app_identifier: None,
                app_icon_data_url: None,
            },
        }
    }

    #[test]
    fn persists_lists_reads_and_acknowledges_in_capture_order() {
        let dir = std::env::temp_dir().join(format!("t3-snapshot-store-{}", uuid::Uuid::new_v4()));
        let store = Store::new(dir.clone());
        assert_eq!(store.list().unwrap(), vec![]);
        store.prepare().unwrap();
        store.persist(&pending("bb", "2026-01-02T00:00:00.000Z"), &[1, 2, 3], false).unwrap();
        store.persist(&pending("aa", "2026-01-01T00:00:00.000Z"), &[4, 5, 6], false).unwrap();
        std::fs::write(dir.join("cc.json"), "not json").unwrap();
        std::fs::write(dir.join("dd.json.tmp"), "{}").unwrap();
        let ids: Vec<String> = store.list().unwrap().into_iter().map(|p| p.id).collect();
        assert_eq!(ids, vec!["aa", "bb"]);
        let (read, png) = store.read("bb").unwrap();
        assert_eq!((read.id.as_str(), png), ("bb", vec![1, 2, 3]));
        assert!(store.read("../escape").is_err());
        store.acknowledge("bb").unwrap();
        assert!(store.read("bb").is_err());
        store.discard("aa");
        assert_eq!(store.list().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn writes_the_wire_shape() {
        let json = serde_json::to_value(pending("ab", "2026-01-01T00:00:00.000Z")).unwrap();
        assert_eq!(json["mimeType"], "image/png");
        assert_eq!(json["source"]["capturedAt"], "2026-01-01T00:00:00.000Z");
        assert!(json["source"].get("accessibleText").is_none());
    }
}
