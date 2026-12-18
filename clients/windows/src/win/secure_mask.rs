//! Best-effort Windows UI Automation scan for password-field rectangles.
//!
//! The focused element is checked on every frame. If UIA cannot identify it,
//! the frame is withheld. Password bounds from the focused app and foreground
//! app are blacked out in pixels before the frame is encoded.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement,
    IUIAutomationElementArray, TreeScope_Subtree,
    UIA_BoundingRectanglePropertyId, UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId, UIA_PROPERTY_ID,
    UIA_ProcessIdPropertyId,
};
use windows::core::Interface;

use super::probe;

const MAX_NODES: usize = 1500;
const MAX_DEPTH: usize = 40;
const SCAN_BUDGET: Duration = Duration::from_millis(300);
const UIA_CONNECTION_TIMEOUT_MS: u32 = 100;
const UIA_TRANSACTION_TIMEOUT_MS: u32 = 250;

pub struct SecureFieldMask {
    automation: IUIAutomation,
    cache: IUIAutomationCacheRequest,
}

impl SecureFieldMask {
    pub fn new() -> Result<Self, String> {
        // SAFETY: the session worker initialized COM before constructing capture.
        let automation: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("capture: password protection could not start UI Automation: {e}"))?;
        // Bound calls into unresponsive UI Automation providers when the
        // IUIAutomation2 interface is available. Some Windows builds do not
        // expose it (E_NOINTERFACE); password protection must still work.
        if let Ok(automation2) = automation.cast::<IUIAutomation2>() {
            unsafe {
                let _ = automation2.SetConnectionTimeout(UIA_CONNECTION_TIMEOUT_MS);
                let _ = automation2.SetTransactionTimeout(UIA_TRANSACTION_TIMEOUT_MS);
            }
        }
        let cache = unsafe { automation.CreateCacheRequest() }
            .map_err(|e| format!("capture: password protection cache setup failed: {e}"))?;
        for property in [
            UIA_IsPasswordPropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_ProcessIdPropertyId,
        ] {
            unsafe { cache.AddProperty(UIA_PROPERTY_ID(property.0)) }
                .map_err(|e| format!("capture: password protection cache setup failed: {e}"))?;
        }
        unsafe { cache.SetTreeScope(TreeScope_Subtree) }
            .map_err(|e| format!("capture: password protection cache setup failed: {e}"))?;
        let condition = unsafe { automation.ControlViewCondition() }
            .map_err(|e| format!("capture: password protection cache setup failed: {e}"))?;
        unsafe { cache.SetTreeFilter(&condition) }
            .map_err(|e| format!("capture: password protection cache setup failed: {e}"))?;
        Ok(Self { automation, cache })
    }

    /// Return secure bounds in global screen pixels. `target_pid` restricts a
    /// Private-mode capture to its bound app; full-screen mode also scans the
    /// process holding keyboard focus and the foreground process.
    pub fn rects(&self, target_pid: Option<u32>) -> Result<Vec<[f64; 4]>, String> {
        let focused = unsafe { self.automation.GetFocusedElementBuildCache(&self.cache) }
            .map_err(|e| format!("capture: password protection cannot verify the focused field: {e}"))?;
        let focused_pid = cached_pid(&focused)
            .filter(|pid| *pid != 0)
            .ok_or_else(|| "capture: password protection cannot identify the focused app; no frame sent".to_string())?;
        let mut rects = Vec::new();
        let focused_password = unsafe { focused.CachedIsPassword() }
            .map_err(|e| format!("capture: password protection cannot verify the focused field: {e}"))?
            .as_bool();
        if focused_password && target_pid.is_none_or(|pid| pid == focused_pid) {
            rects.push(
                cached_rect(&focused)
                    .ok_or_else(|| "capture: password field bounds are unavailable; no frame sent".to_string())?,
            );
        }

        let front_pid = if target_pid.is_none() {
            let foreground = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
            let pid = probe::pid_of(foreground);
            Some((pid != 0).then_some(pid).ok_or_else(|| {
                "capture: password protection cannot identify the foreground app; no frame sent".to_string()
            })?)
        } else {
            None
        };
        let mut processes = Vec::new();
        if let Some(pid) = target_pid {
            processes.push(pid);
        } else {
            processes.push(focused_pid);
            if let Some(pid) = front_pid
                && !processes.contains(&pid)
            {
                processes.push(pid);
            }
        }

        let deadline = Instant::now() + SCAN_BUDGET;
        let mut budget = MAX_NODES;
        for pid in processes {
            self.scan_process(pid, deadline, &mut budget, &mut rects)?;
        }
        Ok(rects)
    }

    fn scan_process(
        &self,
        pid: u32,
        deadline: Instant,
        budget: &mut usize,
        out: &mut Vec<[f64; 4]>,
    ) -> Result<(), String> {
        let mut roots = HashSet::new();
        for (hwnd, info) in probe::windows() {
            if *budget == 0 || Instant::now() >= deadline {
                return Err("capture: password protection scan exceeded its limit; no frame sent".into());
            }
            if !info.on_screen || info.owner.pid != pid {
                continue;
            }
            let (_, root_hwnd) = probe::owner_of(probe::hwnd(hwnd));
            if !roots.insert(root_hwnd) {
                continue;
            }
            let root = unsafe {
                self.automation
                    .ElementFromHandleBuildCache(probe::hwnd(root_hwnd), &self.cache)
            }
            .map_err(|e| format!("capture: password protection cannot inspect a window: {e}; no frame sent"))?;
            self.walk(&root, deadline, budget, 0, out)?;
        }
        Ok(())
    }

    fn walk(
        &self,
        element: &IUIAutomationElement,
        deadline: Instant,
        budget: &mut usize,
        depth: usize,
        out: &mut Vec<[f64; 4]>,
    ) -> Result<(), String> {
        if *budget == 0 || depth > MAX_DEPTH || Instant::now() >= deadline {
            return Err("capture: password protection scan exceeded its limit; no frame sent".into());
        }
        *budget -= 1;
        let is_password = unsafe { element.CachedIsPassword() }
            .map_err(|e| format!("capture: password protection cannot inspect a control: {e}; no frame sent"))?;
        if is_password.as_bool() {
            let offscreen = unsafe { element.CachedIsOffscreen() }
                .map_err(|e| format!("capture: password protection cannot locate a field: {e}; no frame sent"))?;
            if offscreen.as_bool() {
                return Ok(());
            }
            out.push(cached_rect(element).ok_or_else(|| {
                "capture: password field bounds are unavailable; no frame sent".to_string()
            })?);
            return Ok(()); // never inspect descendants of a password field
        }
        // GetCachedChildren can succeed with a null pointer for a leaf. The
        // generated wrapper maps that to an error, so inspect the HRESULT and
        // pointer separately to distinguish a leaf from an unavailable tree.
        let mut raw = std::ptr::null_mut();
        unsafe { (element.vtable().GetCachedChildren)(element.as_raw(), &mut raw) }
            .ok()
            .map_err(|e| format!("capture: password protection cannot inspect children: {e}; no frame sent"))?;
        if raw.is_null() {
            return Ok(());
        }
        let children = unsafe { IUIAutomationElementArray::from_raw(raw) };
        let count = unsafe { children.Length() }
            .map_err(|e| format!("capture: password protection cannot enumerate controls: {e}; no frame sent"))?
            .max(0) as usize;
        for i in 0..count {
            let child = unsafe { children.GetElement(i as i32) }
                .map_err(|e| format!("capture: password protection cannot inspect a child: {e}; no frame sent"))?;
            self.walk(&child, deadline, budget, depth + 1, out)?;
        }
        Ok(())
    }
}

fn cached_pid(element: &IUIAutomationElement) -> Option<u32> {
    let pid = unsafe { element.CachedProcessId().ok()? };
    u32::try_from(pid).ok()
}

fn cached_rect(element: &IUIAutomationElement) -> Option<[f64; 4]> {
    let r = unsafe { element.CachedBoundingRectangle().ok()? };
    if r.right <= r.left || r.bottom <= r.top {
        return None;
    }
    Some([
        r.left as f64,
        r.top as f64,
        (r.right - r.left) as f64,
        (r.bottom - r.top) as f64,
    ])
}
