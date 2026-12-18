//! Onboarding design tokens, Altitude gradient styling, and choice card helper.
//!
//! 1:1 port of `app/Sources/FreefallApp/OnboardingStyle.swift`.

use super::d2d::{AlignH, AlignV, Canvas};
use super::theme::{Rgba, TypeStyle, palette, radius};

pub fn ob_ink(dark: bool) -> Rgba {
    palette::INK.resolve(dark)
}
pub fn ob_ink2(dark: bool) -> Rgba {
    palette::INK2.resolve(dark)
}
pub fn ob_surface(dark: bool) -> Rgba {
    palette::SURFACE.resolve(dark)
}

pub fn paint_altitude_stage(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let stops = [
        (0.0f32, Rgba::from_hex(palette::ALTITUDE_STOPS[0], 1.0)),
        (0.35, Rgba::from_hex(palette::ALTITUDE_STOPS[1], 1.0)),
        (0.70, Rgba::from_hex(palette::ALTITUDE_STOPS[2], 1.0)),
        (1.0, Rgba::from_hex(palette::ALTITUDE_STOPS[3], 1.0)),
    ];
    canvas.fill_linear_gradient_rect(x, y, w, h, r, [x, y], [x, y + h], &stops);
}

pub fn paint_choice_card(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    title: &str,
    subtitle: &str,
    selected: bool,
    dark: bool,
) {
    let bg = if selected {
        palette::CANOPY_SOFT.resolve(dark)
    } else {
        palette::SURFACE_SUNKEN.resolve(dark)
    };
    let border = if selected {
        palette::CANOPY.resolve(dark)
    } else {
        palette::HAIRLINE.resolve(dark)
    };
    canvas.fill_round_rect(x, y, w, h, radius::CARD, bg);
    canvas.stroke_round_rect(x, y, w, h, radius::CARD, border, if selected { 1.5 } else { 0.75 });
    canvas.draw_text(
        title,
        x + 12.0,
        y + 8.0,
        w - 40.0,
        18.0,
        TypeStyle::Headline,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    canvas.draw_text(
        subtitle,
        x + 12.0,
        y + 26.0,
        w - 40.0,
        18.0,
        TypeStyle::Callout,
        palette::INK2.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    if selected {
        canvas.fill_circle(x + w - 18.0, y + h / 2.0, 8.0, palette::CANOPY.resolve(dark));
        canvas.draw_line(
            [x + w - 21.5, y + h / 2.0],
            [x + w - 18.5, y + h / 2.0 + 3.0],
            Rgba::WHITE,
            1.6,
            false,
        );
        canvas.draw_line(
            [x + w - 18.5, y + h / 2.0 + 3.0],
            [x + w - 14.0, y + h / 2.0 - 3.0],
            Rgba::WHITE,
            1.6,
            false,
        );
    }
}

pub fn paint_status_tag(canvas: &Canvas, x: f32, y: f32, text: &str, ok: bool, dark: bool) {
    let col = if ok {
        palette::LANDED.resolve(dark)
    } else {
        palette::HOLD.resolve(dark)
    };
    let (tw, _) = canvas.ctx.measure_text(
        text,
        TypeStyle::Caption.size(),
        TypeStyle::Caption.weight(),
        false,
        180.0,
    );
    let w = tw + 18.0;
    canvas.fill_round_rect(x, y, w, 20.0, 10.0, col.with_alpha(0.14));
    canvas.draw_text(
        text,
        x,
        y,
        w,
        20.0,
        TypeStyle::Caption,
        col,
        AlignH::Center,
        AlignV::Center,
        false,
    );
}
