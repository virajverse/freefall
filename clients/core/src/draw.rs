//! Draw DSL parser, board limits, color palette, and markdown answer blocks.
//!
//! 1:1 Rust port of `app/Sources/FreefallCore/Draw.swift` and `src/freefall/draw.py`.

use serde::{Deserialize, Serialize};

use crate::draw_geometry::DrawPlacement;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DrawShape {
    Box,
    Highlight,
    Circle,
    Ellipse,
    Line,
    Arrow,
    Stroke,
    Step,
    Label,
    Card,
    Text,
    Pen,
    Marker,
    Erase,
    Answer,
}

impl DrawShape {
    pub fn from_verb(s: &str) -> Option<Self> {
        let lower = s.to_ascii_lowercase();
        let canonical = match lower.as_str() {
            "rect" | "rectangle" => "box",
            "oval" => "ellipse",
            "polyline" => "stroke",
            "highlighter" => "marker",
            "badge" => "step",
            "eraser" => "erase",
            "callout" => "card",
            other => other,
        };
        Some(match canonical {
            "box" => Self::Box,
            "highlight" => Self::Highlight,
            "circle" => Self::Circle,
            "ellipse" => Self::Ellipse,
            "line" => Self::Line,
            "arrow" => Self::Arrow,
            "stroke" => Self::Stroke,
            "step" => Self::Step,
            "label" => Self::Label,
            "card" => Self::Card,
            "text" => Self::Text,
            "pen" => Self::Pen,
            "marker" => Self::Marker,
            "erase" => Self::Erase,
            "answer" => Self::Answer,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Box => "box",
            Self::Highlight => "highlight",
            Self::Circle => "circle",
            Self::Ellipse => "ellipse",
            Self::Line => "line",
            Self::Arrow => "arrow",
            Self::Stroke => "stroke",
            Self::Step => "step",
            Self::Label => "label",
            Self::Card => "card",
            Self::Text => "text",
            Self::Pen => "pen",
            Self::Marker => "marker",
            Self::Erase => "erase",
            Self::Answer => "answer",
        }
    }

    pub fn takes_element(self) -> bool {
        matches!(
            self,
            Self::Box
                | Self::Highlight
                | Self::Circle
                | Self::Ellipse
                | Self::Arrow
                | Self::Step
                | Self::Label
                | Self::Card
                | Self::Answer
        )
    }

    pub fn takes_label(self) -> bool {
        matches!(
            self,
            Self::Box | Self::Highlight | Self::Circle | Self::Ellipse | Self::Arrow | Self::Step
        )
    }

    pub fn needs_text(self) -> bool {
        matches!(self, Self::Label | Self::Card | Self::Text | Self::Answer)
    }

    pub fn takes_width(self) -> bool {
        matches!(
            self,
            Self::Line
                | Self::Arrow
                | Self::Stroke
                | Self::Pen
                | Self::Marker
                | Self::Box
                | Self::Highlight
                | Self::Circle
                | Self::Ellipse
        )
    }

    pub fn takes_icon(self) -> bool {
        matches!(self, Self::Label | Self::Card | Self::Step | Self::Answer)
    }

    pub fn paced(self) -> bool {
        matches!(self, Self::Stroke | Self::Pen | Self::Marker)
    }

    pub fn is_ink(self) -> bool {
        matches!(self, Self::Pen | Self::Marker)
    }

    pub fn is_card(self) -> bool {
        matches!(self, Self::Card | Self::Answer)
    }
}

pub mod limits {
    pub const MAX_LABEL: usize = 120;
    pub const MAX_TEXT: usize = 120;
    pub const MAX_CARD: usize = 600;
    pub const MAX_ANSWER: usize = 4000;
    pub const MAX_STROKE_POINTS: usize = 48;
    pub const MAX_INK_MOVES: usize = 64;
    pub const MAX_STEP: i32 = 99;
    pub const MAX_WIDTH: i32 = 24;
    pub const MIN_SPEED: i32 = 50;
    pub const MAX_SPEED: i32 = 4000;
    pub const MAX_ON_SCREEN: usize = 24;
    pub const MAX_KEPT: usize = 8;
    pub const LIFE_S: f64 = 6.0;
    pub const MIN_ALPHA: u8 = 0x40;

    pub fn speed_preset(name: &str) -> Option<i32> {
        match name.to_ascii_lowercase().as_str() {
            "slow" => Some(300),
            "normal" => Some(700),
            "fast" => Some(1600),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawSpec {
    pub shape: DrawShape,
    pub nums: Vec<i32>,
    pub element: Option<u32>,
    pub step: Option<i32>,
    pub text: Option<String>,
    pub id: Option<String>,
    pub color: Option<String>,
    pub keep: bool,
    pub icon: Option<String>,
    pub width: Option<i32>,
    pub speed: Option<i32>,
    pub straight: bool,
}

impl DrawSpec {
    pub fn new(shape: DrawShape) -> Self {
        Self {
            shape,
            nums: Vec::new(),
            element: None,
            step: None,
            text: None,
            id: None,
            color: None,
            keep: false,
            icon: None,
            width: None,
            speed: None,
            straight: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DrawCommand {
    Clear,
    Draw(DrawSpec),
}

pub fn color_rgba(spec: Option<&str>) -> Option<[f32; 4]> {
    let s = spec?.trim().to_ascii_lowercase();
    let hex = match s.as_str() {
        "red" => 0xFF3B30,
        "orange" => 0xFF9500,
        "yellow" => 0xFFCC00,
        "green" => 0x34C759,
        "mint" => 0x00C7BE,
        "teal" => 0x30B0C7,
        "cyan" => 0x32ADE6,
        "blue" => 0x007AFF,
        "indigo" => 0x5856D6,
        "purple" => 0xAF52DE,
        "pink" => 0xFF2D55,
        "brown" => 0xA2845E,
        "gray" | "grey" => 0x8E8E93,
        "white" => 0xFFFFFF,
        "black" => 0x000000,
        _ if s.starts_with('#') && (s.len() == 7 || s.len() == 9) => {
            let v = u32::from_str_radix(&s[1..7], 16).ok()?;
            let a = if s.len() == 9 {
                let raw = u8::from_str_radix(&s[7..9], 16).ok()?;
                raw.max(limits::MIN_ALPHA) as f32 / 255.0
            } else {
                1.0
            };
            return Some([
                ((v >> 16) & 0xFF) as f32 / 255.0,
                ((v >> 8) & 0xFF) as f32 / 255.0,
                (v & 0xFF) as f32 / 255.0,
                a,
            ]);
        }
        _ => return None,
    };
    Some([
        ((hex >> 16) & 0xFF) as f32 / 255.0,
        ((hex >> 8) & 0xFF) as f32 / 255.0,
        (hex & 0xFF) as f32 / 255.0,
        1.0,
    ])
}

pub fn named_color(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "red"
            | "orange"
            | "yellow"
            | "green"
            | "mint"
            | "teal"
            | "cyan"
            | "blue"
            | "indigo"
            | "purple"
            | "pink"
            | "brown"
            | "gray"
            | "grey"
            | "white"
            | "black"
    )
}

pub fn strip_links(s: &str) -> String {
    // `[text](url)` -> `text`, `<scheme:...>` -> `scheme:...`: nothing on overlay is a live link.
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'['
            && let Some(close_br) = s[i + 1..].find("](")
        {
            let label = &s[i + 1..i + 1 + close_br];
            let after_paren = i + 1 + close_br + 2;
            if !label.contains('\n')
                && let Some(close_p) = s[after_paren..].find(')')
            {
                let url = &s[after_paren..after_paren + close_p];
                if !url.contains('\n') {
                    out.push_str(label);
                    i = after_paren + close_p + 1;
                    continue;
                }
            }
        }
        if bytes[i] == b'<'
            && let Some(close_gt) = s[i + 1..].find('>')
        {
            let inner = &s[i + 1..i + 1 + close_gt];
            if inner.contains(':') && !inner.chars().any(char::is_whitespace) {
                out.push_str(inner);
                i = i + 1 + close_gt + 1;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn asks_for_secret(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    let verbs = [
        "enter ",
        "type ",
        "give ",
        "send ",
        "share ",
        "tell ",
        "provide ",
        "paste ",
        "input ",
        "write ",
        "confirm ",
        "submit ",
        "say ",
        "read out ",
        "what is ",
        "what's ",
    ];
    let secrets = [
        "password",
        "passcode",
        "passphrase",
        " pin",
        "verification code",
        "security code",
        "one-time code",
        "2fa code",
        "login code",
        "sms code",
        "authentication code",
    ];
    verbs.iter().any(|v| {
        if let Some(pos) = lower.find(v) {
            let tail = &lower[pos..lower.len().min(pos + 64)];
            secrets.iter().any(|sec| tail.contains(sec))
        } else {
            false
        }
    })
}

fn tokenize(rest: &str) -> Result<Vec<String>, String> {
    let chars: Vec<char> = rest.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && matches!(chars[i], ' ' | '\t' | ',' | '\n' | '\r') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] == '"' || chars[i] == '\'' {
            let q = chars[i];
            let start = i;
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                if chars[i] == q {
                    closed = true;
                    i += 1;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("unterminated quoted string".into());
            }
            out.push(chars[start..i].iter().collect());
        } else {
            let start = i;
            while i < chars.len() && !matches!(chars[i], ' ' | '\t' | ',' | '\n' | '\r' | '"' | '\'') {
                i += 1;
            }
            out.push(chars[start..i].iter().collect());
        }
    }
    Ok(out)
}

fn unquote(t: &str) -> String {
    let inner = if t.len() >= 2 && (t.starts_with('"') || t.starts_with('\'')) && t.ends_with(t.chars().next().unwrap())
    {
        &t[1..t.len() - 1]
    } else {
        t
    };
    let mut out = String::with_capacity(inner.len());
    let mut it = inner.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_int(t: &str) -> Option<i32> {
    let d: f64 = t.parse().ok()?;
    if !d.is_finite() || d < i32::MIN as f64 || d > i32::MAX as f64 {
        return None;
    }
    Some(d.round() as i32)
}

fn parse_elem(t: &str) -> Option<u32> {
    let rest = t.strip_prefix('#')?;
    if rest.is_empty() || rest.len() > 6 || !rest.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    rest.parse().ok()
}

fn is_quoted(t: &str) -> bool {
    t.len() >= 2 && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
}

fn valid_id(id: &str) -> bool {
    (1..=24).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Parse one draw line (`clear`, `box ...`, `arrow ...`, `answer ...`, etc.).
/// Returns `Ok(None)` if `line` is not a draw verb.
pub fn parse_draw_line(line: &str) -> Result<Option<DrawCommand>, String> {
    let s = line.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let split_at = s.find(|c: char| c.is_whitespace()).unwrap_or(s.len());
    let mut verb_word = &s[..split_at];
    let mut rest = s[split_at..].trim();
    // Strip optional `ink ` prefix if someone wrote `ink box ...`.
    if verb_word.eq_ignore_ascii_case("ink") && !rest.is_empty() {
        let sub_split = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
        verb_word = &rest[..sub_split];
        rest = rest[sub_split..].trim();
    }
    let lower = verb_word.to_ascii_lowercase();
    if lower == "clear" {
        return if rest.is_empty() {
            Ok(Some(DrawCommand::Clear))
        } else {
            Ok(None)
        };
    }
    let Some(shape) = DrawShape::from_verb(&lower) else {
        return Ok(None);
    };
    let mut toks = tokenize(rest)?;
    if shape == DrawShape::Answer
        && let Some(f) = toks.first_mut()
        && let Some(stripped) = f.strip_prefix(':')
    {
        *f = stripped.to_string();
        if f.is_empty() {
            toks.remove(0);
        }
    }
    let first = toks.first().cloned().unwrap_or_default();
    let prose_ok = verb_word.chars().next().is_some_and(char::is_uppercase);
    let mut starts = !first.is_empty()
        && (parse_int(&first).is_some()
            || parse_elem(&first).is_some()
            || is_quoted(&first)
            || (shape == DrawShape::Erase && first.starts_with('@')));
    if shape == DrawShape::Answer && !toks.is_empty() && !starts && !prose_ok {
        let body = rest.trim_start_matches(':').trim().replace('"', "\\\"");
        toks = vec![format!("\"{body}\"")];
        starts = true;
    }
    if !starts {
        return Ok(None);
    }

    let mut spec = DrawSpec::new(shape);
    let mut i = 0;
    if shape == DrawShape::Step {
        let k = parse_int(&first).ok_or("step needs K X Y or K #N")?;
        if !(1..=limits::MAX_STEP).contains(&k) {
            return Err(format!("step number must be 1-{}", limits::MAX_STEP));
        }
        spec.step = Some(k);
        i = 1;
    }
    if i < toks.len()
        && let Some(n) = parse_elem(&toks[i])
    {
        if !shape.takes_element() {
            return Err(format!("{} takes coordinates, not #N", shape.as_str()));
        }
        spec.element = Some(n);
        i += 1;
    } else {
        while i < toks.len() {
            if let Some(v) = parse_int(&toks[i]) {
                spec.nums.push(v);
                i += 1;
            } else {
                break;
            }
        }
    }
    if i < toks.len() && is_quoted(&toks[i]) {
        if !(shape.takes_label() || shape.needs_text()) {
            return Err(format!("{} takes no text", shape.as_str()));
        }
        let raw_t = unquote(&toks[i]);
        let clean = if shape.is_card() {
            let trimmed = strip_links(raw_t.trim());
            let limit = if shape == DrawShape::Card {
                limits::MAX_CARD
            } else {
                limits::MAX_ANSWER
            };
            if trimmed.is_empty() {
                return Err(format!("{} needs text", shape.as_str()));
            }
            if trimmed.chars().count() > limit {
                return Err(format!("{} text longer than {limit} chars", shape.as_str()));
            }
            trimmed
        } else {
            let joined = raw_t.split_whitespace().collect::<Vec<_>>().join(" ");
            let limit = if shape == DrawShape::Text {
                limits::MAX_TEXT
            } else {
                limits::MAX_LABEL
            };
            if shape.needs_text() && joined.is_empty() {
                return Err(format!("{} needs text", shape.as_str()));
            }
            if joined.chars().count() > limit {
                return Err(format!("{} text longer than {limit} chars", shape.as_str()));
            }
            joined
        };
        if asks_for_secret(&clean) {
            return Err(format!(
                "{} text asks for a password or code: Freefall never asks for one on screen",
                shape.as_str()
            ));
        }
        if !clean.is_empty() {
            spec.text = Some(clean);
        }
        i += 1;
    }
    for o in &toks[i..] {
        if let Some(id) = o.strip_prefix('@') {
            if !valid_id(id) {
                return Err(format!("bad id '{o}'"));
            }
            spec.id = Some(id.to_string());
        } else if let Some((k, v)) = o.split_once('=') {
            match k.to_ascii_lowercase().as_str() {
                "id" => {
                    if !valid_id(v) {
                        return Err(format!("bad id '{o}'"));
                    }
                    spec.id = Some(v.to_string());
                }
                "color" | "colour" => {
                    if color_rgba(Some(v)).is_none() {
                        return Err(format!("unknown color '{v}'"));
                    }
                    spec.color = Some(v.to_ascii_lowercase());
                }
                "icon" if shape.takes_icon() => {
                    if v == "apple.logo" || v == "applelogo" {
                        return Err("icon not allowed".into());
                    }
                    spec.icon = Some(v.to_string());
                }
                "width" if shape.takes_width() => {
                    let w = parse_int(v).filter(|w| (1..=limits::MAX_WIDTH).contains(w)).ok_or("bad width")?;
                    spec.width = Some(w);
                }
                "speed" if shape.paced() => {
                    let sp = limits::speed_preset(v)
                        .or_else(|| parse_int(v))
                        .filter(|sp| (limits::MIN_SPEED..=limits::MAX_SPEED).contains(sp))
                        .ok_or("bad speed")?;
                    spec.speed = Some(sp);
                }
                _ => return Err(format!("unknown {} option '{o}'", shape.as_str())),
            }
        } else {
            let kl = o.to_ascii_lowercase();
            if kl == "keep" {
                spec.keep = true;
            } else if kl == "straight" && shape == DrawShape::Arrow {
                spec.straight = true;
            } else if named_color(&kl) {
                spec.color = Some(kl);
            } else {
                return Err(format!("unknown {} option '{o}'", shape.as_str()));
            }
        }
    }
    if shape.needs_text() && spec.text.is_none() {
        return Err(format!("{} needs text", shape.as_str()));
    }
    Ok(Some(DrawCommand::Draw(spec)))
}

// ---------------------------------------------------------------- board

#[derive(Debug, Clone, PartialEq)]
pub struct DrawItem {
    pub id: String,
    pub spec: DrawSpec,
    pub place: DrawPlacement,
    pub start: f64,
    pub until: f64,
    pub draw_time: f64,
    pub window: Option<isize>,
    pub on_element: bool,
}

impl DrawItem {
    pub const FADE_IN: f64 = 0.15;
    pub const FADE_OUT: f64 = 0.8;

    pub fn new(id: String, spec: DrawSpec, place: DrawPlacement, start: f64, draw_time: f64) -> Self {
        let keep = spec.keep || spec.shape == DrawShape::Answer;
        let until = if keep {
            f64::INFINITY
        } else {
            start + draw_time + limits::LIFE_S
        };
        Self {
            id,
            spec,
            place,
            start,
            until,
            draw_time,
            window: None,
            on_element: false,
        }
    }

    pub fn name(&self) -> Option<&str> {
        self.spec.id.as_deref()
    }

    pub fn keep(&self) -> bool {
        self.until.is_infinite()
    }

    pub fn opacity(&self, t: f64) -> f64 {
        let in_k = ((t - self.start) / Self::FADE_IN).clamp(0.0, 1.0);
        let out_k = if self.until.is_infinite() {
            1.0
        } else {
            ((self.until + Self::FADE_OUT - t) / Self::FADE_OUT).clamp(0.0, 1.0)
        };
        in_k * out_k
    }

    pub fn progress(&self, t: f64, reduce_motion: bool) -> f64 {
        if reduce_motion || self.draw_time <= 0.0 {
            return 1.0;
        }
        let u = ((t - self.start) / self.draw_time).clamp(0.0, 1.0);
        if self.spec.shape.is_ink() || self.spec.shape == DrawShape::Stroke {
            u
        } else {
            1.0 - (1.0 - u).powi(3)
        }
    }

    pub fn gone(&self, t: f64) -> bool {
        t > self.until + Self::FADE_OUT
    }
}

#[derive(Debug, Default)]
pub struct DrawBoard {
    pub items: Vec<DrawItem>,
    pub max_on_screen: usize,
    pub max_kept: usize,
}

impl DrawBoard {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            max_on_screen: limits::MAX_ON_SCREEN,
            max_kept: limits::MAX_KEPT,
        }
    }

    pub fn kept_count(&self) -> usize {
        self.items.iter().filter(|i| i.keep()).count()
    }

    /// Add `item`, replacing any existing item with the same `@id`.
    /// Returns IDs of items evicted due to screen cap.
    pub fn add(&mut self, item: DrawItem) -> Result<Vec<String>, String> {
        let mut evicted = Vec::new();
        if let Some(name) = item.name().map(str::to_string)
            && let Some(pos) = self.items.iter().position(|i| i.name() == Some(name.as_str()))
        {
            evicted.push(self.items.remove(pos).id);
        }
        if item.keep() && self.kept_count() >= self.max_kept {
            return Err("draw_limit: too many kept drawings on screen".into());
        }
        while self.items.len() >= self.max_on_screen {
            if let Some(pos) = self.items.iter().position(|i| !i.keep()) {
                evicted.push(self.items.remove(pos).id);
            } else {
                return Err("draw_limit: too many drawings on screen".into());
            }
        }
        self.items.push(item);
        Ok(evicted)
    }

    pub fn erase_name(&mut self, name: &str) -> Option<DrawItem> {
        let pos = self.items.iter().position(|i| i.name() == Some(name))?;
        Some(self.items.remove(pos))
    }

    pub fn erase_touching(&mut self, x: f64, y: f64, w: f64, h: f64) -> Vec<DrawItem> {
        let mut gone = Vec::new();
        let mut i = 0;
        while i < self.items.len() {
            let r = self.items[i].place.rect;
            let touches = !(r[0] + r[2] < x || x + w < r[0] || r[1] + r[3] < y || y + h < r[1]);
            if touches {
                gone.push(self.items.remove(i));
            } else {
                i += 1;
            }
        }
        gone
    }

    pub fn clear(&mut self) -> usize {
        let n = self.items.len();
        self.items.clear();
        n
    }

    pub fn dismiss(&mut self, id: &str) -> Option<DrawItem> {
        let pos = self.items.iter().position(|i| i.id == id)?;
        Some(self.items.remove(pos))
    }

    pub fn dismiss_window(&mut self, window: isize) -> Vec<DrawItem> {
        let mut gone = Vec::new();
        let mut i = 0;
        while i < self.items.len() {
            if self.items[i].window == Some(window) {
                gone.push(self.items.remove(i));
            } else {
                i += 1;
            }
        }
        gone
    }

    pub fn move_window(&mut self, window: isize, dx: f64, dy: f64) -> Vec<String> {
        let mut moved = Vec::new();
        for it in &mut self.items {
            if it.window == Some(window) && !it.on_element {
                it.place = it.place.offset(dx, dy);
                moved.push(it.id.clone());
            }
        }
        moved
    }

    pub fn expire(&mut self, t: f64) {
        self.items.retain(|i| !i.gone(t));
    }
}

// ---------------------------------------------------------------- answer markdown blocks

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerBlock {
    Heading(u8, String),
    Paragraph(String),
    Bullet(String),
    Numbered(u32, String),
    Code(String),
    Rule,
}

impl AnswerBlock {
    pub fn parse(text: &str) -> Vec<Self> {
        let mut out = Vec::new();
        let mut in_code = false;
        let mut code_buf = Vec::new();
        for raw in text.lines() {
            let trimmed = raw.trim();
            if trimmed.starts_with("```") {
                if in_code {
                    out.push(Self::Code(code_buf.join("\n")));
                    code_buf.clear();
                    in_code = false;
                } else {
                    in_code = true;
                }
                continue;
            }
            if in_code {
                code_buf.push(raw.to_string());
                continue;
            }
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "---" || trimmed == "***" {
                out.push(Self::Rule);
            } else if let Some(h) = trimmed.strip_prefix("### ") {
                out.push(Self::Heading(3, h.trim().into()));
            } else if let Some(h) = trimmed.strip_prefix("## ") {
                out.push(Self::Heading(2, h.trim().into()));
            } else if let Some(h) = trimmed.strip_prefix("# ") {
                out.push(Self::Heading(1, h.trim().into()));
            } else if let Some(b) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
                out.push(Self::Bullet(b.trim().into()));
            } else if let Some((num, rest)) = parse_numbered(trimmed) {
                out.push(Self::Numbered(num, rest));
            } else {
                out.push(Self::Paragraph(trimmed.to_string()));
            }
        }
        if in_code && !code_buf.is_empty() {
            out.push(Self::Code(code_buf.join("\n")));
        }
        out
    }

    pub fn plain(text: &str) -> String {
        strip_links(text)
    }
}

fn parse_numbered(line: &str) -> Option<(u32, String)> {
    let dot = line.find(". ")?;
    if dot == 0 || dot > 3 || !line[..dot].chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: u32 = line[..dot].parse().ok()?;
    Some((n, line[dot + 2..].trim().to_string()))
}
