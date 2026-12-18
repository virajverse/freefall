//! Share / Disclosure & run transcript export dialog.
//!
//! 1:1 port of `app/Sources/FreefallApp/ShareView.swift`.

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, RegisterClassW, SW_SHOW, SetForegroundWindow,
    ShowWindow, WINDOW_EX_STYLE, WM_DESTROY, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW, WS_CAPTION,
    WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
};
use windows::core::w;

use super::components::{HitList, paint_drop_mark, paint_primary_button, paint_secondary_button};
use super::d2d::{
    AlignH, AlignV, Canvas, LayeredSurface, apply_window_icon, style_window_frame, window_outer_size, with_d2d,
    work_area,
};
use super::dpapi_keys::data_dir;
use super::state::{CaptureScopeMode, TaskRecord, active_theme_mode};
use super::theme::{TypeStyle, palette, radius, resolve_dark};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShareHit {
    CopyTranscript,
    ExportJson,
    Close,
}

struct ShareUi {
    hwnd: HWND,
    title: String,
    transcript: String,
    json_blob: String,
    note: String,
    hovered: Option<ShareHit>,
    hits: HitList<ShareHit>,
    on_copy: Box<dyn FnMut(&str)>,
}

thread_local! {
    static SHARE: RefCell<Option<ShareUi>> = const { RefCell::new(None) };
}

pub fn format_transcript(record: &TaskRecord) -> String {
    let mut lines = vec![
        format!("Freefall Task: {}", record.title),
        format!("Mode: {} | State: {}", record.mode, record.state),
        String::new(),
    ];
    for (idx, s) in record.steps.iter().enumerate() {
        lines.push(format!("{}. {} ({:.0} ms) [{}]", idx + 1, s.text, s.total_ms(), s.line));
    }
    lines.join("\n")
}

pub fn disclosure_summary(scope: CaptureScopeMode, private_app: &str, brain_url: &str) -> String {
    let what = if scope == CaptureScopeMode::App && !private_app.is_empty() {
        format!("only {private_app} (Private mode)")
    } else {
        "your full screen".into()
    };
    format!(
        "Freefall shares {what} with the brain at {brain_url}. Password fields are never read, and Esc twice stops everything."
    )
}

pub fn open_share_dialog(record: &TaskRecord, on_copy: impl FnMut(&str) + 'static) {
    let transcript = format_transcript(record);
    let json_blob = serde_json::to_string_pretty(record).unwrap_or_default();
    let title = record.title.clone();
    let mut on_copy_opt: Option<Box<dyn FnMut(&str)>> = Some(Box::new(on_copy));
    let existing = SHARE.with(|c| {
        if let Some(ref mut st) = *c.borrow_mut() {
            st.title = title.clone();
            st.transcript = transcript.clone();
            st.json_blob = json_blob.clone();
            st.note.clear();
            if let Some(cb_box) = on_copy_opt.take() {
                st.on_copy = cb_box;
            }
            Some(st.hwnd)
        } else {
            None
        }
    });
    if let Some(hwnd) = existing {
        style_window_frame(hwnd, resolve_dark(active_theme_mode()));
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        return;
    }
    SHARE.with(|c| unsafe {
        let class = w!("FreefallShare");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(share_wndproc),
            lpszClassName: class,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE;
        let ex = WINDOW_EX_STYLE(0);
        let (w, h) = window_outer_size(500, 400, style, ex);
        let wa = work_area();
        let px = wa.left + ((wa.right - wa.left) - w).max(0) / 2;
        let py = wa.top + ((wa.bottom - wa.top) - h).max(0) / 2;
        if let Ok(hwnd) = CreateWindowExW(
            ex,
            class,
            w!("Share / Export Run"),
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
            *c.borrow_mut() = Some(ShareUi {
                hwnd,
                title,
                transcript,
                json_blob,
                note: String::new(),
                hovered: None,
                hits: HitList::default(),
                on_copy: on_copy_opt.take().unwrap_or_else(|| Box::new(|_| {})),
            });
        }
    });
}

fn paint_share(canvas: &Canvas, w: f32, h: f32, dark: bool) {
    canvas.fill_rect(0.0, 0.0, w, h, palette::SURFACE.resolve(dark));
    SHARE.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut st) = *b else {
            return;
        };
        st.hits.clear();
        let pad = 20.0;
        paint_drop_mark(canvas, pad, 18.0, 18.0, dark);
        canvas.draw_text(
            &st.title,
            pad + 26.0,
            16.0,
            w - pad * 2.0 - 26.0,
            22.0,
            TypeStyle::Title,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );

        canvas.fill_round_rect(
            pad,
            52.0,
            w - pad * 2.0,
            h - 118.0,
            radius::CARD,
            palette::SURFACE_SUNKEN.resolve(dark),
        );
        canvas.draw_text(
            &st.transcript,
            pad + 12.0,
            62.0,
            w - pad * 2.0 - 24.0,
            h - 138.0,
            TypeStyle::Mono,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Top,
            true,
        );

        if !st.note.is_empty() {
            canvas.draw_text(
                &st.note,
                pad,
                h - 58.0,
                w - pad * 2.0,
                16.0,
                TypeStyle::Caption,
                palette::LANDED.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );
        }

        let by = h - 40.0;
        paint_secondary_button(
            canvas,
            pad,
            by,
            130.0,
            28.0,
            "Copy Transcript",
            st.hovered == Some(ShareHit::CopyTranscript),
            dark,
        );
        st.hits.push(pad, by, 130.0, 28.0, ShareHit::CopyTranscript);
        paint_secondary_button(
            canvas,
            pad + 138.0,
            by,
            120.0,
            28.0,
            "Export JSON…",
            st.hovered == Some(ShareHit::ExportJson),
            dark,
        );
        st.hits.push(pad + 138.0, by, 120.0, 28.0, ShareHit::ExportJson);
        paint_primary_button(
            canvas,
            w - pad - 82.0,
            by,
            82.0,
            28.0,
            "Done",
            st.hovered == Some(ShareHit::Close),
            dark,
        );
        st.hits.push(w - pad - 82.0, by, 82.0, 28.0, ShareHit::Close);
    });
}

extern "system" fn share_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let ch = SHARE.with(|c| {
                if let Some(ref mut s) = *c.borrow_mut() {
                    let h = s.hits.hit(x, y);
                    if h != s.hovered {
                        s.hovered = h;
                        return true;
                    }
                }
                false
            });
            if ch {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = SHARE.with(|c| c.borrow().as_ref().and_then(|s| s.hits.hit(x, y)));
            match hit {
                Some(ShareHit::CopyTranscript) => {
                    let payload = SHARE.with(|c| {
                        c.borrow_mut().as_mut().map(|s| {
                            s.note = "Copied transcript to clipboard.".into();
                            (
                                s.transcript.clone(),
                                std::mem::replace(&mut s.on_copy, Box::new(|_| {})),
                            )
                        })
                    });
                    if let Some((t, mut cb)) = payload {
                        cb(&t);
                        SHARE.with(|c| {
                            if let Some(ref mut s) = *c.borrow_mut() {
                                s.on_copy = cb;
                            }
                        });
                    }
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                Some(ShareHit::ExportJson) => {
                    SHARE.with(|c| {
                        if let Some(ref mut s) = *c.borrow_mut() {
                            let out = data_dir().join("last-export.json");
                            if std::fs::write(&out, &s.json_blob).is_ok() {
                                s.note = format!("Saved to {}", out.display());
                            }
                        }
                    });
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                Some(ShareHit::Close) => unsafe {
                    let _ = DestroyWindow(hwnd);
                },
                None => {}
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
                    surf.paint_to_hdc(hdc, |canvas| paint_share(canvas, w as f32, h as f32, dark))
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            SHARE.with(|c| *c.borrow_mut() = None);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
