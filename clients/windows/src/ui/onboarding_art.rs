//! Direct2D vector onboarding illustrations: ShareArt, PermissionsArt,
//! and PracticeStage.
//!
//! 1:1 port of `app/Sources/FreefallApp/OnboardingArt.swift`.

use super::d2d::{AlignH, AlignV, Canvas};
use super::onboarding_style::paint_altitude_stage;
use super::theme::{Rgba, TypeStyle, palette, radius};

pub fn paint_share_art(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, private_mode: bool, app_name: &str) {
    paint_altitude_stage(canvas, x, y, w, h, radius::CARD);
    // Mini desktop window
    let mx = x + 32.0;
    let my = y + 22.0;
    let mw = w - 64.0;
    let mh = h - 44.0;
    canvas.floating_surface(mx, my, mw, mh, 10.0, Rgba::WHITE, Rgba::BLACK.with_alpha(0.1), 0.75);
    canvas.fill_circle(mx + 14.0, my + 14.0, 4.0, Rgba::from_hex(0xFF5F57, 1.0));
    canvas.fill_circle(mx + 26.0, my + 14.0, 4.0, Rgba::from_hex(0xFEBC2E, 1.0));
    canvas.fill_circle(mx + 38.0, my + 14.0, 4.0, Rgba::from_hex(0x28C840, 1.0));

    let label = if private_mode {
        if app_name.is_empty() {
            "Private mode: one app".into()
        } else {
            format!("Only {app_name} shared")
        }
    } else {
        "Whole screen shared".into()
    };
    let border_col = if private_mode {
        Rgba::from_hex(0xF2A600, 1.0) // Windows capture yellow border!
    } else {
        Rgba::from_hex(0xFF6233, 1.0)
    };
    canvas.stroke_round_rect(mx + 2.0, my + 2.0, mw - 4.0, mh - 4.0, 9.0, border_col, 2.0);
    canvas.draw_text(
        &label,
        mx + 16.0,
        my + 36.0,
        mw - 32.0,
        24.0,
        TypeStyle::Headline,
        Rgba::from_hex(0x15171C, 1.0),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    let sub = if private_mode {
        "Everything outside this app is masked black; password fields are never read."
    } else {
        "Windows draws a yellow border while Freefall is watching."
    };
    canvas.draw_text(
        sub,
        mx + 16.0,
        my + 64.0,
        mw - 32.0,
        44.0,
        TypeStyle::Callout,
        Rgba::from_hex(0x5A606C, 1.0),
        AlignH::Left,
        AlignV::Top,
        true,
    );
}

pub fn paint_permissions_art(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, has_mic: bool, dark: bool) {
    paint_altitude_stage(canvas, x, y, w, h, radius::CARD);
    let items = [
        (
            "Screen capture (Windows.Graphics.Capture)",
            true,
            "Ready — no prompt needed",
        ),
        ("Accessibility (UI Automation)", true, "Ready — reads controls safely"),
        ("Input & Esc×2 safety hooks", true, "Ready — normal & elevated note"),
        (
            "Microphone",
            has_mic,
            if has_mic {
                "Detected on Windows"
            } else {
                "No mic detected (type still works)"
            },
        ),
    ];
    let row_h = (h - 24.0) / items.len() as f32;
    for (i, (name, ok, desc)) in items.iter().enumerate() {
        let ry = y + 12.0 + i as f32 * row_h;
        canvas.fill_round_rect(
            x + 16.0,
            ry + 3.0,
            w - 32.0,
            row_h - 6.0,
            8.0,
            palette::SURFACE.resolve(dark).with_alpha(0.92),
        );
        let dot = if *ok {
            palette::LANDED.resolve(dark)
        } else {
            palette::HOLD.resolve(dark)
        };
        canvas.fill_circle(x + 32.0, ry + row_h / 2.0, 5.0, dot);
        canvas.draw_text(
            name,
            x + 46.0,
            ry + 6.0,
            w - 160.0,
            16.0,
            TypeStyle::Label,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        canvas.draw_text(
            desc,
            x + 46.0,
            ry + 22.0,
            w - 80.0,
            14.0,
            TypeStyle::Caption,
            palette::INK2.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
    }
}

pub fn paint_practice_stage(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, step_idx: usize, dark: bool) {
    paint_altitude_stage(canvas, x, y, w, h, radius::CARD);
    let cx = x + 36.0;
    let cy = y + 20.0;
    let cw = w - 72.0;
    let ch = h - 40.0;
    canvas.floating_surface(cx, cy, cw, ch, 12.0, Rgba::WHITE, Rgba::BLACK.with_alpha(0.12), 0.75);
    canvas.draw_text(
        "Practice: Directory",
        cx + 16.0,
        cy + 14.0,
        cw - 32.0,
        22.0,
        TypeStyle::Title,
        Rgba::from_hex(0x15171C, 1.0),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    let query = if step_idx >= 1 { "Jev" } else { "Search" };
    let q_col = if step_idx >= 1 {
        Rgba::from_hex(0x15171C, 1.0)
    } else {
        Rgba::from_hex(0x8C919C, 1.0)
    };
    canvas.fill_round_rect(
        cx + 16.0,
        cy + 48.0,
        cw - 110.0,
        28.0,
        7.0,
        Rgba::from_hex(0xF2F3F5, 1.0),
    );
    canvas.draw_text(
        query,
        cx + 26.0,
        cy + 48.0,
        cw - 130.0,
        28.0,
        TypeStyle::Body,
        q_col,
        AlignH::Left,
        AlignV::Center,
        false,
    );

    let bx = cx + cw - 86.0;
    canvas.fill_round_rect(bx, cy + 48.0, 70.0, 28.0, 7.0, Rgba::from_hex(0xFF6233, 1.0));
    canvas.draw_text(
        "Search",
        bx,
        cy + 48.0,
        70.0,
        28.0,
        TypeStyle::Label,
        Rgba::WHITE,
        AlignH::Center,
        AlignV::Center,
        false,
    );
    if step_idx >= 2 {
        canvas.stroke_round_rect(bx - 3.0, cy + 45.0, 76.0, 34.0, 9.0, palette::CANOPY.resolve(dark), 2.5);
    }
    let res = if step_idx >= 2 {
        "Found Jev — 1 result"
    } else {
        "Try “Search the directory for Jev”"
    };
    canvas.draw_text(
        res,
        cx + 16.0,
        cy + 92.0,
        cw - 32.0,
        24.0,
        TypeStyle::Mono,
        Rgba::from_hex(0x5A606C, 1.0),
        AlignH::Left,
        AlignV::Center,
        false,
    );
}
