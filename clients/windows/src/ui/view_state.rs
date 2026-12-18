//! View-state projections for the tray icon, status badge, model offers,
//! and time formatting.
//!
//! 1:1 port of `FreefallApp/ViewState.swift`, `FreefallClient/UI/ViewState.swift`,
//! and `MenuBarActivity` / `ConnectionStatus` from `AppState.swift`.

use freefall_client_core::buddy::BuddyState;
use freefall_protocol::Mode;

use super::theme::{Rgba, palette};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionStatus {
    Off,
    Connecting,
    Connected,
    Unreachable(String),
}

/// The brain sends Listening between tasks even when the microphone is closed;
/// the tray & header show Idle unless the mic is actually open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuBarActivity {
    pub label: BuddyState,
    pub microphone_open: bool,
}

impl MenuBarActivity {
    pub fn display_label(self) -> BuddyState {
        if !matches!(self.label, BuddyState::Idle | BuddyState::Listening) {
            return self.label;
        }
        if self.microphone_open {
            BuddyState::Listening
        } else {
            BuddyState::Idle
        }
    }

    pub fn is_active(self) -> bool {
        self.microphone_open
            || matches!(
                self.label,
                BuddyState::Thinking | BuddyState::Working | BuddyState::Waiting
            )
    }
}

pub fn status_badge(status: &ConnectionStatus, activity: MenuBarActivity, dark: bool) -> (String, Rgba) {
    match status {
        ConnectionStatus::Off => ("Not connected".into(), palette::INK3.resolve(dark)),
        ConnectionStatus::Connecting => ("Connecting".into(), palette::HOLD.resolve(dark)),
        ConnectionStatus::Unreachable(_) => ("Not reachable".into(), palette::CUTAWAY.resolve(dark)),
        ConnectionStatus::Connected => {
            let s = activity.display_label();
            if s == BuddyState::Idle {
                ("Ready".into(), palette::LANDED.resolve(dark))
            } else {
                let c = match s {
                    BuddyState::Waiting | BuddyState::Paused => palette::HOLD.resolve(dark),
                    BuddyState::Error => palette::CUTAWAY.resolve(dark),
                    BuddyState::Done => palette::LANDED.resolve(dark),
                    _ => palette::CANOPY.resolve(dark),
                };
                (s.word().into(), c)
            }
        }
    }
}

pub fn mode_title(mode: Mode) -> &'static str {
    match mode {
        Mode::DryRun => "Dry-run",
        Mode::Background => "Background",
        Mode::Drive => "Drive",
        Mode::Guide => "Guide",
    }
}

pub fn mode_note(mode: Mode) -> &'static str {
    match mode {
        Mode::DryRun => "Shows what it would do. Nothing is clicked.",
        Mode::Background => "Acts in your apps while you keep working. Your pointer stays put.",
        Mode::Drive => "Uses your real mouse and keyboard. Move to take over.",
        Mode::Guide => "Explains, points and draws. You do the clicking; it never acts.",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOffer {
    pub title: String,
    pub note: String,
    pub provider: Option<String>,
}

pub fn format_duration(s: f64) -> String {
    if s < 10.0 {
        format!("{s:.1} s")
    } else if s < 60.0 {
        format!("{s:.0} s")
    } else if s < 3600.0 {
        format!("{:.0} min", s / 60.0)
    } else {
        format!("{:.0} h", s / 3600.0)
    }
}

pub fn format_elapsed(s: f64) -> String {
    let total = s.max(0.0) as u64;
    format!("{}:{:02}", total / 60, total % 60)
}
