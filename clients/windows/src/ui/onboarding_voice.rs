//! Onboarding step: Microphone check, Whisper STT & Edge-TTS summary + shortcut preview.
//!
//! 1:1 port of `app/Sources/FreefallApp/OnboardingVoiceStep.swift` with native STT/TTS controls.

use super::components::{HitList, paint_canopy_switch, paint_keycap, paint_play_icon, paint_secondary_button};
use super::d2d::{AlignH, AlignV, Canvas};
use super::onboarding_style::paint_status_tag;
use super::theme::{TypeStyle, palette, radius};

pub struct VoiceStepView<'a, A: Clone> {
    pub has_mic: bool,
    pub voice_on: bool,
    pub stt_spec: &'a str,
    pub stt_ready: bool,
    pub tts_engine: &'a str,
    pub tts_voice: &'a str,
    pub talk_hotkey: &'a str,
    pub open_hotkey: &'a str,
    pub test_hovered: bool,
    pub dark: bool,
    /// On-device speech models: (spec, label, downloaded, selected).
    pub local_models: &'a [(String, String, bool, bool)],
    pub toggle_voice: A,
    pub test_voice: A,
    pub use_model: &'a dyn Fn(&str) -> A,
    pub install_model: &'a dyn Fn(&str) -> A,
}

pub fn paint_voice_step<A: Clone>(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    v: VoiceStepView<'_, A>,
    hits: &mut HitList<A>,
) {
    let dark = v.dark;

    // Card 1: Mic + Speech-to-Text
    canvas.fill_round_rect(x, y, w, 74.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
    canvas.draw_text(
        "Microphone & Speech-to-Text",
        x + 14.0,
        y + 10.0,
        260.0,
        20.0,
        TypeStyle::Headline,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    let (badge, good) = if !v.has_mic {
        ("No Mic", false)
    } else if v.stt_ready {
        ("Whisper Ready", true)
    } else {
        ("Add STT Key", false)
    };
    paint_status_tag(canvas, x + w - 128.0, y + 10.0, badge, good, dark);
    canvas.draw_text(
        &format!("STT engine: {}", v.stt_spec),
        x + 14.0,
        y + 32.0,
        w - 28.0,
        18.0,
        TypeStyle::Callout,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    canvas.draw_text(
        if !v.has_mic {
            "No microphone detected. You can still type every command."
        } else if v.stt_ready {
            "Hold your talk shortcut from any app for fast multilingual speech-to-text."
        } else {
            "Add a Groq/OpenAI key below, or pick Free Google STT with zero API keys."
        },
        x + 14.0,
        y + 50.0,
        w - 28.0,
        18.0,
        TypeStyle::Caption,
        palette::INK2.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );

    // Card 2: Spoken replies (Edge Neural TTS)
    let y2 = y + 84.0;
    canvas.fill_round_rect(x, y2, w, 72.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
    canvas.draw_text(
        "Spoken replies (Neural TTS)",
        x + 14.0,
        y2 + 8.0,
        320.0,
        18.0,
        TypeStyle::Headline,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    let engine_label = match v.tts_engine {
        "local-server" | "viraj-server" => "Local Server (:5050)",
        "system" => "Windows Offline",
        _ => "Edge-TTS (Free)",
    };
    canvas.draw_text(
        &format!("{engine_label} • Voice: {}", v.tts_voice),
        x + 14.0,
        y2 + 26.0,
        w - 76.0,
        16.0,
        TypeStyle::Caption,
        palette::INK2.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    let sw = paint_canopy_switch(canvas, x + w - 46.0, y2 + 12.0, v.voice_on, dark);
    hits.push(sw[0], sw[1], sw[2], sw[3], v.toggle_voice);

    paint_secondary_button(
        canvas,
        x + 14.0,
        y2 + 44.0,
        112.0,
        24.0,
        "   Test Voice",
        v.test_hovered,
        dark,
    );
    paint_play_icon(canvas, x + 28.0, y2 + 56.0, 4.2, palette::INK.resolve(dark));
    hits.push(x + 14.0, y2 + 44.0, 112.0, 24.0, v.test_voice);
    canvas.draw_text(
        "Hear a live neural voice sample right now",
        x + 136.0,
        y2 + 44.0,
        w - 150.0,
        24.0,
        TypeStyle::Caption,
        palette::INK3.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );

    // Card 3: Shortcuts
    let y3 = y2 + 84.0;
    canvas.fill_round_rect(x, y3, w, 84.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
    canvas.draw_text(
        "Shortcuts",
        x + 14.0,
        y3 + 8.0,
        120.0,
        18.0,
        TypeStyle::Headline,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    canvas.draw_text(
        "Open Freefall",
        x + 14.0,
        y3 + 31.0,
        110.0,
        20.0,
        TypeStyle::Callout,
        palette::INK2.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    paint_keycap(canvas, x + 130.0, y3 + 31.0, v.open_hotkey, false, dark);
    canvas.draw_text(
        "Push to talk",
        x + 14.0,
        y3 + 57.0,
        110.0,
        20.0,
        TypeStyle::Callout,
        palette::INK2.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    paint_keycap(canvas, x + 130.0, y3 + 57.0, v.talk_hotkey, false, dark);

    // Card 4: On-device speech models (download once, then voice stays here).
    let y4 = y3 + 94.0;
    let card_h = 30.0 + v.local_models.len() as f32 * 26.0;
    canvas.fill_round_rect(x, y4, w, card_h, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
    canvas.draw_text(
        "Speech to text on this PC",
        x + 14.0,
        y4 + 6.0,
        260.0,
        18.0,
        TypeStyle::Headline,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    canvas.draw_text(
        "Nothing downloads until you pick a model",
        x + w - 214.0,
        y4 + 6.0,
        200.0,
        18.0,
        TypeStyle::Caption,
        palette::INK3.resolve(dark),
        AlignH::Right,
        AlignV::Center,
        false,
    );
    for (i, (spec, label, ready, selected)) in v.local_models.iter().enumerate() {
        let ry = y4 + 28.0 + i as f32 * 26.0;
        canvas.draw_text(
            label,
            x + 14.0,
            ry,
            w - 150.0,
            24.0,
            TypeStyle::Callout,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        if *ready {
            paint_status_tag(canvas, x + w - 132.0, ry + 2.0, if *selected { "In use" } else { "Ready" }, true, dark);
            if !*selected {
                let hit = (v.use_model)(spec);
                hits.push(x + w - 64.0, ry + 1.0, 54.0, 22.0, hit);
                canvas.draw_text(
                    "Use",
                    x + w - 64.0,
                    ry + 1.0,
                    48.0,
                    22.0,
                    TypeStyle::Callout,
                    palette::CANOPY.resolve(dark),
                    AlignH::Right,
                    AlignV::Center,
                    false,
                );
            }
        } else {
            let hit = (v.install_model)(spec);
            canvas.draw_text(
                "Download",
                x + w - 64.0,
                ry + 1.0,
                54.0,
                22.0,
                TypeStyle::Callout,
                palette::CANOPY.resolve(dark),
                AlignH::Right,
                AlignV::Center,
                false,
            );
            hits.push(x + w - 70.0, ry + 1.0, 60.0, 22.0, hit);
        }
    }
}
