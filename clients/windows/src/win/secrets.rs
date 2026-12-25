//! Secret fields on screen, for the capture to paint over before a frame
//! leaves the client. One UI Automation query per window: the text fields
//! (ControlType Edit) under it, with IsPassword, the names and the bounding
//! rectangle cached; `uia::looks_secret` catches fields whose app does not
//! set IsPassword. Nothing read here is sent anywhere: only the rectangles
//! are used, to blank those pixels.
//!
//! The query has short UIA timeouts, so an app that does not answer delays
//! a frame by at most about a quarter of a second; its fields are then not
//! blanked in that frame (`Found::incomplete`).

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    IUIAutomation, IUIAutomationCacheRequest, IUIAutomationCondition, TreeScope_Subtree, UIA_AutomationIdPropertyId,
    UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId, UIA_HelpTextPropertyId,
    UIA_IsPasswordPropertyId, UIA_NamePropertyId, UIA_PROPERTY_ID,
};

use crate::uia;

/// Per UIA call; a window whose app does not answer in time is skipped.
const TIMEOUT_MS: u32 = 250;

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("secrets: {what}: {e}")
}

pub struct Secrets {
    uia: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    edits: IUIAutomationCondition,
}

/// Secret fields found, in screen coordinates `[x, y, width, height]`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Found {
    pub rects: Vec<[f64; 4]>,
    /// A window could not be asked (no answer in time, closed, no UIA).
    pub incomplete: bool,
}

impl Secrets {
    pub fn new() -> Result<Secrets, String> {
        // SAFETY: COM is initialized (MTA) by win::init before any backend.
        unsafe {
            let uia = super::ax::client(TIMEOUT_MS).map_err(err("CUIAutomation"))?;
            let cache = uia.CreateCacheRequest().map_err(err("cache request"))?;
            for id in [
                UIA_BoundingRectanglePropertyId,
                UIA_ControlTypePropertyId,
                UIA_IsPasswordPropertyId,
                UIA_NamePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_HelpTextPropertyId,
                UIA_ClassNamePropertyId,
            ] {
                cache.AddProperty(id).map_err(err("cache property"))?;
            }
            let edits = uia
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(uia::control::EDIT))
                .map_err(err("condition"))?;
            Ok(Secrets { uia, cache, edits })
        }
    }

    /// The secret fields under each window.
    pub fn find(&self, windows: &[HWND]) -> Found {
        let mut found = Found::default();
        for &hwnd in windows {
            match self.under(hwnd) {
                Ok(rects) => found.rects.extend(rects),
                Err(_) => found.incomplete = true,
            }
        }
        found
    }

    fn under(&self, hwnd: HWND) -> Result<Vec<[f64; 4]>, String> {
        // SAFETY: UIA client calls on this thread's COM apartment; every
        // result is checked, and a closed window only fails the call.
        unsafe {
            let root = self.uia.ElementFromHandle(hwnd).map_err(err("window"))?;
            let all = root
                .FindAllBuildCache(TreeScope_Subtree, &self.edits, &self.cache)
                .map_err(err("find"))?;
            let mut out = Vec::new();
            for i in 0..all.Length().unwrap_or(0) {
                let Ok(e) = all.GetElement(i) else { continue };
                let text = |id: UIA_PROPERTY_ID| {
                    e.GetCachedPropertyValue(id)
                        .ok()
                        .and_then(|v| windows::core::BSTR::try_from(&v).ok())
                        .map(|b| b.to_string())
                        .unwrap_or_default()
                };
                // Unknown reads as a secret, as in the element table.
                let is_password = e.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(true);
                let secret = is_password
                    || uia::looks_secret(
                        uia::control::EDIT,
                        &text(UIA_NamePropertyId),
                        &text(UIA_AutomationIdPropertyId),
                        &text(UIA_HelpTextPropertyId),
                        &text(UIA_ClassNamePropertyId),
                    );
                if !secret {
                    continue;
                }
                let r = e.CachedBoundingRectangle().unwrap_or_default();
                if r.right > r.left && r.bottom > r.top {
                    out.push([
                        r.left as f64,
                        r.top as f64,
                        (r.right - r.left) as f64,
                        (r.bottom - r.top) as f64,
                    ]);
                }
            }
            Ok(out)
        }
    }
}
