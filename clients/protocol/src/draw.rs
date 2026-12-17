//! Client-side wire helpers for drawing on screen, safety preview targets,
//! clock reports, and Live audio/transcript events.
//!
//! Re-exports the canonical structs from [`crate::brain`] so existing
//! `BrainEvent::Other` behavior stays untouched for headless clients while the
//! GUI client decodes every visual/live payload with zero duplication.

pub use crate::brain::{
    ClockReport, DrawBy, DrawEvent, DrawKind, InkDraw, InkShape, InputTextAppend, LiveActivity,
    LiveStart, LiveState, LiveTranscript, MemorySet, SafetyEvent, SafetyOutcome, SafetyTarget,
    Speaker,
};
use crate::{Envelope, ev};

/// Capabilities advertised by the Windows GUI client.
pub const UI_CAPABILITIES: [&str; 6] = [
    "ax.query",
    "ax.elements",
    "live",
    "voice.out",
    "draw",
    "draw.visible",
];

/// Extended brain->client events used by the Windows GUI client.
#[derive(Debug, Clone, PartialEq)]
pub enum UiBrainEvent {
    SafetyStarted(SafetyEvent),
    SafetyFinished(SafetyEvent),
    InkDraw(InkDraw),
    ClockReport(ClockReport),
    LiveState(LiveState),
    LiveTranscript(LiveTranscript),
    LiveActivity(LiveActivity),
}

impl UiBrainEvent {
    /// Decode a brain text frame if it is one of the UI-only brain events.
    pub fn parse(text: &str) -> Result<Option<Self>, String> {
        let env: Envelope = serde_json::from_str(text).map_err(|e| format!("bad envelope: {e}"))?;
        fn d<T: serde::de::DeserializeOwned>(env: &Envelope) -> Result<T, String> {
            serde_json::from_value(env.data.clone()).map_err(|e| format!("bad {} data: {e}", env.kind))
        }
        Ok(match env.kind.as_str() {
            ev::SAFETY_STARTED => Some(Self::SafetyStarted(d(&env)?)),
            ev::SAFETY_FINISHED => Some(Self::SafetyFinished(d(&env)?)),
            ev::INK_DRAW => Some(Self::InkDraw(d(&env)?)),
            ev::CLOCK_REPORT => Some(Self::ClockReport(d(&env)?)),
            ev::LIVE_STATE => Some(Self::LiveState(d(&env)?)),
            ev::LIVE_TRANSCRIPT => Some(Self::LiveTranscript(d(&env)?)),
            ev::LIVE_ACTIVITY => Some(Self::LiveActivity(d(&env)?)),
            _ => None,
        })
    }
}
