//! Per-app instructions editor (`%USERPROFILE%\.freefall\app-notes.json` / `freefall notes`).
//!
//! 1:1 port of `app/Sources/FreefallApp/AppNotesModel.swift`.

use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
pub struct AppNotesStore {
    pub notes: BTreeMap<String, Vec<String>>,
}

impl AppNotesStore {
    pub fn file_path() -> PathBuf {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        home.join(".freefall").join("app-notes.json")
    }

    pub fn load() -> Self {
        let p = Self::file_path();
        let Ok(raw) = std::fs::read_to_string(&p) else {
            return Self::default();
        };
        let notes = serde_json::from_str(&raw).unwrap_or_default();
        Self { notes }
    }

    pub fn save(&self) -> Result<(), String> {
        let p = Self::file_path();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(&self.notes).map_err(|e| e.to_string())?;
        std::fs::write(&p, json).map_err(|e| e.to_string())
    }

    pub fn add_note(&mut self, app: &str, line: &str) -> Result<(), String> {
        let app = app.trim().to_ascii_lowercase();
        let line = line.trim();
        if app.is_empty() || line.is_empty() {
            return Err("App name and instruction cannot be empty.".into());
        }
        self.notes.entry(app).or_default().push(line.to_string());
        self.save()
    }

    pub fn remove_app(&mut self, app: &str) -> Result<(), String> {
        self.notes.remove(&app.trim().to_ascii_lowercase());
        self.save()
    }
}
