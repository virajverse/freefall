//! History window: past runs/sessions list, step inspection, 6-clock
//! latency bars (see, send, think, act, app, check), Replay & Share.
//!
//! 1:1 port of `app/Sources/FreefallApp/HistoryView.swift`.

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, RegisterClassW, SW_SHOW, SetForegroundWindow,
    SetWindowDisplayAffinity, ShowWindow, WINDOW_DISPLAY_AFFINITY, WINDOW_EX_STYLE, WM_DESTROY,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WNDCLASSW, WS_CAPTION, WS_OVERLAPPED,
    WS_SYSMENU, WS_VISIBLE,
};
use windows::core::w;

use super::components::{HitList, paint_primary_button, paint_secondary_button, paint_step_glyph};
use super::d2d::{
    AlignH, AlignV, Canvas, LayeredSurface, apply_window_icon, style_window_frame,
    window_outer_size, with_d2d, work_area,
};
use super::share::open_share_dialog;
use super::state::{StepStatus, TaskRecord, active_theme_mode, now_unix};
use super::theme::{TypeStyle, palette, radius, resolve_dark};
use super::view_state::format_duration;

#[derive(Debug, Clone, PartialEq, Eq)]
enum HistHit {
    SelectRun(usize),
    ReplaySelected,
    ShareSelected,
    ClearAll,
}

pub struct HistoryCallbacks {
    pub on_replay: Box<dyn FnMut(String)>,
    pub on_clear: Box<dyn FnMut()>,
    pub on_copy: Box<dyn FnMut(String)>,
}

struct HistState {
    hwnd: HWND,
    tasks: Vec<TaskRecord>,
    selected: usize,
    run_scroll: usize,
    step_scroll: usize,
    hovered: Option<HistHit>,
    hits: HitList<HistHit>,
    cb: Option<HistoryCallbacks>,
}

thread_local! {
    static HIST: RefCell<Option<HistState>> = const { RefCell::new(None) };
}

pub fn open_history(tasks: Vec<TaskRecord>, cb: HistoryCallbacks) {
    let mut cb_opt = Some(cb);
    let existing = HIST.with(|c| {
        if let Some(ref mut st) = *c.borrow_mut() {
            st.tasks = tasks.clone();
            st.cb = cb_opt.take();
            Some(st.hwnd)
        } else {
            None
        }
    });
    if let Some(hwnd) = existing {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        return;
    }
    HIST.with(|c| {
        unsafe {
            let class = w!("FreefallHistory");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(hist_wndproc),
                lpszClassName: class,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE;
            let ex = WINDOW_EX_STYLE(0);
            let (w, h) = window_outer_size(780, 520, style, ex);
            let wa = work_area();
            let px = wa.left + ((wa.right - wa.left) - w).max(0) / 2;
            let py = wa.top + ((wa.bottom - wa.top) - h).max(0) / 2;
            if let Ok(hwnd) = CreateWindowExW(
                ex,
                class,
                w!("Freefall History"),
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
                *c.borrow_mut() = Some(HistState {
                    hwnd,
                    tasks,
                    selected: 0,
                    run_scroll: 0,
                    step_scroll: 0,
                    hovered: None,
                    hits: HitList::default(),
                    cb: cb_opt.take(),
                });
            }
        }
    });
}

pub fn refresh_history(tasks: Vec<TaskRecord>) {
    HIST.with(|c| {
        if let Some(ref mut st) = *c.borrow_mut() {
            st.tasks = tasks;
            if st.selected >= st.tasks.len() {
                st.selected = 0;
            }
            unsafe { let _ = InvalidateRect(Some(st.hwnd), None, false); }
        }
    });
}

fn paint_history(canvas: &Canvas, w: f32, h: f32, dark: bool) {
    canvas.fill_rect(0.0, 0.0, w, h, palette::SURFACE.resolve(dark));
    HIST.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut st) = *b else {
            return;
        };
        st.hits.clear();

        let left_w = 260.0;
        canvas.fill_rect(0.0, 0.0, left_w, h, palette::SURFACE_SUNKEN.resolve(dark));
        canvas.fill_rect(left_w, 0.0, 1.0, h, palette::HAIRLINE.resolve(dark));

        canvas.draw_text("Runs", 16.0, 14.0, 120.0, 22.0, TypeStyle::Title, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
        canvas.draw_text("Clear", left_w - 56.0, 14.0, 44.0, 22.0, TypeStyle::Callout, palette::CUTAWAY.resolve(dark), AlignH::Right, AlignV::Center, false);
        st.hits.push(left_w - 56.0, 14.0, 44.0, 22.0, HistHit::ClearAll);

        let now = now_unix();
        if st.tasks.is_empty() {
            canvas.draw_text("No runs recorded yet.", 16.0, 56.0, left_w - 32.0, 24.0, TypeStyle::Callout, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
        } else {
            let max_runs = ((h - 56.0) / 38.0).floor().max(1.0) as usize;
            let mut ry = 46.0;
            for (idx, t) in st.tasks.iter().enumerate().skip(st.run_scroll).take(max_runs) {
                let sel = idx == st.selected;
                if sel {
                    canvas.fill_round_rect(8.0, ry, left_w - 16.0, 36.0, radius::FIELD, palette::CANOPY_SOFT.resolve(dark));
                }
                paint_step_glyph(canvas, 24.0, ry + 18.0, if t.landed() { StepStatus::Done } else { StepStatus::Failed }, 0.0, dark);
                canvas.draw_text(&t.title, 38.0, ry + 4.0, left_w - 98.0, 16.0, TypeStyle::Label, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                let sub = format!("{} · {}", t.mode, format_duration(t.duration(now)));
                canvas.draw_text(&sub, 38.0, ry + 20.0, left_w - 56.0, 12.0, TypeStyle::Caption, palette::INK3.resolve(dark), AlignH::Left, AlignV::Center, false);
                st.hits.push(8.0, ry, left_w - 16.0, 36.0, HistHit::SelectRun(idx));
                ry += 38.0;
            }
        }

        // Right detail pane
        let rx = left_w + 20.0;
        let rw = w - rx - 20.0;
        let Some(rec) = st.tasks.get(st.selected).cloned() else {
            canvas.draw_text("Select a run to inspect its steps and timing.", rx, 40.0, rw, 24.0, TypeStyle::Body, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
            return;
        };

        canvas.draw_text(&rec.title, rx, 16.0, rw - 170.0, 26.0, TypeStyle::Title, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
        paint_secondary_button(canvas, w - 186.0, 15.0, 76.0, 26.0, "Share…", st.hovered == Some(HistHit::ShareSelected), dark);
        st.hits.push(w - 186.0, 15.0, 76.0, 26.0, HistHit::ShareSelected);
        paint_primary_button(canvas, w - 102.0, 15.0, 82.0, 26.0, "Run Again", st.hovered == Some(HistHit::ReplaySelected), dark);
        st.hits.push(w - 102.0, 15.0, 82.0, 26.0, HistHit::ReplaySelected);

        let meta = format!("Mode: {}  |  State: {}  |  Duration: {}  |  {} steps", rec.mode, rec.state, format_duration(rec.duration(now)), rec.steps.len());
        canvas.draw_text(&meta, rx, 46.0, rw, 18.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);

        // Legend for 6 clocks
        let legend = [
            ("See", palette::SKY.resolve(dark)),
            ("Send", palette::INK3.resolve(dark)),
            ("Think", palette::CANOPY.resolve(dark)),
            ("Act", palette::LANDED.resolve(dark)),
            ("App", palette::HOLD.resolve(dark)),
            ("Check", palette::INK2.resolve(dark)),
        ];
        let mut lx = rx;
        for (name, col) in legend {
            canvas.fill_circle(lx + 4.0, 74.0, 4.0, col);
            canvas.draw_text(name, lx + 12.0, 66.0, 42.0, 16.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
            lx += 60.0;
        }

        let note_text = rec.notes.last().map(|s| s.trim()).filter(|s| !s.is_empty());
        let note_h = if note_text.is_some() { 54.0 } else { 0.0 };
        if let Some(note) = note_text {
            let ny = 88.0;
            canvas.fill_round_rect(rx, ny, rw, 46.0, radius::FIELD, palette::SURFACE_SUNKEN.resolve(dark));
            canvas.stroke_round_rect(rx, ny, rw, 46.0, radius::FIELD, palette::CANOPY.resolve(dark).with_alpha(0.35), 0.75);
            canvas.draw_text("Reply:", rx + 10.0, ny + 4.0, 44.0, 18.0, TypeStyle::Caption, palette::CANOPY.resolve(dark), AlignH::Left, AlignV::Center, false);
            canvas.draw_text(note, rx + 54.0, ny + 4.0, rw - 64.0, 38.0, TypeStyle::Callout, palette::INK.resolve(dark), AlignH::Left, AlignV::Top, true);
        }

        let start_y = 94.0 + note_h;
        let max_steps = ((h - start_y - 10.0) / 42.0).floor().max(1.0) as usize;
        let mut sy = start_y;
        for (idx, step) in rec.steps.iter().enumerate().skip(st.step_scroll).take(max_steps) {
            canvas.fill_round_rect(rx, sy, rw, 38.0, radius::FIELD, palette::SURFACE_SUNKEN.resolve(dark));
            canvas.draw_text(&format!("{}", idx + 1), rx + 10.0, sy + 4.0, 20.0, 18.0, TypeStyle::Mono, palette::INK3.resolve(dark), AlignH::Left, AlignV::Center, false);
            canvas.draw_text(&step.text, rx + 30.0, sy + 4.0, rw - 110.0, 18.0, TypeStyle::Label, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
            let tot = step.total_ms();
            canvas.draw_text(&format!("{tot:.0} ms"), rx + rw - 74.0, sy + 4.0, 64.0, 18.0, TypeStyle::Mono, palette::INK2.resolve(dark), AlignH::Right, AlignV::Center, false);

            // 6-clock stacked timing bar
            let bar_w = (rw - 24.0).max(40.0);
            let bar_y = sy + 26.0;
            canvas.fill_round_rect(rx + 12.0, bar_y, bar_w, 5.0, 2.5, palette::HAIRLINE.resolve(dark));
            if tot > 0.0 {
                let mut bx = rx + 12.0;
                let parts = [
                    (step.see, palette::SKY.resolve(dark)),
                    (step.send, palette::INK3.resolve(dark)),
                    (step.think, palette::CANOPY.resolve(dark)),
                    (step.act, palette::LANDED.resolve(dark)),
                    (step.app, palette::HOLD.resolve(dark)),
                    (step.check, palette::INK2.resolve(dark)),
                ];
                for (val, col) in parts {
                    if let Some(ms) = val
                        && ms > 0.0
                    {
                        let pw = (bar_w * (ms / tot) as f32).max(2.0);
                        canvas.fill_round_rect(bx, bar_y, pw, 5.0, 2.5, col);
                        bx += pw;
                    }
                }
            }
            sy += 42.0;
        }
    });
}

extern "system" fn hist_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let ch = HIST.with(|c| {
                if let Some(ref mut s) = *c.borrow_mut() {
                    let h = s.hits.hit(x, y);
                    if h != s.hovered {
                        s.hovered = h;
                        return true;
                    }
                }
                false
            });
            if ch {
                unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let mut pt_x = (lparam.0 & 0xFFFF) as i16 as i32;
            let mut pt = windows::Win32::Foundation::POINT {
                x: pt_x,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
            }
            pt_x = pt.x;
            HIST.with(|c| {
                if let Some(ref mut s) = *c.borrow_mut() {
                    if pt_x < 260 {
                        if delta < 0 {
                            s.run_scroll = (s.run_scroll + 1).min(s.tasks.len().saturating_sub(1));
                        } else {
                            s.run_scroll = s.run_scroll.saturating_sub(1);
                        }
                    } else if let Some(rec) = s.tasks.get(s.selected) {
                        if delta < 0 {
                            s.step_scroll = (s.step_scroll + 1).min(rec.steps.len().saturating_sub(1));
                        } else {
                            s.step_scroll = s.step_scroll.saturating_sub(1);
                        }
                    }
                }
            });
            unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = HIST.with(|c| c.borrow().as_ref().and_then(|s| s.hits.hit(x, y)));
            if let Some(h) = hit {
                match h {
                    HistHit::SelectRun(i) => {
                        HIST.with(|c| {
                            if let Some(ref mut s) = *c.borrow_mut() {
                                s.selected = i;
                                s.step_scroll = 0;
                            }
                        });
                    }
                    HistHit::ClearAll => {
                        let cb = HIST.with(|c| {
                            if let Some(ref mut s) = *c.borrow_mut() {
                                s.tasks.clear();
                                s.selected = 0;
                                s.cb.take()
                            } else {
                                None
                            }
                        });
                        if let Some(mut cbs) = cb {
                            (cbs.on_clear)();
                            HIST.with(|c| {
                                if let Some(ref mut s) = *c.borrow_mut() {
                                    s.cb = Some(cbs);
                                }
                            });
                        }
                    }
                    HistHit::ReplaySelected => {
                        let item = HIST.with(|c| {
                            if let Some(ref mut s) = *c.borrow_mut()
                                && let Some(rec) = s.tasks.get(s.selected)
                            {
                                let t = rec.title.clone();
                                s.cb.take().map(|cb| (cb, t))
                            } else {
                                None
                            }
                        });
                        if let Some((mut cbs, t)) = item {
                            (cbs.on_replay)(t);
                            HIST.with(|c| {
                                if let Some(ref mut s) = *c.borrow_mut() {
                                    s.cb = Some(cbs);
                                }
                            });
                        }
                    }
                    HistHit::ShareSelected => {
                        let rec = HIST.with(|c| c.borrow().as_ref().and_then(|s| s.tasks.get(s.selected).cloned()));
                        if let Some(r) = rec {
                            open_share_dialog(&r, |txt| {
                                let cb = HIST.with(|c| c.borrow_mut().as_mut().and_then(|s| s.cb.take()));
                                if let Some(mut cbs) = cb {
                                    (cbs.on_copy)(txt.to_string());
                                    HIST.with(|c| {
                                        if let Some(ref mut s) = *c.borrow_mut() {
                                            s.cb = Some(cbs);
                                        }
                                    });
                                }
                            });
                        }
                    }
                }
                unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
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
                    surf.paint_to_hdc(hdc, |canvas| paint_history(canvas, w as f32, h as f32, dark))
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            HIST.with(|c| *c.borrow_mut() = None);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
