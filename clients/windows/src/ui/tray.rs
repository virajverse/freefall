//! Windows System Tray icon (`Shell_NotifyIconW`) with dynamic Canopy/Hold/
//! Cutaway Drop icon and native context menu.
//!
//! 1:1 counterpart of macOS NSStatusItem menu-bar indicator.

use freefall_client_core::buddy::BuddyState;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, GetDC, HBITMAP,
    ReleaseDC,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, HICON, ICONINFO,
    MF_SEPARATOR, MF_STRING, PostMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    TrackPopupMenu, WM_APP, WM_NULL,
};
use windows::core::w;

pub const WM_TRAY: u32 = WM_APP + 101;
pub const TRAY_ID: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    TogglePopover = 1001,
    StopActive = 1002,
    OpenSettings = 1003,
    OpenHistory = 1004,
    OpenOnboarding = 1005,
    OpenDemo = 1006,
    ClearDrawings = 1007,
    CheckUpdates = 1008,
    Quit = 1009,
}

pub struct TrayIcon {
    hwnd: HWND,
    icon: HICON,
    last_state: Option<BuddyState>,
}

impl TrayIcon {
    pub fn install(hwnd: HWND, state: BuddyState, tooltip: &str) -> Result<Self, String> {
        let icon = create_drop_hicon(state)?;
        let mut nid = make_nid(hwnd, icon, tooltip);
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                let _ = DestroyIcon(icon);
                return Err("Shell_NotifyIconW(NIM_ADD) failed".into());
            }
        }
        Ok(Self {
            hwnd,
            icon,
            last_state: Some(state),
        })
    }

    pub fn update(&mut self, state: BuddyState, tooltip: &str) {
        if self.last_state == Some(state) {
            let mut nid = make_nid(self.hwnd, self.icon, tooltip);
            nid.uFlags = NIF_TIP;
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
            return;
        }
        if let Ok(new_icon) = create_drop_hicon(state) {
            let mut nid = make_nid(self.hwnd, new_icon, tooltip);
            nid.uFlags = NIF_ICON | NIF_TIP;
            unsafe {
                if Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() {
                    let _ = DestroyIcon(self.icon);
                    self.icon = new_icon;
                    self.last_state = Some(state);
                } else {
                    let _ = DestroyIcon(new_icon);
                }
            }
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn show_menu(&self, busy: bool, popover_visible: bool) -> Option<TrayAction> {
        Self::show_menu_for_hwnd(self.hwnd, busy, popover_visible)
    }

    pub fn show_menu_for_hwnd(hwnd: HWND, busy: bool, popover_visible: bool) -> Option<TrayAction> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let toggle_lbl = if popover_visible {
                w!("Hide Freefall (Keep Mouse UI)")
            } else {
                w!("Open Freefall")
            };
            let _ = AppendMenuW(menu, MF_STRING, TrayAction::TogglePopover as usize, toggle_lbl);
            if busy {
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    TrayAction::StopActive as usize,
                    w!("Stop Active Run (Esc × 2)"),
                );
            }
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayAction::ClearDrawings as usize,
                w!("Clear Screen Drawings (Esc)"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, TrayAction::OpenHistory as usize, w!("History…"));
            let _ = AppendMenuW(menu, MF_STRING, TrayAction::OpenSettings as usize, w!("Settings…"));
            let _ = AppendMenuW(menu, MF_STRING, TrayAction::CheckUpdates as usize, w!("Check for Updates…"));
            let _ = AppendMenuW(menu, MF_STRING, TrayAction::OpenOnboarding as usize, w!("Setup Guide…"));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                TrayAction::OpenDemo as usize,
                w!("Buddy & Design Strip…"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, TrayAction::Quit as usize, w!("Quit Freefall"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_BOTTOMALIGN | TPM_LEFTALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                None,
                hwnd,
                None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            match cmd.0 as usize {
                x if x == TrayAction::TogglePopover as usize => Some(TrayAction::TogglePopover),
                x if x == TrayAction::StopActive as usize => Some(TrayAction::StopActive),
                x if x == TrayAction::ClearDrawings as usize => Some(TrayAction::ClearDrawings),
                x if x == TrayAction::OpenHistory as usize => Some(TrayAction::OpenHistory),
                x if x == TrayAction::OpenSettings as usize => Some(TrayAction::OpenSettings),
                x if x == TrayAction::OpenOnboarding as usize => Some(TrayAction::OpenOnboarding),
                x if x == TrayAction::CheckUpdates as usize => Some(TrayAction::CheckUpdates),
                x if x == TrayAction::OpenDemo as usize => Some(TrayAction::OpenDemo),
                x if x == TrayAction::Quit as usize => Some(TrayAction::Quit),
                _ => None,
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = DestroyIcon(self.icon);
        }
    }
}

fn make_nid(hwnd: HWND, icon: HICON, tooltip: &str) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let wide: Vec<u16> = tooltip.encode_utf16().take(127).collect();
    nid.szTip[..wide.len()].copy_from_slice(&wide);
    nid
}

/// Render a crisp 32x32 Drop icon directly into an HICON (Canopy/Hold/Cutaway).
fn create_drop_hicon(state: BuddyState) -> Result<HICON, String> {
    let (r_c, g_c, b_c): (u8, u8, u8) = match state {
        BuddyState::Waiting | BuddyState::Paused => (0xF2, 0xA6, 0x00),
        BuddyState::Error => (0xE3, 0x36, 0x5A),
        BuddyState::Done => (0x1F, 0xA9, 0x71),
        _ => (0xFF, 0x62, 0x33),
    };
    let size = 32i32;
    let mut pixels = vec![0u32; (size * size) as usize];
    let cx = 17.5f32;
    let cy = 17.5f32;
    let rad = 10.5f32;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let d_circle = (fx - cx).hypot(fy - cy) - rad;
            // Upper-left beak triangle toward (3.5, 3.5)
            let in_beak = fx >= 3.5
                && fy >= 3.5
                && fx <= cx
                && fy <= cy
                && ((fx - 3.5) * (cy - 3.5) - (fy - 3.5) * (cx - 3.5)).abs()
                    < 6.2 * (fx - 3.5 + fy - 3.5).max(1.0) * 0.45;
            let dist = if in_beak && d_circle > 0.0 { -0.8 } else { d_circle };
            let alpha = (1.0 - (dist + 0.5)).clamp(0.0, 1.0);
            if alpha > 0.01 {
                let a = (alpha * 255.0) as u32;
                let border = dist > -1.8;
                let (pr, pg, pb) = if border {
                    (255u32, 255u32, 255u32)
                } else {
                    (r_c as u32, g_c as u32, b_c as u32)
                };
                let ar = (pr * a) / 255;
                let ag = (pg * a) / 255;
                let ab = (pb * a) / 255;
                pixels[(y * size + x) as usize] = (a << 24) | (ar << 16) | (ag << 8) | ab;
            }
        }
    }

    unsafe {
        let screen_dc = GetDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let color_bmp: HBITMAP = CreateDIBSection(Some(screen_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|e| format!("CreateDIBSection: {e}"))?;
        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u32, pixels.len());
        }
        let mask_bmp = CreateBitmap(size, size, 1, 1, None);
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&info).map_err(|e| format!("CreateIconIndirect: {e}"));
        let _ = DeleteObject(color_bmp.into());
        let _ = DeleteObject(mask_bmp.into());
        ReleaseDC(None, screen_dc);
        icon
    }
}
