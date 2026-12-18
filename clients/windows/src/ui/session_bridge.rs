//! Background session worker bridging the Windows GUI (`PostMessageW`) to
//! `freefall serve` over WebSocket using real `win::backends` (`WinCapture`,
//! `WinAx`, `WinInput`, `WinProbe`), `win::monitor`, and `draw` capabilities.

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use freefall_client_core::backend::{AxAction, Backends};
use freefall_client_core::draw::parse_draw_line;
use freefall_client_core::lines::{self, Line};
use freefall_client_core::media::{self, MediaKind};
use freefall_client_core::plan::{self, Mapping};
use freefall_client_core::privacy::{self, AxNode, CaptureScope, FrameGuard, TargetBinding};
use freefall_client_core::protocol::brain::{
    ClockReport, DrawEvent, InputTextAppend, LiveActivity, LiveStart, LiveState, LiveTranscript, SafetyEvent,
};
use freefall_client_core::protocol::draw::{UI_CAPABILITIES, UiBrainEvent};
use freefall_client_core::protocol::{
    AxElement, AxElements, AxResult, BrainEvent, ClientState, CommandResult, CommandResults, ConfirmReply, FrameMeta,
    InputNack, Mode, NackScope, Point, SessionCreate, TaskUpdated, WireCommand, encode, ev,
};
use freefall_client_core::safety::{self, Decision, InputArbiter};
use freefall_client_core::transport::{Incoming, Transport, WsTransport, loopback_addr};
use serde_json::json;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

const OWNER_APP_ROLE: &str = "freefall owner app\n";
const OWNER_BRAIN_ROLE: &str = "freefall owner brain\n";

fn random_hex_32() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    unsafe {
        BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
            .ok()
            .map_err(|e| format!("BCryptGenRandom failed: {e}"))?;
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity((data.len() + 9 + 63) & !63);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() + 8) % 64 != 0 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha256(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut o_pad = [0u8; 64];
    let mut i_pad = [0u8; 64];
    for i in 0..64 {
        o_pad[i] = k_block[i] ^ 0x5c;
        i_pad[i] = k_block[i] ^ 0x36;
    }
    let mut inner = Vec::with_capacity(64 + msg.len());
    inner.extend_from_slice(&i_pad);
    inner.extend_from_slice(msg);
    let inner_hash = sha256(&inner);
    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend_from_slice(&o_pad);
    outer.extend_from_slice(&inner_hash);
    sha256(&outer).iter().map(|b| format!("{b:02x}")).collect()
}

fn owner_proof(token: &str, role: &str, nonce: &str) -> String {
    hmac_sha256_hex(token.as_bytes(), format!("{role}{nonce}").as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

use super::dpapi_keys::{KeyStore, base_url_env_name, validate_base_url};
use super::state::CaptureScopeMode;

pub const WM_BRIDGE_EVENT: u32 = WM_APP + 202;

#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub brain_url: String,
    pub mode: Mode,
    pub scope_mode: CaptureScopeMode,
    pub private_app: String,
    pub drive_consent: bool,
    pub confirm_risky: bool,
    pub drawing_on: bool,
    pub draw_visible: bool,
    pub auto_start_brain: bool,
    pub speed_settle: f64,
    pub pointer_tolerance: String,
    pub provider: String,
    pub stt: String,
    pub stt_language: String,
    pub base_urls: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub enum UiToBridge {
    Connect(BridgeConfig),
    Disconnect,
    Ask { text: String, replay: bool },
    AudioPcm(Vec<u8>),
    SetMemory(String),
    ConfirmReply { confirm_id: String, approved: bool },
    Stop { scope: NackScope },
    SetLive { on: bool, provider: String, speak: bool },
    DrawFeedback(DrawEvent),
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum BridgeToUi {
    Status {
        status: String,
        detail: String,
    },
    SessionCreated {
        session: String,
        provider: String,
    },
    Label {
        label: String,
        detail: Option<String>,
    },
    Say(String),
    TaskUpdated(TaskUpdated),
    CommandDone {
        cmd_id: String,
        line: String,
        ok: bool,
        via: String,
    },
    ClockReport(ClockReport),
    ConfirmRequest {
        confirm_id: String,
        cmd_id: Option<String>,
        summary: String,
        countdown_s: f64,
    },
    SafetyStarted(SafetyEvent),
    SafetyFinished(SafetyEvent),
    DrawLine {
        line: String,
        mapping: Option<Mapping>,
        element_rect: Option<[f64; 4]>,
    },
    PointAt {
        x: f64,
        y: f64,
        label: String,
        mapping: Option<Mapping>,
    },
    LiveState(LiveState),
    LiveTranscript(LiveTranscript),
    LiveActivity(LiveActivity),
    VoiceAudio(Vec<u8>),
    UserEscapeOnce,
    UserEscapeTwice,
    BrainNote(String),
    Error(String),
}

pub struct BridgeHandle {
    tx: Sender<UiToBridge>,
    inbox: Arc<Mutex<VecDeque<BridgeToUi>>>,
    stop_signal: Arc<AtomicBool>,
    _thread: std::thread::JoinHandle<()>,
}

impl BridgeHandle {
    pub fn spawn(notify_hwnd: HWND) -> Self {
        let (tx, rx) = channel();
        let inbox = Arc::new(Mutex::new(VecDeque::new()));
        let inbox2 = inbox.clone();
        let stop_signal = Arc::new(AtomicBool::new(false));
        let stop_signal_worker = stop_signal.clone();
        let hwnd_raw = notify_hwnd.0 as isize;
        let thread = std::thread::Builder::new()
            .name("freefall-bridge".into())
            .spawn(move || {
                worker_loop(rx, inbox2, hwnd_raw, stop_signal_worker);
            })
            .expect("spawn bridge thread");
        Self {
            tx,
            inbox,
            stop_signal,
            _thread: thread,
        }
    }

    pub fn send(&self, msg: UiToBridge) {
        if matches!(
            &msg,
            UiToBridge::Stop { .. } | UiToBridge::Disconnect | UiToBridge::Shutdown
        ) {
            self.stop_signal.store(true, Ordering::Release);
        }
        let _ = self.tx.send(msg);
    }

    pub fn drain(&self) -> Vec<BridgeToUi> {
        let mut guard = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
        guard.drain(..).collect()
    }
}

fn push_ui(inbox: &Arc<Mutex<VecDeque<BridgeToUi>>>, hwnd_raw: isize, ev: BridgeToUi) {
    if let Ok(mut guard) = inbox.lock() {
        guard.push_back(ev);
    }
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_BRIDGE_EVENT, WPARAM(0), LPARAM(0));
    }
}

struct ManagedBrain {
    child: Child,
    url: String,
    owner_token: String,
}

impl Drop for ManagedBrain {
    fn drop(&mut self) {
        let pid = self.child.id();
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .creation_flags(0x0800_0000)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.child.wait();
    }
}



fn python_from_entry(entry: &str) -> Option<PathBuf> {
    let entry = entry.trim().trim_matches('"');
    if entry.is_empty() {
        return None;
    }
    let p = PathBuf::from(entry);
    if p.is_file() {
        return Some(p);
    }
    for candidate in [
        p.join("Scripts").join("python.exe"),
        p.join("python.exe"),
        p.join(".venv").join("Scripts").join("python.exe"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn python_pointer_path() -> PathBuf {
    super::dpapi_keys::data_dir().join("python.txt")
}

/// Remember the working Python so running the exe from another folder
/// (for example `C:\ft\release`) still finds the project `.venv`.
fn remember_python(py: &Path) {
    let path = python_pointer_path();
    let text = py.to_string_lossy().to_string();
    if std::fs::read_to_string(&path).ok().as_deref().map(str::trim) != Some(text.as_str()) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, text);
    }
}

pub fn find_python_for_brain() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = crate::brain::bundled_python(&exe) {
            return Some(p);
        }
        // Next to the exe: python\python.exe or .venv\Scripts\python.exe
        if let Some(dir) = exe.parent() {
            for candidate in [
                dir.join("python").join("python.exe"),
                dir.join(".venv").join("Scripts").join("python.exe"),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        // Repo dev build: walk up looking for .venv\Scripts\python.exe or freefall\.venv\Scripts\python.exe
        let mut dir = exe.parent().map(PathBuf::from);
        while let Some(d) = dir {
            for candidate in [
                d.join(".venv").join("Scripts").join("python.exe"),
                d.join("freefall").join(".venv").join("Scripts").join("python.exe"),
            ] {
                if candidate.is_file() {
                    remember_python(&candidate);
                    return Some(candidate);
                }
            }
            dir = d.parent().map(PathBuf::from);
        }
    }
    // Explicit override: FREEFALL_PYTHON (python.exe or folder) or FREEFALL_VENV.
    for key in ["FREEFALL_PYTHON", "FREEFALL_VENV"] {
        if let Ok(value) = std::env::var(key)
            && let Some(p) = python_from_entry(&value)
        {
            remember_python(&p);
            return Some(p);
        }
    }
    // Saved pointer from an earlier run (works from any launch folder).
    if let Ok(saved) = std::fs::read_to_string(python_pointer_path())
        && let Some(p) = python_from_entry(&saved)
    {
        return Some(p);
    }
    if let Ok(venv) = std::env::var("VIRTUAL_ENV") {
        if let Some(p) = python_from_entry(&venv) {
            remember_python(&p);
            return Some(p);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let mut dir = Some(cwd);
        while let Some(d) = dir {
            for candidate in [
                d.join(".venv").join("Scripts").join("python.exe"),
                d.join("freefall").join(".venv").join("Scripts").join("python.exe"),
            ] {
                if candidate.is_file() {
                    remember_python(&candidate);
                    return Some(candidate);
                }
            }
            dir = d.parent().map(PathBuf::from);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(out) = Command::new("where.exe")
            .arg("python.exe")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            && out.status.success()
        {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let p = PathBuf::from(line.trim());
                if p.is_file()
                    && !line.contains("WindowsApps")
                    && Command::new(&p)
                        .args(["-B", "-c", "import freefall"])
                        .creation_flags(CREATE_NO_WINDOW)
                        .output()
                        .is_ok_and(|r| r.status.success())
                {
                    remember_python(&p);
                    return Some(p);
                }
            }
        }
    }
    None
}

type BrainFingerprint = (String, String, String, String, BTreeMap<String, String>, bool, u64);

fn brain_fingerprint(cfg: &BridgeConfig, ks: &KeyStore) -> BrainFingerprint {
    (
        cfg.brain_url.clone(),
        cfg.provider.clone(),
        cfg.stt.clone(),
        cfg.stt_language.clone(),
        cfg.base_urls.clone(),
        cfg.auto_start_brain,
        ks.raw_bytes_hash(),
    )
}

fn pick_managed_brain_addr(preferred: SocketAddr) -> SocketAddr {
    if !crate::brain::listening(preferred) && std::net::TcpListener::bind(preferred).is_ok() {
        return preferred;
    }
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .ok()
        .and_then(|l| l.local_addr().ok())
        .unwrap_or(preferred)
}

fn ensure_brain_running(
    cfg: &BridgeConfig,
    inbox: &Arc<Mutex<VecDeque<BridgeToUi>>>,
    hwnd_raw: isize,
) -> Result<Option<ManagedBrain>, String> {
    let requested_addr: SocketAddr = loopback_addr(&cfg.brain_url)?;
    let trimmed = cfg.brain_url.trim();
    let is_default_url =
        trimmed == super::state::DEFAULT_UI_BRAIN_URL || trimmed == freefall_protocol::DEFAULT_BRAIN_URL;
    if !cfg.auto_start_brain {
        if crate::brain::listening(requested_addr) {
            return Ok(None);
        }
        return Err(format!("No brain listening at {}", cfg.brain_url));
    }
    if !is_default_url && crate::brain::listening(requested_addr) {
        return Ok(None);
    }
    // Prefer the unique default port (63749) when completely free; otherwise pick an ephemeral loopback port.
    let addr = pick_managed_brain_addr(requested_addr);
    let url = format!("ws://{addr}/v1/session");
    let Some(python) = find_python_for_brain() else {
        return Err("Cannot find bundled or .venv Python to start `freefall serve`.".into());
    };
    let owner_token = random_hex_32()?;
    let mut cmd = Command::new(&python);
    cmd.args(["-I", "-B", "-m", "freefall.cli", "serve", "--host"])
        .arg(addr.ip().to_string())
        .arg("--port")
        .arg(addr.port().to_string())
        .env("FREEFALL_EXIT_WITH_APP", "1")
        .env("FREEFALL_OWNER_TOKEN", &owner_token)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if !cfg.provider.is_empty() {
        cmd.arg("--provider").arg(&cfg.provider);
    }
    if !cfg.stt.is_empty() {
        cmd.arg("--stt").arg(&cfg.stt);
    }
    if !cfg.stt_language.is_empty() {
        cmd.arg("--stt-language").arg(&cfg.stt_language);
    }
    if (cfg.stt.starts_with("groq:") || cfg.provider.starts_with("groq:")) && !cfg.base_urls.contains_key("groq") {
        cmd.env("FREEFALL_GROQ_BASE_URL", "https://api.groq.com/openai/v1");
    }
    for (vendor, raw_url) in &cfg.base_urls {
        let clean = validate_base_url(raw_url)?;
        if !clean.is_empty() {
            cmd.env(base_url_env_name(vendor), clean);
        }
    }
    let injected = KeyStore::default_store().env_vars();
    let app_key_names: Vec<String> = injected.iter().map(|(k, _)| k.clone()).collect();
    if !app_key_names.is_empty() {
        cmd.env("FREEFALL_APP_KEYS", app_key_names.join(","));
    }
    for (k, v) in injected {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("cannot start brain: {e}"))?;
    let err_lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    if let Some(stderr) = child.stderr.take() {
        let buf_ref = err_lines.clone();
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Ok(mut g) = buf_ref.lock() {
                    if g.len() >= 20 {
                        g.remove(0);
                    }
                    g.push(line);
                }
            }
        });
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        if let Ok(Some(st)) = child.try_wait() {
            std::thread::sleep(Duration::from_millis(40));
            let err_tail = err_lines
                .lock()
                .ok()
                .and_then(|g| g.last().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty());
            return Err(match err_tail {
                Some(line) => format!("brain exited early ({st}): {line}"),
                None => format!("brain exited early ({st})"),
            });
        }
        if crate::brain::listening(addr) {
            push_ui(inbox, hwnd_raw, BridgeToUi::BrainNote("Started local brain.".into()));
            return Ok(Some(ManagedBrain {
                child,
                url,
                owner_token,
            }));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    let _ = child.kill();
    Err("brain did not listen within 20 s".into())
}

struct ActiveSession {
    ws: WsTransport,
    backends: Backends,
    monitor: Option<crate::win::monitor::Monitor>,
    scope: CaptureScope,
    cfg: BridgeConfig,
    guard: FrameGuard,
    arbiter: InputArbiter,
    session_id: Option<String>,
    seq: u32,
    ids: u64,
    started: Instant,
    frames: VecDeque<(u32, Mapping)>,
    tables: VecDeque<(String, Vec<freefall_protocol::AxElement>)>,
    last_table: Option<(Vec<freefall_protocol::AxElement>, [u32; 2])>,
    table_serial: u32,
    stopped: bool,
    stop_signal: Arc<AtomicBool>,
    busy: bool,
    live_on: bool,
    last_capture: Instant,
    capture_warning: Option<String>,
    last_state: Instant,
    owner_token: Option<String>,
    expected_brain_proof: Option<String>,
}

impl ActiveSession {
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    fn send_json(&mut self, kind: &str, data: &impl serde::Serialize) -> Result<(), String> {
        self.ids += 1;
        let text = encode(kind, self.session_id.as_deref(), self.now(), self.ids, data);
        self.ws.send_text(text)
    }

    fn binding(&self) -> Option<TargetBinding> {
        self.scope.binding()
    }

    fn settle_after_action(&self) {
        let pace = self.cfg.speed_settle.clamp(0.0, 1.0);
        let millis = (500.0 * (1.0 - pace).powi(2)).round() as u64;
        if millis == 0 || !self.backends.input.held().is_empty() {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(millis);
        while Instant::now() < deadline {
            if self.stop_signal.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now())));
        }
    }

    fn connect(cfg: BridgeConfig, owner_token: Option<String>, stop_signal: Arc<AtomicBool>) -> Result<Self, String> {
        crate::win::init()?;
        let mut cfg = cfg;
        let want_target =
            (cfg.scope_mode == CaptureScopeMode::App || cfg.mode == Mode::Background) && !cfg.private_app.is_empty();
        let target = if want_target {
            Some(crate::win::find_target(&cfg.private_app)?)
        } else {
            None
        };
        if cfg.mode == Mode::Background && target.is_none() {
            cfg.mode = Mode::Guide;
        }
        let displays = super::app_picker::list_displays();
        let pointer_display = Self::display_at(super::overlay::current_pointer(), &displays).unwrap_or(1);
        let scope = match target {
            Some(binding) => {
                let target_display = crate::win::probe::windows()
                    .into_iter()
                    .find(|(_, w)| w.owner == binding && w.on_screen)
                    .and_then(|(_, w)| {
                        Self::display_at([w.rect[0] + w.rect[2] / 2.0, w.rect[1] + w.rect[3] / 2.0], &displays)
                    })
                    .unwrap_or(pointer_display);
                CaptureScope::Private {
                    name: cfg.private_app.clone(),
                    binding,
                    display: target_display,
                }
            }
            None => CaptureScope::FullScreen {
                display: pointer_display,
            },
        };
        let backends = crate::win::backends(target, cfg.mode == Mode::Background)?;
        let monitor = crate::win::monitor::Monitor::start().ok();
        let ws = WsTransport::connect(&cfg.brain_url, Duration::from_secs(5))?;
        let guard = FrameGuard::new(&scope);
        let tolerance = if cfg.mode == Mode::Background {
            safety::PointerTolerance::Standard
        } else {
            safety::PointerTolerance::from_setting(&cfg.pointer_tolerance)
        };
        let mut arbiter = InputArbiter::new();
        arbiter.apply_pointer_tolerance(tolerance);

        let mut s = Self {
            ws,
            backends,
            monitor,
            scope,
            cfg,
            guard,
            arbiter,
            session_id: None,
            seq: 0,
            ids: 0,
            started: Instant::now(),
            frames: VecDeque::new(),
            tables: VecDeque::new(),
            last_table: None,
            table_serial: 0,
            stopped: false,
            stop_signal,
            busy: false,
            live_on: false,
            last_capture: Instant::now() - Duration::from_secs(5),
            capture_warning: None,
            last_state: Instant::now() - Duration::from_secs(5),
            owner_token,
            expected_brain_proof: None,
        };
        s.send_create()?;
        Ok(s)
    }

    fn display_at(point: [f64; 2], displays: &[freefall_protocol::DisplayInfo]) -> Option<u32> {
        displays.iter().find_map(|d| {
            let [x, y] = d.origin;
            (point[0] >= x && point[0] < x + d.width_pt && point[1] >= y && point[1] < y + d.height_pt).then_some(d.id)
        })
    }

    fn send_create(&mut self) -> Result<(), String> {
        let mut modes = vec![Mode::DryRun, Mode::Guide];
        if self.cfg.drive_consent {
            modes.push(Mode::Drive);
        }
        if self.binding().is_some() {
            modes.push(Mode::Background);
        }
        let target_app = match &self.scope {
            CaptureScope::Private { name, .. } => Some(name.clone()),
            CaptureScope::FullScreen { .. } => None,
        };
        let mut caps: Vec<String> = UI_CAPABILITIES.iter().map(|s| s.to_string()).collect();
        if target_app.is_none() {
            caps.retain(|c| c != "ax.elements");
        }
        if !self.cfg.drawing_on {
            caps.retain(|c| c != "draw" && c != "draw.visible");
        } else if !self.cfg.draw_visible {
            caps.retain(|c| c != "draw.visible");
        }
        let displays = self.backends.capture.displays();
        let (owner_nonce, owner_proof_hex) = match self.owner_token.as_deref() {
            Some(token) => {
                let nonce = random_hex_32()?;
                let app_proof = owner_proof(token, OWNER_APP_ROLE, &nonce);
                self.expected_brain_proof = Some(owner_proof(token, OWNER_BRAIN_ROLE, &nonce));
                (Some(nonce), Some(app_proof))
            }
            None => {
                self.expected_brain_proof = None;
                (None, None)
            }
        };
        let create = SessionCreate {
            client: crate::CLIENT_NAME.to_string(),
            displays,
            modes,
            mode: self.cfg.mode,
            input_backend: if self.cfg.mode.posts_nothing() {
                "dry-run".into()
            } else {
                self.backends.input.name().into()
            },
            target_app,
            capabilities: caps,
            drive_consent: Some(self.cfg.drive_consent),
            platform: Some("windows".into()),
            owner_nonce,
            owner_proof: owner_proof_hex,
        };
        self.send_json(ev::SESSION_CREATE, &create)
    }

    fn capture_once(&mut self) -> Result<(), String> {
        if self.stopped || self.guard.tripped().is_some() {
            return Ok(());
        }
        self.backends.capture.refresh();
        let display = self.scope.display();
        let Some(bounds) = self.backends.capture.display_bounds(display) else {
            return Ok(());
        };
        let windows = self.backends.capture.windows();
        let Ok(plan) = privacy::plan_capture(&self.scope, bounds, &windows) else {
            return Ok(());
        };
        let captured = self.now();
        let frame = self.backends.capture.grab(display, &plan)?;
        if !self.guard.allow(frame.owner, self.backends.probe.as_ref()) {
            return Ok(());
        }
        self.seq += 1;
        let seq = self.seq;
        let size = [frame.width, frame.height];
        self.ws
            .send_binary(media::encode(MediaKind::ScreenFrame, self.now(), seq, &frame.jpeg))?;
        let private = plan.keep.is_some();
        let meta = FrameMeta {
            seq,
            width: frame.width,
            height: frame.height,
            display,
            scale: frame.width as f64 / plan.region[2],
            changed_rect: None,
            region: private.then_some(plan.region),
            windows: plan.windows,
            captured: Some(captured),
        };
        self.send_json(ev::FRAME_META, &meta)?;
        self.frames.push_back((
            seq,
            Mapping {
                region: plan.region,
                frame: size,
            },
        ));
        while self.frames.len() > 16 {
            self.frames.pop_front();
        }
        if let Some(target) = self.binding()
            && let Ok(tree) = self.backends.ax.tree(target, plan.region, size)
        {
            let (elements, truncated) = privacy::element_table(&tree, target, size);
            self.table_serial += 1;
            let table = format!("t{}", self.table_serial);
            self.tables.push_back((table.clone(), elements.clone()));
            while self.tables.len() > 8 {
                self.tables.pop_front();
            }
            self.last_table = Some((elements.clone(), size));
            let _ = self.send_json(
                ev::AX_ELEMENTS,
                &AxElements {
                    table,
                    frame_seq: seq,
                    frame: size,
                    elements: Some(elements),
                    truncated: truncated.then_some(true),
                    unchanged: None,
                },
            );
        }
        Ok(())
    }

    fn capture_and_report(&mut self, inbox: &Arc<Mutex<VecDeque<BridgeToUi>>>, hwnd_raw: isize) {
        match self.capture_once() {
            Ok(()) => {
                if self.capture_warning.take().is_some() {
                    push_ui(
                        inbox,
                        hwnd_raw,
                        BridgeToUi::BrainNote("Password-field check passed; screen capture resumed.".into()),
                    );
                }
            }
            Err(error)
                if error.starts_with("capture: password protection")
                    || error.starts_with("capture: password field") =>
            {
                let note = format!(
                    "Screen capture paused for privacy: {}",
                    error.trim_start_matches("capture: ")
                );
                if self.capture_warning.as_deref() != Some(note.as_str()) {
                    push_ui(inbox, hwnd_raw, BridgeToUi::BrainNote(note.clone()));
                    self.capture_warning = Some(note);
                }
            }
            Err(_) => {}
        }
    }

    fn send_client_state(&mut self) {
        let ptr = super::overlay::current_pointer();
        let held = self.backends.input.held();
        let foreground = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        let (foreground_pid, _) = crate::win::probe::owner_of(foreground);
        let front = match &self.scope {
            CaptureScope::Private { name, binding, .. } => (foreground_pid == binding.pid
                && crate::win::probe::start_time(foreground_pid) == Some(binding.start_time))
                .then_some(name.clone()),
            // Per-app notes use the executable name, never the full path.
            CaptureScope::FullScreen { .. } => crate::win::probe::image_path(foreground_pid).and_then(|path| {
                std::path::Path::new(&path).file_stem()?.to_str().map(str::to_owned)
            }),
        };
        let _ = self.send_json(
            ev::CLIENT_STATE,
            &ClientState {
                held,
                frontmost_app: front,
                pointer: Point { x: ptr[0], y: ptr[1] },
                drive_consent: Some(self.cfg.drive_consent),
            },
        );
    }

    fn poll_monitor(&mut self, inbox: &Arc<Mutex<VecDeque<BridgeToUi>>>, hwnd_raw: isize) {
        let Some(ref mut mon) = self.monitor else {
            return;
        };
        for ev in mon.drain() {
            if let freefall_client_core::safety::UserEventKind::KeyDown { escape: true } = ev.kind
                && ev.tag != freefall_client_core::safety::EVENT_TAG
            {
                push_ui(inbox, hwnd_raw, BridgeToUi::UserEscapeOnce);
            }
            let interrupts = !matches!(self.cfg.mode, Mode::Background | Mode::Guide);
            match self.arbiter.observe(ev, interrupts && self.busy) {
                Decision::Ignore => {}
                Decision::Interrupt => {
                    let released = self.backends.input.let_go().unwrap_or_default();
                    let _ = self.send_json(
                        ev::INPUT_NACK,
                        &InputNack {
                            scope: NackScope::UserInput,
                            cmd_ids: Vec::new(),
                            released,
                        },
                    );
                }
                Decision::KillAll => {
                    self.stopped = true;
                    let released = self.backends.input.let_go().unwrap_or_default();
                    let _ = self.send_json(
                        ev::INPUT_NACK,
                        &InputNack {
                            scope: NackScope::Escape,
                            cmd_ids: Vec::new(),
                            released,
                        },
                    );
                    push_ui(inbox, hwnd_raw, BridgeToUi::UserEscapeTwice);
                }
            }
        }
    }

    fn run_command(
        &mut self,
        c: &WireCommand,
        inbox: &Arc<Mutex<VecDeque<BridgeToUi>>>,
        hwnd_raw: isize,
    ) -> CommandResult {
        let at = self.now();
        // 1. Check draw commands first
        if let Ok(Some(dc)) = parse_draw_line(&c.line) {
            if !self.cfg.drawing_on {
                return CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at,
                    error: Some("draw_paused".into()),
                    observed: None,
                };
            }
            let seq = c.frame_seq.or(c.seq);
            let mapping = seq.and_then(|s| self.frames.iter().find(|(k, _)| *k == s).map(|(_, m)| *m));
            let element_rect = c.element.as_ref().and_then(|er| {
                self.tables
                    .iter()
                    .find(|(t, _)| *t == er.table)
                    .and_then(|(_, els)| els.iter().find(|e| e.n == Some(er.n)))
                    .map(|el| {
                        if let Some(m) = mapping {
                            let p0 = m.to_global(el.x, el.y).unwrap_or((el.x as f64, el.y as f64));
                            let sx = m.region[2] / m.frame[0].max(1) as f64;
                            let sy = m.region[3] / m.frame[1].max(1) as f64;
                            [p0.0, p0.1, el.w as f64 * sx, el.h as f64 * sy]
                        } else {
                            [el.x as f64, el.y as f64, el.w as f64, el.h as f64]
                        }
                    })
            });
            let _ = dc;
            push_ui(
                inbox,
                hwnd_raw,
                BridgeToUi::DrawLine {
                    line: c.line.clone(),
                    mapping,
                    element_rect,
                },
            );
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(json!({ "via": "overlay" })),
            };
        }

        // 2. Normal computer-use command
        if self.stopped {
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some("stopped by the user".into()),
                observed: None,
            };
        }
        let line = match lines::parse(&c.line) {
            Ok(l) => l,
            Err(e) => {
                return CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at,
                    error: Some(format!("bad_command: {e}")),
                    observed: None,
                };
            }
        };
        if let Line::NoInput { ref verb } = line {
            if verb == "point" {
                let seq = c.frame_seq.or(c.seq);
                let mapping = seq.and_then(|s| self.frames.iter().find(|(k, _)| *k == s).map(|(_, m)| *m));
                if let Some((px, py)) = parse_point_coords(&c.line) {
                    push_ui(
                        inbox,
                        hwnd_raw,
                        BridgeToUi::PointAt {
                            x: px,
                            y: py,
                            label: String::new(),
                            mapping,
                        },
                    );
                }
            }
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(json!({ "via": "noop" })),
            };
        }
        if let Line::Wait { ms } = line {
            std::thread::sleep(Duration::from_millis(ms.min(10_000)));
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at: self.now(),
                error: None,
                observed: Some(json!({ "via": "noop" })),
            };
        }

        if let Line::Open {
            target: ref open_target,
        } = line
        {
            if self.cfg.mode == Mode::Drive && !self.cfg.drive_consent {
                return CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at,
                    error: Some("drive_consent_required".into()),
                    observed: None,
                };
            }
            let effective_mode = match c.mode {
                Some(Mode::Guide) => Mode::Guide,
                _ => self.cfg.mode,
            };
            return match crate::open_target::runtime::execute_open(open_target, effective_mode, &self.scope) {
                Ok(obs) => {
                    self.settle_after_action();
                    CommandResult {
                        cmd_id: c.cmd_id.clone(),
                        ok: true,
                        at: self.now(),
                        error: None,
                        observed: Some(obs),
                    }
                }
                Err(e) => CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at: self.now(),
                    error: Some(e),
                    observed: None,
                },
            };
        }

        let target = self.binding();
        if let Err(e) = safety::check_mode(self.cfg.mode, c.mode, self.cfg.drive_consent, target.is_some()) {
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some(e),
                observed: None,
            };
        }

        if matches!(
            line,
            Line::PressElement { .. } | Line::TypeElement { .. } | Line::FocusElement { .. }
        ) {
            return match self.run_element(c, &line) {
                Ok(obs) => {
                    self.settle_after_action();
                    CommandResult {
                        cmd_id: c.cmd_id.clone(),
                        ok: true,
                        at: self.now(),
                        error: None,
                        observed: Some(obs),
                    }
                }
                Err(e) => CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at: self.now(),
                    error: Some(e),
                    observed: None,
                },
            };
        }

        if self.cfg.mode == Mode::DryRun {
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(json!({ "via": "dry-run" })),
            };
        }

        let seq = c.frame_seq.or(c.seq);
        let Some(mapping) = seq.and_then(|s| self.frames.iter().find(|(k, _)| *k == s).map(|(_, m)| *m)) else {
            return CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some("no_frame_mapping".into()),
                observed: None,
            };
        };
        let events = match plan::plan(&line, &mapping) {
            Ok(ev) => ev,
            Err(e) => {
                return CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at,
                    error: Some(e),
                    observed: None,
                };
            }
        };
        match self.backends.input.post(&events, self.cfg.mode, target) {
            Ok(via) => {
                self.settle_after_action();
                CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: true,
                    at: self.now(),
                    error: None,
                    observed: Some(json!({ "via": via })),
                }
            }
            Err(e) => {
                let _ = self.backends.input.let_go();
                CommandResult {
                    cmd_id: c.cmd_id.clone(),
                    ok: false,
                    at: self.now(),
                    error: Some(e),
                    observed: None,
                }
            }
        }
    }

    fn run_element(&mut self, c: &WireCommand, line: &Line) -> Result<serde_json::Value, String> {
        let target = self.binding().ok_or("no_target_app")?;
        let r = c.element.as_ref().ok_or("bad_command: element line without a table")?;
        let n = match line {
            Line::PressElement { n } | Line::TypeElement { n, .. } | Line::FocusElement { n } => *n,
            _ => unreachable!(),
        };
        if n != r.n {
            return Err("bad_command: element id differs from the table reference".into());
        }
        let (_, table) = self.tables.iter().find(|(t, _)| *t == r.table).ok_or("stale_target")?;
        let el = table.iter().find(|e| e.n == Some(n)).cloned().ok_or("stale_target")?;
        let m = self.frames.back().map(|(_, m)| *m).ok_or("no_frame_mapping")?;
        let tree: Vec<AxNode> = self.backends.ax.tree(target, m.region, m.frame)?;
        let (now, _) = privacy::element_table(&tree, target, m.frame);
        let same = |e: &AxElement| {
            e.role == el.role
                && (
                    e.title.as_ref(),
                    e.label.as_ref(),
                    e.placeholder.as_ref(),
                    e.id.as_ref(),
                ) == (
                    el.title.as_ref(),
                    el.label.as_ref(),
                    el.placeholder.as_ref(),
                    el.id.as_ref(),
                )
                && (e.x - el.x).abs() <= 1
                && (e.y - el.y).abs() <= 1
                && (e.w - el.w).abs() <= 1
                && (e.h - el.h).abs() <= 1
        };
        let current = now.into_iter().find(same).ok_or("stale_target")?;
        let action = match line {
            Line::PressElement { .. } => AxAction::Press,
            Line::FocusElement { .. } => AxAction::Focus,
            Line::TypeElement { text, .. } => AxAction::Insert(text.clone()),
            _ => unreachable!(),
        };
        if current.enabled == Some(false) && action != AxAction::Focus {
            return Err("element_disabled".into());
        }
        if self.cfg.mode == Mode::Background
            && (matches!(action, AxAction::Focus)
                || (matches!(action, AxAction::Press)
                    && matches!(current.role.as_str(), "field" | "combobox" | "document")))
        {
            return Err(
                "background_focus: focusing would steal the foreground in Background mode; use coordinates or Drive mode"
                    .into(),
            );
        }
        let read_back = json!({ "role": current.role, "title": current.title, "label": current.label });
        if self.cfg.mode == Mode::DryRun {
            let verb = match action {
                AxAction::Press => "press",
                AxAction::Focus => "focus",
                AxAction::Insert(_) => "insert",
            };
            return Ok(json!({ "via": "dry-run", "planned": [format!("ax {verb} #{n}")], "element": read_back }));
        }
        let via = self.backends.ax.act(target, &current, &action)?;
        Ok(json!({ "via": via, "element": read_back }))
    }
}

fn parse_point_coords(line: &str) -> Option<(f64, f64)> {
    let mut parts = line.split_whitespace();
    let _verb = parts.next()?;
    let x: f64 = parts.next()?.trim_end_matches(',').parse().ok()?;
    let y: f64 = parts.next()?.trim_end_matches(',').parse().ok()?;
    Some((x, y))
}

fn worker_loop(
    rx: Receiver<UiToBridge>,
    inbox: Arc<Mutex<VecDeque<BridgeToUi>>>,
    hwnd_raw: isize,
    stop_signal: Arc<AtomicBool>,
) {
    let mut managed_brain: Option<ManagedBrain> = None;
    let mut last_brain_fp: Option<BrainFingerprint> = None;
    let mut active: Option<ActiveSession> = None;

    loop {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                UiToBridge::Shutdown => return,
                UiToBridge::Disconnect => {
                    active = None;
                    push_ui(
                        &inbox,
                        hwnd_raw,
                        BridgeToUi::Status {
                            status: "off".into(),
                            detail: String::new(),
                        },
                    );
                }
                UiToBridge::Connect(mut cfg) => {
                    stop_signal.store(false, Ordering::Release);
                    active = None;
                    push_ui(
                        &inbox,
                        hwnd_raw,
                        BridgeToUi::Status {
                            status: "connecting".into(),
                            detail: String::new(),
                        },
                    );
                    let fp = brain_fingerprint(&cfg, &KeyStore::default_store());
                    if let Some(ref mut mb) = managed_brain {
                        let exited = mb.child.try_wait().ok().flatten().is_some();
                        if exited || last_brain_fp.as_ref() != Some(&fp) {
                            managed_brain = None;
                            std::thread::sleep(Duration::from_millis(120));
                        }
                    }
                    if managed_brain.is_none() {
                        match ensure_brain_running(&cfg, &inbox, hwnd_raw) {
                            Ok(mb) => {
                                managed_brain = mb;
                                last_brain_fp = Some(fp);
                            }
                            Err(e) => {
                                last_brain_fp = None;
                                push_ui(
                                    &inbox,
                                    hwnd_raw,
                                    BridgeToUi::Status {
                                        status: "unreachable".into(),
                                        detail: e.clone(),
                                    },
                                );
                                push_ui(&inbox, hwnd_raw, BridgeToUi::Error(e));
                                continue;
                            }
                        }
                    }
                    if let Some(ref mb) = managed_brain {
                        cfg.brain_url = mb.url.clone();
                    }
                    let owner_token = managed_brain.as_ref().map(|mb| mb.owner_token.clone());
                    match ActiveSession::connect(cfg, owner_token, stop_signal.clone()) {
                        Ok(s) => active = Some(s),
                        Err(e) => {
                            push_ui(
                                &inbox,
                                hwnd_raw,
                                BridgeToUi::Status {
                                    status: "unreachable".into(),
                                    detail: e.clone(),
                                },
                            );
                            push_ui(&inbox, hwnd_raw, BridgeToUi::Error(e));
                        }
                    }
                }
                UiToBridge::Ask { text, replay } => {
                    if let Some(ref mut s) = active {
                        stop_signal.store(false, Ordering::Release);
                        s.stopped = false;
                        s.arbiter.kill.reset();
                        s.capture_and_report(&inbox, hwnd_raw);
                        let _ = s.send_json(
                            ev::INPUT_TEXT_APPEND,
                            &InputTextAppend {
                                text,
                                replay: replay.then_some(true),
                                routine_only: None,
                            },
                        );
                    } else {
                        push_ui(&inbox, hwnd_raw, BridgeToUi::Error("Not connected to brain.".into()));
                    }
                }
                UiToBridge::AudioPcm(pcm) => {
                    if let Some(ref mut s) = active {
                        stop_signal.store(false, Ordering::Release);
                        s.stopped = false;
                        s.arbiter.kill.reset();
                        s.capture_and_report(&inbox, hwnd_raw);
                        s.seq += 1;
                        let seq = s.seq;
                        let _ = s.ws.send_binary(media::encode(MediaKind::AudioIn, s.now(), seq, &pcm));
                        let _ = s.send_json(ev::INPUT_AUDIO_END, &json!({}));
                    } else {
                        push_ui(&inbox, hwnd_raw, BridgeToUi::Error("Not connected to brain.".into()));
                    }
                }
                UiToBridge::SetMemory(text) => {
                    if let Some(ref mut s) = active {
                        let _ = s.send_json(ev::MEMORY_SET, &json!({"text": text}));
                    }
                }
                UiToBridge::ConfirmReply { confirm_id, approved } => {
                    if let Some(ref mut s) = active {
                        let _ = s.send_json(ev::CONFIRM_REPLY, &ConfirmReply { confirm_id, approved });
                    }
                }
                UiToBridge::Stop { scope } => {
                    stop_signal.store(true, Ordering::Release);
                    if let Some(ref mut s) = active {
                        s.stopped = true;
                        let released = s.backends.input.let_go().unwrap_or_default();
                        let _ = s.send_json(
                            ev::INPUT_NACK,
                            &InputNack {
                                scope,
                                cmd_ids: Vec::new(),
                                released,
                            },
                        );
                    }
                }
                UiToBridge::SetLive { on, provider, speak } => {
                    if let Some(ref mut s) = active {
                        s.live_on = on;
                        if on {
                            let _ = s.send_json(
                                ev::LIVE_START,
                                &LiveStart {
                                    provider: (!provider.is_empty()).then_some(provider),
                                    speak: Some(speak),
                                },
                            );
                        } else {
                            let _ = s.send_json(ev::LIVE_STOP, &json!({}));
                        }
                    }
                }
                UiToBridge::DrawFeedback(ev_draw) => {
                    if let Some(ref mut s) = active {
                        let _ = s.send_json(ev::DRAW_EVENT, &ev_draw);
                    }
                }
            }
        }

        if let Some(ref mut s) = active {
            s.poll_monitor(&inbox, hwnd_raw);
            if s.last_state.elapsed() >= Duration::from_millis(500) {
                s.last_state = Instant::now();
                s.send_client_state();
            }
            let cap_interval = if s.busy || s.live_on {
                Duration::from_millis(250)
            } else {
                Duration::from_secs(2)
            };
            if s.last_capture.elapsed() >= cap_interval {
                s.last_capture = Instant::now();
                s.capture_and_report(&inbox, hwnd_raw);
            }

            match s.ws.recv(Duration::from_millis(25)) {
                Ok(None) => {}
                Ok(Some(Incoming::Closed)) => {
                    push_ui(
                        &inbox,
                        hwnd_raw,
                        BridgeToUi::Status {
                            status: "off".into(),
                            detail: "Brain closed session".into(),
                        },
                    );
                    active = None;
                }
                Ok(Some(Incoming::Binary(bytes))) => {
                    if let Ok((kind, _, _, payload)) = media::decode(&bytes)
                        && kind == MediaKind::VoiceOut
                    {
                        push_ui(&inbox, hwnd_raw, BridgeToUi::VoiceAudio(payload.to_vec()));
                    }
                }
                Ok(Some(Incoming::Text(text))) => {
                    if let Ok(Some(ui_ev)) = UiBrainEvent::parse(&text) {
                        match ui_ev {
                            UiBrainEvent::SafetyStarted(ev) => push_ui(&inbox, hwnd_raw, BridgeToUi::SafetyStarted(ev)),
                            UiBrainEvent::SafetyFinished(ev) => {
                                push_ui(&inbox, hwnd_raw, BridgeToUi::SafetyFinished(ev))
                            }
                            UiBrainEvent::ClockReport(cr) => push_ui(&inbox, hwnd_raw, BridgeToUi::ClockReport(cr)),
                            UiBrainEvent::LiveState(ls) => {
                                s.live_on = ls.on;
                                push_ui(&inbox, hwnd_raw, BridgeToUi::LiveState(ls));
                            }
                            UiBrainEvent::LiveTranscript(lt) => {
                                push_ui(&inbox, hwnd_raw, BridgeToUi::LiveTranscript(lt))
                            }
                            UiBrainEvent::LiveActivity(la) => push_ui(&inbox, hwnd_raw, BridgeToUi::LiveActivity(la)),
                            UiBrainEvent::InkDraw(_) => {}
                        }
                        continue;
                    }
                    if let Ok(ev) = BrainEvent::parse(&text) {
                        match ev {
                            BrainEvent::SessionCreated(c) => {
                                if let Some(expected) = s.expected_brain_proof.take() {
                                    let valid = c
                                        .owner_proof
                                        .as_deref()
                                        .is_some_and(|got| constant_time_eq(got.as_bytes(), expected.as_bytes()));
                                    if !valid {
                                        let err = "The brain did not prove ownership of this session.".to_string();
                                        active = None;
                                        push_ui(
                                            &inbox,
                                            hwnd_raw,
                                            BridgeToUi::Status {
                                                status: "unreachable".into(),
                                                detail: err.clone(),
                                            },
                                        );
                                        push_ui(&inbox, hwnd_raw, BridgeToUi::Error(err));
                                        continue;
                                    }
                                }
                                s.session_id = Some(c.session.clone());
                                push_ui(
                                    &inbox,
                                    hwnd_raw,
                                    BridgeToUi::Status {
                                        status: "connected".into(),
                                        detail: String::new(),
                                    },
                                );
                                push_ui(
                                    &inbox,
                                    hwnd_raw,
                                    BridgeToUi::SessionCreated {
                                        session: c.session,
                                        provider: c.provider.unwrap_or_default(),
                                    },
                                );
                            }
                            BrainEvent::Label(l) => {
                                s.busy = matches!(l.label.as_str(), "Thinking" | "Working" | "Waiting for you");
                                push_ui(
                                    &inbox,
                                    hwnd_raw,
                                    BridgeToUi::Label {
                                        label: l.label,
                                        detail: l.detail,
                                    },
                                );
                            }
                            BrainEvent::Say(say) => push_ui(&inbox, hwnd_raw, BridgeToUi::Say(say.text)),
                            BrainEvent::Error(e) => push_ui(&inbox, hwnd_raw, BridgeToUi::Error(e.message)),
                            BrainEvent::TaskUpdated(t) => push_ui(&inbox, hwnd_raw, BridgeToUi::TaskUpdated(t)),
                            BrainEvent::ConfirmRequest(r) => {
                                push_ui(
                                    &inbox,
                                    hwnd_raw,
                                    BridgeToUi::ConfirmRequest {
                                        confirm_id: r.confirm_id,
                                        cmd_id: r.cmd_id,
                                        summary: r.summary,
                                        countdown_s: r.countdown_s,
                                    },
                                );
                            }
                            BrainEvent::AxQuery(q) => {
                                let (elements, frame) = match (s.binding(), s.frames.back().map(|(_, m)| *m)) {
                                    (Some(target), Some(m)) => {
                                        let tree: Vec<AxNode> =
                                            s.backends.ax.tree(target, m.region, m.frame).unwrap_or_default();
                                        (privacy::element_table(&tree, target, m.frame).0, Some(m.frame))
                                    }
                                    _ => (Vec::new(), None),
                                };
                                let app = match &s.scope {
                                    CaptureScope::Private { name, .. } => Some(name.clone()),
                                    CaptureScope::FullScreen { .. } => None,
                                };
                                let _ = s.send_json(
                                    ev::AX_RESULT,
                                    &AxResult {
                                        query_id: q.query_id,
                                        app,
                                        elements,
                                        frame,
                                    },
                                );
                            }
                            BrainEvent::Commands(batch) => {
                                let mut results = Vec::with_capacity(batch.cmds.len());
                                for cmd in batch.cmds {
                                    let r = s.run_command(&cmd, &inbox, hwnd_raw);
                                    let via = r
                                        .observed
                                        .as_ref()
                                        .and_then(|o| o["via"].as_str())
                                        .unwrap_or("")
                                        .to_string();
                                    push_ui(
                                        &inbox,
                                        hwnd_raw,
                                        BridgeToUi::CommandDone {
                                            cmd_id: cmd.cmd_id.clone(),
                                            line: cmd.line.clone(),
                                            ok: r.ok,
                                            via,
                                        },
                                    );
                                    results.push(r);
                                }
                                let _ = s.send_json(ev::COMMAND_RESULTS, &CommandResults { results });
                            }
                            BrainEvent::Other(_) => {}
                        }
                    }
                }
                Err(e) => {
                    push_ui(
                        &inbox,
                        hwnd_raw,
                        BridgeToUi::Status {
                            status: "unreachable".into(),
                            detail: e.clone(),
                        },
                    );
                    push_ui(&inbox, hwnd_raw, BridgeToUi::Error(e));
                    active = None;
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_proof_matches_rfc_and_python_vectors() {
        // RFC 4231 Test Case 2 (key = "Jefe", data = "what do ya want for nothing?")
        let rfc = hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(rfc, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");

        let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let nonce = "abcdef0123456789abcdef0123456789";
        let p_app = owner_proof(token, OWNER_APP_ROLE, nonce);
        let p_brain = owner_proof(token, OWNER_BRAIN_ROLE, nonce);
        assert_eq!(p_app.len(), 64);
        assert_eq!(p_brain.len(), 64);
        assert_ne!(p_app, p_brain);
        assert!(constant_time_eq(
            p_app.as_bytes(),
            owner_proof(token, OWNER_APP_ROLE, nonce).as_bytes()
        ));
    }

    #[test]
    fn random_hex_is_64_alnum_chars() {
        let a = random_hex_32().unwrap();
        let b = random_hex_32().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
