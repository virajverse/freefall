//! Use the brain's notes command for reads and edits. It owns the config path,
//! file locking, validation, and atomic writes shared with the CLI.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum NotesAction {
    List,
    Add { app: String, text: String },
    Remove { app: String },
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct AppNotesStore {
    pub ok: bool,
    pub error: Option<String>,
    pub app: Option<String>,
    #[serde(rename = "apps")]
    pub notes: BTreeMap<String, Vec<String>>,
    pub enabled: bool,
}

fn read_pipe(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<std::io::Result<Vec<u8>>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

pub fn run(python: &Path, action: &NotesAction) -> Result<AppNotesStore, String> {
    let mut cmd = Command::new(python);
    cmd.args(["-I", "-B", "-m", "freefall.cli", "notes", "--json"]);
    match action {
        NotesAction::List => { cmd.arg("list"); }
        NotesAction::Add { app, text } => { cmd.args(["add", "--", app, text]); }
        NotesAction::Remove { app } => { cmd.args(["remove", "--", app]); }
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Cannot start the brain's notes command: {e}"))?;
    let stdout = read_pipe(child.stdout.take().ok_or("Cannot read notes output.")?);
    let stderr = read_pipe(child.stderr.take().ok_or("Cannot read notes errors.")?);
    let deadline = Instant::now() + Duration::from_secs(45);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("The brain's notes command timed out.".to_string());
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("Cannot wait for the notes command: {e}"));
            }
        }
    };
    let out = stdout.join().map_err(|_| "Cannot read notes output.")?.map_err(|e| e.to_string())?;
    let err = stderr.join().map_err(|_| "Cannot read notes errors.")?.map_err(|e| e.to_string())?;
    let status = status?;
    let answer: AppNotesStore = serde_json::from_slice(&out).map_err(|_| {
        let detail: String = String::from_utf8_lossy(&err).trim().chars().take(300).collect();
        if detail.is_empty() { "The brain returned an invalid notes response.".to_string() } else { detail }
    })?;
    if !status.success() && answer.ok {
        return Err("The brain's notes command failed despite its response.".into());
    }
    Ok(answer)
}
