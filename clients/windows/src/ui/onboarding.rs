//! Multi-step Onboarding Wizard window:
//! Step 1: What gets shared (Whole screen vs Private app)
//! Step 2: Windows permissions & hooks
//! Step 3: Model & API key / Custom provider setup
//! Step 4: Voice & shortcuts
//! Step 5: Try Freefall (Practice stage)
//!
//! 1:1 port of `app/Sources/FreefallApp/OnboardingView.swift`.

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, RegisterClassW, SW_SHOW, SetForegroundWindow,
    SetWindowDisplayAffinity, ShowWindow, WINDOW_DISPLAY_AFFINITY, WINDOW_EX_STYLE, WM_DESTROY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW, WS_CAPTION, WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
};
use windows::core::w;

use super::app_picker::list_shareable_apps;
use super::audio_win::has_microphone;
use super::components::{HitList, paint_drop_mark, paint_primary_button, paint_secondary_button};
use super::d2d::{
    AlignH, AlignV, Canvas, LayeredSurface, apply_window_icon, style_window_frame, window_outer_size, with_d2d,
    work_area,
};
use super::dpapi_keys::KeyStore;
use super::onboarding_agent::paint_agent_step;
use super::onboarding_art::{paint_permissions_art, paint_practice_stage, paint_share_art};
use super::onboarding_style::paint_choice_card;
use super::onboarding_voice::{VoiceStepView, paint_voice_step};
use super::speech_model::{SpeechModelStatus, run_speech_model_action, speech_model_status};
use super::state::{CaptureScopeMode, active_theme_mode};
use super::theme::{TypeStyle, palette, resolve_dark};

#[derive(Debug, Clone, PartialEq, Eq)]
enum ObHit {
    Tab(usize),
    Back,
    Next,
    ShareScreen,
    SharePrivate,
    CyclePrivateApp,
    SelectModel(String),
    ToggleVoice,
    TestVoice,
    RunPractice,
    OpenSettingsKeys,
    OpenSettingsVoice,
    UseSpeechModel(String),
    InstallSpeechModel(String),
}

pub struct OnboardingCallbacks {
    pub on_select_scope: Box<dyn FnMut(CaptureScopeMode, String)>,
    pub on_select_provider: Box<dyn FnMut(String)>,
    pub on_toggle_voice: Box<dyn FnMut()>,
    pub on_select_stt: Box<dyn FnMut(String)>,
    pub on_open_key_settings: Box<dyn FnMut()>,
    pub on_open_voice_settings: Box<dyn FnMut()>,
    pub on_step: Box<dyn FnMut(usize)>,
    pub on_finish: Box<dyn FnMut()>,
}

struct ObState {
    hwnd: HWND,
    step: usize,
    capture_mode: CaptureScopeMode,
    private_app: String,
    provider: String,
    voice_on: bool,
    stt: String,
    tts_engine: String,
    tts_voice: String,
    tts_rate: String,
    tts_server_url: String,
    talk_hotkey: String,
    open_hotkey: String,
    practice_step: usize,
    speech_status: SpeechModelStatus,
    /// (name, spec, signed_in) probed once on open.
    cli_status: Vec<(String, String, bool)>,
    cli_checked: bool,
    hovered: Option<ObHit>,
    hits: HitList<ObHit>,
    cb: Option<OnboardingCallbacks>,
}

thread_local! {
    static OB: RefCell<Option<ObState>> = const { RefCell::new(None) };
}

pub fn open_onboarding(
    capture_mode: CaptureScopeMode,
    private_app: String,
    provider: String,
    voice_on: bool,
    stt: String,
    tts_engine: String,
    tts_voice: String,
    tts_rate: String,
    tts_server_url: String,
    talk_hotkey: String,
    open_hotkey: String,
    initial_step: usize,
    cb: OnboardingCallbacks,
) {
    let existing_hwnd = OB.with(|cell| {
        if let Some(ref mut st) = *cell.borrow_mut() {
            st.capture_mode = capture_mode.clone();
            st.private_app = private_app.clone();
            st.provider = provider.clone();
            st.voice_on = voice_on;
            st.stt = stt.clone();
            st.tts_engine = tts_engine.clone();
            st.tts_voice = tts_voice.clone();
            st.tts_rate = tts_rate.clone();
            st.tts_server_url = tts_server_url.clone();
            st.talk_hotkey = talk_hotkey.clone();
            st.open_hotkey = open_hotkey.clone();
            Some(st.hwnd)
        } else {
            None
        }
    });
    if let Some(hwnd) = existing_hwnd {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        return;
    }
    OB.with(|cell| unsafe {
        let class = w!("FreefallOnboarding");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(ob_wndproc),
            lpszClassName: class,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE;
        let ex = WINDOW_EX_STYLE(0);
        let (w, h) = window_outer_size(720, 640, style, ex);
        let wa = work_area();
        let px = wa.left + ((wa.right - wa.left) - w).max(0) / 2;
        let py = wa.top + ((wa.bottom - wa.top) - h).max(0) / 2;
        if let Ok(hwnd) = CreateWindowExW(
            ex,
            class,
            w!("Welcome to Freefall"),
            style,
            px,
            py,
            w,
            h,
            None,
            None,
            None,
            None,
        ) {
            style_window_frame(hwnd, resolve_dark(active_theme_mode()));
            apply_window_icon(hwnd);
            let _ = SetWindowDisplayAffinity(hwnd, WINDOW_DISPLAY_AFFINITY(0x0000_0011));
            *cell.borrow_mut() = Some(ObState {
                hwnd,
                step: initial_step.min(4),
                capture_mode,
                private_app,
                provider,
                voice_on,
                stt,
                tts_engine,
                tts_voice,
                tts_rate,
                tts_server_url,
                talk_hotkey,
                open_hotkey,
                practice_step: 0,
                speech_status: super::session_bridge::find_python_for_brain()
                    .map(|py| speech_model_status(Some(&py)))
                    .unwrap_or_default(),
                cli_status: Vec::new(),
                cli_checked: false,
                hovered: None,
                hits: HitList::default(),
                cb: Some(cb),
            });
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
    });
}

pub fn refresh_onboarding(
    capture_mode: CaptureScopeMode,
    private_app: String,
    provider: String,
    voice_on: bool,
    stt: String,
    tts_engine: String,
    tts_voice: String,
    tts_rate: String,
    tts_server_url: String,
    talk_hotkey: String,
    open_hotkey: String,
) {
    let hwnd = OB.with(|cell| {
        if let Some(ref mut st) = *cell.borrow_mut() {
            st.capture_mode = capture_mode;
            st.private_app = private_app;
            st.provider = provider;
            st.voice_on = voice_on;
            st.stt = stt;
            st.tts_engine = tts_engine;
            st.tts_voice = tts_voice;
            st.tts_rate = tts_rate;
            st.tts_server_url = tts_server_url;
            st.talk_hotkey = talk_hotkey;
            st.open_hotkey = open_hotkey;
            Some(st.hwnd)
        } else {
            None
        }
    });
    if let Some(hwnd) = hwnd {
        style_window_frame(hwnd, resolve_dark(active_theme_mode()));
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

fn paint_ob(canvas: &Canvas, w: f32, h: f32, dark: bool) {
    canvas.fill_rect(0.0, 0.0, w, h, palette::SURFACE.resolve(dark));
    OB.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(ref mut st) = *borrow else {
            return;
        };
        st.hits.clear();
        let pad = 24.0;

        // Top bar
        paint_drop_mark(canvas, pad, 18.0, 20.0, dark);
        canvas.draw_text("Freefall", pad + 28.0, 16.0, 120.0, 24.0, TypeStyle::Title, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);

        // 5 step dots / tabs
        let labels = ["1. Privacy", "2. Permissions", "3. Model", "4. Voice", "5. Try it"];
        let tab_w = 90.0;
        let start_x = w - pad - labels.len() as f32 * tab_w;
        for (i, lbl) in labels.iter().enumerate() {
            let tx = start_x + i as f32 * tab_w;
            let active = i == st.step;
            if active {
                canvas.fill_round_rect(tx, 16.0, tab_w - 4.0, 24.0, 12.0, palette::CANOPY_SOFT.resolve(dark));
            }
            let c = if active { palette::CANOPY.resolve(dark) } else { palette::INK3.resolve(dark) };
            canvas.draw_text(lbl, tx, 16.0, tab_w - 4.0, 24.0, TypeStyle::Caption, c, AlignH::Center, AlignV::Center, false);
            st.hits.push(tx, 16.0, tab_w - 4.0, 24.0, ObHit::Tab(i));
        }

        let (title, subtitle) = match st.step {
            0 => ("What Freefall sees", "Pick whole screen or Private mode for one app only."),
            1 => ("Windows permissions", "Windows capture, UI Automation and safety hooks are built in."),
            2 => ("Pick your AI model", "Use a cloud key, custom OpenAI-compatible URL, Ollama, or Demo."),
            3 => ("Voice & shortcuts", "Talk hands-free or open Freefall from any app."),
            _ => ("Try a quick practice", "See how Freefall plans and highlights before touching anything."),
        };

        canvas.draw_text(title, pad, 54.0, w - pad * 2.0, 30.0, TypeStyle::Display, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
        canvas.draw_text(subtitle, pad, 86.0, w - pad * 2.0, 20.0, TypeStyle::Body, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);

        let body_y = 118.0;
        let body_w = w - pad * 2.0;
        match st.step {
            0 => {
                paint_share_art(canvas, pad, body_y, body_w, 168.0, st.capture_mode == CaptureScopeMode::App, &st.private_app);
                paint_choice_card(canvas, pad, body_y + 184.0, body_w, 54.0, "Whole screen", "Best when you want Freefall to help across apps", st.capture_mode == CaptureScopeMode::Screen, dark);
                st.hits.push(pad, body_y + 184.0, body_w, 54.0, ObHit::ShareScreen);
                let psub = if st.private_app.is_empty() {
                    "Click to choose one app (Notepad, Chrome, etc.)".into()
                } else {
                    format!("Locked to: {} (click to cycle)", st.private_app)
                };
                paint_choice_card(canvas, pad, body_y + 246.0, body_w, 54.0, "Private mode: one app", &psub, st.capture_mode == CaptureScopeMode::App, dark);
                st.hits.push(pad, body_y + 246.0, body_w, 54.0, if st.capture_mode == CaptureScopeMode::App { ObHit::CyclePrivateApp } else { ObHit::SharePrivate });
            }
            1 => {
                paint_permissions_art(canvas, pad, body_y, body_w, 260.0, has_microphone(), dark);
                canvas.draw_text(
                    "Note: Pressing Esc twice always stops everything. Elevated (Administrator) windows ignore non-admin UI hooks on Windows.",
                    pad,
                    body_y + 276.0,
                    body_w,
                    44.0,
                    TypeStyle::Callout,
                    palette::INK2.resolve(dark),
                    AlignH::Left,
                    AlignV::Top,
                    true,
                );
            }
            2 => {
                if !st.cli_checked {
                    st.cli_status = super::chatgpt_plan::probe_agent_clis()
                        .into_iter()
                        .map(|a| {
                            let signed = matches!(a.status, super::chatgpt_plan::AgentSignIn::SignedIn(_));
                            (a.name.to_string(), a.spec.to_string(), signed)
                        })
                        .collect();
                    st.cli_checked = true;
                }
                let keys = KeyStore::default_store();
                paint_agent_step(
                    canvas,
                    pad,
                    body_y,
                    body_w,
                    &st.provider,
                    |v| keys.has(v),
                    dark,
                    &mut st.hits,
                    |s| ObHit::SelectModel(s.to_string()),
                );
                // Accounts already signed in on this PC (Codex / Claude / Antigravity).
                let cy = body_y + 338.0;
                canvas.fill_round_rect(pad, cy, body_w, 26.0 + st.cli_status.len() as f32 * 22.0, 10.0, palette::SURFACE_SUNKEN.resolve(dark));
                canvas.draw_text(
                    "Signed in on this PC",
                    pad + 12.0,
                    cy + 4.0,
                    180.0,
                    18.0,
                    TypeStyle::Caption,
                    palette::INK2.resolve(dark),
                    AlignH::Left,
                    AlignV::Center,
                    false,
                );
                for (i, (name, spec, signed)) in st.cli_status.iter().enumerate() {
                    let ry = cy + 24.0 + i as f32 * 22.0;
                    let line = if name == "Antigravity" {
                        format!("{name} · {} · not a Freefall model option", if *signed { "detected" } else { "not signed in" })
                    } else {
                        format!("{name} · {}", if *signed { "Signed in" } else { "Not signed in" })
                    };
                    canvas.draw_text(
                        &line,
                        pad + 12.0,
                        ry,
                        body_w - 140.0,
                        20.0,
                        TypeStyle::Caption,
                        if *signed { palette::LANDED.resolve(dark) } else { palette::INK3.resolve(dark) },
                        AlignH::Left,
                        AlignV::Center,
                        false,
                    );
                    if *signed && name != "Antigravity" {
                        let (btn, act) = if name.starts_with("ChatGPT") {
                            ("Use ChatGPT", ObHit::SelectModel("chatgpt:gpt-5.4".into()))
                        } else if name.starts_with("Claude") {
                            ("Anthropic key…", ObHit::OpenSettingsKeys)
                        } else {
                            ("Gemini key…", ObHit::OpenSettingsKeys)
                        };
                        let _ = spec;
                        canvas.draw_text(
                            btn,
                            pad + body_w - 126.0,
                            ry,
                            116.0,
                            20.0,
                            TypeStyle::Caption,
                            palette::CANOPY.resolve(dark),
                            AlignH::Right,
                            AlignV::Center,
                            false,
                        );
                        st.hits.push(pad + body_w - 128.0, ry, 120.0, 20.0, act);
                    }
                }
                let btn_y = body_y + 266.0;
                paint_secondary_button(
                    canvas,
                    pad,
                    btn_y,
                    268.0,
                    30.0,
                    "API Keys, Custom Model & Base URL…",
                    st.hovered == Some(ObHit::OpenSettingsKeys),
                    dark,
                );
                st.hits.push(pad, btn_y, 268.0, 30.0, ObHit::OpenSettingsKeys);
                canvas.draw_text(
                    "Encrypted locally via Windows DPAPI. Custom endpoints work on all OpenAI-compatible servers.",
                    pad,
                    btn_y + 38.0,
                    body_w,
                    22.0,
                    TypeStyle::Caption,
                    palette::INK3.resolve(dark),
                    AlignH::Left,
                    AlignV::Center,
                    false,
                );
            }
            3 => {
                let keys = KeyStore::default_store();
                let local_models: Vec<(String, String, bool, bool)> = [
                    ("parakeet:v3", "Parakeet · 670 MB · recommended"),
                    ("canary:180m-flash", "Canary · 580 MB · EN/FR/DE/ES"),
                    ("whisper:small", "Whisper Small · 250 MB · 99 languages"),
                    ("whisper:turbo", "Whisper Turbo · 1.1 GB"),
                ]
                .into_iter()
                .map(|(spec, label)| {
                    (
                        spec.to_string(),
                        label.to_string(),
                        st.speech_status.is_ready(spec),
                        st.stt == spec,
                    )
                })
                .collect();
                let stt_vendor = st.stt.split(':').next().unwrap_or("");
                let stt_ready = match stt_vendor {
                    "groq" | "gemini" | "openai" | "openai-compatible" | "deepgram" => keys.has(stt_vendor),
                    "google-free" | "viraj" | "whisper-local" => true,
                    _ => false,
                };
                paint_voice_step(
                    canvas,
                    pad,
                    body_y,
                    body_w,
                    VoiceStepView {
                        has_mic: has_microphone(),
                        voice_on: st.voice_on,
                        stt_spec: &st.stt,
                        stt_ready,
                        tts_engine: &st.tts_engine,
                        tts_voice: &st.tts_voice,
                        talk_hotkey: &st.talk_hotkey,
                        open_hotkey: &st.open_hotkey,
                        test_hovered: st.hovered == Some(ObHit::TestVoice),
                        dark,
                        local_models: &local_models,
                        toggle_voice: ObHit::ToggleVoice,
                        test_voice: ObHit::TestVoice,
                        use_model: &|s| ObHit::UseSpeechModel(s.to_string()),
                        install_model: &|s| ObHit::InstallSpeechModel(s.to_string()),
                    },
                    &mut st.hits,
                );
                paint_secondary_button(
                    canvas,
                    pad,
                    body_y + 416.0,
                    268.0,
                    30.0,
                    "Customize Voice, Whisper & Edge-TTS…",
                    st.hovered == Some(ObHit::OpenSettingsVoice),
                    dark,
                );
                st.hits.push(pad, body_y + 416.0, 268.0, 30.0, ObHit::OpenSettingsVoice);
            }
            _ => {
                paint_practice_stage(canvas, pad, body_y, body_w, 236.0, st.practice_step, dark);
                let btn_lbl = if st.practice_step == 0 { "Show me" } else { "Run again" };
                paint_secondary_button(canvas, pad, body_y + 252.0, 124.0, 30.0, btn_lbl, st.hovered == Some(ObHit::RunPractice), dark);
                st.hits.push(pad, body_y + 252.0, 124.0, 30.0, ObHit::RunPractice);
                canvas.draw_text(
                    "You can run real tasks cleanly from the tray icon or Command Box shortcut anytime.",
                    pad + 136.0,
                    body_y + 252.0,
                    body_w - 136.0,
                    30.0,
                    TypeStyle::Callout,
                    palette::INK2.resolve(dark),
                    AlignH::Left,
                    AlignV::Center,
                    false,
                );
            }
        }

        // Bottom nav bar (generous clearance >= 54px below body content)
        let fy = h - 56.0;
        canvas.fill_rect(0.0, fy, w, 1.0, palette::HAIRLINE.resolve(dark));
        if st.step > 0 {
            paint_secondary_button(canvas, pad, fy + 14.0, 92.0, 28.0, "Back", st.hovered == Some(ObHit::Back), dark);
            st.hits.push(pad, fy + 14.0, 92.0, 28.0, ObHit::Back);
        }
        let next_lbl = if st.step >= 4 { "Start Freefall" } else { "Continue" };
        paint_primary_button(canvas, w - pad - 128.0, fy + 14.0, 128.0, 28.0, next_lbl, st.hovered == Some(ObHit::Next), dark);
        st.hits.push(w - pad - 128.0, fy + 14.0, 128.0, 28.0, ObHit::Next);
    });
}

extern "system" fn ob_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let changed = OB.with(|c| {
                if let Some(ref mut st) = *c.borrow_mut() {
                    let h = st.hits.hit(x, y);
                    if h != st.hovered {
                        st.hovered = h;
                        return true;
                    }
                }
                false
            });
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            if vk == 0x0D {
                let mut cb = None;
                let mut close_now = false;
                let mut new_step: Option<usize> = None;
                OB.with(|c| {
                    if let Some(ref mut st) = *c.borrow_mut() {
                        let blocked = st.step == 0
                            && st.capture_mode == CaptureScopeMode::App
                            && st.private_app.trim().is_empty();
                        if blocked {
                        } else if st.step >= 4 {
                            cb = st.cb.take();
                            close_now = true;
                        } else {
                            st.step += 1;
                            new_step = Some(st.step);
                            cb = st.cb.take();
                        }
                    }
                });
                if let Some(mut cbs) = cb {
                    if let Some(s) = new_step {
                        (cbs.on_step)(s);
                    } else {
                        (cbs.on_finish)();
                    }
                    OB.with(|c| {
                        if let Some(ref mut st) = *c.borrow_mut() {
                            st.cb = Some(cbs);
                        }
                    });
                }
                if close_now {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                } else {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                return LRESULT(0);
            } else if vk == 0x1B {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = OB.with(|c| c.borrow().as_ref().and_then(|s| s.hits.hit(x, y)));
            if let Some(h) = hit {
                enum ObEffect {
                    None,
                    Finish,
                    Step(usize),
                    Scope(CaptureScopeMode, String),
                    Provider(String),
                    ToggleVoice,
                    SelectStt(String),
                    OpenKeys,
                    OpenVoice,
                }
                let (effect, cb) = OB.with(|c| {
                    let mut eff = ObEffect::None;
                    let mut taken_cb = None;
                    if let Some(ref mut st) = *c.borrow_mut() {
                        match h {
                            // The wizard moves forward in order only; already visited
                            // steps can be revisited, later ones cannot be skipped.
                            ObHit::Tab(i) => {
                                if i < st.step {
                                    st.step = i;
                                    eff = ObEffect::Step(st.step);
                                }
                            }
                            ObHit::Back => {
                                if st.step > 0 {
                                    st.step -= 1;
                                    eff = ObEffect::Step(st.step);
                                }
                            }
                            ObHit::Next => {
                                let blocked = st.step == 0
                                    && st.capture_mode == CaptureScopeMode::App
                                    && st.private_app.trim().is_empty();
                                if blocked {
                                } else if st.step >= 4 {
                                    eff = ObEffect::Finish;
                                } else {
                                    st.step += 1;
                                    eff = ObEffect::Step(st.step);
                                }
                            }
                            ObHit::ShareScreen => {
                                st.capture_mode = CaptureScopeMode::Screen;
                                eff = ObEffect::Scope(st.capture_mode, st.private_app.clone());
                            }
                            ObHit::SharePrivate | ObHit::CyclePrivateApp => {
                                st.capture_mode = CaptureScopeMode::App;
                                let apps = list_shareable_apps();
                                if !apps.is_empty() {
                                    let idx = apps
                                        .iter()
                                        .position(|a| a.exe_name.eq_ignore_ascii_case(&st.private_app))
                                        .map(|i| (i + 1) % apps.len())
                                        .unwrap_or(0);
                                    st.private_app = apps[idx].exe_name.clone();
                                }
                                eff = ObEffect::Scope(st.capture_mode, st.private_app.clone());
                            }
                            ObHit::SelectModel(p) => {
                                st.provider = p.clone();
                                eff = ObEffect::Provider(p);
                            }
                            ObHit::ToggleVoice => {
                                st.voice_on = !st.voice_on;
                                eff = ObEffect::ToggleVoice;
                            }
                            ObHit::TestVoice => {
                                super::tts_win::test_speak(
                                    "Hello from Freefall! Whisper speech-to-text and Edge neural voices are ready.",
                                    &st.tts_engine,
                                    &st.tts_voice,
                                    &st.tts_rate,
                                    &st.tts_server_url,
                                    |_| {},
                                );
                            }
                            ObHit::RunPractice => st.practice_step = (st.practice_step + 1) % 3,
                            ObHit::UseSpeechModel(spec) => {
                                st.stt = spec.clone();
                                eff = ObEffect::SelectStt(spec);
                            }
                            ObHit::InstallSpeechModel(spec) => {
                                if let Some(py) = super::session_bridge::find_python_for_brain() {
                                    let act = if st.speech_status.is_ready(&spec) { "remove" } else { "install" };
                                    let _ = run_speech_model_action(&py, act, &spec);
                                    st.speech_status = speech_model_status(Some(&py));
                                }
                            }
                            ObHit::OpenSettingsKeys => eff = ObEffect::OpenKeys,
                            ObHit::OpenSettingsVoice => eff = ObEffect::OpenVoice,
                        }
                        if !matches!(eff, ObEffect::None) {
                            taken_cb = st.cb.take();
                        }
                    }
                    (eff, taken_cb)
                });
                let mut close_now = false;
                if let Some(mut cbs) = cb {
                    match effect {
                        ObEffect::Finish => {
                            (cbs.on_finish)();
                            close_now = true;
                        }
                        ObEffect::Step(s) => (cbs.on_step)(s),
                        ObEffect::Scope(cm, pa) => (cbs.on_select_scope)(cm, pa),
                        ObEffect::Provider(p) => (cbs.on_select_provider)(p),
                        ObEffect::ToggleVoice => (cbs.on_toggle_voice)(),
                        ObEffect::SelectStt(spec) => (cbs.on_select_stt)(spec),
                        ObEffect::OpenKeys => (cbs.on_open_key_settings)(),
                        ObEffect::OpenVoice => (cbs.on_open_voice_settings)(),
                        ObEffect::None => {}
                    }
                    OB.with(|c| {
                        if let Some(ref mut st) = *c.borrow_mut() {
                            st.cb = Some(cbs);
                        }
                    });
                }
                if close_now {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    return LRESULT(0);
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                let _ = with_d2d(|ctx| {
                    let surf = LayeredSurface::new(ctx, w, h)?;
                    let dark = resolve_dark(active_theme_mode());
                    surf.paint_to_hdc(hdc, |canvas| paint_ob(canvas, w as f32, h as f32, dark))
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            OB.with(|c| {
                *c.borrow_mut() = None;
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
