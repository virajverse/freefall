//! ChatGPT / Codex CLI / Claude Code / Antigravity account plan detection.
//!
//! 1:1 port of `app/Sources/FreefallApp/ChatGPTPlanOption.swift` & `FreefallCore/ChatGPTPlan.swift`.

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
            status: probe_one("codex", &["login", "status"]),
        },
        AgentStatus {
            name: "Claude Code CLI",
            spec: "claude:sonnet",
            status: probe_one("claude", &["--version"]),
        },
    ]
}

fn probe_one(bin: &str, args: &[&str]) -> AgentSignIn {
    let out = Command::new(bin).args(args).output();
    let Ok(out) = out else {
        return AgentSignIn::NotInstalled;
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        let line = text.lines().next().unwrap_or("Ready").trim().to_string();
        AgentSignIn::SignedIn(if line.is_empty() { "Ready".into() } else { line })
    } else {
        AgentSignIn::NotSignedIn
    }
}
