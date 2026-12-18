//! Reusable macOS-style interactive Direct2D controls: DropMark, Keycap,
//! ModeSegments, CanopySwitch, PrimaryButton, SecondaryButton, LinkButton,
//! StepGlyph, SectionHeader, and HitList hit-testing.
//!
//! 1:1 port of `app/Sources/FreefallApp/Components.swift`.

use freefall_protocol::Mode;

use super::buddy_paint::drop_geometry;
use super::d2d::{AlignH, AlignV, Canvas};
use super::state::StepStatus;
use super::theme::{Rgba, TypeStyle, palette, radius};
use super::view_state::mode_title;

#[derive(Debug, Clone)]
pub struct HitRegion<A> {
    pub rect: [f32; 4],
    pub action: A,
    pub cursor_hand: bool,
}

#[derive(Debug)]
pub struct HitList<A> {
    pub items: Vec<HitRegion<A>>,
}

impl<A> Default for HitList<A> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

impl<A: Clone> HitList<A> {
    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn push(&mut self, x: f32, y: f32, w: f32, h: f32, action: A) {
        self.items.push(HitRegion {
            rect: [x, y, w, h],
            action,
            cursor_hand: true,
        });
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<A> {
        self.items
            .iter()
            .rev()
            .find(|r| x >= r.rect[0] && x <= r.rect[0] + r.rect[2] && y >= r.rect[1] && y <= r.rect[1] + r.rect[3])
            .map(|r| r.action.clone())
    }
}

pub fn paint_drop_mark(canvas: &Canvas, x: f32, y: f32, size: f32, dark: bool) {
    if let Some(geo) = drop_geometry(canvas, x, y, size) {
        canvas.fill_path_linear_gradient(
            &geo,
            [x, y],
            [x + size, y + size],
            &[
                (0.0, palette::CANOPY_HI.resolve(dark)),
                (0.5, palette::CANOPY.resolve(dark)),
                (1.0, palette::CANOPY_DEEP.resolve(dark)),
            ],
        );
        canvas.stroke_path(&geo, Rgba::WHITE.with_alpha(0.9), 1.0, false);
    }
}

pub fn paint_keycap(canvas: &Canvas, x: f32, y: f32, text: &str, lit: bool, dark: bool) -> f32 {
    let (tw, _) = canvas
        .ctx
        .measure_text(text, TypeStyle::Mono.size(), TypeStyle::Mono.weight(), true, 240.0);
    let w = (tw + 12.0).max(22.0);
    let h = 20.0;
    canvas.fill_round_rect(x, y, w, h, 5.0, palette::SURFACE.resolve(dark));
    let stroke = if lit {
        palette::CANOPY.resolve(dark)
    } else {
        palette::HAIRLINE_STRONG.resolve(dark)
    };
    canvas.stroke_round_rect(x, y, w, h, 5.0, stroke, if lit { 1.5 } else { 0.75 });
    canvas.draw_text(
        text,
        x,
        y,
        w,
        h,
        TypeStyle::Mono,
        palette::INK2.resolve(dark),
        AlignH::Center,
        AlignV::Center,
        false,
    );
    w
}

pub fn paint_mode_segments<A: Clone>(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    current: Mode,
    drive_allowed: bool,
    dark: bool,
    hits: &mut HitList<A>,
    make_action: impl Fn(Mode) -> A,
) {
    let h = 30.0;
    let track = if dark {
        palette::SURFACE_SUNKEN.resolve(dark)
    } else {
        Rgba::from_hex(0xECEEF2, 1.0)
    };
    canvas.fill_round_rect(x, y, w, h, 9.0, track);
    let modes = [Mode::DryRun, Mode::Background, Mode::Drive, Mode::Guide];
    let seg_w = (w - 5.0 - 6.0) / 4.0;
    for (idx, m) in modes.iter().enumerate() {
        let sx = x + 2.5 + idx as f32 * (seg_w + 2.0);
        let sy = y + 2.5;
        let sh = h - 5.0;
        let selected = *m == current;
        let needs_consent = *m == Mode::Drive && !drive_allowed;
        if selected {
            canvas.fill_round_rect(sx, sy + 0.8, seg_w, sh, radius::SEGMENT, Rgba::BLACK.with_alpha(0.08));
            canvas.fill_round_rect(sx, sy, seg_w, sh, radius::SEGMENT, palette::SURFACE.resolve(dark));
        }
        let col = if needs_consent {
            palette::INK3.resolve(dark)
        } else if selected {
            palette::INK.resolve(dark)
        } else {
            palette::INK2.resolve(dark)
        };
        canvas.draw_text_custom(
            mode_title(*m),
            sx,
            sy,
            seg_w,
            sh,
            12.0,
            if selected { 600 } else { 400 },
            false,
            col,
            AlignH::Center,
            AlignV::Center,
            false,
        );
        hits.push(sx, sy, seg_w, sh, make_action(*m));
    }
}

pub fn paint_canopy_switch(canvas: &Canvas, x: f32, y: f32, on: bool, dark: bool) -> [f32; 4] {
    let w = 32.0;
    let h = 19.0;
    let bg = if on {
        palette::CANOPY.resolve(dark)
    } else {
        palette::INK.resolve(dark).with_alpha(0.14)
    };
    canvas.fill_round_rect(x, y, w, h, h / 2.0, bg);
    let kx = if on { x + w - 18.0 } else { x + 1.0 };
    canvas.fill_circle(kx + 8.5, y + 10.0, 8.5, Rgba::BLACK.with_alpha(0.18));
    canvas.fill_circle(kx + 8.5, y + 9.5, 8.5, Rgba::WHITE);
    [x, y, w, h]
}

pub fn paint_primary_button(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, label: &str, hovered: bool, dark: bool) {
    let top = palette::CANOPY_HI.resolve(dark);
    let bot = if hovered {
        palette::CANOPY_DEEP.resolve(dark)
    } else {
        palette::CANOPY.resolve(dark)
    };
    canvas.fill_round_rect(
        x,
        y + 2.0,
        w,
        h,
        radius::BUTTON,
        palette::CANOPY.resolve(dark).with_alpha(0.30),
    );
    canvas.fill_linear_gradient_rect(
        x,
        y,
        w,
        h,
        radius::BUTTON,
        [x, y],
        [x, y + h],
        &[(0.0, top), (1.0, bot)],
    );
    canvas.draw_text_custom(
        label,
        x,
        y,
        w,
        h,
        12.5,
        600,
        false,
        Rgba::WHITE,
        AlignH::Center,
        AlignV::Center,
        false,
    );
}

pub fn paint_secondary_button(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, label: &str, hovered: bool, dark: bool) {
    let bg = if hovered {
        palette::SURFACE_SUNKEN.resolve(dark)
    } else {
        palette::SURFACE.resolve(dark)
    };
    canvas.fill_round_rect(x, y, w, h, radius::BUTTON, bg);
    canvas.stroke_round_rect(x, y, w, h, radius::BUTTON, palette::HAIRLINE_STRONG.resolve(dark), 0.75);
    canvas.draw_text_custom(
        label,
        x,
        y,
        w,
        h,
        12.5,
        500,
        false,
        palette::INK.resolve(dark),
        AlignH::Center,
        AlignV::Center,
        false,
    );
}

pub fn paint_link_button(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, label: &str, color: Rgba) {
    canvas.draw_text(
        label,
        x,
        y,
        w,
        h,
        TypeStyle::Callout,
        color,
        AlignH::Center,
        AlignV::Center,
        false,
    );
}

pub fn paint_step_glyph(canvas: &Canvas, cx: f32, cy: f32, status: StepStatus, time_s: f64, dark: bool) {
    let r = 8.0;
    match status {
        StepStatus::Done => {
            canvas.fill_circle(cx, cy, r, palette::CANOPY_SOFT.resolve(dark));
            let c = palette::CANOPY.resolve(dark);
            canvas.draw_line([cx - 3.2, cy + 0.2], [cx - 0.8, cy + 2.6], c, 1.6, false);
            canvas.draw_line([cx - 0.8, cy + 2.6], [cx + 3.4, cy - 2.2], c, 1.6, false);
        }
        StepStatus::Active => {
            canvas.fill_circle(cx, cy, r, palette::CANOPY_SOFT.resolve(dark));
            let pulse = (0.5 + 0.5 * (time_s * 4.0).cos()) as f32;
            canvas.fill_circle(cx, cy, 3.0, palette::CANOPY.resolve(dark).with_alpha(pulse));
        }
        StepStatus::Waiting => {
            canvas.stroke_circle(cx, cy, 6.0, palette::HOLD.resolve(dark), 2.0);
        }
        StepStatus::Todo => {
            canvas.stroke_circle(cx, cy, 6.5, palette::INK3.resolve(dark), 1.0);
        }
        StepStatus::Failed => {
            canvas.fill_circle(cx, cy, r, palette::CUTAWAY.resolve(dark).with_alpha(0.14));
            let c = palette::CUTAWAY.resolve(dark);
            canvas.draw_line([cx - 2.8, cy - 2.8], [cx + 2.8, cy + 2.8], c, 1.6, false);
            canvas.draw_line([cx + 2.8, cy - 2.8], [cx - 2.8, cy + 2.8], c, 1.6, false);
        }
    }
}

pub fn paint_section_header(canvas: &Canvas, x: f32, y: f32, w: f32, title: &str, dark: bool) {
    canvas.draw_text(
        title,
        x,
        y,
        w,
        16.0,
        TypeStyle::Caption,
        palette::INK3.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
}

pub fn paint_close_icon(canvas: &Canvas, cx: f32, cy: f32, half: f32, color: Rgba) {
    canvas.draw_line([cx - half, cy - half], [cx + half, cy + half], color, 1.5, false);
    canvas.draw_line([cx + half, cy - half], [cx - half, cy + half], color, 1.5, false);
}

pub fn paint_gear_icon(canvas: &Canvas, cx: f32, cy: f32, r: f32, color: Rgba) {
    use std::f32::consts::TAU;
    let ring_r = r * 0.54;
    let inner_r = r * 0.25;
    let tooth_in = r * 0.66;
    let tooth_out = r * 0.96;
    canvas.stroke_circle(cx, cy, ring_r, color, 1.45);
    canvas.fill_circle(cx, cy, inner_r, color.with_alpha(0.0)); // keep clear center
    for i in 0..8 {
        let a = (i as f32 / 8.0) * TAU;
        let (s, c) = a.sin_cos();
        canvas.draw_line(
            [cx + tooth_in * c, cy + tooth_in * s],
            [cx + tooth_out * c, cy + tooth_out * s],
            color,
            1.5,
            false,
        );
    }
}

pub fn paint_mic_icon(canvas: &Canvas, cx: f32, cy: f32, size: f32, color: Rgba) {
    use std::f32::consts::PI;
    let k = size / 14.0;
    let cap_w = 4.6 * k;
    let cap_h = 7.6 * k;
    canvas.fill_round_rect(cx - cap_w / 2.0, cy - 5.6 * k, cap_w, cap_h, cap_w / 2.0, color);
    let cradle_r = 4.2 * k;
    let arc_cy = cy - 0.6 * k;
    if let Some(geo) = canvas.build_path(|pb| {
        let steps = 14;
        pb.begin_hollow(cx - cradle_r, arc_cy);
        for i in 1..=steps {
            let a = PI - (i as f32 / steps as f32) * PI;
            pb.line_to(cx + cradle_r * a.cos(), arc_cy + cradle_r * a.sin());
        }
        pb.end_open();
    }) {
        canvas.stroke_path(&geo, color, 1.35 * k, false);
    }
    let stem_top = arc_cy + cradle_r;
    let base_y = cy + 5.7 * k;
    canvas.draw_line([cx, stem_top], [cx, base_y], color, 1.35 * k, false);
    canvas.draw_line([cx - 2.6 * k, base_y], [cx + 2.6 * k, base_y], color, 1.35 * k, false);
}

pub fn paint_play_icon(canvas: &Canvas, cx: f32, cy: f32, r: f32, color: Rgba) {
    if let Some(geo) = canvas.build_path(|pb| {
        pb.begin_filled(cx - r * 0.55, cy - r * 0.78);
        pb.line_to(cx + r * 0.85, cy);
        pb.line_to(cx - r * 0.55, cy + r * 0.78);
        pb.end_closed();
    }) {
        canvas.fill_path(&geo, color);
    }
}

pub fn paint_segmented_track<A: Clone>(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    labels: &[&str],
    selected_idx: Option<usize>,
    dark: bool,
    hits: &mut HitList<A>,
    make_action: impl Fn(usize) -> A,
) {
    if labels.is_empty() {
        return;
    }
    let track = if dark {
        palette::SURFACE_SUNKEN.resolve(dark)
    } else {
        Rgba::from_hex(0xECEEF2, 1.0)
    };
    canvas.fill_round_rect(x, y, w, h, 8.5, track);
    let pad = 2.5;
    let inner_w = w - pad * 2.0;
    let gap = 2.0;
    let seg_w = (inner_w - gap * (labels.len() as f32 - 1.0)) / labels.len() as f32;
    let sh = h - pad * 2.0;
    for (idx, lbl) in labels.iter().enumerate() {
        let sx = x + pad + idx as f32 * (seg_w + gap);
        let sy = y + pad;
        let sel = selected_idx == Some(idx);
        if sel {
            canvas.fill_round_rect(sx, sy + 0.8, seg_w, sh, 6.5, Rgba::BLACK.with_alpha(0.08));
            canvas.fill_round_rect(sx, sy, seg_w, sh, 6.5, palette::SURFACE.resolve(dark));
        }
        canvas.draw_text_custom(
            lbl,
            sx + 4.0,
            sy,
            seg_w - 8.0,
            sh,
            12.0,
            if sel { 600 } else { 400 },
            false,
            if sel {
                palette::INK.resolve(dark)
            } else {
                palette::INK2.resolve(dark)
            },
            AlignH::Center,
            AlignV::Center,
            false,
        );
        hits.push(sx, sy, seg_w, sh, make_action(idx));
    }
}

pub fn paint_pill_chip(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: &str,
    selected: bool,
    hovered: bool,
    status_dot: Option<Rgba>,
    dark: bool,
) {
    let fill = if selected {
        palette::CANOPY_SOFT.resolve(dark)
    } else if hovered {
        palette::SURFACE.resolve(dark)
    } else if dark {
        palette::SURFACE.resolve(dark).with_alpha(0.55)
    } else {
        Rgba::WHITE.with_alpha(0.88)
    };
    let stroke = if selected {
        palette::CANOPY.resolve(dark)
    } else if hovered {
        palette::HAIRLINE_STRONG.resolve(dark)
    } else {
        palette::HAIRLINE.resolve(dark)
    };
    canvas.fill_round_rect(x, y, w, h, 7.5, fill);
    canvas.stroke_round_rect(x, y, w, h, 7.5, stroke, if selected { 1.25 } else { 0.65 });
    let text_col = if selected {
        palette::CANOPY.resolve(dark)
    } else {
        palette::INK.resolve(dark)
    };
    let pad_r = if status_dot.is_some() { 14.0 } else { 6.0 };
    canvas.draw_text_custom(
        label,
        x + 6.0,
        y,
        w - 6.0 - pad_r,
        h,
        12.0,
        if selected { 600 } else { 400 },
        false,
        text_col,
        AlignH::Center,
        AlignV::Center,
        false,
    );
    if let Some(dot) = status_dot {
        canvas.fill_circle(x + w - 9.0, y + h / 2.0, 2.8, dot);
    }
}
