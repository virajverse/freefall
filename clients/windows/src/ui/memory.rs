//! Local task and preference memory for the Windows client.
//!
//! The contents stay under the current user's profile. Only the bounded
//! context string is sent to the connected brain through `memory.set`.

use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_TASKS: usize = 12;
const MAX_PREFERENCES: usize = 12;
const MAX_ENTRY_CHARS: usize = 200;
const MAX_CONTEXT_CHARS: usize = 1500;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MemoryEntry {
    pub text: String,
    pub at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryContents {
    #[serde(default = "version_one")]
    pub version: u8,
    #[serde(default)]
    pub tasks: Vec<MemoryEntry>,
    #[serde(default)]
    pub preferences: Vec<MemoryEntry>,
}

fn version_one() -> u8 {
    1
}

impl Default for MemoryContents {
    fn default() -> Self {
        Self {
            version: 1,
            tasks: Vec::new(),
            preferences: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MemoryStore {
    contents: MemoryContents,
    load_error: Option<String>,
}

impl MemoryStore {
    fn path() -> PathBuf {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        home.join(".freefall").join("memory.json")
    }

    pub fn load() -> Self {
        let bytes = match fs::read(Self::path()) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => return Self { load_error: Some(format!("Cannot read memory: {e}")), ..Self::default() },
        };
        let contents = match serde_json::from_slice::<MemoryContents>(&bytes) {
            Ok(contents) => contents,
            Err(e) => return Self { load_error: Some(format!("Memory file is invalid: {e}")), ..Self::default() },
        };
        if contents.version != 1 {
            return Self { load_error: Some("Memory file has an unsupported version.".into()), ..Self::default() };
        }
        Self { contents, load_error: None }
    }

    pub fn load_error(&self) -> Option<&str> { self.load_error.as_deref() }

    pub fn counts(&self) -> (usize, usize) {
        (self.contents.tasks.len(), self.contents.preferences.len())
    }

    pub fn record_task(&mut self, task: &str) -> Result<bool, String> {
        if let Some(error) = &self.load_error { return Err(error.clone()); }
        let Some(task) = clean(task) else { return Ok(false) };
        let previous = self.contents.clone();
        let at = iso8601_now();
        self.contents.tasks.retain(|e| !e.text.eq_ignore_ascii_case(&task));
        self.contents.tasks.insert(
            0,
            MemoryEntry {
                text: task.clone(),
                at: at.clone(),
            },
        );
        self.contents.tasks.truncate(MAX_TASKS);
        if let Some(pref) = stated_preference(task.as_str()).and_then(clean) {
            self.contents
                .preferences
                .retain(|e| !e.text.eq_ignore_ascii_case(&pref));
            self.contents.preferences.insert(0, MemoryEntry { text: pref, at });
            self.contents.preferences.truncate(MAX_PREFERENCES);
        }
        match self.save() {
            Ok(()) => Ok(true),
            Err(error) => { self.contents = previous; Err(error) }
        }
    }

    pub fn context(&self, enabled: bool) -> String {
        if !enabled {
            return String::new();
        }
        let mut lines = Vec::new();
        if !self.contents.preferences.is_empty() {
            lines.push(format!(
                "Stated preferences: {}",
                self.contents
                    .preferences
                    .iter()
                    .map(|e| e.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" | ")
            ));
        }
        if !self.contents.tasks.is_empty() {
            lines.push(format!(
                "Recent tasks (newest first): {}",
                self.contents
                    .tasks
                    .iter()
                    .map(|e| e.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" | ")
            ));
        }
        lines.join("\n").chars().take(MAX_CONTEXT_CHARS).collect()
    }

    pub fn clear(&mut self) -> Result<(), String> {
        let path = Self::path();
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot clear memory: {e}")),
        }
        self.contents = MemoryContents::default();
        self.load_error = None;
        Ok(())
    }

    fn save(&self) -> Result<(), String> {
        let path = Self::path();
        let parent = path.parent().ok_or("memory path has no parent")?;
        fs::create_dir_all(parent).map_err(|e| format!("cannot create memory folder: {e}"))?;
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".memory-{}-{n}.tmp", std::process::id()));
        let bytes = serde_json::to_vec_pretty(&self.contents).map_err(|e| format!("cannot encode memory: {e}"))?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("cannot create memory file: {e}"))?;
        if let Err(e) = file.write_all(&bytes).and_then(|_| file.sync_all()) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("cannot write memory file: {e}"));
        }
        drop(file);
        let result = replace_file(&tmp, &path);
        if result.is_err() { let _ = fs::remove_file(&tmp); }
        result
    }
}

#[cfg(windows)]
fn replace_file(from: &std::path::Path, to: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        MoveFileExW(
            windows::core::PCWSTR(from.as_ptr()),
            windows::core::PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| format!("cannot replace memory file: {e}"))
}

#[cfg(not(windows))]
fn replace_file(from: &std::path::Path, to: &std::path::Path) -> Result<(), String> {
    fs::rename(from, to).map_err(|e| format!("cannot replace memory file: {e}"))
}

fn clean(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    if ["password", "passcode", "api key", "secret", "token"]
        .iter()
        .any(|s| lower.contains(s))
    {
        return None;
    }
    let words: Vec<&str> = text.split_whitespace().filter(|word| !looks_secret(word)).collect();
    let clean = words.join(" ");
    if clean.is_empty() {
        return None;
    }
    Some(clean.chars().take(MAX_ENTRY_CHARS).collect())
}

fn looks_secret(word: &str) -> bool {
    let core = word.trim_matches(|c: char| c.is_ascii_punctuation());
    core.len() >= 20
        && core.chars().any(|c| c.is_ascii_digit())
        && core.chars().any(|c| c.is_ascii_alphabetic())
        && core.chars().all(|c| c.is_ascii_alphanumeric() || "-_./+=".contains(c))
}

fn stated_preference(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase();
    for prefix in ["remember that ", "remember: ", "remember "] {
        if lower.starts_with(prefix) {
            return Some(text.get(prefix.len()..)?);
        }
    }
    for prefix in [
        "i prefer ",
        "i always ",
        "i never ",
        "i like ",
        "i use ",
        "call me ",
        "always ",
        "never ",
        "my name is ",
    ] {
        if lower.starts_with(prefix) {
            return Some(text);
        }
    }
    None
}

fn iso8601_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        day_seconds / 3600,
        (day_seconds / 60) % 60,
        day_seconds % 60
    )
}

// Gregorian civil date from days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month, day)
}
