//! Global Windows hotkeys (`RegisterHotKey` for toggling Command Box & Talk)
//! plus `Escape` detection (1 Esc clears screen drawings; 2 Esc stops all).

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT, VK_SPACE,
};

pub const HOTKEY_OPEN_ID: i32 = 101;
pub const HOTKEY_TALK_ID: i32 = 102;
pub const HOTKEY_STOP_ID: i32 = 103;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedHotkey {
    pub mods: u32,
    pub vk: u32,
}

pub fn parse_hotkey(spec: &str) -> Option<ParsedHotkey> {
    let mut mods = 0u32;
    let mut vk: Option<u32> = None;
    for part in spec.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL.0,
            "shift" => mods |= MOD_SHIFT.0,
            "alt" | "option" => mods |= MOD_ALT.0,
            "win" | "cmd" | "super" => mods |= MOD_WIN.0,
            "space" => vk = Some(VK_SPACE.0 as u32),
            "enter" | "return" => vk = Some(VK_RETURN.0 as u32),
            "esc" | "escape" => vk = Some(VK_ESCAPE.0 as u32),
            s if s.len() == 1 => {
                let ch = s.chars().next()?.to_ascii_uppercase();
                if ch.is_ascii_alphanumeric() {
                    vk = Some(ch as u32);
                }
            }
            s if s.starts_with('f') || s.starts_with('F') => {
                if let Ok(n) = s[1..].parse::<u32>()
                    && (1..=12).contains(&n)
                {
                    vk = Some(0x70 + n - 1);
                }
            }
            _ => return None,
        }
    }
    vk.map(|vk| ParsedHotkey { mods, vk })
}

pub fn register_global(hwnd: HWND, id: i32, spec: &str) -> Result<(), String> {
    let parsed = parse_hotkey(spec).ok_or_else(|| format!("invalid shortcut: {spec}"))?;
    unsafe {
        UnregisterHotKey(Some(hwnd), id).ok();
        RegisterHotKey(
            Some(hwnd),
            id,
            HOT_KEY_MODIFIERS(parsed.mods | MOD_NOREPEAT.0),
            parsed.vk,
        )
        .map_err(|_| format!("{spec} is in use by another app or Windows"))
    }
}

pub fn unregister_global(hwnd: HWND, id: i32) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), id);
    }
}

/// Returns true while the primary key and modifiers of `spec` are physically held down.
pub fn is_hotkey_held(spec: &str) -> bool {
    let Some(parsed) = parse_hotkey(spec) else {
        return false;
    };
    unsafe {
        if (GetAsyncKeyState(parsed.vk as i32) as u16 & 0x8000) == 0 {
            return false;
        }
        if (parsed.mods & MOD_CONTROL.0) != 0 && (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) == 0 {
            return false;
        }
        if (parsed.mods & MOD_SHIFT.0) != 0 && (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) == 0 {
            return false;
        }
        if (parsed.mods & MOD_ALT.0) != 0 && (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) == 0 {
            return false;
        }
        if (parsed.mods & MOD_WIN.0) != 0
            && (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) == 0
            && (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) == 0
        {
            return false;
        }
        true
    }
}
