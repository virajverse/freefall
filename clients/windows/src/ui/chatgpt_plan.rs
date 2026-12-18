//! ChatGPT / Codex CLI / Claude Code / Antigravity account plan detection.
//!
//! 1:1 port of `app/Sources/FreefallApp/ChatGPTPlanOption.swift` & `FreefallCore/ChatGPTPlan.swift`.

use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentSignIn {
    Unknown,
    SignedIn(String),
    NotSignedIn,
    NotInstalled,
}

#[derive(Debug, Clone)]
pub struct AgentStatus {
    pub name: &'static str,
    pub spec: &'static str,
    pub status: AgentSignIn,
}

pub fn probe_agent_clis() -> Vec<AgentStatus> {
    vec![
        AgentStatus {
            name: "ChatGPT (Codex CLI)",
            spec: "chatgpt:gpt-5.4",
            status: probe_one("codex", &["login", "status"], false),
        },
        AgentStatus {
            name: "Claude Code",
            spec: "",
            status: probe_one("claude", &["auth", "status"], true),
        },
        AgentStatus {
            name: "Antigravity",
            spec: "",
            status: probe_antigravity(),
        },
    ]
}

fn hidden_cmd(program: &std::ffi::OsStr) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Find a CLI on PATH, or in the places the Antigravity CLI installer uses
/// (it puts `agy.exe` in `~/.gemini/bin`, which is often not on PATH).
fn resolve_bin(bin: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    if let Ok(out) = hidden_cmd(std::ffi::OsStr::new("where.exe"))
        .arg(format!("{bin}.exe"))
        .output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let p = PathBuf::from(line.trim());
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let home = PathBuf::from(home);
        if bin == "agy" {
            dirs.push(home.join(".gemini").join("bin"));
            dirs.push(home.join(".local").join("bin"));
        }
    }
    if bin == "agy"
        && let Some(local) = std::env::var_os("LOCALAPPDATA")
    {
        let local = PathBuf::from(local);
        dirs.push(local.join("agy-byom").join("bin"));
        dirs.push(local.join("Programs").join("Antigravity").join("resources").join("bin"));
    }
    for dir in dirs {
        for name in [format!("{bin}.exe"), bin.to_string()] {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn probe_antigravity() -> AgentSignIn {
    let Some(bin) = resolve_bin("agy") else {
        return AgentSignIn::NotInstalled;
    };
    // Older agy CLI: `agy login --status`.
    let out = hidden_cmd(bin.as_os_str())
        .args(["login", "--status"])
        .output();
    if let Ok(out) = &out {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if !text.to_ascii_lowercase().contains("unexpected argument") {
            return if out.status.success() {
                AgentSignIn::SignedIn("signed in".into())
            } else {
                AgentSignIn::NotSignedIn
            };
        }
    }
    // Newer agy CLI (1.5+): no `login` subcommand; `agy usage` needs a sign-in.
    let Ok(usage) = hidden_cmd(bin.as_os_str()).arg("usage").output() else {
        return AgentSignIn::Unknown;
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&usage.stdout),
        String::from_utf8_lossy(&usage.stderr)
    );
    if usage.status.success() {
        agent_line_status(&text)
    } else {
        let lower = text.to_ascii_lowercase();
        if lower.contains("sign in") || lower.contains("not logged") || lower.contains("logged out") {
            AgentSignIn::NotSignedIn
        } else {
            AgentSignIn::Unknown
        }
    }
}

fn agent_line_status(text: &str) -> AgentSignIn {
    let line = text.lines().next().unwrap_or("signed in").trim().to_string();
    AgentSignIn::SignedIn(if line.is_empty() { "signed in".into() } else { line })
}

fn probe_one(bin: &str, args: &[&str], json_logged_in: bool) -> AgentSignIn {
    let Some(bin) = resolve_bin(bin) else {
        return AgentSignIn::NotInstalled;
    };
    let out = hidden_cmd(bin.as_os_str()).args(args).output();
    let Ok(out) = out else {
        return AgentSignIn::NotInstalled;
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if json_logged_in {
        if let (Some(start), Some(end)) = (text.find('{'), text.rfind('}'))
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text[start..=end])
        {
            return if v.get("loggedIn").and_then(|b| b.as_bool()) == Some(true) {
                AgentSignIn::SignedIn("signed in".into())
            } else {
                AgentSignIn::NotSignedIn
            };
        }
        return AgentSignIn::Unknown;
    }
    if out.status.success() {
        let line = text.lines().next().unwrap_or("Ready").trim().to_string();
        AgentSignIn::SignedIn(if line.is_empty() { "Ready".into() } else { line })
    } else {
        AgentSignIn::NotSignedIn
    }
}
