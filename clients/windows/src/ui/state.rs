//! App-wide state, persistent Settings, HistoryStore, and TaskBook.
//!
//! 1:1 port of `app/Sources/FreefallApp/AppState.swift`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use freefall_client_core::buddy::{BuddySpeed, BuddyState};
use freefall_protocol::{Mode, TaskUpdated};
use serde::{Deserialize, Serialize};

use super::dpapi_keys::data_dir;
use super::memory::MemoryStore;
use super::theme::ThemeMode;
use super::view_state::{ConnectionStatus, MenuBarActivity, ModelOffer};

pub const DEFAULT_PROVIDER_SPEC: &str = "openrouter:google/gemini-3.1-flash-lite";
pub const DEFAULT_STT_SPEC: &str = "groq:whisper-large-v3-turbo";
pub const DEFAULT_TTS_ENGINE: &str = "edge";
pub const DEFAULT_TTS_VOICE: &str = "en-US-ChristopherNeural";
pub const DEFAULT_TTS_RATE: &str = "+0%";
pub const DEFAULT_TTS_SERVER_URL: &str = "http://127.0.0.1:5050";
pub const DEFAULT_UI_BRAIN_PORT: u16 = 63749;
pub const DEFAULT_UI_BRAIN_URL: &str = "ws://127.0.0.1:63749/v1/session";

fn default_stt_spec() -> String {
    DEFAULT_STT_SPEC.to_string()
}
fn default_tts_engine() -> String {
    DEFAULT_TTS_ENGINE.to_string()
}
fn default_tts_voice() -> String {
    DEFAULT_TTS_VOICE.to_string()
}
fn default_tts_rate() -> String {
    DEFAULT_TTS_RATE.to_string()
}
fn default_tts_server_url() -> String {
    DEFAULT_TTS_SERVER_URL.to_string()
}
fn default_pointer_tolerance() -> String {
    "standard".into()
}

static ACTIVE_THEME_MODE: AtomicU8 = AtomicU8::new(0);

pub fn set_active_theme_mode(mode: ThemeMode) {
    let v = match mode {
        ThemeMode::System => 0,
        ThemeMode::Light => 1,
        ThemeMode::Dark => 2,
    };
    ACTIVE_THEME_MODE.store(v, Ordering::Relaxed);
}

pub fn active_theme_mode() -> ThemeMode {
    match ACTIVE_THEME_MODE.load(Ordering::Relaxed) {
        1 => ThemeMode::Light,
        2 => ThemeMode::Dark,
        _ => ThemeMode::System,
    }
}

pub fn split_provider_spec(spec: &str) -> (&str, &str) {
    let s = spec.trim();
    match s.split_once(':') {
        Some((v, m)) => (v.trim(), m.trim()),
        None if s.is_empty() => ("openrouter", "google/gemini-3.1-flash-lite"),
        None => (s, ""),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepStatus {
    Done,
    Active,
    Waiting,
    Todo,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub line: String,
    pub text: String,
    pub status: StepStatus,
    pub ok: bool,
    #[serde(default)]
    pub via: String,
    #[serde(default)]
    pub see: Option<f64>,
    #[serde(default)]
    pub send: Option<f64>,
    #[serde(default)]
    pub think: Option<f64>,
    #[serde(default)]
    pub act: Option<f64>,
    #[serde(default)]
    pub app: Option<f64>,
    #[serde(default)]
    pub check: Option<f64>,
    #[serde(default)]
    pub waited_ms: Option<f64>,
}

impl Step {
    pub fn total_ms(&self) -> f64 {
        [self.see, self.send, self.think, self.act, self.app, self.check]
            .into_iter()
            .flatten()
            .sum()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: String,
    #[serde(default)]
    pub run: Option<String>,
    pub title: String,
    pub state: String, // active | queued | done | stopped
    pub started_unix: f64,
    #[serde(default)]
    pub ended_unix: Option<f64>,
    pub mode: String,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub steps: Vec<Step>,
}

impl TaskRecord {
    pub fn duration(&self, now_unix: f64) -> f64 {
        (self.ended_unix.unwrap_or(now_unix) - self.started_unix).max(0.0)
    }
    pub fn landed(&self) -> bool {
        self.state == "done"
    }
}

pub fn now_unix() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn new_uuid() -> String {
    static CTR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = CTR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{t:016x}-{n:06x}")
}

/// History bookkeeping: brain events land on the record of their own run.
pub struct TaskBook;

impl TaskBook {
    pub fn run_key(session: Option<&str>, task_id: &str) -> String {
        format!("{}/{task_id}", session.unwrap_or(""))
    }

    pub fn update(tasks: &mut Vec<TaskRecord>, t: &TaskUpdated, session: Option<&str>, mode: Mode, now: f64) {
        let tid = match &t.task_id {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let key = Self::run_key(session, &tid);
        let finished = t.state == "done" || t.state == "stopped";
        if let Some(rec) = tasks.iter_mut().find(|r| r.run.as_deref() == Some(key.as_str())) {
            rec.state = t.state.clone();
            rec.title = t.title.clone();
            if !t.notes.is_empty() {
                rec.notes = t.notes.clone();
            }
            if finished && rec.ended_unix.is_none() {
                rec.ended_unix = Some(now);
            }
        } else {
            tasks.insert(
                0,
                TaskRecord {
                    id: new_uuid(),
                    run: Some(key),
                    title: t.title.clone(),
                    state: t.state.clone(),
                    started_unix: now,
                    ended_unix: finished.then_some(now),
                    mode: mode.as_str().to_string(),
                    notes: t.notes.clone(),
                    steps: Vec::new(),
                },
            );
        }
        Self::retain(tasks, session);
    }

    pub fn retain(tasks: &mut Vec<TaskRecord>, session: Option<&str>) {
        let prefix = Self::run_key(session, "");
        let mut kept = 0usize;
        tasks.retain(|t| {
            if (t.state == "active" || t.state == "queued") && t.run.as_deref().is_some_and(|r| r.starts_with(&prefix))
            {
                return true;
            }
            kept += 1;
            kept <= 200
        });
    }

    pub fn active_index(tasks: &[TaskRecord], session: Option<&str>) -> Option<usize> {
        let prefix = Self::run_key(session, "");
        tasks
            .iter()
            .position(|t| t.state == "active" && t.run.as_deref().is_some_and(|r| r.starts_with(&prefix)))
    }

    pub fn record_step(tasks: &mut Vec<TaskRecord>, step: Step, session: Option<&str>) {
        let Some(i) = Self::active_index(tasks, session) else {
            return;
        };
        if let Some(s) = tasks[i].steps.iter_mut().find(|s| s.id == step.id) {
            *s = step;
        } else {
            tasks[i].steps.push(step);
        }
    }

    pub fn step_index(tasks: &[TaskRecord], cmd_id: &str, session: Option<&str>) -> Option<(usize, usize)> {
        let prefix = Self::run_key(session, "");
        for (i, t) in tasks.iter().enumerate() {
            if !t.run.as_deref().is_some_and(|r| r.starts_with(&prefix)) {
                continue;
            }
            if let Some(j) = t.steps.iter().position(|s| s.id == cmd_id) {
                return Some((i, j));
            }
        }
        None
    }
}

/// Plain words for a command line (`click 712 116` -> `Clicked`).
pub fn words_for_line(line: &str) -> String {
    let s = line.trim();
    let mut parts = s.splitn(2, char::is_whitespace);
    let verb = parts.next().unwrap_or("").to_ascii_lowercase();
    let rest = parts.next().unwrap_or("").trim();
    let quoted = |t: &str| -> String {
        if let Some(a) = t.find('"')
            && let Some(b) = t[a + 1..].rfind('"')
        {
            return t[a + 1..a + 1 + b].to_string();
        }
        t.to_string()
    };
    match verb.as_str() {
        "type" => {
            let body = if rest.starts_with('#') {
                rest.split_once(' ').map(|x| x.1).unwrap_or("")
            } else {
                rest
            };
            format!("Typed \"{}\"", quoted(body))
        }
        "click" => if rest.starts_with('#') { "Pressed" } else { "Clicked" }.into(),
        "double" => "Double-clicked".into(),
        "press" => {
            if rest.starts_with('#') {
                "Pressed".into()
            } else {
                format!("Pressed {rest}")
            }
        }
        "scroll" => "Scrolled".into(),
        "drag" => "Dragged".into(),
        "move" => "Moved".into(),
        "wait" => {
            if rest.is_empty() {
                "Waited".into()
            } else {
                format!("Waited {rest} ms")
            }
        }
        "say" => format!("Said \"{}\"", quoted(rest)),
        "done" => {
            let q = quoted(rest);
            if q.is_empty() { "Done".into() } else { q }
        }
        "inspect" => "Looked closer".into(),
        "focus" => "Focused".into(),
        "open" => format!("Opened \"{}\"", quoted(rest)),
        "point" => {
            let q = quoted(rest);
            if q == rest || q.is_empty() {
                "Pointed".into()
            } else {
                format!("Pointed at \"{q}\"")
            }
        }
        "clear" => "Cleared the drawings".into(),
        "erase" => "Erased a drawing".into(),
        "answer" => "Wrote the answer".into(),
        "box" | "highlight" => "Highlighted".into(),
        "circle" | "ellipse" => "Circled".into(),
        "line" => "Drew a line".into(),
        "arrow" => "Drew an arrow".into(),
        "stroke" | "pen" => "Drew".into(),
        "marker" => "Marked".into(),
        "step" => "Showed a step".into(),
        "label" | "text" => "Labelled".into(),
        "card" => "Showed a note".into(),
        _ => line.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureScopeMode {
    #[default]
    Screen,
    App,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    pub brain_url: String,
    pub provider: String,
    pub decider: String,
    #[serde(default = "default_stt_spec")]
    pub stt: String,
    pub stt_language: String,
    pub drive_consent: bool,
    pub confirm_risky: bool,
    pub countdown_s: u32,
    pub speed_settle: f64, // 0.0 (careful) .. 1.0 (fast)
    #[serde(default = "default_pointer_tolerance")]
    pub pointer_tolerance: String,
    pub show_buddy: bool,
    pub follow_cursor: bool,
    pub drawing_on: bool,
    pub drawings_visible: bool,
    pub let_model_see_freefall: bool,
    pub cursor_speed: String, // slow | normal | fast
    pub onboarded: bool,
    /// Page the first-run wizard left off on, so a relaunch resumes there.
    #[serde(default)]
    pub onboarding_step: usize,
    pub capture_mode: CaptureScopeMode,
    pub private_app: String,
    pub auto_start_brain: bool,
    #[serde(default)]
    pub launch_at_login: bool,
    pub voice_on: bool,
    #[serde(default)]
    pub microphone_device: Option<u32>,
    #[serde(default = "default_tts_engine")]
    pub tts_engine: String, // edge | local-server | system
    #[serde(default = "default_tts_voice")]
    pub tts_voice: String,
    #[serde(default = "default_tts_rate")]
    pub tts_rate: String,
    #[serde(default = "default_tts_server_url")]
    pub tts_server_url: String,
    pub theme: String, // system | light | dark
    pub open_hotkey: String,
    pub talk_hotkey: String,
    #[serde(default)]
    pub stop_hotkey: String,
    pub memory_enabled: bool,
    pub speech_model: String,
    pub live_provider: String,
    pub app_notes: bool,
    #[serde(default)]
    pub base_urls: BTreeMap<String, String>,
    /// Recipient names the user saw and accepted before screen or audio capture.
    /// `None` means no disclosure has been accepted; `Some([])` is a valid local-only acceptance.
    #[serde(default)]
    pub disclosure_recipients: Option<Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::DryRun,
            brain_url: DEFAULT_UI_BRAIN_URL.to_string(),
            provider: DEFAULT_PROVIDER_SPEC.to_string(),
            decider: String::new(),
            stt: DEFAULT_STT_SPEC.to_string(),
            stt_language: String::new(),
            drive_consent: false,
            confirm_risky: true,
            countdown_s: 30,
            speed_settle: 0.5,
            pointer_tolerance: default_pointer_tolerance(),
            show_buddy: true,
            follow_cursor: true,
            drawing_on: true,
            drawings_visible: true,
            let_model_see_freefall: false,
            cursor_speed: "normal".into(),
            onboarded: false,
            onboarding_step: 0,
            capture_mode: CaptureScopeMode::Screen,
            private_app: String::new(),
            auto_start_brain: true,
            launch_at_login: false,
            voice_on: false,
            microphone_device: None,
            tts_engine: DEFAULT_TTS_ENGINE.to_string(),
            tts_voice: DEFAULT_TTS_VOICE.to_string(),
            tts_rate: DEFAULT_TTS_RATE.to_string(),
            tts_server_url: DEFAULT_TTS_SERVER_URL.to_string(),
            theme: "system".into(),
            open_hotkey: "Ctrl+Shift+Space".into(),
            talk_hotkey: "Ctrl+Space".into(),
            stop_hotkey: String::new(),
            memory_enabled: true,
            speech_model: String::new(),
            live_provider: "gemini-live:gemini-4-live".into(),
            app_notes: true,
            base_urls: BTreeMap::new(),
            disclosure_recipients: None,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        let mut s: Self = std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        s.launch_at_login = super::login_item::is_enabled();
        if s.brain_url.trim().is_empty() || s.brain_url.trim() == freefall_protocol::DEFAULT_BRAIN_URL {
            s.brain_url = DEFAULT_UI_BRAIN_URL.to_string();
        }
        if s.stt.trim().is_empty() {
            s.stt = DEFAULT_STT_SPEC.to_string();
        }
        if s.tts_engine.trim().is_empty() {
            s.tts_engine = DEFAULT_TTS_ENGINE.to_string();
        }
        if s.tts_engine == "openai"
            && ![
                "alloy", "ash", "ballad", "coral", "echo", "sage", "shimmer", "verse", "marin", "cedar",
            ]
            .contains(&s.tts_voice.as_str())
        {
            s.tts_voice = "alloy".into();
        } else if s.tts_voice.trim().is_empty() && s.tts_engine != "system" {
            s.tts_voice = DEFAULT_TTS_VOICE.to_string();
        }
        if s.tts_rate.trim().is_empty() {
            s.tts_rate = DEFAULT_TTS_RATE.to_string();
        }
        if s.tts_server_url.trim().is_empty() {
            s.tts_server_url = DEFAULT_TTS_SERVER_URL.to_string();
        }
        s
    }

    pub fn save(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("tmp");
        if let Ok(json) = serde_json::to_string_pretty(self)
            && std::fs::write(&tmp, json).is_ok()
        {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    pub fn theme_mode(&self) -> ThemeMode {
        ThemeMode::from_str(&self.theme)
    }

    pub fn buddy_speed(&self) -> BuddySpeed {
        BuddySpeed::from_str(&self.cursor_speed)
    }
}

/// The model cannot do real work as it stands (the Demo model, or a cloud
/// provider without a saved key). Mirrors macOS `ModelChoice.offer`.
pub fn model_offer_for(settings: &Settings) -> Option<ModelOffer> {
    let vendor = split_provider_spec(&settings.provider).0.to_ascii_lowercase();
    let scripted = matches!(vendor.as_str(), "fake" | "demo");
    let needs_key = matches!(
        vendor.as_str(),
        "openai" | "anthropic" | "gemini" | "google" | "openrouter" | "groq" | "deepseek" | "vercel"
    );
    if !scripted && !needs_key {
        return None;
    }
    let ks = super::dpapi_keys::KeyStore::default_store();
    if needs_key && ks.has(&vendor) {
        return None;
    }
    let vendor_name = match vendor.as_str() {
        "openai" => "OpenAI",
        "anthropic" => "Anthropic",
        "gemini" | "google" => "Gemini",
        "openrouter" => "OpenRouter",
        "groq" => "Groq",
        "deepseek" => "DeepSeek",
        "vercel" => "Vercel AI Gateway",
        _ => "The model",
    };
    let why = if scripted {
        "This is the Demo model. It is a scripted demo: it shows a plan and where it would act, but it never clicks or types. Pick a real model to get work done.".to_string()
    } else {
        format!("{vendor_name} needs a key before it can work.")
    };
    let ready = [
        ("openrouter", "OpenRouter", "openrouter:google/gemini-3.1-flash-lite"),
        ("openai", "OpenAI", "openai:gpt-5.4"),
        ("anthropic", "Anthropic", "anthropic:claude-sonnet-4-6"),
        ("gemini", "Gemini", "gemini:gemini-2.5-flash"),
        ("groq", "Groq", "groq:qwen/qwen3.8-27b"),
        ("deepseek", "DeepSeek", "deepseek:deepseek-chat"),
    ]
    .into_iter()
    .find(|(v, _, _)| ks.has(v));
    match ready {
        Some((_, name, spec)) => Some(ModelOffer {
            title: format!("Use {name}"),
            note: format!("{why} Your {name} key is already saved."),
            provider: Some(spec.to_string()),
        }),
        None => Some(ModelOffer {
            title: "Pick a real model".into(),
            note: if scripted {
                why
            } else {
                format!("{why} Paste it in Settings > Brain & Keys, or pick another model.")
            },
            provider: None,
        }),
    }
}

pub struct HistoryStore;

impl HistoryStore {
    pub fn default_path() -> PathBuf {
        data_dir().join("history.json")
    }

    pub fn load(path: &Path) -> Vec<TaskRecord> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default()
    }

    pub fn save(path: &Path, tasks: &[TaskRecord], session: Option<&str>) {
        let mut kept = tasks.to_vec();
        TaskBook::retain(&mut kept, session);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("tmp");
        if let Ok(json) = serde_json::to_string(&kept)
            && std::fs::write(&tmp, json).is_ok()
        {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

#[derive(Debug, Clone)]
pub struct PendingConfirm {
    pub confirm_id: String,
    pub cmd_id: Option<String>,
    pub summary: String,
    pub countdown_s: f64,
    pub shown_at: f64,
}

pub struct AppState {
    pub settings: Settings,
    pub settings_path: PathBuf,
    pub history_path: PathBuf,
    pub status: ConnectionStatus,
    pub label: BuddyState,
    pub tasks: Vec<TaskRecord>,
    pub draft: String,
    pub listening: bool,
    pub live: bool,
    pub live_detail: Option<String>,
    pub answer: Option<String>,
    pub answer_note: Option<String>,
    pub answer_is_problem: bool,
    pub brain_session: Option<String>,
    pub brain_provider: String,
    pub brain_note: Option<String>,
    pub update_note: Option<String>,
    pub shortcut_note: Option<String>,
    pub talk_moved_note: Option<String>,
    pub model_offer: Option<ModelOffer>,
    pub pending_confirm: Option<PendingConfirm>,
    pub needs_drive_consent_prompt: bool,
    pub memory: MemoryStore,
    pub memory_note: Option<String>,
    remembered_task_runs: BTreeSet<String>,
}

impl AppState {
    pub fn load_default() -> Self {
        let dir = data_dir();
        let settings_path = dir.join("settings.json");
        let history_path = dir.join("history.json");
        let settings = Settings::load(&settings_path);
        let tasks = HistoryStore::load(&history_path);
        let memory = MemoryStore::load();
        let memory_note = memory.load_error().map(str::to_owned);
        Self {
            settings,
            settings_path,
            history_path,
            status: ConnectionStatus::Off,
            label: BuddyState::Idle,
            tasks,
            draft: String::new(),
            listening: false,
            live: false,
            live_detail: None,
            answer: None,
            answer_note: None,
            answer_is_problem: false,
            brain_session: None,
            brain_provider: String::new(),
            brain_note: None,
            update_note: None,
            shortcut_note: None,
            talk_moved_note: None,
            model_offer: None,
            pending_confirm: None,
            needs_drive_consent_prompt: false,
            memory,
            memory_note,
            remembered_task_runs: BTreeSet::new(),
        }
    }

    pub fn save_settings(&self) {
        self.settings.save(&self.settings_path);
    }

    pub fn clear_memory(&mut self) -> Result<(), String> {
        match self.memory.clear() {
            Ok(()) => {
                self.memory_note = Some("Memory cleared.".into());
                Ok(())
            }
            Err(e) => {
                self.memory_note = Some(e.clone());
                Err(e)
            }
        }
    }

    pub fn save_history(&self) {
        HistoryStore::save(&self.history_path, &self.tasks, self.brain_session.as_deref());
    }

    pub fn set_mode(&mut self, mode: Mode) -> Result<(), String> {
        if mode == Mode::Drive && !self.settings.drive_consent {
            self.needs_drive_consent_prompt = true;
            return Err("Drive mode needs your consent first.".into());
        }
        if mode == Mode::Background && self.settings.private_app.trim().is_empty() {
            return Err("Background mode acts on one app: pick a Private app first.".into());
        }
        self.settings.mode = mode;
        self.save_settings();
        Ok(())
    }

    pub fn menu_activity(&self) -> MenuBarActivity {
        MenuBarActivity {
            label: self.label,
            microphone_open: self.listening,
        }
    }

    pub fn active_task(&self) -> Option<&TaskRecord> {
        let i = TaskBook::active_index(&self.tasks, self.brain_session.as_deref())?;
        self.tasks.get(i)
    }

    pub fn recent_tasks(&self, limit: usize) -> Vec<&TaskRecord> {
        let prefix = TaskBook::run_key(self.brain_session.as_deref(), "");
        self.tasks
            .iter()
            .filter(|t| !(t.state == "active" && t.run.as_deref().is_some_and(|r| r.starts_with(&prefix))))
            .take(limit)
            .collect()
    }

    pub fn sending_text(&self) -> String {
        let what = if self.settings.capture_mode == CaptureScopeMode::App && !self.settings.private_app.is_empty() {
            format!("Sharing {} only", self.settings.private_app)
        } else {
            "Sharing whole screen".into()
        };
        if self.brain_provider.is_empty() {
            what
        } else {
            format!("{what} · {}", self.brain_provider)
        }
    }

    pub fn on_task_updated(&mut self, t: &TaskUpdated) -> Option<String> {
        TaskBook::update(
            &mut self.tasks,
            t,
            self.brain_session.as_deref(),
            self.settings.mode,
            now_unix(),
        );
        self.save_history();
        let tid = match &t.task_id {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let run = TaskBook::run_key(self.brain_session.as_deref(), &tid);
        if self.settings.onboarded
            && self.settings.memory_enabled
            && t.origin.as_deref() == Some("user")
            && t.state == "active"
            && self.remembered_task_runs.insert(run)
        {
            match self.memory.record_task(&t.title) {
                Ok(true) => {
                    self.memory_note = None;
                    return Some(self.memory.context(self.settings.memory_enabled));
                }
                Ok(false) => {}
                Err(e) => self.memory_note = Some(e),
            }
        }
        None
    }

    pub fn on_command_done(&mut self, cmd_id: &str, line: &str, ok: bool, via: &str) {
        let step = Step {
            id: cmd_id.to_string(),
            line: line.to_string(),
            text: words_for_line(line),
            status: if ok { StepStatus::Done } else { StepStatus::Failed },
            ok,
            via: via.to_string(),
            see: None,
            send: None,
            think: None,
            act: None,
            app: None,
            check: None,
            waited_ms: None,
        };
        TaskBook::record_step(&mut self.tasks, step, self.brain_session.as_deref());
        self.save_history();
    }

    pub fn on_clock_report(&mut self, c: &freefall_protocol::brain::ClockReport) {
        if let Some((i, j)) = TaskBook::step_index(&self.tasks, &c.cmd_id, self.brain_session.as_deref()) {
            let s = &mut self.tasks[i].steps[j];
            s.see = c.obs;
            s.send = c.net;
            s.think = c.inf;
            s.act = c.disp;
            s.app = c.app;
            s.check = c.fb;
            self.save_history();
        }
    }
}
