//! Interactive global hotkey & talk-shortcut recorder helper.
//!
//! 1:1 port of `app/Sources/FreefallApp/ShortcutRecorder.swift`.

use super::components::paint_keycap;
use super::d2d::{AlignH, AlignV, Canvas};
use super::hotkeys::parse_hotkey;
use super::theme::{TypeStyle, palette, radius};

#[derive(Debug, Clone, Default)]
pub struct ShortcutRecorder {
    pub recording_open: bool,
    pub recording_talk: bool,
    pub error: Option<String>,
}

impl ShortcutRecorder {
    pub fn key_from_vk(ctrl: bool, shift: bool, alt: bool, vk: u32) -> Option<String> {
        let mut parts = Vec::new();
        if ctrl {
            parts.push("Ctrl".to_string());
        }
        if alt {
            parts.push("Alt".to_string());
        }
        if shift {
            parts.push("Shift".to_string());
        }
        let key_name = match vk {
            0x20 => "Space".to_string(),
            0x0D => "Return".to_string(),
            0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
            0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
            _ => return None,
        };
        if parts.is_empty() && !matches!(vk, 0x70..=0x7B) {
            return None; // Require modifier for non-function keys
        }
        parts.push(key_name);
        let spec = parts.join("+");
        parse_hotkey(&spec).map(|_| spec)
    }

    pub fn paint_row(
        canvas: &Canvas,
        x: f32,
        y: f32,
        w: f32,
        title: &str,
        value: &str,
        recording: bool,
        dark: bool,
    ) -> [f32; 4] {
        canvas.fill_round_rect(x, y, w, 36.0, radius::FIELD, palette::SURFACE_SUNKEN.resolve(dark));
        canvas.draw_text(title, x + 12.0, y, 160.0, 36.0, TypeStyle::Body, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
        let shown = if recording { "Press shortcut…" } else { value };
        let kw = paint_keycap(canvas, x + w - 150.0, y + 8.0, shown, recording, dark);
        let _ = kw;
        [x + w - 160.0, y + 4.0, 150.0, 28.0]
    }
}
