//! Companion painting primitives: DropShape, BuddyView, LabelPill,
//! ConfirmPill, SpeechBubble, and trail/ripple rendering in Direct2D.
//!
//! 1:1 port of `app/Sources/FreefallClient/UI/BuddyViews.swift`.

use std::f32::consts::PI;

use freefall_client_core::buddy::{Bubble, BubbleStyle, BuddyModel, BuddyState, buddy_constants};
use freefall_client_core::draw_geometry::Rect;
use windows::Win32::Graphics::Direct2D::ID2D1PathGeometry;

use super::d2d::{AlignH, AlignV, Canvas};
use super::theme::{
    Rgba, TypeStyle, gradient_colors, palette, radius, reduce_motion, state_dot_color, surface_fill, surface_stroke,
};

pub fn drop_geometry(canvas: &Canvas, x: f32, y: f32, size: f32) -> Option<ID2D1PathGeometry> {
    let k = size / 28.0;
    let p = |px: f32, py: f32| -> [f32; 2] { [x + px * k, y + py * k] };
    let cx = x + 16.0 * k;
    let cy = y + 16.0 * k;
    let r = 9.0 * k;
    // Approximate the 270-degree circle arc from (18.43, 7.34) CCW/CW around (16, 16) to (7.34, 18.43)
    // using cubic/polyline segments so it works identically with any transform.
    let a0 = (7.34f32 - 16.0).atan2(18.43 - 16.0);
    let mut a1 = (18.43f32 - 16.0).atan2(7.34 - 16.0);
    if a1 < a0 {
        a1 += 2.0 * PI;
    }
    let tip = p(3.0, 3.0);
    let start = p(18.43, 7.34);
    canvas.build_path(|pb| {
        pb.begin_filled(tip[0], tip[1]);
        pb.line_to(start[0], start[1]);
        let steps = 28;
        for i in 1..=steps {
            let a = a0 + (a1 - a0) * (i as f32 / steps as f32);
            pb.line_to(cx + r * a.cos(), cy + r * a.sin());
        }
        pb.end_closed();
    })
}

pub fn paint_drop(
    canvas: &Canvas,
    x: f32,
    y: f32,
    size: f32,
    state: BuddyState,
    dark: bool,
    mic_level: f64,
    time_s: f64,
    breath: f64,
    burst_elapsed: Option<f64>,
    tilt_deg: f64,
    scale: f64,
) {
    let k = size / 28.0;
    let reduce = reduce_motion();
    let eff_scale = scale as f32 * (1.0 + 0.035 * breath as f32);
    let eff_size = size * eff_scale;
    let dx = x - (eff_size - size) * (16.0 / 28.0);
    let dy = y - (eff_size - size) * (16.0 / 28.0) - 1.5 * breath as f32 * k;
    let ek = eff_size / 28.0;
    let cx = dx + 16.0 * ek;
    let cy = dy + 16.0 * ek;

    // Listening concentric rings
    if state == BuddyState::Listening {
        let canopy = palette::CANOPY.resolve(dark);
        let r1 = 11.0 * ek * if reduce { 1.3 } else { 1.0 + mic_level as f32 * 0.9 };
        let a1 = if reduce { 0.2 + mic_level as f32 * 0.5 } else { 0.55 };
        canvas.stroke_circle(cx, cy, r1, canopy.with_alpha(a1), 1.6 * ek);
        if !reduce {
            let r2 = 11.0 * ek * (1.3 + mic_level as f32 * 1.3);
            canvas.stroke_circle(cx, cy, r2, canopy.with_alpha(0.22), 1.2 * ek);
        }
    }

    // Done burst ring
    if let Some(b) = burst_elapsed
        && (0.0..0.6).contains(&b)
    {
        let u = (b / 0.6) as f32;
        let landed = palette::LANDED.resolve(dark).with_alpha(0.5 * (1.0 - u));
        canvas.stroke_circle(cx, cy, 11.0 * ek * (0.6 + 1.6 * u), landed, 2.0 * ek);
    }

    // Apply tilt around (cx, cy) via D2D transform
    let prev_xform = unsafe {
        let mut m = windows_numerics::Matrix3x2::default();
        canvas.rt.GetTransform(&mut m);
        m
    };
    if tilt_deg.abs() > 0.01 {
        let rad = (tilt_deg as f32).to_radians();
        let (s, c) = rad.sin_cos();
        let rot = windows_numerics::Matrix3x2 {
            M11: c,
            M12: s,
            M21: -s,
            M22: c,
            M31: cx - cx * c + cy * s,
            M32: cy - cx * s - cy * c,
        };
        unsafe { canvas.rt.SetTransform(&rot) };
    }

    if let Some(geo) = drop_geometry(canvas, dx, dy, eff_size) {
        // State glow
        let glow_c = match state {
            BuddyState::Waiting | BuddyState::Paused => palette::HOLD.resolve(dark).with_alpha(0.25),
            BuddyState::Error => palette::CUTAWAY.resolve(dark).with_alpha(0.25),
            BuddyState::Working => palette::CANOPY.resolve(dark).with_alpha(0.32),
            _ => palette::CANOPY.resolve(dark).with_alpha(0.22),
        };
        canvas.stroke_path(&geo, glow_c, 4.5 * ek, false);

        // Body gradient
        let cols = gradient_colors(state, dark);
        canvas.fill_path_linear_gradient(
            &geo,
            [dx, dy],
            [dx + eff_size, dy + eff_size],
            &[(0.0, cols[0]), (0.5, cols[1]), (1.0, cols[2])],
        );

        // Thinking shimmer highlight
        if state == BuddyState::Thinking && !reduce {
            let phase = ((time_s % 1.1) / 1.1) as f32;
            let sx = dx + (-10.0 + 42.0 * phase) * ek;
            canvas.fill_circle(
                sx.clamp(dx + 6.0 * ek, dx + 22.0 * ek),
                cy,
                5.0 * ek,
                palette::SKY.resolve(dark).with_alpha(0.35),
            );
        }

        // Specular highlight
        canvas.fill_circle(dx + 12.0 * ek, dy + 12.0 * ek, 3.2 * ek, Rgba::WHITE.with_alpha(0.35));

        // White outline
        canvas.stroke_path(&geo, Rgba::WHITE.with_alpha(0.95), 1.6 * ek, false);
    }

    // Inner glyph
    match state {
        BuddyState::Paused | BuddyState::Waiting => {
            canvas.fill_round_rect(cx - 3.3 * ek, cy - 3.5 * ek, 2.2 * ek, 7.0 * ek, 0.8 * ek, Rgba::WHITE);
            canvas.fill_round_rect(cx + 1.1 * ek, cy - 3.5 * ek, 2.2 * ek, 7.0 * ek, 0.8 * ek, Rgba::WHITE);
        }
        BuddyState::Error => {
            canvas.draw_text_custom(
                "!",
                cx - 6.0 * ek,
                cy - 7.0 * ek,
                12.0 * ek,
                14.0 * ek,
                10.0 * ek,
                800,
                false,
                Rgba::WHITE,
                AlignH::Center,
                AlignV::Center,
                false,
            );
        }
        BuddyState::Done => {
            canvas.draw_line(
                [cx - 3.2 * ek, cy + 0.3 * ek],
                [cx - 0.8 * ek, cy + 2.7 * ek],
                Rgba::WHITE,
                1.8 * ek,
                false,
            );
            canvas.draw_line(
                [cx - 0.8 * ek, cy + 2.7 * ek],
                [cx + 3.5 * ek, cy - 2.3 * ek],
                Rgba::WHITE,
                1.8 * ek,
                false,
            );
        }
        _ => {}
    }

    if tilt_deg.abs() > 0.01 {
        unsafe { canvas.rt.SetTransform(&prev_xform) };
    }
}

pub fn paint_overlay_buddy(
    canvas: &Canvas,
    model: &BuddyModel,
    origin_x: f64,
    origin_y: f64,
    screen_w: f64,
    screen_h: f64,
    dark: bool,
) -> (Option<Rect>, Option<Rect>, Option<Rect>, Option<Rect>) {
    let pose = &model.pose;
    let tip_x = (pose.tip[0] - origin_x) as f32;
    let tip_y = (pose.tip[1] - origin_y) as f32;
    let cx = tip_x + buddy_constants::TIP_TO_CENTER[0] as f32;
    let cy = tip_y + buddy_constants::TIP_TO_CENTER[1] as f32;

    // Trail
    if !model.reduce_motion {
        for dot in &pose.trail {
            let px = (dot.point[0] - origin_x) as f32;
            let py = (dot.point[1] - origin_y) as f32;
            canvas.fill_circle(
                px,
                py,
                dot.size as f32 / 2.0,
                palette::CANOPY.resolve(dark).with_alpha(dot.alpha as f32),
            );
        }
    }

    // Click ripple
    if let Some((rp, rt)) = model.ripple {
        let k = ((pose.time - rt) / 0.6).max(0.0) as f32;
        if k <= 1.0 {
            let rx = (rp[0] - origin_x) as f32;
            let ry = (rp[1] - origin_y) as f32;
            canvas.stroke_circle(
                rx,
                ry,
                13.0 * (0.4 + 1.2 * k),
                palette::CANOPY.resolve(dark).with_alpha(0.7 * (1.0 - k)),
                2.0,
            );
        }
    }

    let on_screen =
        tip_x >= -60.0 && tip_y >= -60.0 && tip_x <= screen_w as f32 + 60.0 && tip_y <= screen_h as f32 + 60.0;
    if !model.visible || !on_screen {
        return (None, None, None, None);
    }

    paint_drop(
        canvas,
        tip_x - 3.0 + pose.shake as f32,
        tip_y - 3.0,
        buddy_constants::SIZE as f32,
        model.state,
        dark,
        model.mic_level,
        pose.time,
        pose.breath,
        model.burst_start.map(|bs| pose.time - bs),
        pose.tilt,
        pose.scale,
    );

    if let Some(ref bubble) = model.bubble {
        paint_speech_bubble(canvas, [cx, cy], screen_w as f32, bubble, pose.time, dark);
    }

    let pill_center = [cx, cy + buddy_constants::PILL_GAP as f32 + 15.0];
    if let Some(ref c) = model.confirm {
        let rem = c.remaining(pose.time);
        let (pr, cancel_r, now_r) = paint_confirm_pill(
            canvas,
            pill_center,
            &c.summary,
            rem,
            c.total,
            c.hover_start.is_some(),
            dark,
        );
        let to_global = |r: Rect| [r[0] + origin_x, r[1] + origin_y, r[2], r[3]];
        return (
            Some(to_global(pr)),
            None,
            Some(to_global(cancel_r)),
            Some(to_global(now_r)),
        );
    } else if model.state != BuddyState::Idle && !model.label_text.is_empty() {
        let (pr, stop_r) = paint_label_pill(canvas, pill_center, model.state, &model.label_text, pose.time, dark);
        let to_global = |r: Rect| [r[0] + origin_x, r[1] + origin_y, r[2], r[3]];
        return (Some(to_global(pr)), Some(to_global(stop_r)), None, None);
    }

    (None, None, None, None)
}

pub fn paint_label_pill(
    canvas: &Canvas,
    center: [f32; 2],
    state: BuddyState,
    text: &str,
    time_s: f64,
    dark: bool,
) -> (Rect, Rect) {
    let (tw, _) = canvas
        .ctx
        .measure_text(text, TypeStyle::Label.size(), TypeStyle::Label.weight(), false, 240.0);
    let h = 26.0f32;
    let w = 10.0 + 6.0 + 7.0 + tw + 7.0 + 18.0 + 4.0;
    let x = center[0] - w / 2.0;
    let y = center[1] - h / 2.0;
    let (stroke_c, stroke_w) = surface_stroke(dark);
    canvas.floating_surface(x, y, w, h, h / 2.0, surface_fill(dark), stroke_c, stroke_w);

    let mut dot = state_dot_color(state, dark);
    if state == BuddyState::Listening {
        dot = dot.with_alpha(0.55 + 0.45 * (2.0 * std::f64::consts::PI * time_s / 1.2).cos() as f32);
    }
    canvas.fill_circle(x + 13.0, center[1], 3.0, dot);
    canvas.draw_text(
        text,
        x + 23.0,
        y,
        tw + 2.0,
        h,
        TypeStyle::Label,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );

    let sx = x + w - 22.0;
    let sy = center[1] - 9.0;
    canvas.fill_circle(sx + 9.0, sy + 9.0, 9.0, palette::INK.resolve(dark).with_alpha(0.10));
    canvas.fill_round_rect(sx + 5.5, sy + 5.5, 7.0, 7.0, 1.5, palette::INK.resolve(dark));

    (
        [x as f64, y as f64, w as f64, h as f64],
        [sx as f64, sy as f64, 18.0, 18.0],
    )
}

pub fn paint_confirm_pill(
    canvas: &Canvas,
    center: [f32; 2],
    summary: &str,
    remaining: f64,
    total: f64,
    hovering: bool,
    dark: bool,
) -> (Rect, Rect, Rect) {
    let secs = remaining.ceil().max(0.0) as i32;
    let in_text = format!("in {secs} s");
    let (sum_w, _) = canvas.ctx.measure_text(
        summary,
        TypeStyle::Label.size(),
        TypeStyle::Label.weight(),
        false,
        240.0,
    );
    let sum_w = sum_w.min(240.0);
    let (in_w, _) = canvas.ctx.measure_text(
        &in_text,
        TypeStyle::Callout.size(),
        TypeStyle::Callout.weight(),
        false,
        100.0,
    );
    let (can_tw, _) = canvas.ctx.measure_text(
        "Cancel",
        TypeStyle::Label.size(),
        TypeStyle::Label.weight(),
        false,
        100.0,
    );
    let (now_tw, _) = canvas
        .ctx
        .measure_text("Now", TypeStyle::Label.size(), TypeStyle::Label.weight(), false, 100.0);
    let cancel_w = can_tw + 18.0;
    let now_w = now_tw + 18.0;
    let h = 34.0f32;
    let w = 6.0 + 22.0 + 8.0 + sum_w + 8.0 + in_w + 8.0 + 1.0 + 8.0 + cancel_w + 4.0 + now_w + 6.0;
    let x = center[0] - w / 2.0;
    let y = center[1] - h / 2.0;
    let (stroke_c, stroke_w) = surface_stroke(dark);
    canvas.floating_surface(x, y, w, h, h / 2.0, surface_fill(dark), stroke_c, stroke_w);

    let mut cur = x + 6.0;
    let cy = center[1];
    let track = if hovering {
        palette::HOLD.resolve(dark).with_alpha(0.22)
    } else {
        palette::INK.resolve(dark).with_alpha(0.12)
    };
    canvas.stroke_circle(cur + 11.0, cy, 9.5, track, 2.2);
    // Arc progress indicator
    let frac = if total > 0.0 {
        (remaining / total).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    if frac > 0.01
        && let Some(arc) = canvas.build_path(|pb| {
            let steps = (24.0 * frac).ceil().max(2.0) as usize;
            let a_start = -PI / 2.0;
            let a_end = a_start + 2.0 * PI * frac;
            pb.begin_hollow(cur + 11.0 + 9.5 * a_start.cos(), cy + 9.5 * a_start.sin());
            for i in 1..=steps {
                let a = a_start + (a_end - a_start) * (i as f32 / steps as f32);
                pb.line_to(cur + 11.0 + 9.5 * a.cos(), cy + 9.5 * a.sin());
            }
            pb.end_open();
        })
    {
        canvas.stroke_path(&arc, palette::HOLD.resolve(dark), 2.2, false);
    }
    canvas.draw_text(
        &secs.to_string(),
        cur,
        cy - 11.0,
        22.0,
        22.0,
        TypeStyle::MonoStrong,
        palette::INK.resolve(dark),
        AlignH::Center,
        AlignV::Center,
        false,
    );
    cur += 22.0 + 8.0;

    canvas.draw_text(
        summary,
        cur,
        y,
        sum_w + 2.0,
        h,
        TypeStyle::Label,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    cur += sum_w + 8.0;

    canvas.draw_text(
        &in_text,
        cur,
        y,
        in_w + 2.0,
        h,
        TypeStyle::Callout,
        palette::INK2.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    cur += in_w + 8.0;

    canvas.fill_rect(cur, cy - 9.0, 1.0, 18.0, palette::HAIRLINE_STRONG.resolve(dark));
    cur += 9.0;

    let cancel_r = [cur as f64, (cy - 11.0) as f64, cancel_w as f64, 22.0];
    canvas.fill_round_rect(
        cur,
        cy - 11.0,
        cancel_w,
        22.0,
        11.0,
        palette::INK.resolve(dark).with_alpha(0.08),
    );
    canvas.draw_text(
        "Cancel",
        cur,
        cy - 11.0,
        cancel_w,
        22.0,
        TypeStyle::Label,
        palette::INK.resolve(dark),
        AlignH::Center,
        AlignV::Center,
        false,
    );
    cur += cancel_w + 4.0;

    let now_r = [cur as f64, (cy - 11.0) as f64, now_w as f64, 22.0];
    canvas.draw_text(
        "Now",
        cur,
        cy - 11.0,
        now_w,
        22.0,
        TypeStyle::Label,
        palette::CANOPY.resolve(dark),
        AlignH::Center,
        AlignV::Center,
        false,
    );

    ([x as f64, y as f64, w as f64, h as f64], cancel_r, now_r)
}

pub fn paint_speech_bubble(
    canvas: &Canvas,
    buddy_center: [f32; 2],
    screen_width: f32,
    bubble: &Bubble,
    time_s: f64,
    dark: bool,
) {
    let alpha = bubble.opacity(time_s) as f32;
    if alpha <= 0.005 {
        return;
    }
    let shown: String = bubble.text.chars().take(bubble.visible_chars(time_s)).collect();
    let (tw, th) = canvas.ctx.measure_text(
        if shown.is_empty() { " " } else { &shown },
        TypeStyle::Bubble.size(),
        TypeStyle::Bubble.weight(),
        false,
        216.0,
    );
    let w = (tw.max(24.0).min(216.0)) + 24.0;
    let h = th.clamp(20.0, 96.0) + 18.0;
    let flip = buddy_center[0] + 24.0 + 240.0 > screen_width;
    let x = if flip {
        buddy_center[0] - 24.0 - w
    } else {
        buddy_center[0] + 24.0
    };
    let y = buddy_center[1] - h / 2.0 - 4.0 * (1.0 - alpha);
    let r = radius::BUBBLE.min(h / 2.0);
    let (stroke_c, stroke_w) = surface_stroke(dark);
    canvas.floating_surface(
        x,
        y,
        w,
        h,
        r,
        surface_fill(dark).with_alpha(alpha),
        stroke_c.with_alpha(alpha),
        stroke_w,
    );

    let text_c = if bubble.style == BubbleStyle::Transcript {
        palette::INK2.resolve(dark)
    } else {
        palette::INK.resolve(dark)
    }
    .with_alpha(alpha);
    canvas.draw_text(
        &shown,
        x + 12.0,
        y + 9.0,
        w - 24.0,
        h - 18.0,
        TypeStyle::Bubble,
        text_c,
        AlignH::Left,
        AlignV::Center,
        true,
    );
}
