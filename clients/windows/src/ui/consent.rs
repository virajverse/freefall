//! Drive mode consent modal & safety confirmation modal (`confirm.request`).
//!
//! Enforces the 0.5 s settle window against agent-injected input so Freefall
//! can never approve its own confirmation dialog.

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, KillTimer, RegisterClassW, SW_SHOW,
    SetForegroundWindow, SetTimer, ShowWindow, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT,
    WM_TIMER, WNDCLASSW, WS_CAPTION, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_VISIBLE,
};
use windows::core::w;

use super::components::{HitList, paint_drop_mark, paint_primary_button, paint_secondary_button};
use super::d2d::{
    AlignH, AlignV, Canvas, LayeredSurface, apply_window_icon, style_window_frame, window_outer_size, with_d2d,
    work_area,
};
use super::state::active_theme_mode;
use super::theme::{TypeStyle, palette, radius, resolve_dark};

#[derive(Debug, Clone)]
pub enum ConsentKind {
    DriveEnable,
    DataDisclosure {
        body: String,
    },
    SafetyAction {
        confirm_id: String,
        summary: String,
        countdown_s: f64,
        shown_at: std::time::Instant,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalHit {
    Approve,
    Deny,
    StopAll,
}

struct ModalData {
    kind: ConsentKind,
    hovered: Option<ModalHit>,
    hits: HitList<ModalHit>,
    on_result: Box<dyn FnMut(bool, bool)>, // (approved, stop_all)
}

thread_local! {
    static MODAL: RefCell<Option<ModalData>> = const { RefCell::new(None) };
    static MODAL_HWND: RefCell<Option<HWND>> = const { RefCell::new(None) };
}

pub fn show_drive_consent(on_result: impl FnMut(bool, bool) + 'static) {
    open_modal(ConsentKind::DriveEnable, on_result);
}

pub fn show_data_disclosure(body: String, on_result: impl FnMut(bool, bool) + 'static) {
    open_modal(ConsentKind::DataDisclosure { body }, on_result);
}

pub fn is_data_disclosure_open() -> bool {
    MODAL.with(|cell| {
        matches!(
            cell.borrow().as_ref().map(|d| &d.kind),
            Some(ConsentKind::DataDisclosure { .. })
        )
    })
}

pub fn show_confirm_modal(
    confirm_id: String,
    summary: String,
    countdown_s: f64,
    on_result: impl FnMut(bool, bool) + 'static,
) {
    open_modal(
        ConsentKind::SafetyAction {
            confirm_id,
            summary,
            countdown_s: countdown_s.max(1.0),
            shown_at: std::time::Instant::now(),
        },
        on_result,
    );
}

pub fn close_modal() {
    let hwnd = MODAL_HWND.with(|h| h.borrow_mut().take());
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
    MODAL.with(|m| *m.borrow_mut() = None);
}

fn open_modal(kind: ConsentKind, on_result: impl FnMut(bool, bool) + 'static) {
    close_modal();
    MODAL.with(|m| {
        *m.borrow_mut() = Some(ModalData {
            kind,
            hovered: None,
            hits: HitList::default(),
            on_result: Box::new(on_result),
        });
    });

    unsafe {
        let class = w!("FreefallConsentModal");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(modal_wndproc),
            lpszClassName: class,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE;
        let ex = WS_EX_TOPMOST;
        let (client_w, client_h) = MODAL.with(|cell| {
            if matches!(
                cell.borrow().as_ref().map(|d| &d.kind),
                Some(ConsentKind::DataDisclosure { .. })
            ) {
                (510, 300)
            } else {
                (450, 215)
            }
        });
        let (w, h) = window_outer_size(client_w, client_h, style, ex);
        let wa = work_area();
        let px = wa.left + ((wa.right - wa.left) - w).max(0) / 2;
        let py = wa.top + ((wa.bottom - wa.top) - h).max(0) / 2;
        if let Ok(hwnd) = CreateWindowExW(
            ex,
            class,
            w!("Freefall — Confirmation"),
            style,
            px,
            py,
            w,
            h,
            None,
            None,
            None,
            None,
        ) {
            style_window_frame(hwnd, resolve_dark(active_theme_mode()));
            apply_window_icon(hwnd);
            MODAL_HWND.with(|cell| *cell.borrow_mut() = Some(hwnd));
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetTimer(Some(hwnd), 1, 200, None);
        }
    }
}

fn paint_modal(canvas: &Canvas, w: f32, h: f32, dark: bool) {
    canvas.fill_rect(0.0, 0.0, w, h, palette::SURFACE.resolve(dark));
    MODAL.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(ref mut data) = *borrow else {
            return;
        };
        data.hits.clear();

        paint_drop_mark(canvas, 20.0, 18.0, 22.0, dark);
        let (title, body, approve_lbl, deny_lbl, remaining, body_height, disclosure) = match &data.kind {
            ConsentKind::DriveEnable => (
                "Allow Drive mode?",
                "Drive uses your real mouse and keyboard to act across Windows apps. Move the pointer or press Esc twice at any time to stop immediately.",
                "Allow Drive",
                "Cancel",
                None,
                82.0,
                false,
            ),
            ConsentKind::DataDisclosure { body } => (
                "Before Freefall connects",
                body.as_str(),
                "I Understand",
                "Not Now",
                None,
                166.0,
                true,
            ),
            ConsentKind::SafetyAction {
                summary,
                countdown_s,
                shown_at,
                ..
            } => {
                let rem = (countdown_s - shown_at.elapsed().as_secs_f64()).max(0.0);
                (
                    "Confirm action",
                    summary.as_str(),
                    "Allow Now",
                    "Cancel",
                    Some(rem),
                    82.0,
                    false,
                )
            }
        };

        canvas.draw_text(
            title,
            50.0,
            18.0,
            w - 70.0,
            24.0,
            TypeStyle::Title,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        if let Some(rem) = remaining {
            let secs = rem.ceil() as i32;
            canvas.fill_round_rect(w - 86.0, 18.0, 66.0, 22.0, 11.0, palette::HOLD.resolve(dark).with_alpha(0.16));
            canvas.draw_text(
                &format!("in {secs} s"),
                w - 86.0,
                18.0,
                66.0,
                22.0,
                TypeStyle::MonoStrong,
                palette::HOLD_DEEP.resolve(dark),
                AlignH::Center,
                AlignV::Center,
                false,
            );
        }

        canvas.fill_round_rect(20.0, 56.0, w - 40.0, body_height, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
        canvas.draw_text(
            body,
            32.0,
            66.0,
            w - 64.0,
            body_height - 20.0,
            TypeStyle::Body,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Top,
            true,
        );

        let by = h - 46.0;
        if !disclosure {
            paint_secondary_button(canvas, 20.0, by, 96.0, 28.0, "Stop All", data.hovered == Some(ModalHit::StopAll), dark);
            data.hits.push(20.0, by, 96.0, 28.0, ModalHit::StopAll);
        }

        paint_secondary_button(
            canvas,
            w - 236.0,
            by,
            104.0,
            28.0,
            deny_lbl,
            data.hovered == Some(ModalHit::Deny),
            dark,
        );
        data.hits.push(w - 236.0, by, 104.0, 28.0, ModalHit::Deny);

        paint_primary_button(
            canvas,
            w - 124.0,
            by,
            104.0,
            28.0,
            approve_lbl,
            data.hovered == Some(ModalHit::Approve),
            dark,
        );
        data.hits.push(w - 124.0, by, 104.0, 28.0, ModalHit::Approve);
    });
}

fn finish_modal(approved: bool, stop_all: bool) {
    // 0.5 s settle window against agent-injected key/click events
    let settle_blocked = MODAL.with(|cell| {
        let borrow = cell.borrow();
        if !approved {
            return false;
        }
        if let Some(ModalData {
            kind: ConsentKind::SafetyAction { shown_at, .. },
            ..
        }) = *borrow
        {
            return shown_at.elapsed().as_secs_f64() < 0.5;
        }
        false
    });
    if settle_blocked {
        return;
    }

    let mut cb = MODAL.with(|cell| cell.borrow_mut().take());
    let hwnd = MODAL_HWND.with(|h| h.borrow_mut().take());
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
    if let Some(ref mut data) = cb {
        (data.on_result)(approved, stop_all);
    }
}

extern "system" fn modal_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            let expired = MODAL.with(|cell| {
                if let Some(ModalData {
                    kind:
                        ConsentKind::SafetyAction {
                            countdown_s, shown_at, ..
                        },
                    ..
                }) = *cell.borrow()
                {
                    shown_at.elapsed().as_secs_f64() >= countdown_s
                } else {
                    false
                }
            });
            if expired {
                finish_modal(false, false);
                return LRESULT(0);
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let changed = MODAL.with(|cell| {
                let mut b = cell.borrow_mut();
                if let Some(ref mut d) = *b {
                    let h = d.hits.hit(x, y);
                    if h != d.hovered {
                        d.hovered = h;
                        return true;
                    }
                }
                false
            });
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = MODAL.with(|cell| cell.borrow().as_ref().and_then(|d| d.hits.hit(x, y)));
            match hit {
                Some(ModalHit::Approve) => finish_modal(true, false),
                Some(ModalHit::Deny) => finish_modal(false, false),
                Some(ModalHit::StopAll) => finish_modal(false, true),
                None => {}
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == 0x1B {
                // Esc denies
                finish_modal(false, false);
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                let _ = with_d2d(|ctx| {
                    let surf = LayeredSurface::new(ctx, w, h)?;
                    let dark = resolve_dark(active_theme_mode());
                    surf.paint_to_hdc(hdc, |canvas| paint_modal(canvas, w as f32, h as f32, dark))
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), 1);
            }
            let cb = MODAL.with(|cell| cell.borrow_mut().take());
            MODAL_HWND.with(|h| {
                if let Ok(mut b) = h.try_borrow_mut() {
                    *b = None;
                }
            });
            if let Some(mut data) = cb {
                (data.on_result)(false, false);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
