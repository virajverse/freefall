//! On-device speech-to-text model manager (`freefall speech-model status/install/remove`).
//!
//! 1:1 port of `app/Sources/FreefallApp/SpeechModel.swift`.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpeechModelStatus {
    pub ready: BTreeSet<String>,
    pub runtime_available: bool,
    pub detail: String,
}

impl SpeechModelStatus {
    pub fn is_ready(&self, model: &str) -> bool {
        self.ready.contains(model)
    }
}

pub fn speech_model_status(python_exe: Option<&Path>) -> SpeechModelStatus {
    let Some(py) = python_exe else {
        return SpeechModelStatus {
            ready: BTreeSet::new(),
            runtime_available: false,
            detail: "Bundled Python brain not located; run `freefall speech-model status`.".into(),
        };
    };
    let mut cmd = Command::new(py);
    cmd.args(["-m", "freefall.cli", "speech-model", "status"]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output();
    match out {
        Ok(o) => {
            let txt = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let runtime_available =
                o.status.success() && !txt.contains("needs-runtime") && !txt.contains("unavailable");
            let ready = if runtime_available {
                txt.lines()
                    .filter_map(|line| {
                        let mut parts = line.split_whitespace();
                        let spec = parts.next()?;
                        (parts.next() == Some("ready")).then(|| spec.to_string())
                    })
                    .collect()
            } else {
                BTreeSet::new()
            };
            SpeechModelStatus {
                ready,
                runtime_available,
                detail: if txt.is_empty() {
                    "On-device speech status returned no details.".into()
                } else if o.status.success() {
                    txt
                } else {
                    format!("Speech model status failed: {txt}")
                },
            }
        }
        Err(e) => SpeechModelStatus {
            ready: BTreeSet::new(),
            runtime_available: false,
            detail: format!("Check failed: {e}"),
        },
    }
}

pub fn run_speech_model_action(python_exe: &Path, action: &str, model: &str) -> Result<String, String> {
    let mut cmd = Command::new(python_exe);
    cmd.args(["-m", "freefall.cli", "speech-model", action, model]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("speech-model {action}: {e}"))?;
    let msg = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .trim()
    .to_string();
    if out.status.success() {
        Ok(msg)
    } else {
        Err(if msg.is_empty() { "command failed".into() } else { msg })
    }
}
