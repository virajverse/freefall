//! Per-monitor transparent click-through overlay window + DrawingStore +
//! 60 Hz tick loop.
//!
//! 1:1 port of `Overlay.swift` and `DrawOverlay.swift`:
//! - Uses `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`
//!   so clicks pass straight through everywhere except over interactive pills
//!   (Stop / Cancel / Now) or drawn shapes/cards.
//! - Uses `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` so screen capture
//!   excludes Freefall unless the user turns on "Let the model see its drawings".

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use freefall_client_core::buddy::BuddyModel;
use freefall_client_core::draw::{AnswerBlock, DrawBoard, DrawItem, DrawShape};
use freefall_client_core::draw_geometry::{Pt, Rect, rect_contains};
use freefall_protocol::draw::{DrawBy, DrawEvent, DrawKind};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetCursorPos, GetWindowLongW,
    HWND_TOPMOST, KillTimer, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowDisplayAffinity, SetWindowLongW, SetWindowPos,
    ShowWindow, WINDOW_DISPLAY_AFFINITY, WINDOW_EX_STYLE, WM_DESTROY, WM_LBUTTONDOWN,
    WM_RBUTTONDOWN, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use super::buddy_paint::paint_overlay_buddy;
use super::d2d::{LayeredSurface, with_d2d};
use super::draw_paint::{DrawHit, hit_test, paint_draw_layer};
use super::theme::{ThemeMode, reduce_motion, resolve_dark};

const WDA_NONE: u32 = 0x0000_0000;
const WDA_EXCLUDEFROMCAPTURE: u32 = 0x0000_0011;

pub struct DrawingStore {
    pub board: DrawBoard,
    pub now: f64,
    pub hover: Option<String>,
    pub paused: bool,
    pub card_frames: HashMap<String, Rect>,
    pub last_moved: HashMap<String, f64>,
    pub on_event: Option<Box<dyn Fn(DrawEvent)>>,
}

impl Default for DrawingStore {
    fn default() -> Self {
        Self::new()
    }
}

impl DrawingStore {
    pub const SETTLE_S: f64 = 0.5;

    pub fn new() -> Self {
        Self {
            board: DrawBoard::new(),
            now: 0.0,
            hover: None,
            paused: false,
            card_frames: HashMap::new(),
            last_moved: HashMap::new(),
            on_event: None,
        }
    }

    pub fn add(&mut self, item: DrawItem, now: f64) -> Result<(), String> {
        if self.paused {
            return Err("draw_paused: the user turned drawing off".into());
        }
        let evicted = self.board.add(item)?;
        for id in evicted {
            self.forget(&id);
        }
        self.now = now;
        Ok(())
    }

    fn forget(&mut self, id: &str) {
        self.card_frames.remove(id);
        self.last_moved.remove(id);
        if self.hover.as_deref() == Some(id) {
            self.hover = None;
        }
    }

    pub fn erase_name(&mut self, name: &str) -> bool {
        let Some(it) = self.board.erase_name(name) else {
            return false;
        };
        self.forget(&it.id);
        true
    }

    pub fn erase_touching(&mut self, r: Rect) -> usize {
        let gone = self.board.erase_touching(r[0], r[1], r[2], r[3]);
        for it in &gone {
            self.forget(&it.id);
        }
        gone.len()
    }

    pub fn clear(&mut self, by_user: bool) {
        let names: Vec<String> = self
            .board
            .items
            .iter()
            .filter_map(|i| i.name().map(str::to_string))
            .collect();
        if self.board.clear() == 0 {
            return;
        }
        self.card_frames.clear();
        self.last_moved.clear();
        self.hover = None;
        if by_user && let Some(ref cb) = self.on_event {
            cb(DrawEvent {
                kind: DrawKind::Cleared,
                ids: (!names.is_empty()).then_some(names),
                by: Some(DrawBy::User),
            });
        }
    }

    pub fn dismiss(&mut self, id: &str, by_user: bool) {
        let Some(it) = self.board.dismiss(id) else {
            return;
        };
        self.forget(&it.id);
        if let Some(ref cb) = self.on_event {
            cb(DrawEvent {
                kind: DrawKind::Dismissed,
                ids: it.name().map(|n| vec![n.to_string()]),
                by: Some(if by_user { DrawBy::User } else { DrawBy::Client }),
            });
        }
    }

    pub fn set_paused(&mut self, on: bool) {
        if on == self.paused {
            return;
        }
        self.paused = on;
        if on {
            self.clear(false);
        }
        if let Some(ref cb) = self.on_event {
            cb(DrawEvent {
                kind: if on { DrawKind::Paused } else { DrawKind::Resumed },
                ids: None,
                by: Some(DrawBy::User),
            });
        }
    }

    pub fn tick(&mut self, t: f64) {
        self.settle_moves(t);
        if !self.board.items.is_empty() {
            let before = self.board.items.len();
            self.board.expire(t);
            if self.board.items.len() != before {
                let ids: std::collections::HashSet<&str> = self.board.items.iter().map(|i| i.id.as_str()).collect();
                self.card_frames.retain(|k, _| ids.contains(k.as_str()));
            }
        }
        self.now = t;
    }

    fn settle_moves(&mut self, t: f64) {
        if self.last_moved.is_empty() {
            return;
        }
        let mut settled = Vec::new();
        self.last_moved.retain(|id, when| {
            let live = self.board.items.iter().any(|i| i.id == *id);
            if !live {
                return false;
            }
            if t - *when >= Self::SETTLE_S {
                settled.push(id.clone());
                return false;
            }
            true
        });
        if settled.is_empty() {
            return;
        }
        if let Some(ref cb) = self.on_event {
            let names: Vec<String> = self
                .board
                .items
                .iter()
                .filter(|i| settled.contains(&i.id))
                .filter_map(|i| i.name().map(str::to_string))
                .collect();
            if !names.is_empty() {
                cb(DrawEvent {
                    kind: DrawKind::Moved,
                    ids: Some(names),
                    by: Some(DrawBy::Client),
                });
            }
        }
    }
}

pub struct DisplayPanel {
    pub hwnd: HWND,
    pub bounds: Rect,
    pub surface: LayeredSurface,
    pub click_through: bool,
    pub was_blank: bool,
}

#[derive(Default)]
pub struct OverlayCallbacks {
    pub on_stop: Option<Box<dyn Fn()>>,
    pub on_confirm: Option<Box<dyn Fn(String, bool)>>,
    pub on_copy_text: Option<Box<dyn Fn(String)>>,
}

pub struct OverlayState {
    pub buddy: BuddyModel,
    pub drawing: DrawingStore,
    pub panels: Vec<DisplayPanel>,
    pub visible_to_capture: bool,
    pub theme_mode: ThemeMode,
    pub pill_rect: Option<Rect>,
    pub stop_rect: Option<Rect>,
    pub cancel_rect: Option<Rect>,
    pub now_rect: Option<Rect>,
    pub callbacks: OverlayCallbacks,
    start_instant: std::time::Instant,
}

impl OverlayState {
    pub fn new() -> Self {
        let ptr = current_pointer();
        Self {
            buddy: BuddyModel::new(ptr),
            drawing: DrawingStore::new(),
            panels: Vec::new(),
            visible_to_capture: false,
            theme_mode: ThemeMode::System,
            pill_rect: None,
            stop_rect: None,
            cancel_rect: None,
            now_rect: None,
            callbacks: OverlayCallbacks::default(),
            start_instant: std::time::Instant::now(),
        }
    }

    pub fn now_s(&self) -> f64 {
        self.start_instant.elapsed().as_secs_f64()
    }
}

thread_local! {
    static OVERLAY: RefCell<Option<Rc<RefCell<OverlayState>>>> = const { RefCell::new(None) };
}

pub struct OverlayManager {
    pub state: Rc<RefCell<OverlayState>>,
}

impl OverlayManager {
    pub fn new() -> Self {
        let state = Rc::new(RefCell::new(OverlayState::new()));
        OVERLAY.with(|cell| *cell.borrow_mut() = Some(state.clone()));
        Self { state }
    }

    pub fn show(&self) -> Result<(), String> {
        self.rebuild()?;
        if let Some(first) = self.state.borrow().panels.first() {
            unsafe {
                let _ = SetTimer(Some(first.hwnd), 42, 16, None);
            }
        }
        Ok(())
    }

    pub fn hide(&self) {
        let mut st = self.state.borrow_mut();
        for p in &st.panels {
            unsafe {
                let _ = KillTimer(Some(p.hwnd), 42);
                let _ = ShowWindow(p.hwnd, SW_HIDE);
            }
        }
        st.panels.clear();
    }

    pub fn set_visible_to_capture(&self, on: bool) {
        let mut st = self.state.borrow_mut();
        st.visible_to_capture = on;
        let aff = WINDOW_DISPLAY_AFFINITY(if on { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE });
        for p in &st.panels {
            unsafe {
                let _ = SetWindowDisplayAffinity(p.hwnd, aff);
            }
        }
    }

    pub fn rebuild(&self) -> Result<(), String> {
        let displays = super::app_picker::list_displays();
        let mut st = self.state.borrow_mut();
        for p in st.panels.drain(..) {
            unsafe {
                let _ = KillTimer(Some(p.hwnd), 42);
                let _ = DestroyWindow(p.hwnd);
            }
        }
        unsafe {
            let class = w!("FreefallOverlay");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(overlay_wndproc),
                lpszClassName: class,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let aff = WINDOW_DISPLAY_AFFINITY(if st.visible_to_capture { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE });
            for d in displays {
                let bx = d.origin[0].round() as i32;
                let by = d.origin[1].round() as i32;
                let bw = d.width_pt.round().max(1.0) as i32;
                let bh = d.height_pt.round().max(1.0) as i32;
                let hwnd = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    class,
                    w!("Freefall Overlay"),
                    WS_POPUP,
                    bx,
                    by,
                    bw,
                    bh,
                    None,
                    None,
                    None,
                    None,
                )
                .map_err(|e| format!("overlay CreateWindowExW: {e}"))?;
                let _ = SetWindowDisplayAffinity(hwnd, aff);
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), bx, by, bw, bh, SWP_NOACTIVATE);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let surf = with_d2d(|ctx| LayeredSurface::new(ctx, bw, bh))?;
                st.panels.push(DisplayPanel {
                    hwnd,
                    bounds: [bx as f64, by as f64, bw as f64, bh as f64],
                    surface: surf,
                    click_through: true,
                    was_blank: false,
                });
            }
        }
        Ok(())
    }
}

pub fn current_pointer() -> Pt {
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_ok() {
            return [pt.x as f64, pt.y as f64];
        }
    }
    [200.0, 200.0]
}

fn set_click_through(hwnd: HWND, click_through: bool) {
    unsafe {
        let mut ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
        if click_through {
            ex |= WS_EX_TRANSPARENT;
        } else {
            ex &= !WS_EX_TRANSPARENT;
        }
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex.0 as i32);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

fn step_overlay() {
    let ptr = current_pointer();
    let mut on_confirm_cb: Option<(String, Box<dyn Fn(String, bool)>)> = None;

    let rc = OVERLAY.with(|cell| cell.borrow().clone());
    let Some(rc) = rc else {
        return;
    };
    {
        let mut st = rc.borrow_mut();
        let mut timed_out_confirm: Option<String> = None;
        let now = st.now_s();
        if let Some(id) = st.buddy.advance(ptr, now) {
            timed_out_confirm = Some(id);
        }
        st.drawing.tick(now);

        let dark = resolve_dark(st.theme_mode);
        let reduce = reduce_motion();

        // Hit-test drawing layer
        let hit = if st.drawing.board.items.is_empty() {
            None
        } else {
            let panel_bounds: Vec<Rect> = st.panels.iter().map(|p| p.bounds).collect();
            let find_bounds = |p: Pt| panel_bounds.iter().copied().find(|&b| rect_contains(b, p));
            with_d2d(|ctx| {
                Ok(hit_test(
                    ptr,
                    &st.drawing.board.items,
                    &st.drawing.card_frames,
                    st.drawing.hover.as_deref(),
                    now,
                    find_bounds,
                    |s, sz, mw| ctx.measure_text(s, sz, 600, false, mw),
                ))
            })
            .ok()
            .flatten()
        };

        st.drawing.hover = match &hit {
            Some(DrawHit::Shape(id)) | Some(DrawHit::Close(id)) => Some(id.clone()),
            _ => None,
        };

        // Render each panel
        let mut new_pill = None;
        let mut new_stop = None;
        let mut new_cancel = None;
        let mut new_now = None;
        let mut new_cards = HashMap::new();

        let panel_count = st.panels.len();
        for idx in 0..panel_count {
            let bounds = st.panels[idx].bounds;
            let hwnd = st.panels[idx].hwnd;
            let items: Vec<DrawItem> = st
                .drawing
                .board
                .items
                .iter()
                .filter(|it| {
                    if it.spec.shape.is_card() {
                        let p = if it.spec.shape == DrawShape::Answer
                            && it.spec.nums.is_empty()
                            && it.spec.element.is_none()
                        {
                            ptr
                        } else {
                            it.place.anchor
                        };
                        rect_contains(bounds, p) || panel_count == 1
                    } else {
                        true
                    }
                })
                .cloned()
                .collect();
            let tip = st.buddy.pose.tip;
            let buddy_on_panel = st.buddy.visible
                && tip[0] >= bounds[0] - 80.0
                && tip[0] <= bounds[0] + bounds[2] + 80.0
                && tip[1] >= bounds[1] - 80.0
                && tip[1] <= bounds[1] + bounds[3] + 80.0;
            let trail_on_panel = !st.buddy.reduce_motion
                && st.buddy.pose.trail.iter().any(|d| rect_contains(bounds, d.point));
            let panel_is_blank = items.is_empty()
                && !buddy_on_panel
                && !trail_on_panel
                && st.buddy.ripple.is_none()
                && st.buddy.confirm.is_none();

            if panel_is_blank && st.panels[idx].was_blank {
                if !st.panels[idx].click_through {
                    st.panels[idx].click_through = true;
                    set_click_through(hwnd, true);
                }
                continue;
            }
            st.panels[idx].was_blank = panel_is_blank;

            let hover = st.drawing.hover.clone();
            let mut panel_cards = HashMap::new();
            let mut p_rects = (None, None, None, None);
            let _ = st.panels[idx].surface.render_and_present(
                hwnd,
                bounds[0] as i32,
                bounds[1] as i32,
                |canvas| {
                    panel_cards = paint_draw_layer(
                        canvas,
                        &items,
                        bounds[0],
                        bounds[1],
                        bounds,
                        ptr,
                        hover.as_deref(),
                        now,
                        reduce,
                        dark,
                    );
                    p_rects = paint_overlay_buddy(canvas, &st.buddy, bounds[0], bounds[1], bounds[2], bounds[3], dark);
                },
            );
            for (k, v) in panel_cards {
                new_cards.insert(k, v);
            }
            if p_rects.0.is_some() {
                new_pill = p_rects.0;
                new_stop = p_rects.1;
                new_cancel = p_rects.2;
                new_now = p_rects.3;
            }
            let over_pill = p_rects.0.is_some_and(|r| rect_contains(r, ptr));
            let over_draw = hit.is_some() && rect_contains(bounds, ptr);
            let should_click_through = !(over_pill || over_draw);
            if st.panels[idx].click_through != should_click_through {
                st.panels[idx].click_through = should_click_through;
                set_click_through(hwnd, should_click_through);
            }
        }
        st.drawing.card_frames = new_cards;
        st.pill_rect = new_pill;
        st.stop_rect = new_stop;
        st.cancel_rect = new_cancel;
        st.now_rect = new_now;

        if let Some(id) = timed_out_confirm.take()
            && let Some(cb) = st.callbacks.on_confirm.take()
        {
            on_confirm_cb = Some((id, cb));
        }
    }
    if let Some((id, cb)) = on_confirm_cb {
        cb(id, false);
        if let Ok(mut st) = rc.try_borrow_mut()
            && st.callbacks.on_confirm.is_none()
        {
            st.callbacks.on_confirm = Some(cb);
        }
    }
}

fn handle_click(right: bool) {
    let ptr = current_pointer();
    let Some(rc) = OVERLAY.with(|cell| cell.borrow().clone()) else {
        return;
    };
    let mut do_stop = false;
    let mut confirm_reply: Option<(String, bool)> = None;
    let mut copy_text: Option<String> = None;

    {
        let mut st = rc.borrow_mut();
        let now = st.now_s();
            if !right {
                if st.stop_rect.is_some_and(|r| rect_contains(r, ptr)) {
                    do_stop = true;
                } else if st.cancel_rect.is_some_and(|r| rect_contains(r, ptr)) {
                    confirm_reply = st.buddy.answer_confirm(false, None, Some(ptr), now);
                } else if st.now_rect.is_some_and(|r| rect_contains(r, ptr)) {
                    confirm_reply = st.buddy.answer_confirm(true, None, Some(ptr), now);
                }
            }
            if !do_stop && confirm_reply.is_none() {
                let panel_bounds: Vec<Rect> = st.panels.iter().map(|p| p.bounds).collect();
                let find_bounds = |p: Pt| panel_bounds.iter().copied().find(|&b| rect_contains(b, p));
                let hit = with_d2d(|ctx| {
                    Ok(hit_test(
                        ptr,
                        &st.drawing.board.items,
                        &st.drawing.card_frames,
                        st.drawing.hover.as_deref(),
                        now,
                        find_bounds,
                        |s, sz, mw| ctx.measure_text(s, sz, 600, false, mw),
                    ))
                })
                .ok()
                .flatten();

                match hit {
                    Some(DrawHit::Close(id)) | Some(DrawHit::Shape(id)) => {
                        if right {
                            st.drawing.clear(true);
                        } else {
                            st.drawing.dismiss(&id, true);
                        }
                    }
                    Some(DrawHit::Card(id)) => {
                        if let Some(&r) = st.drawing.card_frames.get(&id)
                            && let Some(it) = st.drawing.board.items.iter().find(|i| i.id == id)
                            && it.spec.shape == DrawShape::Answer
                        {
                            let copy_r = [r[0] + r[2] - 84.0, r[1] + 9.0, 48.0, 22.0];
                            if rect_contains(copy_r, ptr) {
                                copy_text = Some(AnswerBlock::plain(it.spec.text.as_deref().unwrap_or("")));
                            } else {
                                st.drawing.dismiss(&id, true);
                            }
                        } else {
                            st.drawing.dismiss(&id, true);
                        }
                    }
                    None => {}
                }
            }
        }

    let (stop_cb, confirm_cb, copy_cb) = {
        let mut st = rc.borrow_mut();
        (
            if do_stop { st.callbacks.on_stop.take() } else { None },
            confirm_reply.as_ref().and_then(|_| st.callbacks.on_confirm.take()),
            copy_text.as_ref().and_then(|_| st.callbacks.on_copy_text.take()),
        )
    };
    if let Some(cb) = stop_cb {
        cb();
        if let Ok(mut st) = rc.try_borrow_mut()
            && st.callbacks.on_stop.is_none()
        {
            st.callbacks.on_stop = Some(cb);
        }
    }
    if let Some((cid, ok)) = confirm_reply
        && let Some(cb) = confirm_cb
    {
        cb(cid, ok);
        if let Ok(mut st) = rc.try_borrow_mut()
            && st.callbacks.on_confirm.is_none()
        {
            st.callbacks.on_confirm = Some(cb);
        }
    }
    if let Some(txt) = copy_text
        && let Some(cb) = copy_cb
    {
        cb(txt);
        if let Ok(mut st) = rc.try_borrow_mut()
            && st.callbacks.on_copy_text.is_none()
        {
            st.callbacks.on_copy_text = Some(cb);
        }
    }
}

extern "system" fn overlay_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            step_overlay();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            handle_click(false);
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            handle_click(true);
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), 42);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
