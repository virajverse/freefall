//! Pure geometry for drawings (`docs/draw.md`): frame-pixel to global-point
//! placement, curved arrows, Catmull-Rom spline smoothing, polyline walking,
//! and smart card placement.
//!
//! 1:1 port of `app/Sources/FreefallCore/DrawGeometry.swift`.

use crate::draw::{DrawShape, DrawSpec};
use crate::plan::Mapping;

/// `[x, y, w, h]` rectangle helper in global points.
pub type Rect = [f64; 4];
pub type Pt = [f64; 2];

pub fn rect_mid_x(r: Rect) -> f64 {
    r[0] + r[2] / 2.0
}
pub fn rect_mid_y(r: Rect) -> f64 {
    r[1] + r[3] / 2.0
}
pub fn rect_max_x(r: Rect) -> f64 {
    r[0] + r[2]
}
pub fn rect_max_y(r: Rect) -> f64 {
    r[1] + r[3]
}
pub fn rect_inset(r: Rect, dx: f64, dy: f64) -> Rect {
    [r[0] + dx, r[1] + dy, (r[2] - 2.0 * dx).max(0.0), (r[3] - 2.0 * dy).max(0.0)]
}
pub fn rect_contains(r: Rect, p: Pt) -> bool {
    p[0] >= r[0] && p[0] <= r[0] + r[2] && p[1] >= r[1] && p[1] <= r[1] + r[3]
}
pub fn rect_intersects(a: Rect, b: Rect) -> bool {
    a[0] <= b[0] + b[2] && b[0] <= a[0] + a[2] && a[1] <= b[1] + b[3] && b[1] <= a[1] + a[3]
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrawPlacement {
    pub rect: Rect,
    pub points: Vec<Pt>,
    pub anchor: Pt,
}

impl DrawPlacement {
    pub fn new(rect: Rect, points: Vec<Pt>, anchor: Option<Pt>) -> Self {
        let a = anchor.unwrap_or([rect_mid_x(rect), rect_max_y(rect)]);
        Self {
            rect,
            points,
            anchor: a,
        }
    }

    pub fn offset(&self, dx: f64, dy: f64) -> Self {
        Self {
            rect: [self.rect[0] + dx, self.rect[1] + dy, self.rect[2], self.rect[3]],
            points: self.points.iter().map(|p| [p[0] + dx, p[1] + dy]).collect(),
            anchor: [self.anchor[0] + dx, self.anchor[1] + dy],
        }
    }
}

pub fn bounding(pts: &[Pt]) -> Rect {
    let Some(&first) = pts.first() else {
        return [0.0; 4];
    };
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (first[0], first[1], first[0], first[1]);
    for &p in &pts[1..] {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    [min_x, min_y, max_x - min_x, max_y - min_y]
}

pub fn place(
    spec: &DrawSpec,
    mapping: Option<&Mapping>,
    element: Option<Rect>,
    bounds: Option<Rect>,
) -> Option<DrawPlacement> {
    if let Some(el) = element {
        return place_on_element(spec, el, bounds);
    }
    let n = &spec.nums;
    if spec.shape == DrawShape::Answer && n.is_empty() {
        return None; // client picks placement near pointer / corner
    }
    let m = mapping?;
    let sx = m.region[2] / m.frame[0].max(1) as f64;
    let sy = m.region[3] / m.frame[1].max(1) as f64;
    let g = |x: i32, y: i32| -> Option<Pt> {
        let px = x.clamp(0, m.frame[0].saturating_sub(1) as i32) as i64;
        let py = y.clamp(0, m.frame[1].saturating_sub(1) as i32) as i64;
        m.to_global(px, py).ok().map(|(gx, gy)| [gx, gy])
    };
    match spec.shape {
        DrawShape::Box | DrawShape::Highlight | DrawShape::Ellipse | DrawShape::Erase => {
            if n.len() != 4 {
                return None;
            }
            let a = g(n[0], n[1])?;
            let r = [a[0] - sx / 2.0, a[1] - sy / 2.0, n[2] as f64 * sx, n[3] as f64 * sy];
            Some(DrawPlacement::new(r, Vec::new(), None))
        }
        DrawShape::Circle => {
            if n.len() != 3 {
                return None;
            }
            let c = g(n[0], n[1])?;
            let r = n[2] as f64 * sx;
            Some(DrawPlacement::new(
                [c[0] - r, c[1] - r, 2.0 * r, 2.0 * r],
                Vec::new(),
                None,
            ))
        }
        DrawShape::Line | DrawShape::Arrow => {
            if n.len() != 4 {
                return None;
            }
            let a = g(n[0], n[1])?;
            let b = g(n[2], n[3])?;
            Some(DrawPlacement::new(bounding(&[a, b]), vec![a, b], Some(a)))
        }
        DrawShape::Stroke => {
            let mut pts = Vec::with_capacity(n.len() / 2);
            for chunk in n.chunks_exact(2) {
                pts.push(g(chunk[0], chunk[1])?);
            }
            Some(DrawPlacement::new(bounding(&pts), pts, None))
        }
        DrawShape::Pen | DrawShape::Marker => {
            if n.len() < 4 {
                return None;
            }
            let (mut x, mut y) = (n[0], n[1]);
            let mut pts = vec![g(x, y)?];
            for chunk in n[2..].chunks_exact(2) {
                x += chunk[0];
                y += chunk[1];
                pts.push(g(x, y)?);
            }
            Some(DrawPlacement::new(bounding(&pts), pts, None))
        }
        DrawShape::Step | DrawShape::Label | DrawShape::Card | DrawShape::Text | DrawShape::Answer => {
            if n.len() != 2 {
                return None;
            }
            let p = g(n[0], n[1])?;
            Some(DrawPlacement::new(
                [p[0] - 13.0, p[1] - 13.0, 26.0, 26.0],
                Vec::new(),
                Some(p),
            ))
        }
    }
}

pub fn place_on_element(spec: &DrawSpec, el: Rect, bounds: Option<Rect>) -> Option<DrawPlacement> {
    let cx = rect_mid_x(el);
    let cy = rect_mid_y(el);
    match spec.shape {
        DrawShape::Box | DrawShape::Highlight => Some(DrawPlacement::new(rect_inset(el, -4.0, -4.0), vec![], None)),
        DrawShape::Ellipse => Some(DrawPlacement::new(rect_inset(el, -10.0, -8.0), vec![], None)),
        DrawShape::Circle => {
            let r = el[2].hypot(el[3]) / 2.0 + 4.0;
            Some(DrawPlacement::new([cx - r, cy - r, 2.0 * r, 2.0 * r], vec![], None))
        }
        DrawShape::Arrow => {
            let (a, b) = arrow_to_element(el, bounds, 90.0);
            Some(DrawPlacement::new(bounding(&[a, b]), vec![a, b], Some(a)))
        }
        DrawShape::Step => {
            let p = [el[0] - 4.0, cy];
            Some(DrawPlacement::new(
                [p[0] - 13.0, p[1] - 13.0, 26.0, 26.0],
                vec![],
                Some(p),
            ))
        }
        DrawShape::Label => Some(DrawPlacement::new(el, vec![], Some([cx, rect_max_y(el) + 6.0]))),
        DrawShape::Card | DrawShape::Answer => Some(DrawPlacement::new(el, vec![], Some([rect_max_x(el) + 12.0, el[1]]))),
        _ => None,
    }
}

pub fn arrow_to_element(el: Rect, bounds: Option<Rect>, reach: f64) -> (Pt, Pt) {
    let c = [rect_mid_x(el), rect_mid_y(el)];
    let dirs = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)];
    let mut start = [el[0] - reach, el[1] - reach * 0.6];
    for (dx, dy) in dirs {
        let sx = (if dx < 0.0 { el[0] } else { rect_max_x(el) }) + dx * reach;
        let sy = (if dy < 0.0 { el[1] } else { rect_max_y(el) }) + dy * reach * 0.6;
        let s = [sx, sy];
        if bounds.is_none_or(|b| rect_contains(rect_inset(b, 12.0, 12.0), s)) {
            start = s;
            break;
        }
    }
    let end = edge_point(rect_inset(el, -6.0, -6.0), start, c);
    (start, end)
}

pub fn edge_point(r: Rect, p: Pt, c: Pt) -> Pt {
    let dx = p[0] - c[0];
    let dy = p[1] - c[1];
    if dx == 0.0 && dy == 0.0 {
        return c;
    }
    let tx = if dx == 0.0 { f64::INFINITY } else { (r[2] / 2.0) / dx.abs() };
    let ty = if dy == 0.0 { f64::INFINITY } else { (r[3] / 2.0) / dy.abs() };
    let t = tx.min(ty).min(1.0);
    [c[0] + dx * t, c[1] + dy * t]
}

pub fn arrow_control(a: Pt, b: Pt, straight: bool) -> Option<Pt> {
    if straight {
        return None;
    }
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let d = dx.hypot(dy);
    if d <= 1.0 {
        return None;
    }
    let (mut nx, mut ny) = (-dy / d, dx / d);
    if ny > 0.0 || (ny == 0.0 && nx > 0.0) {
        nx = -nx;
        ny = -ny;
    }
    let bend = (d * 0.2).min(80.0);
    Some([(a[0] + b[0]) / 2.0 + nx * bend, (a[1] + b[1]) / 2.0 + ny * bend])
}

pub fn head_angle(a: Pt, b: Pt, control: Option<Pt>) -> f64 {
    let from = control.unwrap_or(a);
    (b[1] - from[1]).atan2(b[0] - from[0])
}

pub fn head_corners(tip: Pt, angle: f64, size: f64) -> (Pt, Pt) {
    let spread = std::f64::consts::PI / 7.0;
    (
        [tip[0] - (angle - spread).cos() * size, tip[1] - (angle - spread).sin() * size],
        [tip[0] - (angle + spread).cos() * size, tip[1] - (angle + spread).sin() * size],
    )
}

/// Catmull-Rom cubic Bezier segments `(c1, c2, end)` for smoothed polylines.
pub fn smooth_segments(pts: &[Pt]) -> Vec<(Pt, Pt, Pt)> {
    if pts.len() < 2 {
        return Vec::new();
    }
    let n = pts.len();
    let mut out = Vec::with_capacity(n - 1);
    for i in 0..n - 1 {
        let p0 = pts[i.saturating_sub(1)];
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = pts[(i + 2).min(n - 1)];
        let c1 = [p1[0] + (p2[0] - p0[0]) / 6.0, p1[1] + (p2[1] - p0[1]) / 6.0];
        let c2 = [p2[0] - (p3[0] - p1[0]) / 6.0, p2[1] - (p3[1] - p1[1]) / 6.0];
        out.push((c1, c2, p2));
    }
    out
}

pub fn polyline_length(pts: &[Pt]) -> f64 {
    pts.windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum()
}

pub fn polyline_point(pts: &[Pt], fraction: f64) -> Option<Pt> {
    let first = *pts.first()?;
    let total = polyline_length(pts);
    if total <= 0.0 {
        return Some(first);
    }
    let mut left = fraction.clamp(0.0, 1.0) * total;
    for w in pts.windows(2) {
        let d = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        if left <= d {
            let k = if d == 0.0 { 0.0 } else { left / d };
            return Some([w[0][0] + (w[1][0] - w[0][0]) * k, w[0][1] + (w[1][1] - w[0][1]) * k]);
        }
        left -= d;
    }
    pts.last().copied()
}

pub fn polyline_duration(pts: &[Pt], speed: f64) -> f64 {
    (polyline_length(pts) / speed.max(1.0)).clamp(0.2, 6.0)
}

/// Keep a `size` box near `anchor` inside `bounds` (to the right, else left, else below, then clamped).
pub fn place_card(
    size: [f64; 2],
    anchor: Option<Rect>,
    _pointer: Pt,
    bounds: Rect,
    margin: f64,
    top_inset: f64,
) -> Rect {
    let area = [
        bounds[0] + margin,
        bounds[1] + top_inset,
        (bounds[2] - 2.0 * margin).max(size[0]),
        (bounds[3] - top_inset - margin).max(size[1]),
    ];
    let mut r = if let Some(a) = anchor {
        let right = [rect_max_x(a) + 14.0, a[1], size[0], size[1]];
        let left = [a[0] - 14.0 - size[0], a[1], size[0], size[1]];
        let below = [a[0], rect_max_y(a) + 14.0, size[0], size[1]];
        [right, left, below]
            .into_iter()
            .find(|c| rect_contains(area, [c[0], c[1]]) && rect_contains(area, [c[0] + c[2], c[1]]))
            .unwrap_or(right)
    } else {
        [rect_max_x(area) - size[0], area[1], size[0], size[1]]
    };
    r[0] = r[0].clamp(area[0], (rect_max_x(area) - size[0]).max(area[0]));
    r[1] = r[1].clamp(area[1], (rect_max_y(area) - size[1]).max(area[1]));
    r
}
