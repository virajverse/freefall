//! Drawing layer renderer & hit-tester: box, highlight, circle, ellipse,
//! line, curved arrow, smoothed stroke, pen/marker ink, numbered step badges,
//! labels with the Freefall "F" mark, glass note cards, markdown answer cards,
//! hover close buttons, and dashed connectors.
//!
//! 1:1 port of `DrawLayer.swift` and `DrawHitTest` in `DrawOverlay.swift`.

use std::collections::HashMap;

use freefall_client_core::draw::{AnswerBlock, DrawItem, DrawShape};
use freefall_client_core::draw_geometry::{
    Pt, Rect, arrow_control, head_angle, head_corners, place_card, rect_contains, rect_inset, rect_max_x, rect_max_y,
    rect_mid_x, rect_mid_y, smooth_segments,
};

use super::d2d::{AlignH, AlignV, Canvas};
use super::theme::{Rgba, TypeStyle, palette, parse_draw_color, radius, surface_fill, surface_stroke};

pub mod metrics {
    pub const BADGE: f64 = 26.0;
    pub const CLOSE: f64 = 18.0;
    pub const CARD_WIDTH: f64 = 260.0;
    pub const ANSWER_WIDTH: f64 = 380.0;
    pub const ANSWER_MAX_HEIGHT: f64 = 420.0;
    pub const MARK: f64 = 14.0;
    pub const MARK_SPAN: f64 = 18.0;
    pub const CARD_HEADER: f64 = 20.0;
}

#[derive(Debug, Clone, PartialEq)]
pub enum DrawHit {
    Shape(String),
    Close(String),
    Card(String),
}

impl DrawHit {
    pub fn id(&self) -> &str {
        match self {
            Self::Shape(i) | Self::Close(i) | Self::Card(i) => i,
        }
    }
}

pub fn label_rect(text: &str, has_icon: bool, anchor: Pt, measure: impl Fn(&str, f32, f32) -> (f32, f32)) -> Rect {
    let (tw, th) = measure(text, 12.5, 280.0);
    let w = tw as f64 + 20.0 + metrics::MARK_SPAN + if has_icon { 18.0 } else { 0.0 };
    let h = (th as f64 + 8.0).max(22.0);
    [anchor[0] - w / 2.0, anchor[1], w, h]
}

pub fn label_anchor(item: &DrawItem, bounds: Option<Rect>, measure: impl Fn(&str, f32, f32) -> (f32, f32)) -> Pt {
    let p = &item.place;
    let size = label_rect(item.spec.text.as_deref().unwrap_or(""), false, [0.0, 0.0], measure);
    let (sw, sh) = (size[2], size[3]);
    match item.spec.shape {
        DrawShape::Arrow | DrawShape::Line => {
            let a = p.points.first().copied().unwrap_or(p.anchor);
            let b = p.points.last().copied().unwrap_or(p.anchor);
            let up = a[1] <= b[1];
            [a[0], if up { a[1] - sh - 8.0 } else { a[1] + 8.0 }]
        }
        DrawShape::Step => {
            let left = [
                p.anchor[0] - metrics::BADGE / 2.0 - 6.0 - sw / 2.0,
                p.anchor[1] - sh / 2.0,
            ];
            if bounds.is_none_or(|b| left[0] - sw / 2.0 >= b[0] + 8.0) {
                left
            } else {
                [
                    p.anchor[0] + metrics::BADGE / 2.0 + 6.0 + sw / 2.0,
                    p.anchor[1] - sh / 2.0,
                ]
            }
        }
        _ => {
            let side = [rect_max_x(p.rect) + 10.0 + sw / 2.0, rect_mid_y(p.rect) - sh / 2.0];
            if bounds.is_none_or(|b| side[0] + sw / 2.0 <= rect_max_x(b) - 8.0) {
                return side;
            }
            let below = [rect_mid_x(p.rect), rect_max_y(p.rect) + 8.0];
            if let Some(b) = bounds
                && below[1] + sh + 8.0 > rect_max_y(b)
            {
                return [rect_mid_x(p.rect), p.rect[1] - sh - 8.0];
            }
            below
        }
    }
}

pub fn close_rect(item: &DrawItem) -> Rect {
    let p = &item.place;
    let corner = match item.spec.shape {
        DrawShape::Arrow | DrawShape::Line => p.points.first().copied().unwrap_or(p.anchor),
        DrawShape::Step | DrawShape::Label | DrawShape::Text => [p.anchor[0] + 14.0, p.anchor[1] - 14.0],
        _ => [rect_max_x(p.rect), p.rect[1]],
    };
    [
        corner[0] - metrics::CLOSE / 2.0,
        corner[1] - metrics::CLOSE / 2.0,
        metrics::CLOSE,
        metrics::CLOSE,
    ]
}

pub fn card_rect(item: &DrawItem, bounds: Rect, pointer: Pt, measure: impl Fn(&str, f32, f32) -> (f32, f32)) -> Rect {
    let text = item.spec.text.as_deref().unwrap_or("");
    if item.spec.shape == DrawShape::Answer {
        let h = answer_card_height(text, metrics::ANSWER_WIDTH as f32, &measure);
        let target = if item.spec.nums.is_empty() && item.spec.element.is_none() {
            None
        } else if item.on_element {
            Some(item.place.rect)
        } else {
            Some([item.place.anchor[0], item.place.anchor[1], 0.0, 0.0])
        };
        return place_card([metrics::ANSWER_WIDTH, h], target, pointer, bounds, 16.0, 40.0);
    }
    let extra = 36.0;
    let (tw, th) = measure(text, 12.5, (metrics::CARD_WIDTH - extra) as f32);
    let size = [
        (tw as f64 + extra).max(120.0).min(metrics::CARD_WIDTH + 20.0),
        th as f64 + 22.0 + metrics::CARD_HEADER,
    ];
    let a = item.place.anchor;
    place_card(
        size,
        Some([a[0] - 1.0, a[1] - 1.0, 2.0, 2.0]),
        pointer,
        bounds,
        8.0,
        8.0,
    )
}

pub fn solids(
    item: &DrawItem,
    bounds: Option<Rect>,
    measure: impl Fn(&str, f32, f32) -> (f32, f32) + Copy,
) -> Vec<Rect> {
    let a = item.place.anchor;
    match item.spec.shape {
        DrawShape::Step => {
            let mut out = vec![[a[0] - 13.0, a[1] - 13.0, 26.0, 26.0]];
            if let Some(ref l) = item.spec.text
                && !l.is_empty()
            {
                let mut at = label_anchor(item, bounds, measure);
                if item.spec.icon.is_some() {
                    at[0] += 9.0;
                }
                out.push(label_rect(l, item.spec.icon.is_some(), at, measure));
            }
            out
        }
        DrawShape::Label => vec![label_rect(
            item.spec.text.as_deref().unwrap_or(""),
            item.spec.icon.is_some(),
            a,
            measure,
        )],
        DrawShape::Text => {
            let (tw, th) = measure(item.spec.text.as_deref().unwrap_or(""), 15.0, 1000.0);
            vec![[a[0], a[1] - th as f64 / 2.0, tw as f64 + metrics::MARK_SPAN, th as f64]]
        }
        _ => {
            if let Some(ref l) = item.spec.text
                && !l.is_empty()
            {
                vec![label_rect(l, false, label_anchor(item, bounds, measure), measure)]
            } else {
                Vec::new()
            }
        }
    }
}

pub fn line_width(item: &DrawItem) -> f64 {
    if let Some(w) = item.spec.width {
        return w as f64;
    }
    match item.spec.shape {
        DrawShape::Marker => 16.0,
        DrawShape::Arrow | DrawShape::Stroke | DrawShape::Pen => 3.5,
        _ => 3.0,
    }
}

fn dist_to_segment(p: Pt, a: Pt, b: Pt) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let l2 = dx * dx + dy * dy;
    if l2 <= 1e-6 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0);
    (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
}

fn hit_outline(p: Pt, item: &DrawItem) -> bool {
    let tol = (line_width(item) / 2.0 + 4.0).max(6.0);
    let r = item.place.rect;
    match item.spec.shape {
        DrawShape::Box | DrawShape::Highlight => {
            let outer = rect_inset(r, -tol, -tol);
            let inner = rect_inset(r, tol, tol);
            rect_contains(outer, p) && !rect_contains(inner, p)
        }
        DrawShape::Circle | DrawShape::Ellipse => {
            let (rx, ry) = (r[2] / 2.0, r[3] / 2.0);
            if rx <= 1.0 || ry <= 1.0 {
                return false;
            }
            let (dx, dy) = (p[0] - rect_mid_x(r), p[1] - rect_mid_y(r));
            let norm = (dx / rx).hypot(dy / ry);
            let dr = tol / rx.min(ry);
            (norm - 1.0).abs() <= dr
        }
        DrawShape::Line | DrawShape::Arrow => {
            let (Some(&a), Some(&b)) = (item.place.points.first(), item.place.points.last()) else {
                return false;
            };
            if let Some(c) = arrow_control(a, b, item.spec.straight && item.spec.shape == DrawShape::Arrow)
                && item.spec.shape == DrawShape::Arrow
            {
                let mut prev = a;
                for i in 1..=12 {
                    let u = i as f64 / 12.0;
                    let q = [
                        (1.0 - u) * (1.0 - u) * a[0] + 2.0 * (1.0 - u) * u * c[0] + u * u * b[0],
                        (1.0 - u) * (1.0 - u) * a[1] + 2.0 * (1.0 - u) * u * c[1] + u * u * b[1],
                    ];
                    if dist_to_segment(p, prev, q) <= tol {
                        return true;
                    }
                    prev = q;
                }
                false
            } else {
                dist_to_segment(p, a, b) <= tol
            }
        }
        DrawShape::Stroke | DrawShape::Pen | DrawShape::Marker => item
            .place
            .points
            .windows(2)
            .any(|w| dist_to_segment(p, w[0], w[1]) <= tol),
        _ => false,
    }
}

pub fn hit_test(
    p: Pt,
    items: &[DrawItem],
    cards: &HashMap<String, Rect>,
    hover: Option<&str>,
    time_s: f64,
    bounds: impl Fn(Pt) -> Option<Rect>,
    measure: impl Fn(&str, f32, f32) -> (f32, f32) + Copy,
) -> Option<DrawHit> {
    if let Some(h) = hover
        && let Some(it) = items.iter().find(|i| i.id == h)
        && !it.spec.shape.is_card()
        && rect_contains(rect_inset(close_rect(it), -3.0, -3.0), p)
    {
        return Some(DrawHit::Close(h.to_string()));
    }
    for it in items.iter().rev() {
        if it.opacity(time_s) <= 0.3 {
            continue;
        }
        if it.spec.shape.is_card() {
            if cards.get(&it.id).is_some_and(|&r| rect_contains(r, p)) {
                return Some(DrawHit::Card(it.id.clone()));
            }
            continue;
        }
        if solids(it, bounds(it.place.anchor), measure)
            .iter()
            .any(|&r| rect_contains(r, p))
        {
            return Some(DrawHit::Shape(it.id.clone()));
        }
        if hit_outline(p, it) {
            return Some(DrawHit::Shape(it.id.clone()));
        }
    }
    None
}

// ---------------------------------------------------------------- Direct2D rendering

pub fn paint_draw_layer(
    canvas: &Canvas,
    items: &[DrawItem],
    origin_x: f64,
    origin_y: f64,
    bounds: Rect,
    pointer: Pt,
    hover: Option<&str>,
    time_s: f64,
    reduce_motion: bool,
    dark: bool,
) -> HashMap<String, Rect> {
    let mut card_frames = HashMap::new();
    let measure = |s: &str, sz: f32, max_w: f32| canvas.ctx.measure_text(s, sz, 600, false, max_w);
    let measure_card = |s: &str, sz: f32, max_w: f32| canvas.ctx.measure_text(s, sz, 400, false, max_w);

    for item in items.iter().filter(|i| !i.spec.shape.is_card()) {
        paint_item(
            canvas,
            item,
            origin_x,
            origin_y,
            bounds,
            hover == Some(item.id.as_str()),
            time_s,
            reduce_motion,
            dark,
            measure,
        );
    }

    for item in items.iter().filter(|i| i.spec.shape.is_card()) {
        let r = card_rect(item, bounds, pointer, measure_card);
        card_frames.insert(item.id.clone(), r);
        let alpha = item.opacity(time_s) as f32;
        if alpha <= 0.001 {
            continue;
        }
        if item.spec.element.is_some() || !item.spec.nums.is_empty() {
            paint_connector(canvas, item, r, origin_x, origin_y, alpha, dark);
        }
        let lx = (r[0] - origin_x) as f32;
        let ly = (r[1] - origin_y) as f32;
        let accent = parse_draw_color(item.spec.color.as_deref(), dark);
        let text = item.spec.text.as_deref().unwrap_or("");
        if item.spec.shape == DrawShape::Answer {
            paint_answer_card(canvas, lx, ly, r[2] as f32, r[3] as f32, text, accent, alpha, dark);
        } else {
            paint_note_card(canvas, lx, ly, r[2] as f32, r[3] as f32, text, accent, alpha, dark);
        }
    }
    card_frames
}

fn paint_item(
    canvas: &Canvas,
    item: &DrawItem,
    ox: f64,
    oy: f64,
    bounds: Rect,
    hovered: bool,
    time_s: f64,
    reduce: bool,
    dark: bool,
    measure: impl Fn(&str, f32, f32) -> (f32, f32) + Copy,
) {
    let alpha = item.opacity(time_s) as f32;
    if alpha <= 0.001 {
        return;
    }
    let k = item.progress(time_s, reduce) as f32;
    let color = parse_draw_color(item.spec.color.as_deref(), dark).with_alpha(alpha);
    let w = line_width(item) as f32;
    let loc = |p: Pt| -> [f32; 2] { [(p[0] - ox) as f32, (p[1] - oy) as f32] };

    match item.spec.shape {
        DrawShape::Step => {
            let p = loc(item.place.anchor);
            let s = if reduce {
                1.0
            } else if k < 0.7 {
                0.6 + 0.48 * k / 0.7
            } else {
                1.08 - 0.08 * (k - 0.7) / 0.3
            };
            let r = (metrics::BADGE as f32 * s) / 2.0;
            canvas.fill_circle(p[0], p[1] + 2.0, r, Rgba::BLACK.with_alpha(0.30 * alpha));
            canvas.fill_circle(p[0], p[1], r, color);
            canvas.stroke_circle(p[0], p[1], r, Rgba::WHITE.with_alpha(alpha), 2.0);
            canvas.draw_text_custom(
                &item.spec.step.unwrap_or(1).to_string(),
                p[0] - r,
                p[1] - r,
                r * 2.0,
                r * 2.0,
                13.0 * s,
                700,
                false,
                Rgba::WHITE.with_alpha(alpha),
                AlignH::Center,
                AlignV::Center,
                false,
            );
            if let Some(ref lbl) = item.spec.text
                && !lbl.is_empty()
                && k > 0.5
            {
                let mut a = label_anchor(item, Some(bounds), measure);
                if item.spec.icon.is_some() {
                    a[0] += 9.0;
                }
                paint_pill(canvas, lbl, loc(a), color, alpha, measure);
            }
        }
        DrawShape::Label => {
            paint_pill(
                canvas,
                item.spec.text.as_deref().unwrap_or(""),
                loc(item.place.anchor),
                color,
                alpha,
                measure,
            );
        }
        DrawShape::Text => {
            let p = loc(item.place.anchor);
            let txt = item.spec.text.as_deref().unwrap_or("");
            paint_f_mark(
                canvas,
                p[0] + metrics::MARK as f32 / 2.0,
                p[1],
                color,
                Rgba::WHITE.with_alpha(alpha),
            );
            canvas.draw_text_custom(
                txt,
                p[0] + metrics::MARK_SPAN as f32 + 1.0,
                p[1] - 11.0,
                800.0,
                24.0,
                15.0,
                600,
                false,
                Rgba::BLACK.with_alpha(0.55 * alpha),
                AlignH::Left,
                AlignV::Center,
                false,
            );
            canvas.draw_text_custom(
                txt,
                p[0] + metrics::MARK_SPAN as f32,
                p[1] - 12.0,
                800.0,
                24.0,
                15.0,
                600,
                false,
                color,
                AlignH::Left,
                AlignV::Center,
                false,
            );
        }
        DrawShape::Box | DrawShape::Highlight => {
            let r = item.place.rect;
            let (lx, ly, lw, lh) = ((r[0] - ox) as f32, (r[1] - oy) as f32, r[2] as f32, r[3] as f32);
            let cr = 8.0f32.min(lw.min(lh) / 3.0);
            canvas.stroke_round_rect(lx, ly, lw, lh, cr, color.with_alpha(0.40 * alpha), w + 4.0);
            canvas.stroke_round_rect(lx, ly, lw, lh, cr, Rgba::BLACK.with_alpha(0.28 * alpha), w + 2.0);
            canvas.stroke_round_rect(lx, ly, lw, lh, cr, color, w);
            if k >= 1.0 {
                canvas.fill_round_rect(lx, ly, lw, lh, cr, color.with_alpha(0.08 * alpha));
            }
            if let Some(ref lbl) = item.spec.text
                && !lbl.is_empty()
                && k > 0.6
            {
                let a = label_anchor(item, Some(bounds), measure);
                paint_pill(canvas, lbl, loc(a), color, alpha * ((k - 0.6) / 0.4).min(1.0), measure);
            }
        }
        DrawShape::Circle | DrawShape::Ellipse => {
            let r = item.place.rect;
            let (lx, ly, lw, lh) = ((r[0] - ox) as f32, (r[1] - oy) as f32, r[2] as f32, r[3] as f32);
            canvas.stroke_ellipse(lx, ly, lw, lh, color.with_alpha(0.40 * alpha), w + 4.0);
            canvas.stroke_ellipse(lx, ly, lw, lh, Rgba::BLACK.with_alpha(0.28 * alpha), w + 2.0);
            canvas.stroke_ellipse(lx, ly, lw, lh, color, w);
            if let Some(ref lbl) = item.spec.text
                && !lbl.is_empty()
                && k > 0.6
            {
                let a = label_anchor(item, Some(bounds), measure);
                paint_pill(canvas, lbl, loc(a), color, alpha * ((k - 0.6) / 0.4).min(1.0), measure);
            }
        }
        DrawShape::Line | DrawShape::Arrow => {
            let (Some(&a), Some(&b)) = (item.place.points.first(), item.place.points.last()) else {
                return;
            };
            let la = loc(a);
            let lb = loc(b);
            let ctrl = arrow_control(a, b, item.spec.straight || item.spec.shape == DrawShape::Line);
            let lc = ctrl.map(loc);
            if let Some(geo) = canvas.build_path(|pb| {
                pb.begin_hollow(la[0], la[1]);
                if let Some(c) = lc {
                    let end = [
                        (1.0 - k) * (1.0 - k) * la[0] + 2.0 * (1.0 - k) * k * c[0] + k * k * lb[0],
                        (1.0 - k) * (1.0 - k) * la[1] + 2.0 * (1.0 - k) * k * c[1] + k * k * lb[1],
                    ];
                    let q_ctrl = [la[0] + k * (c[0] - la[0]), la[1] + k * (c[1] - la[1])];
                    pb.quad_to(q_ctrl[0], q_ctrl[1], end[0], end[1]);
                } else {
                    pb.line_to(la[0] + (lb[0] - la[0]) * k, la[1] + (lb[1] - la[1]) * k);
                }
                pb.end_open();
            }) {
                canvas.stroke_path(&geo, color.with_alpha(0.40 * alpha), w + 4.0, false);
                canvas.stroke_path(&geo, Rgba::BLACK.with_alpha(0.28 * alpha), w + 2.0, false);
                canvas.stroke_path(&geo, color, w, false);
            }
            if item.spec.shape == DrawShape::Arrow && k > 0.8 {
                let ha = alpha * ((k - 0.8) / 0.2).min(1.0);
                let ang = head_angle(a, b, ctrl);
                let sz = 11.0 + w as f64 * 1.6;
                let (l, r) = head_corners(b, ang, sz);
                let ll = loc(l);
                let lr = loc(r);
                if let Some(head) = canvas.build_path(|pb| {
                    pb.begin_filled(lb[0], lb[1]);
                    pb.line_to(ll[0], ll[1]);
                    pb.line_to(lr[0], lr[1]);
                    pb.end_closed();
                }) {
                    canvas.stroke_path(&head, Rgba::BLACK.with_alpha(0.28 * ha), 2.5, false);
                    canvas.fill_path(&head, color.with_alpha(ha));
                }
            }
            if let Some(ref lbl) = item.spec.text
                && !lbl.is_empty()
                && k > 0.6
            {
                let a = label_anchor(item, Some(bounds), measure);
                paint_pill(canvas, lbl, loc(a), color, alpha * ((k - 0.6) / 0.4).min(1.0), measure);
            }
        }
        DrawShape::Stroke | DrawShape::Pen | DrawShape::Marker => {
            let pts = &item.place.points;
            if pts.len() < 2 {
                return;
            }
            let take = ((pts.len() as f32 * k).ceil() as usize).clamp(2, pts.len());
            let segs = smooth_segments(&pts[..take]);
            let first = loc(pts[0]);
            if let Some(geo) = canvas.build_path(|pb| {
                pb.begin_hollow(first[0], first[1]);
                for (c1, c2, end) in segs {
                    let lc1 = loc(c1);
                    let lc2 = loc(c2);
                    let le = loc(end);
                    pb.cubic_to(lc1[0], lc1[1], lc2[0], lc2[1], le[0], le[1]);
                }
                pb.end_open();
            }) {
                if item.spec.shape == DrawShape::Marker {
                    canvas.stroke_path(&geo, color.with_alpha(0.38 * alpha), w, false);
                } else {
                    canvas.stroke_path(&geo, color.with_alpha(0.45 * alpha), w + 4.0, false);
                    canvas.stroke_path(&geo, Rgba::BLACK.with_alpha(0.25 * alpha), w + 2.0, false);
                    canvas.stroke_path(&geo, color, w, false);
                }
            }
        }
        DrawShape::Erase | DrawShape::Card | DrawShape::Answer => {}
    }

    if hovered {
        let cr = close_rect(item);
        let (cx, cy) = ((rect_mid_x(cr) - ox) as f32, (rect_mid_y(cr) - oy) as f32);
        let r = (metrics::CLOSE / 2.0) as f32;
        canvas.fill_circle(cx, cy + 1.0, r, Rgba::BLACK.with_alpha(0.25));
        canvas.fill_circle(cx, cy, r, palette::SURFACE.resolve(dark).with_alpha(0.95));
        canvas.stroke_circle(cx, cy, r, palette::INK.resolve(dark).with_alpha(0.18), 0.75);
        let ic = palette::INK.resolve(dark).with_alpha(0.8);
        canvas.draw_line([cx - 3.5, cy - 3.5], [cx + 3.5, cy + 3.5], ic, 1.6, false);
        canvas.draw_line([cx + 3.5, cy - 3.5], [cx - 3.5, cy + 3.5], ic, 1.6, false);
    }
}

fn paint_f_mark(canvas: &Canvas, cx: f32, cy: f32, disc: Rgba, ink: Rgba) {
    let r = metrics::MARK as f32 / 2.0;
    canvas.fill_circle(cx, cy, r, disc);
    canvas.draw_text_custom(
        "F",
        cx - r,
        cy - r,
        r * 2.0,
        r * 2.0,
        9.5,
        800,
        false,
        ink,
        AlignH::Center,
        AlignV::Center,
        false,
    );
}

fn paint_pill(
    canvas: &Canvas,
    text: &str,
    anchor: [f32; 2],
    color: Rgba,
    alpha: f32,
    measure: impl Fn(&str, f32, f32) -> (f32, f32),
) {
    if text.is_empty() {
        return;
    }
    let r = label_rect(text, false, [anchor[0] as f64, anchor[1] as f64], measure);
    let (x, y, w, h) = (r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32);
    canvas.fill_round_rect(x, y + 2.0, w, h, h / 2.0, Rgba::BLACK.with_alpha(0.25 * alpha));
    canvas.fill_round_rect(x, y, w, h, h / 2.0, color.with_alpha(alpha));
    canvas.stroke_round_rect(x, y, w, h, h / 2.0, Rgba::WHITE.with_alpha(0.85 * alpha), 1.0);
    let mx = x + 8.0 + metrics::MARK as f32 / 2.0;
    paint_f_mark(
        canvas,
        mx,
        y + h / 2.0,
        Rgba::WHITE.with_alpha(alpha),
        color.with_alpha(alpha),
    );
    canvas.draw_text_custom(
        text,
        x + 8.0 + metrics::MARK_SPAN as f32 + 2.0,
        y,
        w - 28.0,
        h,
        12.5,
        600,
        false,
        Rgba::WHITE.with_alpha(alpha),
        AlignH::Left,
        AlignV::Center,
        false,
    );
}

fn paint_connector(canvas: &Canvas, item: &DrawItem, card: Rect, ox: f64, oy: f64, alpha: f32, dark: bool) {
    let target = if item.on_element {
        item.place.rect
    } else {
        [item.place.anchor[0], item.place.anchor[1], 0.0, 0.0]
    };
    let from = freefall_client_core::draw_geometry::edge_point(
        card,
        [rect_mid_x(target), rect_mid_y(target)],
        [rect_mid_x(card), rect_mid_y(card)],
    );
    let to = freefall_client_core::draw_geometry::edge_point(
        rect_inset(target, -4.0, -4.0),
        from,
        [rect_mid_x(target), rect_mid_y(target)],
    );
    if (to[0] - from[0]).hypot(to[1] - from[1]) <= 12.0 {
        return;
    }
    let c = parse_draw_color(item.spec.color.as_deref(), dark).with_alpha(0.8 * alpha);
    let lf = [(from[0] - ox) as f32, (from[1] - oy) as f32];
    let lt = [(to[0] - ox) as f32, (to[1] - oy) as f32];
    canvas.draw_line(lf, lt, c, 1.5, true);
    canvas.fill_circle(lt[0], lt[1], 3.0, c);
}

fn paint_note_card(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, text: &str, accent: Rgba, alpha: f32, dark: bool) {
    let (sc, sw) = surface_stroke(dark);
    canvas.floating_surface(
        x,
        y,
        w,
        h,
        radius::CARD,
        surface_fill(dark).with_alpha(alpha),
        sc.with_alpha(alpha),
        sw,
    );
    canvas.fill_round_rect(
        x + 4.0,
        y + 8.0,
        3.0,
        (h - 16.0).max(8.0),
        1.5,
        accent.with_alpha(alpha),
    );
    canvas.draw_text(
        "Freefall",
        x + 14.0,
        y + 10.0,
        w - 28.0,
        16.0,
        TypeStyle::Caption,
        palette::INK2.resolve(dark).with_alpha(alpha),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    canvas.draw_text_custom(
        text,
        x + 14.0,
        y + 30.0,
        w - 28.0,
        (h - 38.0).max(16.0),
        12.5,
        400,
        false,
        palette::INK.resolve(dark).with_alpha(alpha),
        AlignH::Left,
        AlignV::Top,
        true,
    );
}

fn paint_answer_card(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    text: &str,
    accent: Rgba,
    alpha: f32,
    dark: bool,
) {
    let (sc, sw) = surface_stroke(dark);
    canvas.floating_surface(
        x,
        y,
        w,
        h,
        radius::BUBBLE,
        surface_fill(dark).with_alpha(alpha),
        sc.with_alpha(alpha),
        sw,
    );
    canvas.fill_circle(x + 18.0, y + 19.0, 5.0, accent.with_alpha(alpha));
    canvas.draw_text(
        "Freefall",
        x + 28.0,
        y + 10.0,
        120.0,
        18.0,
        TypeStyle::Caption,
        palette::INK2.resolve(dark).with_alpha(alpha),
        AlignH::Left,
        AlignV::Center,
        false,
    );

    // Copy & Close pills
    let ink = palette::INK.resolve(dark);
    let ink2 = palette::INK2.resolve(dark);
    canvas.fill_round_rect(x + w - 84.0, y + 9.0, 48.0, 22.0, 11.0, ink.with_alpha(0.07 * alpha));
    canvas.draw_text(
        "Copy",
        x + w - 84.0,
        y + 9.0,
        48.0,
        22.0,
        TypeStyle::Caption,
        ink2.with_alpha(alpha),
        AlignH::Center,
        AlignV::Center,
        false,
    );
    canvas.fill_round_rect(x + w - 32.0, y + 9.0, 22.0, 22.0, 11.0, ink.with_alpha(0.07 * alpha));
    canvas.draw_text(
        "×",
        x + w - 32.0,
        y + 9.0,
        22.0,
        22.0,
        TypeStyle::Label,
        ink2.with_alpha(alpha),
        AlignH::Center,
        AlignV::Center,
        false,
    );

    let mut cy = y + 38.0;
    let max_y = y + h - 12.0;
    let ink_a = ink.with_alpha(alpha);
    for block in AnswerBlock::parse(text) {
        if cy >= max_y {
            break;
        }
        match block {
            AnswerBlock::Heading(level, t) => {
                let sz = if level == 1 { 15.0 } else { 13.5 };
                let bh = paint_inline(canvas, &t, x + 14.0, cy, w - 28.0, sz, 600, ink_a, sz * 1.38);
                cy += bh + 8.0;
            }
            AnswerBlock::Paragraph(t) => {
                let bh = paint_inline(canvas, &t, x + 14.0, cy, w - 28.0, 13.0, 400, ink_a, 18.0);
                cy += bh + 8.0;
            }
            AnswerBlock::Bullet(t) => {
                canvas.fill_circle(x + 17.0, cy + 7.0, 2.5, accent.with_alpha(alpha));
                let bh = paint_inline(canvas, &t, x + 26.0, cy, w - 40.0, 13.0, 400, ink_a, 18.0);
                cy += bh + 7.0;
            }
            AnswerBlock::Numbered(n, t) => {
                canvas.fill_circle(x + 22.0, cy + 9.0, 9.0, accent.with_alpha(alpha));
                canvas.draw_text_custom(
                    &n.to_string(),
                    x + 13.0,
                    cy,
                    18.0,
                    18.0,
                    11.0,
                    700,
                    false,
                    Rgba::WHITE.with_alpha(alpha),
                    AlignH::Center,
                    AlignV::Center,
                    false,
                );
                let bh = paint_inline(canvas, &t, x + 36.0, cy, w - 50.0, 13.0, 400, ink_a, 18.0);
                cy += bh.max(18.0) + 7.0;
            }
            AnswerBlock::Code(t) => {
                let (_, bh) = canvas.ctx.measure_text(&t, 11.0, 400, true, w - 44.0);
                let ch = bh + 16.0;
                canvas.fill_round_rect(
                    x + 14.0,
                    cy,
                    w - 28.0,
                    ch,
                    6.0,
                    palette::SURFACE_SUNKEN.resolve(dark).with_alpha(alpha),
                );
                canvas.draw_text(
                    &t,
                    x + 22.0,
                    cy + 8.0,
                    w - 44.0,
                    bh + 2.0,
                    TypeStyle::Mono,
                    ink.with_alpha(alpha),
                    AlignH::Left,
                    AlignV::Top,
                    true,
                );
                cy += ch + 8.0;
            }
            AnswerBlock::Rule => {
                canvas.fill_rect(
                    x + 14.0,
                    cy + 3.0,
                    w - 28.0,
                    1.0,
                    palette::HAIRLINE.resolve(dark).with_alpha(alpha),
                );
                cy += 8.0;
            }
        }
    }
}

// ------------------------------------------------------------------ inline markdown

#[derive(Debug, Clone)]
struct InlineToken {
    text: String,
    bold: bool,
    code: bool,
    space_after: bool,
}

/// Split inline markdown (`**bold**`, `*italic*`, `` `code` ``) into styled words.
/// Unknown or unmatched markers stay as plain text, like the macOS `AttributedString` path.
fn inline_tokens(input: &str) -> Vec<InlineToken> {
    let chars: Vec<char> = input.chars().collect();
    let mut spans: Vec<(String, bool, bool)> = Vec::new();
    let mut buf = String::new();
    let mut bold = false;
    let mut italic = false;
    let mut code = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if code {
            if c == '`' {
                spans.push((std::mem::take(&mut buf), bold, true));
                code = false;
            } else {
                buf.push(c);
            }
            i += 1;
        } else if c == '`' {
            if !buf.is_empty() {
                spans.push((std::mem::take(&mut buf), bold || italic, false));
            }
            code = true;
            i += 1;
        } else if c == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            if !buf.is_empty() {
                spans.push((std::mem::take(&mut buf), bold || italic, false));
            }
            bold = !bold;
            i += 2;
        } else if c == '*' {
            if !buf.is_empty() {
                spans.push((std::mem::take(&mut buf), bold || italic, false));
            }
            italic = !italic;
            i += 1;
        } else {
            buf.push(c);
            i += 1;
        }
    }
    if !buf.is_empty() {
        spans.push((buf, bold || italic, code));
    }
    let mut tokens = Vec::new();
    for (text, is_bold, is_code) in spans {
        let mut word = String::new();
        for c in text.chars() {
            if c == ' ' || c == '\t' || c == '\n' {
                if !word.is_empty() {
                    tokens.push(InlineToken {
                        text: std::mem::take(&mut word),
                        bold: is_bold,
                        code: is_code,
                        space_after: true,
                    });
                } else if let Some(last) = tokens.last_mut() {
                    last.space_after = true;
                }
            } else {
                word.push(c);
            }
        }
        if !word.is_empty() {
            tokens.push(InlineToken {
                text: word,
                bold: is_bold,
                code: is_code,
                space_after: false,
            });
        }
    }
    tokens
}

/// Visible text with inline markdown markers removed.
pub fn strip_inline_markdown(input: &str) -> String {
    let mut out = String::new();
    for tok in inline_tokens(input) {
        out.push_str(&tok.text);
        if tok.space_after {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

/// Draw wrapped text with **bold** and `code` styling. Returns the height used.
fn paint_inline(
    canvas: &Canvas,
    input: &str,
    x: f32,
    y: f32,
    max_w: f32,
    size: f32,
    base_weight: u32,
    color: Rgba,
    line_h: f32,
) -> f32 {
    let tokens = inline_tokens(input);
    if tokens.is_empty() {
        return line_h;
    }
    let mut cx = x;
    let mut line = 0u32;
    let mut line_has = false;
    for tok in &tokens {
        let sz = if tok.code { size * 0.94 } else { size };
        let weight = if tok.bold { 700 } else { base_weight };
        let (ww, _) = canvas.ctx.measure_text(&tok.text, sz, weight, tok.code, 10000.0);
        if line_has && cx + ww > x + max_w + 0.5 {
            line += 1;
            cx = x;
            line_has = false;
        }
        let ty = y + line as f32 * line_h;
        canvas.draw_text_custom(
            &tok.text,
            cx,
            ty,
            ww + 4.0,
            line_h + 2.0,
            sz,
            weight,
            tok.code,
            color,
            AlignH::Left,
            AlignV::Top,
            false,
        );
        cx += ww;
        line_has = true;
        if tok.space_after {
            let (sw, _) = canvas.ctx.measure_text(" ", sz, weight, tok.code, 10000.0);
            cx += sw.max(2.0);
        }
    }
    (line + 1) as f32 * line_h
}

/// Height of the answer card, measured block by block so the card fits its text.
fn answer_card_height(text: &str, card_w: f32, measure: impl Fn(&str, f32, f32) -> (f32, f32)) -> f64 {
    let mut h = 38.0f32;
    for block in AnswerBlock::parse(text) {
        h += match block {
            AnswerBlock::Heading(level, t) => {
                let sz = if level == 1 { 15.0 } else { 13.5 };
                let plain = strip_inline_markdown(&t);
                measure(&plain, sz, card_w - 28.0).1.max(sz * 1.38) + 8.0
            }
            AnswerBlock::Paragraph(t) => {
                let plain = strip_inline_markdown(&t);
                measure(&plain, 13.0, card_w - 28.0).1.max(18.0) + 8.0
            }
            AnswerBlock::Bullet(t) => {
                let plain = strip_inline_markdown(&t);
                measure(&plain, 13.0, card_w - 40.0).1.max(18.0) + 7.0
            }
            AnswerBlock::Numbered(_, t) => {
                let plain = strip_inline_markdown(&t);
                measure(&plain, 13.0, card_w - 50.0).1.max(18.0) + 7.0
            }
            AnswerBlock::Code(t) => measure(&t, 11.0, card_w - 44.0).1.max(14.0) + 16.0 + 8.0,
            AnswerBlock::Rule => 8.0,
        };
    }
    h += 12.0;
    (h as f64).clamp(80.0, metrics::ANSWER_MAX_HEIGHT)
}
