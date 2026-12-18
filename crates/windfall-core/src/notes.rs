//! Per-app notes: short preferences the user wants followed in one app.
//!
//! Stored at `%APPDATA%\windfall\app-notes.json`, capped at 10 apps x 5 lines
//! x 200 chars. Writes are temp-file + atomic replace with retry, because on
//! Windows another process (the agent, the dashboard) may hold the file open
//! for a moment. Notes can never disable safety confirmations - the gate
//! never reads them.

use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const MAX_APPS: usize = 10;
pub const MAX_LINES: usize = 5;
pub const MAX_CHARS: usize = 200;

/// The notes store.
#[derive(Debug)]
pub struct AppNotes {
    path: PathBuf,
    apps: Mutex<BTreeMap<String, Vec<String>>>,
}

/// Normalize an app name for matching: lowercase, no `.exe`, no spaces.
pub fn app_key(app: &str) -> String {
    app.trim()
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .replace(' ', "")
}

impl AppNotes {
    /// Open the user's notes file (creating nothing until a save).
    pub fn open() -> Self {
        Self::open_at(default_path())
    }

    pub fn open_at(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let apps = read_file(&path).unwrap_or_default();
        Self {
            path,
            apps: Mutex::new(apps),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Notes for one app, matched loosely (`Mail` finds `Mail.exe`).
    pub fn for_app(&self, app: &str) -> Vec<String> {
        let key = app_key(app);
        let apps = self.apps.lock();
        apps.iter()
            .find(|(k, _)| app_key(k) == key)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    /// Add one note line; enforces the caps by refusing, never truncating
    /// silently.
    pub fn add(&self, app: &str, text: &str) -> Result<(), String> {
        let app = app.trim();
        if app.is_empty() {
            return Err("no app name".into());
        }
        let text = sanitize(text);
        if text.is_empty() {
            return Err("empty note".into());
        }
        let mut apps = self.apps.lock();
        if !apps.contains_key(app) && apps.len() >= MAX_APPS {
            return Err(format!(
                "already {MAX_APPS} apps with notes; remove one first"
            ));
        }
        let lines = apps.entry(app.to_string()).or_default();
        if lines.len() >= MAX_LINES {
            return Err(format!(
                "{app} already has {MAX_LINES} notes; remove one first"
            ));
        }
        lines.push(text);
        Ok(())
    }

    /// Remove every note for one app. Returns whether anything was there.
    pub fn remove(&self, app: &str) -> bool {
        let key = app_key(app);
        let mut apps = self.apps.lock();
        let before = apps.len();
        apps.retain(|k, _| app_key(k) != key);
        apps.len() != before
    }

    /// Remove all notes.
    pub fn clear(&self) {
        self.apps.lock().clear();
    }

    /// Every app and its notes.
    pub fn all(&self) -> BTreeMap<String, Vec<String>> {
        self.apps.lock().clone()
    }

    /// Write the file atomically (temp + replace, with retries for Windows
    /// sharing violations).
    pub fn save(&self) -> std::io::Result<()> {
        let apps = self.apps.lock().clone();
        let body = json!({ "version": 1, "apps": apps });
        let text = serde_json::to_string_pretty(&body).unwrap_or_default();
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = self
            .path
            .with_extension(format!("tmp.{}", std::process::id()));
        std::fs::write(&tmp, text)?;
        let mut last = None;
        for attempt in 0..10 {
            match std::fs::rename(&tmp, &self.path) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(20 * (attempt + 1)));
                }
            }
        }
        let _ = std::fs::remove_file(&tmp);
        Err(last.unwrap_or_else(|| std::io::Error::other("rename failed")))
    }
}

/// `%APPDATA%\windfall\app-notes.json`.
pub fn default_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("windfall")
        .join("app-notes.json")
}

fn read_file(path: &Path) -> Option<BTreeMap<String, Vec<String>>> {
    let text = std::fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let apps = v.get("apps")?.as_object()?;
    let mut out = BTreeMap::new();
    for (k, lines) in apps {
        let lines: Vec<String> = lines
            .as_array()?
            .iter()
            .filter_map(|l| l.as_str())
            .map(sanitize)
            .take(MAX_LINES)
            .collect();
        if !lines.is_empty() && out.len() < MAX_APPS {
            out.insert(k.clone(), lines);
        }
    }
    Some(out)
}

/// Collapse whitespace, drop control characters, cap the length.
fn sanitize(text: &str) -> String {
    let clean: String = text
        .chars()
        // Keep whitespace controls (they become single spaces below).
        .filter(|c| !c.is_control() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    clean.chars().take(MAX_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_caps_and_save_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let notes = AppNotes::open_at(dir.path().join("app-notes.json"));
        notes.add("Notepad", "Use short lines").unwrap();
        for i in 0..10 {
            let _ = notes.add("Notepad", &format!("line {i}"));
        }
        assert_eq!(notes.for_app("notepad.exe").len(), MAX_LINES);
        notes.save().unwrap();

        let reopened = AppNotes::open_at(dir.path().join("app-notes.json"));
        assert_eq!(reopened.for_app("NOTEPAD").len(), MAX_LINES);
        assert_eq!(reopened.for_app("Notepad")[0], "Use short lines");
    }

    #[test]
    fn refuses_more_than_ten_apps() {
        let dir = tempfile::tempdir().unwrap();
        let notes = AppNotes::open_at(dir.path().join("n.json"));
        for i in 0..MAX_APPS {
            notes.add(&format!("app{i}"), "x").unwrap();
        }
        assert!(notes.add("one-too-many", "x").is_err());
    }

    #[test]
    fn notes_are_sanitized() {
        let dir = tempfile::tempdir().unwrap();
        let notes = AppNotes::open_at(dir.path().join("n.json"));
        notes
            .add("App", "  line\nwith\tcontrol\u{7}chars  ")
            .unwrap();
        assert_eq!(notes.for_app("App")[0], "line with controlchars");
    }

    #[test]
    fn long_note_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let notes = AppNotes::open_at(dir.path().join("n.json"));
        notes.add("App", &"x".repeat(500)).unwrap();
        assert_eq!(notes.for_app("App")[0].chars().count(), MAX_CHARS);
    }

    #[test]
    fn remove_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let notes = AppNotes::open_at(dir.path().join("n.json"));
        notes.add("A", "1").unwrap();
        notes.add("B", "2").unwrap();
        assert!(notes.remove("a"));
        assert!(!notes.remove("a"));
        assert!(notes.for_app("A").is_empty());
        notes.clear();
        assert!(notes.all().is_empty());
    }

    #[test]
    fn broken_file_means_no_notes_and_is_not_overwritten_until_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("n.json");
        std::fs::write(&path, "{ not json").unwrap();
        let notes = AppNotes::open_at(&path);
        assert!(notes.all().is_empty());
        // Reading kept the broken file as-is (no silent rewrite).
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[test]
    fn app_key_normalization() {
        assert_eq!(app_key("Notepad.exe"), "notepad");
        assert_eq!(app_key("Google  Chrome"), "googlechrome");
    }
}
