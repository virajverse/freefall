//! Native Windows TTS playback controller for Freefall.
//!
//! Primary neural voices come from the Edge-TTS integration (`freefall.audio.tts --worker`)
//! and play back natively via `winmm.dll` (`audio_win::play_audio_file`) with instant
//! barge-in cancellation on `Escape` or starting push-to-talk.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default)]
pub struct TtsStatus {
    pub python_found: bool,
    pub edge_tts: bool,
    pub speech_recognition: bool,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct SpeakRequest {
    pub text: String,
    pub engine: String,
    pub voice: String,
    pub rate: String,
    pub server_url: String,
}

struct QueuedSpeak {
    epoch: u64,
    req: SpeakRequest,
    done: Option<Box<dyn FnOnce(Result<String, String>) + Send>>,
}

struct TtsState {
    epoch: AtomicU64,
    next_id: AtomicU64,
    active_cancel: Mutex<Arc<AtomicBool>>,
    tx: Mutex<Option<Sender<QueuedSpeak>>>,
}

static STATE: OnceLock<TtsState> = OnceLock::new();

fn state() -> &'static TtsState {
    STATE.get_or_init(|| {
        let s = TtsState {
            epoch: AtomicU64::new(1),
            next_id: AtomicU64::new(1),
            active_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
            tx: Mutex::new(None),
        };
        s
    })
}

fn ensure_sender() -> Sender<QueuedSpeak> {
    let st = state();
    let mut guard = st.tx.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(tx) = guard.as_ref() {
        return tx.clone();
    }
    let (tx, rx) = mpsc::channel::<QueuedSpeak>();
    *guard = Some(tx.clone());
    std::thread::Builder::new()
        .name("freefall-tts".into())
        .spawn(move || worker_thread(rx))
        .ok();
    tx
}

/// Immediately cancel any currently playing or queued speech.
pub fn stop() {
    let st = state();
    st.epoch.fetch_add(1, Ordering::SeqCst);
    if let Ok(g) = st.active_cancel.lock() {
        g.store(true, Ordering::SeqCst);
    }
}

/// Queue text to be spoken with the configured TTS engine and voice.
pub fn speak(text: &str, engine: &str, voice: &str, rate: &str, server_url: &str) {
    speak_with_callback(text, engine, voice, rate, server_url, |_| {});
}

/// Interrupt current audio and speak immediately (used by Settings / Onboarding "Test Voice").
pub fn test_speak<F>(text: &str, engine: &str, voice: &str, rate: &str, server_url: &str, on_done: F)
where
    F: FnOnce(Result<String, String>) + Send + 'static,
{
    stop();
    speak_with_callback(text, engine, voice, rate, server_url, on_done);
}

pub fn speak_with_callback<F>(text: &str, engine: &str, voice: &str, rate: &str, server_url: &str, on_done: F)
where
    F: FnOnce(Result<String, String>) + Send + 'static,
{
    let cleaned = clean_tts_text(text);
    if cleaned.is_empty() {
        on_done(Ok("Skipped empty speech".into()));
        return;
    }
    let epoch = state().epoch.load(Ordering::SeqCst);
    let tx = ensure_sender();
    let item = QueuedSpeak {
        epoch,
        req: SpeakRequest {
            text: cleaned,
            engine: if engine.trim().is_empty() { "edge".into() } else { engine.trim().into() },
            voice: if voice.trim().is_empty() { "en-US-ChristopherNeural".into() } else { voice.trim().into() },
            rate: if rate.trim().is_empty() { "+0%".into() } else { rate.trim().into() },
            server_url: if server_url.trim().is_empty() { "http://127.0.0.1:5050".into() } else { server_url.trim().into() },
        },
        done: Some(Box::new(on_done)),
    };
    let _ = tx.send(item);
}

struct PyWorker {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl PyWorker {
    fn spawn() -> Result<Self, String> {
        let Some(py) = super::session_bridge::find_python_for_brain() else {
            return Err("Python environment (.venv) not found".into());
        };
        let mut cmd = Command::new(&py);
        cmd.args(["-u", "-B", "-m", "freefall.audio.tts", "--worker"])
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let mut child = cmd.spawn().map_err(|e| format!("Cannot launch TTS worker: {e}"))?;
        let stdin = child.stdin.take().ok_or_else(|| "TTS worker stdin unavailable".to_string())?;
        let stdout = child.stdout.take().ok_or_else(|| "TTS worker stdout unavailable".to_string())?;
        Ok(Self {
            child,
            stdin: BufWriter::new(stdin),
            stdout: BufReader::new(stdout),
        })
    }

    fn synthesize(&mut self, req_id: u64, req: &SpeakRequest) -> Result<(PathBuf, String), String> {
        let payload = serde_json::json!({
            "id": req_id,
            "text": req.text,
            "engine": req.engine,
            "voice": req.voice,
            "rate": req.rate,
            "server_url": req.server_url,
        });
        let line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
        self.stdin.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        self.stdin.write_all(b"\n").map_err(|e| e.to_string())?;
        self.stdin.flush().map_err(|e| e.to_string())?;

        let mut resp_line = String::new();
        let n = self.stdout.read_line(&mut resp_line).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("TTS worker closed stdout".into());
        }
        let v: serde_json::Value = serde_json::from_str(resp_line.trim()).map_err(|e| format!("Bad TTS JSON: {e}"))?;
        if v.get("ok").and_then(|b| b.as_bool()) == Some(true) {
            let path = v.get("path").and_then(|s| s.as_str()).ok_or_else(|| "Missing path from TTS".to_string())?;
            let used_engine = v.get("engine").and_then(|s| s.as_str()).unwrap_or(&req.engine).to_string();
            Ok((PathBuf::from(path), used_engine))
        } else {
            let err = v.get("error").and_then(|s| s.as_str()).unwrap_or("TTS synthesis failed");
            Err(err.to_string())
        }
    }
}

impl Drop for PyWorker {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"{\"cmd\":\"quit\"}\n");
        let _ = self.stdin.flush();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn sweep_old_temp_files() {
    let dir = std::env::temp_dir().join("freefall_tts");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let cutoff = std::time::Duration::from_secs(3600);
    for entry in entries.flatten() {
        if let Ok(meta) = entry.metadata()
            && meta.is_file()
            && let Ok(modified) = meta.modified()
            && modified.elapsed().is_ok_and(|age| age > cutoff)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn worker_thread(rx: mpsc::Receiver<QueuedSpeak>) {
    sweep_old_temp_files();
    let mut py_worker: Option<PyWorker> = None;

    while let Ok(mut item) = rx.recv() {
        let st = state();
        if item.epoch != st.epoch.load(Ordering::SeqCst) {
            if let Some(cb) = item.done.take() {
                cb(Ok("Cancelled".into()));
            }
            continue;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        if let Ok(mut g) = st.active_cancel.lock() {
            *g = cancel.clone();
        }
        if item.epoch != st.epoch.load(Ordering::SeqCst) {
            cancel.store(true, Ordering::SeqCst);
            if let Some(cb) = item.done.take() {
                cb(Ok("Cancelled".into()));
            }
            continue;
        }

        let req_id = st.next_id.fetch_add(1, Ordering::Relaxed);
        let mut synth_res: Option<Result<(PathBuf, String), String>> = None;
        for attempt in 0..2 {
            if py_worker.is_none() {
                match PyWorker::spawn() {
                    Ok(w) => py_worker = Some(w),
                    Err(e) => {
                        synth_res = Some(Err(e));
                        break;
                    }
                }
            }
            if let Some(w) = py_worker.as_mut() {
                match w.synthesize(req_id, &item.req) {
                    Ok(ok) => {
                        synth_res = Some(Ok(ok));
                        break;
                    }
                    Err(err) => {
                        py_worker = None;
                        if attempt == 1 {
                            synth_res = Some(Err(err));
                        }
                    }
                }
            }
        }

        let final_res = if cancel.load(Ordering::SeqCst) || item.epoch != st.epoch.load(Ordering::SeqCst) {
            if let Some(Ok((p, _))) = &synth_res {
                let _ = std::fs::remove_file(p);
            }
            Ok("Cancelled".into())
        } else {
            match synth_res {
                Some(Ok((path, used_engine))) => {
                    match super::audio_win::play_audio_file(&path, &cancel) {
                        Ok(()) => Ok(format!("Spoke via {used_engine} ({})", item.req.voice)),
                        Err(mci_err) => match speak_sapi_direct(&item.req.text, &item.req.rate, &cancel) {
                            Ok(()) => Ok(format!("Spoke via Windows Offline fallback ({mci_err})")),
                            Err(sapi_err) => Err(format!("{mci_err}; {sapi_err}")),
                        },
                    }
                }
                Some(Err(py_err)) => {
                    // Direct offline SAPI safety net so Windows users still hear speech if Python/Edge fails.
                    match speak_sapi_direct(&item.req.text, &item.req.rate, &cancel) {
                        Ok(()) => Ok(format!("Spoke via Windows Offline fallback ({py_err})")),
                        Err(sapi_err) => Err(format!("{py_err}; {sapi_err}")),
                    }
                }
                None => Err("TTS worker unavailable".into()),
            }
        };

        if let Some(cb) = item.done.take() {
            cb(final_res);
        }
    }
}

fn rate_to_sapi(rate: &str) -> i32 {
    let trimmed = rate.trim().trim_end_matches('%');
    let pct: i32 = trimmed.parse().unwrap_or(0);
    (pct / 10).clamp(-6, 6)
}

fn speak_sapi_direct(text: &str, rate: &str, cancel: &AtomicBool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let escaped = text.replace('\'', "''");
        let sapi_rate = rate_to_sapi(rate);
        let script = format!(
            "Add-Type -AssemblyName System.Speech; \
             $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
             $s.Rate = {sapi_rate}; \
             $p = $s.SpeakAsync('{escaped}'); \
             while (-not $p.IsCompleted) {{ Start-Sleep -Milliseconds 50 }}"
        );
        let mut child = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("PowerShell SAPI failed: {e}"))?;
        loop {
            if cancel.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(());
            }
            match child.try_wait() {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => std::thread::sleep(Duration::from_millis(35)),
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (text, rate, cancel);
        Err("Windows only".into())
    }
}

/// Query installed Python TTS & Google SpeechRecognition availability.
pub fn tts_status() -> TtsStatus {
    let Some(py) = super::session_bridge::find_python_for_brain() else {
        return TtsStatus {
            python_found: false,
            edge_tts: false,
            speech_recognition: false,
            detail: "Python .venv not found — Windows Offline fallback active".into(),
        };
    };
    let mut cmd = Command::new(&py);
    cmd.args(["-B", "-m", "freefall.audio.tts", "--status"])
        .env("PYTHONUTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let Ok(out) = cmd.output() else {
        return TtsStatus {
            python_found: true,
            edge_tts: false,
            speech_recognition: false,
            detail: "Could not query TTS module status".into(),
        };
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim()) else {
        return TtsStatus {
            python_found: true,
            edge_tts: false,
            speech_recognition: false,
            detail: "TTS status check returned non-JSON".into(),
        };
    };
    let edge_tts = v.get("edge_tts").and_then(|b| b.as_bool()).unwrap_or(false);
    let speech_recognition = v.get("speech_recognition").and_then(|b| b.as_bool()).unwrap_or(false);
    let detail = match (edge_tts, speech_recognition) {
        (true, true) => "Edge-TTS + Free STT ready".into(),
        (true, false) => "Edge-TTS ready".into(),
        (false, _) => "Click Setup Edge-TTS to install neural voices".into(),
    };
    TtsStatus {
        python_found: true,
        edge_tts,
        speech_recognition,
        detail,
    }
}

/// Install `edge-tts` and `SpeechRecognition` into the active Python `.venv` without terminal prompts.
pub fn install_edge_tts() -> Result<String, String> {
    let Some(py) = super::session_bridge::find_python_for_brain() else {
        return Err("Python .venv not found next to Freefall.".into());
    };
    let mut cmd = Command::new(&py);
    cmd.args(["-B", "-m", "freefall.audio.tts", "--install"])
        .env("PYTHONUTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("Install command failed: {e}"))?;
    let body = String::from_utf8_lossy(&out.stdout);
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body.trim()) {
        let msg = v.get("message").and_then(|s| s.as_str()).unwrap_or("Done").to_string();
        if v.get("ok").and_then(|b| b.as_bool()) == Some(true) {
            return Ok(msg);
        }
        return Err(msg);
    }
    if out.status.success() {
        Ok("Edge-TTS ready".into())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.trim().to_string())
    }
}

/// Clean markdown noise before feeding text to neural TTS.
pub fn clean_tts_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_code_fence = false;
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            continue;
        }
        let cleaned_line = t
            .trim_start_matches('#')
            .trim_start_matches("- ")
            .trim_start_matches("* ")
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        let cleaned_line = cleaned_line.trim();
        if !cleaned_line.is_empty() {
            if !out.is_empty() {
                out.push_str(". ");
            }
            out.push_str(cleaned_line);
        }
    }
    // Cap absurdly long single reads to 1600 chars (~90 seconds of audio).
    if out.chars().count() > 1600 {
        let truncated: String = out.chars().take(1600).collect();
        format!("{truncated}…")
    } else {
        out
    }
}
