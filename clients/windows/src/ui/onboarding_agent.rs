//! Onboarding step: AI provider/model selection & DPAPI key check.
//!
//! 1:1 port of `app/Sources/FreefallApp/OnboardingAgentStep.swift`, extended with
//! Custom / OpenAI-compatible provider support for Windows.

use super::components::HitList;
use super::d2d::{AlignH, AlignV, Canvas};
use super::onboarding_style::{paint_choice_card, paint_status_tag};
use super::theme::{TypeStyle, palette};

pub const MODEL_CHOICES: &[(&str, &str, &str, &str)] = &[
    (
        "openrouter:google/gemini-3.1-flash-lite",
        "openrouter",
        "OpenRouter",
        "One key for Gemini, Claude, GPT",
    ),
    ("openai:gpt-5.4", "openai", "OpenAI GPT", "Strong planning & reasoning"),
    (
        "anthropic:claude-sonnet-4-6",
        "anthropic",
        "Anthropic Claude",
        "Accurate desktop & tool use",
    ),
    (
        "gemini:gemini-2.5-flash",
        "gemini",
        "Google Gemini",
        "2.5 / 3.8 Flash, Hydrogen + STT & Live",
    ),
    (
        "groq:qwen/qwen3.8-27b",
        "groq",
        "Groq Vision",
        "Ultra-fast Qwen vision + Whisper STT",
    ),
    (
        "ollama:qwen2.5vl",
        "ollama",
        "Local (Ollama)",
        "Offline on your PC — no key",
    ),
    (
        "openai-compatible:gpt-4o",
        "openai-compatible",
        "Custom / Compatible",
        "Custom Base URL & API key",
    ),
    ("fake:demo", "fake", "Demo (Offline)", "Try the UI with no model or key"),
];

pub fn paint_agent_step<A: Clone>(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    selected_provider: &str,
    has_key: impl Fn(&str) -> bool,
    dark: bool,
    hits: &mut HitList<A>,
    make_action: impl Fn(&str) -> A,
) {
    canvas.draw_text(
        "Choose a model or custom provider",
        x,
        y,
        w,
        20.0,
        TypeStyle::Headline,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );

    let sel_vendor = selected_provider
        .split_once(':')
        .map(|(v, _)| v.trim())
        .unwrap_or(selected_provider.trim());

    let gap = 10.0;
    let col_w = (w - gap) / 2.0;
    let card_h = 52.0;
    let row_step = 58.0;
    let start_y = y + 26.0;

    for (i, (spec, vendor, title, sub)) in MODEL_CHOICES.iter().enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let cx = x + col * (col_w + gap);
        let cy = start_y + row * row_step;

        let sel = if selected_provider.is_empty() {
            *vendor == "openrouter"
        } else if *vendor == "openai-compatible" {
            sel_vendor == "openai-compatible" || sel_vendor == "lmstudio" || sel_vendor == "vllm"
        } else {
            selected_provider == *spec || sel_vendor == *vendor
        };

        paint_choice_card(canvas, cx, cy, col_w, card_h, title, sub, sel, dark);

        let needs_key = !matches!(*vendor, "ollama" | "fake");
        if needs_key {
            let ok = has_key(vendor);
            let badge = if *vendor == "openai-compatible" && !ok {
                "Custom URL"
            } else if ok {
                "Key ready"
            } else {
                "Needs key"
            };
            let (tw, _) = canvas.ctx.measure_text(
                badge,
                TypeStyle::Caption.size(),
                TypeStyle::Caption.weight(),
                false,
                120.0,
            );
            let badge_w = tw + 18.0;
            let right_margin = if sel { 32.0 } else { 10.0 };
            paint_status_tag(canvas, cx + col_w - badge_w - right_margin, cy + 7.0, badge, ok, dark);
        }
        hits.push(cx, cy, col_w, card_h, make_action(spec));
    }
}
