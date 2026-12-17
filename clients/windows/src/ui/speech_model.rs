//! On-device speech-to-text model manager (`freefall speech-model status/install/remove`).
//!
//! 1:1 port of `app/Sources/FreefallApp/SpeechModel.swift`.

use std::path::Path;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpeechModelStatus {
    pub installed: bool,
    pub model: String,
    pub detail: String,
}

pub fn speech_model_status(python_exe: Option<&Path>) -> SpeechModelStatus {
    let Some(py) = python_exe else {
        return SpeechModelStatus {
            installed: false,
            model: "parakeet:v3".into(),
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
            let installed = o.status.success() && !txt.contains("missing");
            SpeechModelStatus {
                installed,
                model: "parakeet:v3".into(),
                detail: if txt.is_empty() { "Not installed (~121 MB)".into() } else { txt },
            }
        }
        Err(e) => SpeechModelStatus {
            installed: false,
            model: "parakeet:v3".into(),
            detail: format!("Check failed: {e}"),
        },
    }
}

pub fn run_speech_model_action(python_exe: &Path, action: &str) -> Result<String, String> {
    let mut cmd = Command::new(python_exe);
    cmd.args(["-m", "freefall.cli", "speech-model", action]);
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
