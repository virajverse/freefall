//! Floating Command Box popover (`PopoverWindow`): width 360 px.
//!
//! 1:1 port of `app/Sources/FreefallApp/PopoverView.swift`:
//! - Header: DropMark + "Freefall" + live connection badge + Settings gear + Hide (×) button
//! - Auto-hides to background (keeping the cursor Drop overlay & tray running) when clicking outside, pressing Esc, or clicking ×
//! - Brain note / Model offer banners (when relevant)
//! - Ask input field + Mic toggle button + "Hold [shortcut] to talk" + Instant hint
//! - Live toggle + `Dry-run | Background | Drive | Guide` segmented bar + Private app picker
//! - Answer card (Copy / Insert / Dismiss), `Now` active task & steps + Stop, `Recent` runs + See all
//! - Footer: History | Settings | Quit

use std::cell::RefCell;

use freefall_protocol::Mode;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FONT_CHARSET, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, FONT_QUALITY, HBRUSH, HFONT, InvalidateRect, PAINTSTRUCT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, ES_AUTOHSCROLL, GWLP_WNDPROC, GetClientRect, GetWindowTextW, HMENU, KillTimer,
    RegisterClassW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow, SetTimer,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WINDOW_DISPLAY_AFFINITY,
    WM_ACTIVATE, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT,
    WM_SETFONT, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::w;

use super::app_picker::list_shareable_apps;
use super::components::{
    HitList, paint_canopy_switch, paint_close_icon, paint_drop_mark, paint_gear_icon, paint_keycap, paint_mic_icon,
    paint_mode_segments, paint_primary_button, paint_secondary_button, paint_step_glyph,
};
use super::d2d::{
    AlignH, AlignV, Canvas, LayeredSurface, apply_window_icon, rgba_to_colorref, set_edit_cue_banner,
    style_window_frame, with_d2d, work_area,
};
use super::state::{AppState, CaptureScopeMode, StepStatus};
use super::theme::{Rgba, TypeStyle, palette, radius, resolve_dark};
use super::view_state::{ConnectionStatus, ModelOffer, format_duration, format_elapsed, mode_note, status_badge};

pub const POPOVER_WIDTH: i32 = 360;
const EDIT_ID: usize = 5001;
const EN_CHANGE: u32 = 0x0300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopoverAction {
    OpenSettings,
    HidePopover,
    OpenHistory,
    OpenOnboarding,
    ToggleMic,
    SubmitAsk,
    ToggleLive,
    SetMode(Mode),
    CyclePrivateApp,
    StopTask,
    CopyAnswer,
    InsertAnswer,
    DismissAnswer,
    RetryConnect,
    UseDemoModel,
    AcceptModelOffer,
    OtherModels,
    DismissShortcutNote,
    DismissUpdateNote,
    OpenUpdate,
    Quit,
}

pub enum PopoverHostEvent {
    Action(PopoverAction),
    DraftChanged(String),
}

struct PopoverUi {
    hwnd: HWND,
    edit_hwnd: HWND,
    edit_font: HFONT,
    brush_light: HBRUSH,
    brush_dark: HBRUSH,
    hits: HitList<PopoverAction>,
    hovered: Option<PopoverAction>,
    visible: bool,
    shown_at: Option<std::time::Instant>,
    blur_hidden_at: Option<std::time::Instant>,
    on_event: Option<Box<dyn FnMut(PopoverHostEvent)>>,
    snapshot: PopoverSnapshot,
}

#[derive(Clone, Default)]
pub struct PopoverSnapshot {
    pub status: Option<ConnectionStatus>,
    pub status_label: String,
    pub status_color: Option<Rgba>,
    pub brain_note: Option<String>,
    pub sending_text: String,
    pub draft: String,
    pub listening: bool,
    pub live: bool,
    pub live_detail: Option<String>,
    pub mode: Mode,
    pub drive_consent: bool,
    pub talk_hotkey: String,
    pub private_app: String,
    pub capture_mode: CaptureScopeMode,
    pub model_offer: Option<ModelOffer>,
    pub shortcut_note: Option<String>,
    pub update_note: Option<String>,
    pub demo_provider: bool,
    pub answer: Option<String>,
    pub answer_is_problem: bool,
    pub active_title: Option<String>,
    pub active_elapsed: f64,
    pub active_steps: Vec<(String, StepStatus, f64)>,
    pub recent: Vec<(String, bool, f64, f64)>, // title, landed, dur, age_s
    pub dark: bool,
}

impl PopoverSnapshot {
    pub fn from_state(st: &AppState) -> Self {
        let dark = resolve_dark(st.settings.theme_mode());
        let (sl, sc) = status_badge(&st.status, st.menu_activity(), dark);
        let now = super::state::now_unix();
        let active = st.active_task();
        Self {
            status: Some(st.status.clone()),
            status_label: sl,
            status_color: Some(sc),
            brain_note: st.brain_note.clone(),
            sending_text: st.sending_text(),
            draft: st.draft.clone(),
            listening: st.listening,
            live: st.live,
            live_detail: st.live_detail.clone(),
            mode: st.settings.mode,
            drive_consent: st.settings.drive_consent,
            talk_hotkey: st.settings.talk_hotkey.clone(),
            private_app: st.settings.private_app.clone(),
            capture_mode: st.settings.capture_mode,
            model_offer: st.model_offer.clone(),
            shortcut_note: st.shortcut_note.clone(),
            update_note: st.update_note.clone(),
            demo_provider: st.settings.provider.starts_with("fake:") || st.settings.provider.starts_with("demo:"),
            answer: st.answer.clone(),
            answer_is_problem: st.answer_is_problem,
            active_title: active.map(|t| t.title.clone()),
            active_elapsed: active.map(|t| t.duration(now)).unwrap_or(0.0),
            active_steps: active
                .map(|t| {
                    t.steps
                        .iter()
                        .map(|s| (s.text.clone(), s.status, s.total_ms()))
                        .collect()
                })
                .unwrap_or_default(),
            recent: st
                .recent_tasks(4)
                .into_iter()
                .map(|t| {
                    (
                        t.title.clone(),
                        t.landed(),
                        t.duration(now),
                        (now - t.started_unix).max(0.0),
                    )
                })
                .collect(),
            dark,
        }
    }
}

thread_local! {
    static POP: RefCell<Option<PopoverUi>> = const { RefCell::new(None) };
    static ORIG_EDIT_PROC: RefCell<Option<isize>> = const { RefCell::new(None) };
}

pub fn create_popover(on_event: impl FnMut(PopoverHostEvent) + 'static) -> Result<HWND, String> {
    unsafe {
        let class = w!("FreefallPopover");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(popover_wndproc),
            lpszClassName: class,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let wa = work_area();
        let h = 480;
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            w!("Freefall"),
            WS_POPUP | WS_CLIPCHILDREN,
            (wa.right - POPOVER_WIDTH - 12).max(wa.left + 8),
            (wa.bottom - h - 12).max(wa.top + 8),
            POPOVER_WIDTH,
            h,
            None,
            None,
            None,
            None,
        )
        .map_err(|e| format!("popover CreateWindowExW: {e}"))?;
        apply_window_icon(hwnd);
        style_window_frame(hwnd, resolve_dark(super::theme::ThemeMode::System));
        // Keep Freefall's own Command Box out of model screenshots so typed prompts never confuse screen vision.
        let _ = SetWindowDisplayAffinity(hwnd, WINDOW_DISPLAY_AFFINITY(0x0000_0011));

        let edit_hwnd = CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            62,
            87,
            POPOVER_WIDTH - 86,
            22,
            Some(hwnd),
            Some(HMENU(EDIT_ID as isize as *mut _)),
            None,
            None,
        )
        .map_err(|e| format!("edit CreateWindowExW: {e}"))?;

        let edit_font = CreateFontW(
            -14,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            FONT_CHARSET(0),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(0),
            0,
            w!("Segoe UI"),
        );
        SendMessageW(
            edit_hwnd,
            WM_SETFONT,
            Some(WPARAM(edit_font.0 as usize)),
            Some(LPARAM(1)),
        );
        set_edit_cue_banner(edit_hwnd, "Ask Freefall to do something");
        let orig = SetWindowLongPtrW(edit_hwnd, GWLP_WNDPROC, edit_subclass_proc as *const () as isize);
        ORIG_EDIT_PROC.with(|c| *c.borrow_mut() = Some(orig));

        let brush_light = CreateSolidBrush(rgba_to_colorref(palette::SURFACE_SUNKEN.resolve(false)));
        let brush_dark = CreateSolidBrush(rgba_to_colorref(palette::SURFACE_SUNKEN.resolve(true)));

        POP.with(|c| {
            *c.borrow_mut() = Some(PopoverUi {
                hwnd,
                edit_hwnd,
                edit_font,
                brush_light,
                brush_dark,
                hits: HitList::default(),
                hovered: None,
                visible: false,
                shown_at: None,
                blur_hidden_at: None,
                on_event: Some(Box::new(on_event)),
                snapshot: PopoverSnapshot::default(),
            });
        });
        let _ = SetTimer(Some(hwnd), 1, 250, None);
        Ok(hwnd)
    }
}

pub fn update_popover(snap: PopoverSnapshot) {
    let target_h = compute_height(&snap);
    let info = POP.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut ui) = *b else {
            return None;
        };
        let dark = snap.dark;
        let hwnd = ui.hwnd;
        let edit_hwnd = ui.edit_hwnd;
        let edit_y = compute_edit_y(&snap);
        ui.snapshot = snap;
        Some((hwnd, edit_hwnd, dark, edit_y))
    });
    let Some((hwnd, edit_hwnd, dark, edit_y)) = info else {
        return;
    };
    unsafe {
        let mut rc = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rc);
        let wa = work_area();
        let cur_h = rc.bottom - rc.top;
        if (cur_h - target_h).abs() > 2 {
            let new_y = rc.top.min((wa.bottom - target_h - 12).max(wa.top + 8));
            let new_x = rc
                .left
                .clamp(wa.left + 8, (wa.right - POPOVER_WIDTH - 12).max(wa.left + 8));
            let _ = SetWindowPos(hwnd, None, new_x, new_y, POPOVER_WIDTH, target_h, SWP_NOACTIVATE);
        }
        let _ = SetWindowPos(edit_hwnd, None, 62, edit_y, POPOVER_WIDTH - 86, 22, SWP_NOACTIVATE);
        style_window_frame(hwnd, dark);
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn is_popover_visible() -> bool {
    POP.with(|c| c.borrow().as_ref().is_some_and(|u| u.visible))
}

pub fn hide_popover(from_blur: bool) {
    let hwnd = POP.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut ui) = *b else {
            return None;
        };
        if !ui.visible {
            return None;
        }
        ui.visible = false;
        ui.hovered = None;
        ui.blur_hidden_at = from_blur.then(std::time::Instant::now);
        Some(ui.hwnd)
    });
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

pub fn toggle_popover() {
    if is_popover_visible() {
        hide_popover(false);
    } else {
        show_popover();
    }
}

pub fn toggle_popover_from_tray() {
    let suppress_reopen = POP.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut ui) = *b else {
            return false;
        };
        if !ui.visible
            && let Some(t) = ui.blur_hidden_at.take()
            && t.elapsed() < std::time::Duration::from_millis(350)
        {
            return true;
        }
        false
    });
    if suppress_reopen {
        return;
    }
    toggle_popover();
}

pub fn clear_edit_text() {
    let edit_hwnd = POP.with(|c| c.borrow().as_ref().map(|ui| ui.edit_hwnd));
    if let Some(eh) = edit_hwnd {
        unsafe {
            let _ = SetWindowTextW(eh, w!(""));
        }
    }
}

pub fn show_popover() {
    let info = POP.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut ui) = *b else {
            return None;
        };
        ui.visible = true;
        ui.shown_at = Some(std::time::Instant::now());
        ui.blur_hidden_at = None;
        Some((ui.hwnd, ui.edit_hwnd))
    });
    let Some((hwnd, edit_hwnd)) = info else {
        return;
    };
    unsafe {
        let wa = work_area();
        let mut rc = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rc);
        let h = (rc.bottom - rc.top).clamp(320, (wa.bottom - wa.top - 20).max(320));
        let _ = SetWindowPos(
            hwnd,
            None,
            (wa.right - POPOVER_WIDTH - 12).max(wa.left + 8),
            (wa.bottom - h - 12).max(wa.top + 8),
            POPOVER_WIDTH,
            h,
            SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit_hwnd));
    }
}

fn answer_body_height(answer: &str) -> i32 {
    let chars = answer.chars().count();
    let lines = (chars / 42 + 1).max(answer.lines().count()).min(7);
    (lines as i32 * 18).clamp(38, 128)
}

fn offer_height(s: &PopoverSnapshot) -> i32 {
    if s.model_offer.is_some() { 80 } else { 0 }
}

fn notices_height(s: &PopoverSnapshot) -> i32 {
    let mut h = 0;
    if s.shortcut_note.is_some() {
        h += 22;
    }
    if s.update_note.is_some() {
        h += 22;
    }
    h
}

fn compute_edit_y(s: &PopoverSnapshot) -> i32 {
    let mut y = 48;
    if s.brain_note.is_some() && !matches!(s.status, Some(ConnectionStatus::Connected)) {
        y += 44;
    }
    if matches!(s.status, Some(ConnectionStatus::Connected)) {
        y += 28;
    }
    y += offer_height(s) + notices_height(s);
    y + 11
}

fn compute_height(s: &PopoverSnapshot) -> i32 {
    let wa = work_area();
    let max_h = (wa.bottom - wa.top - 24).clamp(380, 740);
    // Base chrome: Header(14+34) + Ask(54) + Hint(28) + Div(12) + Live(46) + Mode(38+30) + RecentDiv+Hdr(13+24) + Pad(12) + Footer(42) = 347
    let mut h = 347;
    if s.brain_note.is_some() && !matches!(s.status, Some(ConnectionStatus::Connected)) {
        h += 44;
    }
    if matches!(s.status, Some(ConnectionStatus::Connected)) {
        h += 28;
    }
    h += offer_height(s) + notices_height(s);
    if s.mode == Mode::Background || s.capture_mode == CaptureScopeMode::App {
        h += 42;
    }
    if let Some(ref ans) = s.answer {
        h += 88 + answer_body_height(ans);
    }
    if s.active_title.is_some() {
        h += 68 + (s.active_steps.len().min(8) as i32 * 24);
    }
    h += s.recent.len().max(1).min(4) as i32 * 28;
    h.min(max_h)
}

fn paint_popover(canvas: &Canvas, w: f32, h: f32) {
    POP.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut ui) = *b else {
            return;
        };
        let s = ui.snapshot.clone();
        let dark = s.dark;
        let hovered = ui.hovered.clone();
        ui.hits.clear();

        canvas.fill_rect(0.0, 0.0, w, h, palette::SURFACE.resolve(dark));
        canvas.stroke_round_rect(
            0.5,
            0.5,
            w - 1.0,
            h - 1.0,
            radius::POPOVER,
            palette::HAIRLINE_STRONG.resolve(dark),
            1.0,
        );

        let pad = 16.0;
        let mut y = 14.0;

        // Header
        paint_drop_mark(canvas, pad, y + 4.0, 16.0, dark);
        canvas.draw_text(
            "Freefall",
            pad + 24.0,
            y,
            90.0,
            24.0,
            TypeStyle::Headline,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );

        let close_x = w - pad - 24.0;
        let gear_x = close_x - 28.0;
        let sc = s.status_color.unwrap_or_else(|| palette::INK3.resolve(dark));
        let (sl_w, _) = canvas.ctx.measure_text(
            &s.status_label,
            TypeStyle::Caption.size(),
            TypeStyle::Caption.weight(),
            false,
            140.0,
        );
        let badge_x = gear_x - sl_w - 14.0;
        canvas.fill_circle(badge_x, y + 12.0, 3.0, sc);
        canvas.draw_text(
            &s.status_label,
            badge_x + 7.0,
            y,
            sl_w + 4.0,
            24.0,
            TypeStyle::Caption,
            palette::INK2.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );

        if hovered == Some(PopoverAction::OpenSettings) {
            canvas.fill_circle(
                gear_x + 12.0,
                y + 12.0,
                12.0,
                palette::INK.resolve(dark).with_alpha(0.07),
            );
        }
        paint_gear_icon(canvas, gear_x + 12.0, y + 12.0, 6.2, palette::INK2.resolve(dark));
        ui.hits.push(gear_x, y, 24.0, 24.0, PopoverAction::OpenSettings);

        if hovered == Some(PopoverAction::HidePopover) {
            canvas.fill_circle(
                close_x + 12.0,
                y + 12.0,
                12.0,
                palette::INK.resolve(dark).with_alpha(0.07),
            );
        }
        paint_close_icon(canvas, close_x + 12.0, y + 12.0, 4.2, palette::INK2.resolve(dark));
        ui.hits.push(close_x, y, 24.0, 24.0, PopoverAction::HidePopover);
        y += 34.0;

        // Brain status / problem banner
        if let Some(ref note) = s.brain_note
            && !matches!(s.status, Some(ConnectionStatus::Connected))
        {
            canvas.draw_text(
                note,
                pad,
                y,
                w - pad * 2.0 - 102.0,
                34.0,
                TypeStyle::Callout,
                palette::INK2.resolve(dark),
                AlignH::Left,
                AlignV::Top,
                true,
            );
            if matches!(s.status, Some(ConnectionStatus::Unreachable(_))) {
                canvas.draw_text(
                    "Retry",
                    w - pad - 42.0,
                    y,
                    42.0,
                    18.0,
                    TypeStyle::Callout,
                    palette::CANOPY.resolve(dark),
                    AlignH::Right,
                    AlignV::Center,
                    false,
                );
                ui.hits.push(w - pad - 44.0, y, 44.0, 18.0, PopoverAction::RetryConnect);
                canvas.draw_text(
                    "Use Demo",
                    w - pad - 96.0,
                    y + 18.0,
                    96.0,
                    16.0,
                    TypeStyle::Caption,
                    palette::SKY.resolve(dark),
                    AlignH::Right,
                    AlignV::Center,
                    false,
                );
                ui.hits
                    .push(w - pad - 96.0, y + 18.0, 96.0, 18.0, PopoverAction::UseDemoModel);
            }
            y += 44.0;
        }
        if matches!(s.status, Some(ConnectionStatus::Connected)) {
            canvas.fill_circle(pad + 3.0, y + 9.0, 3.0, palette::CANOPY.resolve(dark));
            canvas.draw_text(
                &s.sending_text,
                pad + 12.0,
                y,
                w - pad * 2.0 - 12.0,
                18.0,
                TypeStyle::Callout,
                palette::INK2.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );
            y += 28.0;
        }

        // Model offer: the selected model cannot do real work (Demo, or no key).
        if let Some(ref offer) = s.model_offer {
            let cw = w - pad * 2.0;
            canvas.fill_round_rect(pad, y, cw, 72.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
            canvas.stroke_round_rect(
                pad,
                y,
                cw,
                72.0,
                radius::CARD,
                palette::HOLD.resolve(dark).with_alpha(0.6),
                1.0,
            );
            canvas.draw_text(
                &offer.note,
                pad + 10.0,
                y + 7.0,
                cw - 20.0,
                34.0,
                TypeStyle::Callout,
                palette::INK.resolve(dark),
                AlignH::Left,
                AlignV::Top,
                true,
            );
            let (tw, _) = canvas.ctx.measure_text(
                &offer.title,
                TypeStyle::Callout.size(),
                TypeStyle::Callout.weight(),
                false,
                200.0,
            );
            let bw = (tw + 24.0).clamp(80.0, 210.0);
            paint_primary_button(
                canvas,
                pad + 10.0,
                y + 42.0,
                bw,
                24.0,
                &offer.title,
                hovered == Some(PopoverAction::AcceptModelOffer),
                dark,
            );
            ui.hits
                .push(pad + 10.0, y + 42.0, bw, 24.0, PopoverAction::AcceptModelOffer);
            if offer.provider.is_some() {
                canvas.draw_text(
                    "Other models",
                    pad + 20.0 + bw,
                    y + 42.0,
                    100.0,
                    24.0,
                    TypeStyle::Callout,
                    palette::CANOPY.resolve(dark),
                    AlignH::Left,
                    AlignV::Center,
                    false,
                );
                ui.hits.push(
                    pad + 20.0 + bw,
                    y + 42.0,
                    100.0,
                    24.0,
                    PopoverAction::OtherModels,
                );
            }
            y += 80.0;
        }

        // Ask field container
        let ask_stroke = if s.listening || hovered == Some(PopoverAction::ToggleMic) {
            palette::CANOPY.resolve(dark).with_alpha(0.75)
        } else {
            palette::HAIRLINE_STRONG.resolve(dark)
        };
        canvas.fill_round_rect(
            pad,
            y,
            w - pad * 2.0,
            44.0,
            radius::FIELD + 2.0,
            palette::SURFACE_SUNKEN.resolve(dark),
        );
        canvas.stroke_round_rect(
            pad,
            y,
            w - pad * 2.0,
            44.0,
            radius::FIELD + 2.0,
            ask_stroke,
            if s.listening { 1.35 } else { 0.9 },
        );

        // Vector Mic button inside Ask field
        let mx = pad + 7.0;
        let my = y + 7.0;
        if s.listening {
            canvas.fill_circle(mx + 15.0, my + 15.0, 15.0, palette::CANOPY.resolve(dark));
            paint_mic_icon(canvas, mx + 15.0, my + 15.0, 13.0, Rgba::WHITE);
        } else {
            let ring_col = if hovered == Some(PopoverAction::ToggleMic) {
                palette::CANOPY.resolve(dark)
            } else {
                palette::CANOPY.resolve(dark).with_alpha(0.8)
            };
            canvas.fill_circle(mx + 15.0, my + 15.0, 15.0, palette::CANOPY_SOFT.resolve(dark));
            canvas.stroke_circle(mx + 15.0, my + 15.0, 14.5, ring_col, 1.15);
            paint_mic_icon(canvas, mx + 15.0, my + 15.0, 13.0, ring_col);
        }
        ui.hits.push(mx, my, 30.0, 30.0, PopoverAction::ToggleMic);
        y += 54.0;

        // Talk shortcut hint
        canvas.draw_text(
            "Hold",
            pad,
            y,
            28.0,
            20.0,
            TypeStyle::Caption,
            palette::INK2.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        let kw = paint_keycap(canvas, pad + 31.0, y, &s.talk_hotkey, s.listening, dark);
        canvas.draw_text(
            "to talk",
            pad + 38.0 + kw,
            y,
            64.0,
            20.0,
            TypeStyle::Caption,
            palette::INK2.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        canvas.draw_text(
            "Instant: “scroll down”",
            w - pad - 140.0,
            y,
            140.0,
            20.0,
            TypeStyle::Caption,
            palette::INK3.resolve(dark),
            AlignH::Right,
            AlignV::Center,
            false,
        );
        y += 28.0;

        // Shortcut notice: chosen shortcut already used by another app.
        if let Some(ref note) = s.shortcut_note {
            canvas.draw_text(
                note,
                pad,
                y,
                w - pad * 2.0 - 42.0,
                20.0,
                TypeStyle::Caption,
                palette::INK2.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );
            let change = "Change";
            canvas.draw_text(
                change,
                w - pad - 44.0,
                y,
                44.0,
                20.0,
                TypeStyle::Callout,
                palette::CANOPY.resolve(dark),
                AlignH::Right,
                AlignV::Center,
                false,
            );
            ui.hits.push(w - pad - 46.0, y, 46.0, 20.0, PopoverAction::OpenSettings);
            y += 22.0;
        }

        // Update notice: a newer release was found; it only tells.
        if let Some(ref note) = s.update_note {
            canvas.draw_text(
                note,
                pad,
                y,
                w - pad * 2.0 - 110.0,
                20.0,
                TypeStyle::Caption,
                palette::INK2.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );
            canvas.draw_text(
                "Download…",
                w - pad - 112.0,
                y,
                56.0,
                20.0,
                TypeStyle::Caption,
                palette::CANOPY.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );
            ui.hits.push(w - pad - 114.0, y, 58.0, 20.0, PopoverAction::OpenUpdate);
            canvas.draw_text(
                "Later",
                w - pad - 44.0,
                y,
                44.0,
                20.0,
                TypeStyle::Caption,
                palette::INK2.resolve(dark),
                AlignH::Right,
                AlignV::Center,
                false,
            );
            ui.hits.push(w - pad - 46.0, y, 46.0, 20.0, PopoverAction::DismissUpdateNote);
            y += 22.0;
        }

        // Soft section divider
        canvas.fill_rect(pad, y, w - pad * 2.0, 1.0, palette::HAIRLINE.resolve(dark));
        y += 12.0;

        // Live toggle
        let dot_c = if s.live {
            palette::CANOPY.resolve(dark)
        } else {
            palette::INK3.resolve(dark)
        };
        canvas.fill_circle(pad + 3.0, y + 10.0, 3.0, dot_c);
        canvas.draw_text(
            "Live",
            pad + 12.0,
            y,
            60.0,
            18.0,
            TypeStyle::Label,
            palette::INK.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        let live_sub = if s.live {
            s.live_detail.as_deref().unwrap_or("Listening and watching")
        } else {
            "Talk while it watches and acts"
        };
        canvas.draw_text(
            live_sub,
            pad + 12.0,
            y + 18.0,
            w - pad * 2.0 - 56.0,
            16.0,
            TypeStyle::Caption,
            palette::INK2.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        let sw_r = paint_canopy_switch(canvas, w - pad - 32.0, y + 8.0, s.live, dark);
        ui.hits
            .push(sw_r[0], sw_r[1], sw_r[2], sw_r[3], PopoverAction::ToggleLive);
        y += 46.0;

        // Mode segments
        paint_mode_segments(
            canvas,
            pad,
            y,
            w - pad * 2.0,
            s.mode,
            s.drive_consent,
            dark,
            &mut ui.hits,
            PopoverAction::SetMode,
        );
        y += 38.0;
        let note_text = if s.demo_provider && s.mode != Mode::Guide {
            "The Demo model always runs as a dry run (or Guide): it plans and clicks nothing."
        } else {
            mode_note(s.mode)
        };
        canvas.draw_text(
            note_text,
            pad,
            y,
            w - pad * 2.0,
            18.0,
            TypeStyle::Callout,
            palette::INK2.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        y += 30.0;

        // Private app selector (when Background or App scope)
        if s.mode == Mode::Background || s.capture_mode == CaptureScopeMode::App {
            canvas.fill_round_rect(
                pad,
                y,
                w - pad * 2.0,
                30.0,
                radius::FIELD,
                palette::SURFACE_SUNKEN.resolve(dark),
            );
            let app_lbl = if s.private_app.is_empty() {
                "Pick an app for Background / Private mode…".into()
            } else {
                format!("Private app: {}", s.private_app)
            };
            canvas.draw_text(
                &app_lbl,
                pad + 10.0,
                y,
                w - pad * 2.0 - 30.0,
                30.0,
                TypeStyle::Callout,
                palette::INK.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );
            canvas.draw_text(
                "▾",
                w - pad - 20.0,
                y,
                16.0,
                30.0,
                TypeStyle::Caption,
                palette::INK2.resolve(dark),
                AlignH::Center,
                AlignV::Center,
                false,
            );
            ui.hits
                .push(pad, y, w - pad * 2.0, 30.0, PopoverAction::CyclePrivateApp);
            y += 42.0;
        }

        // Answer card
        if let Some(ref ans) = s.answer {
            let ans_clean = super::draw_paint::strip_inline_markdown(ans);
            let body_h = answer_body_height(&ans_clean) as f32;
            let card_h = body_h + 64.0;
            canvas.fill_rect(0.0, y, w, 1.0, palette::HAIRLINE.resolve(dark));
            y += 12.0;
            canvas.fill_round_rect(
                pad,
                y,
                w - pad * 2.0,
                card_h,
                radius::CARD,
                palette::SURFACE_SUNKEN.resolve(dark),
            );
            let title = if s.answer_is_problem { "What happened" } else { "Answer" };
            canvas.draw_text(
                title,
                pad + 12.0,
                y + 8.0,
                120.0,
                16.0,
                TypeStyle::Caption,
                palette::INK3.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );
            canvas.draw_text(
                "Dismiss",
                w - pad - 60.0,
                y + 8.0,
                48.0,
                16.0,
                TypeStyle::Caption,
                palette::INK2.resolve(dark),
                AlignH::Right,
                AlignV::Center,
                false,
            );
            ui.hits
                .push(w - pad - 62.0, y + 6.0, 52.0, 20.0, PopoverAction::DismissAnswer);

            canvas.draw_text(
                &ans_clean,
                pad + 12.0,
                y + 26.0,
                w - pad * 2.0 - 24.0,
                body_h,
                TypeStyle::Body,
                palette::INK.resolve(dark),
                AlignH::Left,
                AlignV::Top,
                true,
            );
            let btn_y = y + 30.0 + body_h;
            paint_secondary_button(
                canvas,
                pad + 12.0,
                btn_y,
                64.0,
                26.0,
                "Copy",
                hovered == Some(PopoverAction::CopyAnswer),
                dark,
            );
            ui.hits.push(pad + 12.0, btn_y, 64.0, 26.0, PopoverAction::CopyAnswer);
            if !s.answer_is_problem {
                paint_primary_button(
                    canvas,
                    pad + 82.0,
                    btn_y,
                    70.0,
                    26.0,
                    "Insert",
                    hovered == Some(PopoverAction::InsertAnswer),
                    dark,
                );
                ui.hits.push(pad + 82.0, btn_y, 70.0, 26.0, PopoverAction::InsertAnswer);
            }
            y += card_h + 12.0;
        }

        // Now active task
        if let Some(ref title) = s.active_title {
            canvas.fill_rect(0.0, y, w, 1.0, palette::HAIRLINE.resolve(dark));
            y += 12.0;
            let card_h = 44.0 + s.active_steps.len().min(8) as f32 * 24.0;
            canvas.fill_round_rect(
                pad,
                y,
                w - pad * 2.0,
                card_h,
                radius::CARD,
                palette::SURFACE_SUNKEN.resolve(dark),
            );
            canvas.draw_text(
                title,
                pad + 12.0,
                y + 10.0,
                w - pad * 2.0 - 114.0,
                20.0,
                TypeStyle::Headline,
                palette::INK.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );
            canvas.draw_text(
                &format_elapsed(s.active_elapsed),
                w - pad - 108.0,
                y + 10.0,
                42.0,
                20.0,
                TypeStyle::Mono,
                palette::INK2.resolve(dark),
                AlignH::Right,
                AlignV::Center,
                false,
            );

            // Stop pill
            let stx = w - pad - 60.0;
            let sty = y + 9.0;
            canvas.fill_round_rect(stx, sty, 50.0, 22.0, 11.0, palette::SURFACE.resolve(dark));
            canvas.stroke_round_rect(stx, sty, 50.0, 22.0, 11.0, palette::HAIRLINE_STRONG.resolve(dark), 0.75);
            canvas.fill_round_rect(stx + 8.0, sty + 7.5, 7.0, 7.0, 1.5, palette::CUTAWAY.resolve(dark));
            canvas.draw_text(
                "Stop",
                stx + 16.0,
                sty,
                30.0,
                22.0,
                TypeStyle::Label,
                palette::INK.resolve(dark),
                AlignH::Center,
                AlignV::Center,
                false,
            );
            ui.hits.push(stx, sty, 50.0, 22.0, PopoverAction::StopTask);

            let mut sy = y + 36.0;
            for (stxt, sst, ms) in s.active_steps.iter().take(8) {
                paint_step_glyph(canvas, pad + 18.0, sy + 12.0, *sst, 0.0, dark);
                canvas.draw_text(
                    stxt,
                    pad + 34.0,
                    sy,
                    w - pad * 2.0 - 94.0,
                    24.0,
                    TypeStyle::Body,
                    palette::INK.resolve(dark),
                    AlignH::Left,
                    AlignV::Center,
                    false,
                );
                if *ms > 0.0 {
                    canvas.draw_text(
                        &format!("{:.1} s", ms / 1000.0),
                        w - pad - 56.0,
                        sy,
                        44.0,
                        24.0,
                        TypeStyle::Mono,
                        palette::INK3.resolve(dark),
                        AlignH::Right,
                        AlignV::Center,
                        false,
                    );
                }
                sy += 24.0;
            }
            y += card_h + 12.0;
        }

        // Recent
        canvas.fill_rect(0.0, y, w, 1.0, palette::HAIRLINE.resolve(dark));
        y += 12.0;
        canvas.draw_text(
            "Recent",
            pad,
            y,
            100.0,
            18.0,
            TypeStyle::Caption,
            palette::INK3.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
        let see_col = if hovered == Some(PopoverAction::OpenHistory) {
            palette::CANOPY.resolve(dark)
        } else {
            palette::INK2.resolve(dark)
        };
        canvas.draw_text(
            "See all",
            w - pad - 60.0,
            y,
            60.0,
            18.0,
            TypeStyle::Callout,
            see_col,
            AlignH::Right,
            AlignV::Center,
            false,
        );
        ui.hits.push(w - pad - 60.0, y, 60.0, 20.0, PopoverAction::OpenHistory);
        y += 24.0;

        if s.recent.is_empty() {
            canvas.draw_text(
                "Nothing yet. Ask for something above.",
                pad,
                y,
                w - pad * 2.0,
                28.0,
                TypeStyle::Callout,
                palette::INK2.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );
        } else {
            for (title, landed, dur, _age) in s.recent.iter().take(4) {
                paint_step_glyph(
                    canvas,
                    pad + 8.0,
                    y + 14.0,
                    if *landed { StepStatus::Done } else { StepStatus::Failed },
                    0.0,
                    dark,
                );
                canvas.draw_text(
                    title,
                    pad + 26.0,
                    y,
                    w - pad * 2.0 - 80.0,
                    28.0,
                    TypeStyle::Body,
                    palette::INK.resolve(dark),
                    AlignH::Left,
                    AlignV::Center,
                    false,
                );
                canvas.draw_text(
                    &format_duration(*dur),
                    w - pad - 48.0,
                    y,
                    48.0,
                    28.0,
                    TypeStyle::Mono,
                    palette::INK3.resolve(dark),
                    AlignH::Right,
                    AlignV::Center,
                    false,
                );
                y += 28.0;
            }
        }

        // Footer
        let fy = h - 42.0;
        canvas.fill_rect(0.0, fy, w, 1.0, palette::HAIRLINE.resolve(dark));
        let col_hist = if hovered == Some(PopoverAction::OpenHistory) {
            palette::INK.resolve(dark)
        } else {
            palette::INK2.resolve(dark)
        };
        let col_set = if hovered == Some(PopoverAction::OpenSettings) {
            palette::INK.resolve(dark)
        } else {
            palette::INK2.resolve(dark)
        };
        let col_ob = if hovered == Some(PopoverAction::OpenOnboarding) {
            palette::INK.resolve(dark)
        } else {
            palette::INK2.resolve(dark)
        };
        let col_quit = if hovered == Some(PopoverAction::Quit) {
            palette::CUTAWAY.resolve(dark)
        } else {
            palette::INK2.resolve(dark)
        };

        canvas.draw_text(
            "History",
            pad,
            fy + 9.0,
            56.0,
            24.0,
            TypeStyle::Callout,
            col_hist,
            AlignH::Left,
            AlignV::Center,
            false,
        );
        ui.hits.push(pad, fy + 9.0, 56.0, 24.0, PopoverAction::OpenHistory);

        canvas.draw_text(
            "Settings",
            pad + 68.0,
            fy + 9.0,
            60.0,
            24.0,
            TypeStyle::Callout,
            col_set,
            AlignH::Left,
            AlignV::Center,
            false,
        );
        ui.hits
            .push(pad + 68.0, fy + 9.0, 60.0, 24.0, PopoverAction::OpenSettings);

        let _ = col_ob;

        canvas.draw_text(
            "Quit",
            w - pad - 40.0,
            fy + 9.0,
            40.0,
            24.0,
            TypeStyle::Callout,
            col_quit,
            AlignH::Right,
            AlignV::Center,
            false,
        );
        ui.hits.push(w - pad - 40.0, fy + 9.0, 40.0, 24.0, PopoverAction::Quit);
    });
}

pub fn pick_next_private_app(current: &str) -> String {
    let apps = list_shareable_apps();
    if apps.is_empty() {
        return String::new();
    }
    if let Some(pos) = apps.iter().position(|a| a.exe_name.eq_ignore_ascii_case(current)) {
        apps[(pos + 1) % apps.len()].exe_name.clone()
    } else {
        apps[0].exe_name.clone()
    }
}

fn emit(ev: PopoverHostEvent) {
    let mut cb = POP.with(|c| c.borrow_mut().as_mut().and_then(|u| u.on_event.take()));
    if let Some(ref mut f) = cb {
        f(ev);
    }
    POP.with(|c| {
        if let Some(ref mut u) = *c.borrow_mut() {
            u.on_event = cb;
        }
    });
}

unsafe extern "system" fn edit_subclass_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_KEYDOWN && wparam.0 == VK_RETURN.0 as usize {
        emit(PopoverHostEvent::Action(PopoverAction::SubmitAsk));
        return LRESULT(0);
    }
    if msg == WM_KEYDOWN && wparam.0 == VK_ESCAPE.0 as usize {
        emit(PopoverHostEvent::Action(PopoverAction::HidePopover));
        return LRESULT(0);
    }
    let orig = ORIG_EDIT_PROC.with(|c| *c.borrow());
    if let Some(p) = orig {
        let proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = unsafe { std::mem::transmute(p) };
        unsafe { proc(hwnd, msg, wparam, lparam) }
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

extern "system" fn popover_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CTLCOLOREDIT => {
            let hdc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut _);
            POP.with(|c| {
                let b = c.borrow();
                let Some(ref u) = *b else {
                    return LRESULT(0);
                };
                let dark = u.snapshot.dark;
                let ink = palette::INK.resolve(dark);
                let bg = palette::SURFACE_SUNKEN.resolve(dark);
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::SetTextColor(hdc, rgba_to_colorref(ink));
                    let _ = windows::Win32::Graphics::Gdi::SetBkColor(hdc, rgba_to_colorref(bg));
                }
                let brush = if dark { u.brush_dark } else { u.brush_light };
                LRESULT(brush.0 as isize)
            })
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 {
                let can_blur_hide = POP.with(|c| {
                    c.borrow().as_ref().is_some_and(|u| {
                        u.visible
                            && u.shown_at
                                .is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(150))
                    })
                });
                if can_blur_hide {
                    hide_popover(true);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == VK_ESCAPE.0 as usize {
                hide_popover(false);
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            hide_popover(false);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as usize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == EDIT_ID && code == EN_CHANGE {
                let text = POP.with(|c| {
                    c.borrow().as_ref().map(|u| unsafe {
                        let mut buf = [0u16; 1024];
                        let n = GetWindowTextW(u.edit_hwnd, &mut buf);
                        String::from_utf16_lossy(&buf[..n.max(0) as usize])
                    })
                });
                if let Some(t) = text {
                    emit(PopoverHostEvent::DraftChanged(t));
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let changed = POP.with(|c| {
                let mut b = c.borrow_mut();
                if let Some(ref mut u) = *b {
                    let h = u.hits.hit(x, y);
                    if h != u.hovered {
                        u.hovered = h;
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
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = POP.with(|c| c.borrow().as_ref().and_then(|u| u.hits.hit(x, y)));
            if let Some(act) = hit {
                emit(PopoverHostEvent::Action(act));
            }
            LRESULT(0)
        }
        WM_TIMER => {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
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
                    surf.paint_to_hdc(hdc, |canvas| paint_popover(canvas, w as f32, h as f32))
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            POP.with(|c| {
                if let Some(u) = c.borrow_mut().take() {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), 1);
                        let _ = DeleteObject(u.edit_font.into());
                        let _ = DeleteObject(u.brush_light.into());
                        let _ = DeleteObject(u.brush_dark.into());
                    }
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
