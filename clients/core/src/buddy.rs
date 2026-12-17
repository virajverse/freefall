//! Companion (Drop) state machine, quadratic Bezier arc flight math,
//! breathing pulse, trail, click ripple, error shake, speech bubble, and
//! confirmation countdown.
//!
//! 1:1 port of `Flight.swift` and `BuddyModel.swift`.

use crate::draw_geometry::{Pt, polyline_point};

pub mod buddy_constants {
    pub const SIZE: f64 = 28.0;
    pub const TIP_TO_CENTER: [f64; 2] = [13.0, 13.0];
    pub const REST_OFFSET: [f64; 2] = [24.0, 20.0];
    pub const BREATH_PERIOD: f64 = 3.6;
    pub const TRAIL_SAMPLES: usize = 12;
    pub const TRAIL_STEP: f64 = 0.022;
    pub const MAX_TILT: f64 = 40.0;
    pub const PILL_GAP: f64 = 22.0;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuddySpeed {
    Slow,
    Normal,
    Fast,
}

impl BuddySpeed {
    pub fn from_str(s: &str) -> Self {
        match s {
            "slow" => Self::Slow,
            "fast" => Self::Fast,
            _ => Self::Normal,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Slow => "slow",
            Self::Normal => "normal",
            Self::Fast => "fast",
        }
    }
    pub fn factor(self) -> f64 {
        match self {
            Self::Slow => 0.65,
            Self::Normal => 1.0,
            Self::Fast => 1.6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuddyState {
    Idle,
    Listening,
    Thinking,
    Working,
    Waiting,
    Paused,
    Error,
    Done,
}

impl BuddyState {
    pub fn from_label(label: &str) -> Self {
        match label {
            "Listening" => Self::Listening,
            "Thinking" => Self::Thinking,
            "Working" => Self::Working,
            "Paused" => Self::Paused,
            "Waiting for you" => Self::Waiting,
            _ => Self::Idle,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Idle => "",
            Self::Listening => "Listening",
            Self::Thinking => "Thinking",
            Self::Working => "Working",
            Self::Waiting => "Waiting for you",
            Self::Paused => "Paused",
            Self::Error => "Error",
            Self::Done => "Done",
        }
    }

    pub fn uses_canopy(self) -> bool {
        !matches!(self, Self::Waiting | Self::Paused | Self::Error)
    }

    pub fn busy(self) -> bool {
        matches!(self, Self::Thinking | Self::Working | Self::Waiting)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flight {
    pub start: Pt,
    pub control: Pt,
    pub end: Pt,
    pub duration: f64,
    pub start_time: f64,
}

impl Flight {
    pub fn plan(s: Pt, t: Pt, at: f64, speed: BuddySpeed) -> Self {
        let dx = t[0] - s[0];
        let dy = t[1] - s[1];
        let d = dx.hypot(dy).max(0.001);
        let mid = [(s[0] + t[0]) / 2.0, (s[1] + t[1]) / 2.0];
        let (mut nx, mut ny) = (-dy / d, dx / d);
        if ny > 0.0 || (ny == 0.0 && nx > 0.0) {
            nx = -nx;
            ny = -ny;
        }
        let lift = (d * 0.22).min(110.0);
        let control = [mid[0] + nx * lift, mid[1] + ny * lift];
        let duration = (d / 900.0).clamp(0.55, 1.2) / speed.factor();
        Self {
            start: s,
            control,
            end: t,
            duration,
            start_time: at,
        }
    }

    pub fn ease_in_out_cubic(u: f64) -> f64 {
        if u < 0.5 {
            4.0 * u * u * u
        } else {
            1.0 - (-2.0 * u + 2.0).powi(3) / 2.0
        }
    }

    pub fn progress(&self, at: f64) -> f64 {
        if self.duration <= 0.0 {
            1.0
        } else {
            ((at - self.start_time) / self.duration).clamp(0.0, 1.0)
        }
    }

    pub fn finished(&self, at: f64) -> bool {
        at >= self.start_time + self.duration
    }

    pub fn point(&self, e: f64) -> Pt {
        let a = (1.0 - e) * (1.0 - e);
        let b = 2.0 * (1.0 - e) * e;
        let c = e * e;
        [
            a * self.start[0] + b * self.control[0] + c * self.end[0],
            a * self.start[1] + b * self.control[1] + c * self.end[1],
        ]
    }

    pub fn tangent(&self, e: f64) -> Pt {
        [
            2.0 * (1.0 - e) * (self.control[0] - self.start[0]) + 2.0 * e * (self.end[0] - self.control[0]),
            2.0 * (1.0 - e) * (self.control[1] - self.start[1]) + 2.0 * e * (self.end[1] - self.control[1]),
        ]
    }

    pub fn pose(&self, at: f64) -> (Pt, f64, f64) {
        let u = self.progress(at);
        let e = Self::ease_in_out_cubic(u);
        let tan = self.tangent(e);
        let mut angle = tan[1].atan2(tan[0]) * 180.0 / std::f64::consts::PI + 135.0;
        while angle > 180.0 {
            angle -= 360.0;
        }
        while angle < -180.0 {
            angle += 360.0;
        }
        let w = (std::f64::consts::PI * u).sin();
        let tilt = (angle * w).clamp(-buddy_constants::MAX_TILT, buddy_constants::MAX_TILT);
        (self.point(e), tilt, 1.0 + 0.12 * w)
    }

    pub fn trail(&self, at: f64) -> Vec<(Pt, f64, f64)> {
        if self.finished(at) {
            return Vec::new();
        }
        let n = buddy_constants::TRAIL_SAMPLES;
        let mut out = Vec::with_capacity(n);
        for i in 1..=n {
            let t = at - i as f64 * buddy_constants::TRAIL_STEP;
            if t <= self.start_time {
                break;
            }
            let k = (i - 1) as f64 / (n - 1) as f64;
            let pt = self.point(Self::ease_in_out_cubic(self.progress(t)));
            out.push((pt, 7.0 - 6.0 * k, 0.45 * (1.0 - k)));
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrailDot {
    pub point: Pt,
    pub size: f64,
    pub alpha: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pose {
    pub tip: Pt,
    pub tilt: f64,
    pub scale: f64,
    pub breath: f64,
    pub trail: Vec<TrailDot>,
    pub shake: f64,
    pub time: f64,
}

impl Default for Pose {
    fn default() -> Self {
        Self {
            tip: [0.0, 0.0],
            tilt: 0.0,
            scale: 1.0,
            breath: 0.0,
            trail: Vec::new(),
            shake: 0.0,
            time: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BubbleStyle {
    Transcript,
    Say,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bubble {
    pub text: String,
    pub style: BubbleStyle,
    pub start: f64,
}

impl Bubble {
    pub fn visible_chars(&self, at: f64) -> usize {
        let len = self.text.chars().count();
        if self.style != BubbleStyle::Say || len == 0 {
            return len;
        }
        let per = (0.9 / len as f64).min(0.022);
        (((at - self.start) / per).max(0.0) as usize).min(len)
    }

    pub fn expired(&self, at: f64) -> bool {
        if self.style != BubbleStyle::Say {
            return false;
        }
        let len = self.text.chars().count();
        let typed = (0.022 * len as f64).min(0.9);
        let words = self.text.split_whitespace().count() as f64;
        at > self.start + typed + 3.0 + 0.04 * words + 0.40
    }

    pub fn opacity(&self, at: f64) -> f64 {
        if self.style != BubbleStyle::Say {
            return 1.0;
        }
        let len = self.text.chars().count();
        let typed = (0.022 * len as f64).min(0.9);
        let words = self.text.split_whitespace().count() as f64;
        let fade_start = self.start + typed + 3.0 + 0.04 * words;
        if at < fade_start {
            1.0
        } else {
            (1.0 - (at - fade_start) / 0.40).max(0.0)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfirmState {
    pub id: String,
    pub summary: String,
    pub total: f64,
    pub start: f64,
    pub paused_for: f64,
    pub hover_start: Option<f64>,
}

impl ConfirmState {
    pub fn remaining(&self, at: f64) -> f64 {
        let paused = self.paused_for + self.hover_start.map(|h| at - h).unwrap_or(0.0);
        (self.total - (at - self.start - paused)).max(0.0)
    }
}

pub fn fit_notice(text: &str, limit: usize) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= limit {
        return joined;
    }
    let prefix: String = joined.chars().take(limit).collect();
    let cut = prefix.rfind(' ').map(|idx| &prefix[..idx]).unwrap_or(&prefix);
    format!("{}…", cut.trim_end_matches(['.', ',', ';', ':']))
}

/// Pure, testable state machine of the Drop companion.
#[derive(Debug, Clone)]
pub struct BuddyModel {
    pub state: BuddyState,
    pub label_text: String,
    pub pose: Pose,
    pub bubble: Option<Bubble>,
    pub confirm: Option<ConfirmState>,
    pub mic_level: f64,
    pub visible: bool,
    pub follow_pointer: bool,
    pub speed: BuddySpeed,
    pub reduce_motion: bool,
    pub burst_start: Option<f64>,
    pub ripple: Option<(Pt, f64)>,
    pub hold_until: Option<f64>,
    pub previewing: bool,

    flight: Option<Flight>,
    flight_ripples: bool,
    trace_path: Option<(Vec<Pt>, f64, f64)>,
    velocity: Pt,
    last_advance: f64,
    last_state_change: f64,
    error_start: Option<f64>,
    state_reset: Option<f64>,
    raw_level: f64,
}

impl BuddyModel {
    pub const APPROVE_SETTLE: f64 = 0.5;
    pub const GUIDE_INK_SECONDS: f64 = 6.0;

    pub fn new(initial_pointer: Pt) -> Self {
        let mut m = Self {
            state: BuddyState::Idle,
            label_text: String::new(),
            pose: Pose::default(),
            bubble: None,
            confirm: None,
            mic_level: 0.0,
            visible: true,
            follow_pointer: true,
            speed: BuddySpeed::Normal,
            reduce_motion: false,
            burst_start: None,
            ripple: None,
            hold_until: None,
            previewing: false,
            flight: None,
            flight_ripples: true,
            trace_path: None,
            velocity: [0.0, 0.0],
            last_advance: 0.0,
            last_state_change: 0.0,
            error_start: None,
            state_reset: None,
            raw_level: 0.0,
        };
        m.pose.tip = [
            initial_pointer[0] + buddy_constants::REST_OFFSET[0],
            initial_pointer[1] + buddy_constants::REST_OFFSET[1],
        ];
        m
    }

    pub fn set_label(&mut self, label: &str, detail: Option<&str>, now: f64) {
        let s = BuddyState::from_label(label);
        let text = if s == BuddyState::Working {
            detail.unwrap_or(label).chars().take(28).collect()
        } else if s == BuddyState::Idle {
            String::new()
        } else {
            label.to_string()
        };
        self.set_state(s, Some(text), now);
    }

    /// Returns any pending confirm id that was auto-denied when leaving `Waiting`.
    pub fn set_state(&mut self, s: BuddyState, text: Option<String>, now: f64) -> Option<String> {
        let changed = s != self.state;
        self.state = s;
        self.label_text = text.unwrap_or_else(|| s.word().to_string());
        if changed {
            self.last_state_change = now;
        }
        self.error_start = (s == BuddyState::Error).then_some(now);
        if s == BuddyState::Done {
            self.burst_start = Some(now);
        }
        self.state_reset = matches!(s, BuddyState::Error | BuddyState::Done).then_some(now + 4.0);
        if s != BuddyState::Waiting
            && let Some(c) = self.confirm.take()
        {
            self.cancel_preview(None, now);
            return Some(c.id);
        }
        None
    }

    pub fn show_error(&mut self, text: &str, now: f64) {
        self.set_state(BuddyState::Error, Some(fit_notice(text, 40)), now);
    }

    pub fn say(&mut self, text: &str, now: f64) {
        if !text.is_empty() {
            self.bubble = Some(Bubble {
                text: text.to_string(),
                style: BubbleStyle::Say,
                start: now,
            });
        }
    }

    pub fn transcript(&mut self, text: &str, now: f64) {
        self.bubble = Some(Bubble {
            text: text.to_string(),
            style: BubbleStyle::Transcript,
            start: now,
        });
    }

    pub fn request_confirm(&mut self, id: String, summary: String, countdown_s: f64, now: f64) {
        self.confirm = Some(ConfirmState {
            id,
            summary,
            total: countdown_s.max(1.0),
            start: now,
            paused_for: 0.0,
            hover_start: None,
        });
        self.set_state(BuddyState::Waiting, Some("Waiting for you".into()), now);
    }

    pub fn approval_refusal(since_shown: f64, injected: Option<&str>) -> Option<String> {
        if since_shown < Self::APPROVE_SETTLE {
            return Some(format!("it came less than {} s after the pill appeared", Self::APPROVE_SETTLE));
        }
        injected.map(str::to_string)
    }

    /// Answer a pending confirmation. Returns `Some((confirm_id, approved))` if answered.
    pub fn answer_confirm(
        &mut self,
        approved: bool,
        injected_reason: Option<&str>,
        pointer: Option<Pt>,
        now: f64,
    ) -> Option<(String, bool)> {
        let c = self.confirm.as_ref()?.clone();
        if approved && Self::approval_refusal(now - c.start, injected_reason).is_some() {
            return None;
        }
        self.confirm = None;
        if !approved {
            self.cancel_preview(pointer, now);
        }
        let next = if approved { BuddyState::Working } else { BuddyState::Idle };
        self.set_state(next, None, now);
        Some((c.id, approved))
    }

    pub fn hover_confirm(&mut self, inside: bool, now: f64) {
        let Some(c) = self.confirm.as_mut() else {
            return;
        };
        if inside && c.hover_start.is_none() {
            c.hover_start = Some(now);
        } else if !inside && let Some(h) = c.hover_start.take() {
            c.paused_for += now - h;
        }
    }

    pub fn set_mic_level(&mut self, level: f64) {
        self.raw_level = level.clamp(0.0, 1.0);
    }

    pub fn fly(&mut self, target: Pt, now: f64) {
        self.hold_until = None;
        self.previewing = false;
        self.flight_ripples = true;
        if self.reduce_motion {
            self.pose.tip = target;
            self.flight = None;
            return;
        }
        self.flight = Some(Flight::plan(self.pose.tip, target, now, self.speed));
    }

    pub fn point(&mut self, target: Pt, hold_s: f64, now: f64) {
        self.fly(target, now);
        let dur = self.flight.map(|f| f.duration).unwrap_or(0.0);
        self.hold_until = Some(now + hold_s + dur);
    }

    pub fn preview(&mut self, target: Pt, now: f64) {
        self.fly(target, now);
        self.flight_ripples = false;
        self.previewing = true;
    }

    pub fn cancel_preview(&mut self, pointer: Option<Pt>, now: f64) {
        if !self.previewing {
            return;
        }
        self.previewing = false;
        self.hold_until = None;
        let ptr = pointer.unwrap_or(self.pose.tip);
        let home = [
            ptr[0] + buddy_constants::REST_OFFSET[0],
            ptr[1] + buddy_constants::REST_OFFSET[1],
        ];
        self.pose.trail.clear();
        self.pose.tilt = 0.0;
        self.pose.scale = 1.0;
        if self.reduce_motion {
            self.pose.tip = home;
            self.flight = None;
        } else {
            self.flight = Some(Flight::plan(self.pose.tip, home, now, self.speed));
        }
        self.flight_ripples = false;
    }

    pub fn trace(&mut self, points: Vec<Pt>, duration: f64, now: f64) -> f64 {
        let Some(&first) = points.first() else {
            return 0.0;
        };
        if self.reduce_motion {
            return 0.0;
        }
        self.fly(first, now);
        let begin = self.flight.map(|f| f.start_time + f.duration).unwrap_or(now) + 0.05;
        self.trace_path = Some((points, begin, duration));
        self.hold_until = Some(begin + duration + 1.5);
        begin - now
    }

    pub fn clear_trace(&mut self) {
        self.hold_until = None;
        self.trace_path = None;
    }

    /// Advance 1 frame. Returns `Some(confirm_id)` if a confirmation timed out.
    pub fn advance(&mut self, pointer: Pt, now: f64) -> Option<String> {
        let dt = if self.last_advance == 0.0 {
            1.0 / 60.0
        } else {
            (now - self.last_advance).clamp(0.0, 0.05)
        };
        self.last_advance = now;

        let mut p = self.pose.clone();
        p.time = now;

        let tau = if self.raw_level > self.mic_level { 0.04 } else { 0.18 };
        let lv = self.mic_level + (self.raw_level - self.mic_level) * (1.0 - (-dt / tau).exp());
        if (lv - self.mic_level).abs() > 0.002 {
            self.mic_level = lv;
        }

        if let Some((ref pts, start, dur)) = self.trace_path
            && now >= start
            && self.flight.is_none_or(|f| f.finished(now))
        {
            self.flight = None;
            let done = now >= start + dur;
            p.tip = if done {
                *pts.last().unwrap_or(&p.tip)
            } else {
                polyline_point(pts, (now - start) / dur.max(0.01)).unwrap_or(p.tip)
            };
            p.trail.clear();
            p.tilt = 0.0;
            p.scale = 1.0;
            if done {
                self.trace_path = None;
            }
        } else if let Some(f) = self.flight {
            let (pt, tilt, scale) = f.pose(now);
            p.tip = pt;
            p.tilt = tilt;
            p.scale = scale;
            p.trail = f
                .trail(now)
                .into_iter()
                .map(|(point, size, alpha)| TrailDot { point, size, alpha })
                .collect();
            if f.finished(now) {
                self.flight = None;
                p.trail.clear();
                p.tilt = 0.0;
                p.scale = 1.0;
                if self.flight_ripples {
                    self.ripple = Some((f.end, now));
                }
            }
        } else if self.follow_pointer
            && !matches!(self.state, BuddyState::Working | BuddyState::Waiting)
            && !self.hold_until.is_some_and(|h| now < h)
        {
            let target = [
                pointer[0] + buddy_constants::REST_OFFSET[0],
                pointer[1] + buddy_constants::REST_OFFSET[1],
            ];
            let k: f64 = 120.0;
            let damp = 2.0 * k.sqrt() * 0.72;
            let ax = k * (target[0] - p.tip[0]) - damp * self.velocity[0];
            let ay = k * (target[1] - p.tip[1]) - damp * self.velocity[1];
            self.velocity[0] += ax * dt;
            self.velocity[1] += ay * dt;
            p.tip[0] += self.velocity[0] * dt;
            p.tip[1] += self.velocity[1] * dt;
            p.trail.clear();
        }

        if !self.reduce_motion && self.flight.is_none() && now - self.last_state_change > 2.0 {
            let phase = (now - self.last_state_change - 2.0) / buddy_constants::BREATH_PERIOD;
            p.breath = (1.0 - (2.0 * std::f64::consts::PI * phase).cos()) / 2.0;
        } else {
            p.breath = 0.0;
        }

        if let Some(es) = self.error_start
            && now - es < 0.4
            && !self.reduce_motion
        {
            let u = (now - es) / 0.4;
            p.shake = 6.0 * (u * 3.0 * 2.0 * std::f64::consts::PI).sin() * (1.0 - u);
        } else {
            p.shake = 0.0;
        }

        if let Some(r) = self.state_reset
            && now > r
        {
            self.state_reset = None;
            self.set_state(BuddyState::Idle, Some(String::new()), now);
        }
        if let Some(ref b) = self.bubble
            && b.expired(now)
        {
            self.bubble = None;
        }
        let mut timed_out = None;
        if let Some(ref c) = self.confirm
            && c.remaining(now) <= 0.0
            && let Some((id, _)) = self.answer_confirm(false, None, Some(pointer), now)
        {
            timed_out = Some(id);
        }
        if let Some(h) = self.hold_until
            && now >= h
        {
            self.hold_until = None;
            self.velocity = [0.0, 0.0];
        }
        if let Some((_, rt)) = self.ripple
            && now - rt > 0.6
        {
            self.ripple = None;
        }
        if let Some(bt) = self.burst_start
            && now - bt > 0.7
        {
            self.burst_start = None;
        }
        self.pose = p;
        timed_out
    }
}
