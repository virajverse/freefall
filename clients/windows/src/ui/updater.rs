//! Signed GitHub release update checker (`freefall update --check --json`).
//!
//! 1:1 port of `app/Sources/FreefallApp/UpdateController.swift`.

use std::path::Path;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateStatus {
    pub current: String,
    pub latest: Option<String>,
    pub update_available: bool,
    pub release_url: String,
    pub note: String,
}

impl Default for UpdateStatus {
    fn default() -> Self {
        Self {
            current: env!("CARGO_PKG_VERSION").to_string(),
            latest: None,
            update_available: false,
            release_url: "https://github.com/virajverse/freefall/releases".into(),
            note: "Not checked yet.".into(),
        }
    }
}

pub fn check_for_updates(python_exe: Option<&Path>) -> UpdateStatus {
    let mut st = UpdateStatus::default();
    let Some(py) = python_exe else {
        st.note = "Open GitHub Releases to check for newer Windows MSI builds.".into();
        return st;
    };
    let mut cmd = Command::new(py);
    cmd.args(["-m", "freefall.cli", "update", "--check", "--json"]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output();
    match out {
        Ok(o) if o.status.success() => {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&o.stdout) {
                st.latest = v["latest"].as_str().map(str::to_string);
                st.update_available = v["update_available"].as_bool().unwrap_or(false);
                if let Some(url) = v["url"].as_str() {
                    st.release_url = url.to_string();
                }
                st.note = if st.update_available {
                    format!("Freefall {} is available.", st.latest.as_deref().unwrap_or("new"))
                } else {
                    format!("You're up to date (v{}).", st.current)
                };
            }
        }
        _ => {
            st.note = "Could not check GitHub releases right now.".into();
        }
    }
    st
}
