//! Offline DemoStage & BuddySheet visual showcase window.
//!
//! 1:1 port of `app/Sources/FreefallClient/UI/DemoStage.swift`: shows the
//! Altitude backdrop, Directory card, all 7 Buddy states side-by-side, and
//! live draw primitives.

use freefall_client_core::buddy::BuddyState;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, GetClientRect, KillTimer, RegisterClassW, SW_SHOW, SetTimer,
    ShowWindow, WINDOW_EX_STYLE, WM_DESTROY, WM_PAINT, WM_TIMER, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::w;

use super::buddy_paint::{paint_drop, paint_label_pill};
use super::d2d::{AlignH, AlignV, Canvas, LayeredSurface, apply_window_icon, style_window_frame, with_d2d};
use super::state::active_theme_mode;
use super::theme::{Rgba, TypeStyle, palette, radius, resolve_dark};

pub struct DemoStage;

impl DemoStage {
    pub fn open() -> Result<HWND, String> {
        unsafe {
            let class = w!("FreefallDemoStage");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                lpszClassName: class,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("Freefall — Design & Buddy Strip"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                1140,
                520,
                None,
                None,
                None,
                None,
            )
            .map_err(|e| format!("CreateWindowExW: {e}"))?;
            style_window_frame(hwnd, resolve_dark(active_theme_mode()));
            apply_window_icon(hwnd);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetTimer(Some(hwnd), 1, 16, None);
            Ok(hwnd)
        }
    }
}

pub fn paint_demo_stage(canvas: &Canvas, w: f32, h: f32, time_s: f64, dark: bool) {
    // Top half: Altitude gradient + mock Directory window
    let top_h = (h * 0.56).max(240.0);
    canvas.fill_linear_gradient_rect(
        0.0,
        0.0,
        w,
        top_h,
        0.0,
        [0.0, 0.0],
        [0.0, top_h],
        &[
            (0.0, Rgba::from_hex(palette::ALTITUDE_STOPS[0], 1.0)),
            (0.33, Rgba::from_hex(palette::ALTITUDE_STOPS[1], 1.0)),
            (0.67, Rgba::from_hex(palette::ALTITUDE_STOPS[2], 1.0)),
            (1.0, Rgba::from_hex(palette::ALTITUDE_STOPS[3], 1.0)),
        ],
    );

    let cx = w / 2.0 - 220.0;
    let cy = top_h / 2.0 - 95.0;
    canvas.floating_surface(
        cx,
        cy,
        360.0,
        190.0,
        12.0,
        Rgba::WHITE,
        Rgba::BLACK.with_alpha(0.1),
        0.75,
    );
    canvas.fill_circle(cx + 22.0, cy + 20.0, 5.5, Rgba::from_hex(0xFF5F57, 1.0));
    canvas.fill_circle(cx + 39.0, cy + 20.0, 5.5, Rgba::from_hex(0xFEBC2E, 1.0));
    canvas.fill_circle(cx + 56.0, cy + 20.0, 5.5, Rgba::from_hex(0x28C840, 1.0));
    canvas.draw_text(
        "Directory",
        cx + 16.0,
        cy + 36.0,
        200.0,
        22.0,
        TypeStyle::Title,
        Rgba::from_hex(0x15171C, 1.0),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    canvas.fill_round_rect(cx + 16.0, cy + 66.0, 220.0, 26.0, 7.0, Rgba::WHITE);
    canvas.stroke_round_rect(
        cx + 16.0,
        cy + 66.0,
        220.0,
        26.0,
        7.0,
        Rgba::BLACK.with_alpha(0.18),
        0.75,
    );
    canvas.draw_text(
        "Search",
        cx + 26.0,
        cy + 66.0,
        180.0,
        26.0,
        TypeStyle::Body,
        Rgba::from_hex(0x8C919C, 1.0),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    canvas.fill_round_rect(cx + 244.0, cy + 66.0, 76.0, 26.0, 7.0, Rgba::from_hex(0xF2F3F5, 1.0));
    canvas.draw_text(
        "Search",
        cx + 244.0,
        cy + 66.0,
        76.0,
        26.0,
        TypeStyle::Headline,
        Rgba::from_hex(0x15171C, 1.0),
        AlignH::Center,
        AlignV::Center,
        false,
    );
    canvas.draw_text(
        "No search yet",
        cx + 16.0,
        cy + 106.0,
        240.0,
        18.0,
        TypeStyle::Mono,
        Rgba::from_hex(0x5A606C, 1.0),
        AlignH::Left,
        AlignV::Center,
        false,
    );

    // Bottom half: 7 Buddy state cards
    canvas.fill_rect(0.0, top_h, w, h - top_h, palette::SURFACE_SUNKEN.resolve(dark));
    let states = [
        (BuddyState::Idle, "Idle", "Follows your cursor"),
        (BuddyState::Listening, "Listening", "Rings follow your voice"),
        (BuddyState::Thinking, "Thinking", "A light shimmer"),
        (BuddyState::Working, "Working", "Flies, leaves a trail"),
        (BuddyState::Paused, "Paused", "Amber and still"),
        (BuddyState::Error, "Can't find Search", "One shake, plain words"),
        (BuddyState::Done, "Done", "Landed, verified"),
    ];
    let card_w = ((w - 32.0 - 6.0 * 12.0) / 7.0).max(120.0);
    let card_h = (h - top_h - 32.0).max(140.0);
    for (idx, (st, lbl, sub)) in states.iter().enumerate() {
        let sx = 16.0 + idx as f32 * (card_w + 12.0);
        let sy = top_h + 16.0;
        canvas.fill_round_rect(sx, sy, card_w, card_h, radius::CARD, palette::SURFACE.resolve(dark));
        canvas.stroke_round_rect(
            sx,
            sy,
            card_w,
            card_h,
            radius::CARD,
            palette::HAIRLINE.resolve(dark),
            0.75,
        );
        canvas.fill_round_rect(
            sx + 1.0,
            sy + 1.0,
            card_w - 2.0,
            card_h - 62.0,
            radius::CARD - 1.0,
            palette::SURFACE_SUNKEN.resolve(dark),
        );
        let drop_size = 40.0;
        paint_drop(
            canvas,
            sx + card_w / 2.0 - drop_size / 2.0,
            sy + 18.0,
            drop_size,
            *st,
            dark,
            0.45 + 0.35 * (time_s * 5.0).sin(),
            time_s,
            0.0,
            (*st == BuddyState::Done).then_some((time_s % 2.0).min(0.55)),
            0.0,
            1.0,
        );
        if *st != BuddyState::Idle {
            paint_label_pill(canvas, [sx + card_w / 2.0, sy + card_h - 78.0], *st, lbl, time_s, dark);
        }
        let title = if *st == BuddyState::Error { "Error" } else { lbl };
        canvas.draw_text(
            title,
            sx + 10.0,
            sy + card_h - 52.0,
            card_w - 20.0,
            18.0,
            TypeStyle::Headline,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        canvas.draw_text(
            sub,
            sx + 10.0,
            sy + card_h - 32.0,
            card_w - 20.0,
            20.0,
            TypeStyle::Callout,
            palette::INK2.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
    }
}

pub fn show_demo_window() -> Result<HWND, String> {
    DemoStage::open()
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false);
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
                    let t = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0);
                    let dark = resolve_dark(active_theme_mode());
                    surf.paint_to_hdc(hdc, |canvas| {
                        paint_demo_stage(canvas, w as f32, h as f32, t, dark);
                    })
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), 1);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
