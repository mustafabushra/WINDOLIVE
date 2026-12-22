//! The layer the marks are drawn on ([`crate::marks`]): one window over the
//! apps that takes no click and no focus and is left out of the screenshots
//! the brain gets. It is as big as what is on it, and goes by itself.

use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

use windolive_client_core::marks::Mark;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteObject, HFONT, MONITOR_DEFAULTTONEAREST, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::ui::{self, Dib};
use crate::marks::{BADGE_TEXT, LABEL_TEXT, Rect, lay_out};

const WM_MARKS: u32 = WM_APP + 1;
const TIMER_GONE: usize = 1;

static LAYER: AtomicIsize = AtomicIsize::new(0);
static MARKS: Mutex<Vec<Mark>> = Mutex::new(Vec::new());
/// How long the marks stay when not as long as their kind does (0: as usual).
static BRIEF_MS: AtomicU32 = AtomicU32::new(0);

/// Makes the layer, hidden, on this (the UI) thread.
pub fn create(instance: HINSTANCE) -> Result<(), String> {
    // SAFETY: a window class and a window of this thread.
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(layer_proc),
            hInstance: instance,
            lpszClassName: w!("WindoliveMarks"),
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return Err("marks: cannot register the window class".into());
        }
        let h = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            w!("WindoliveMarks"),
            w!(""),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(|e| format!("marks window: {e}"))?;
        // Never in a screenshot the brain gets (Windows 10 2004 and later).
        if std::env::var("WINDOLIVE_APP_SHOTS").is_err() {
            let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
        }
        LAYER.store(h.0 as isize, Ordering::SeqCst);
    }
    Ok(())
}

/// Adds `marks` to the screen; none takes them all away. From any thread.
/// Without the app's windows (the command line client) nothing is drawn.
pub fn show(marks: &[Mark]) {
    show_for(marks, 0);
}

/// [`show`] for `ms` milliseconds (0: as long as their kind of mark stays).
/// Brief marks never join lasting ones: they would take them along.
pub fn show_for(marks: &[Mark], ms: u32) {
    let v = LAYER.load(Ordering::SeqCst);
    if v == 0 {
        return;
    }
    if let Ok(mut now) = MARKS.lock() {
        if marks.is_empty() {
            if now.is_empty() {
                return; // before every action: most have nothing to take away
            }
            now.clear();
        }
        if ms > 0 || BRIEF_MS.load(Ordering::SeqCst) > 0 {
            now.clear();
        }
        BRIEF_MS.store(ms, Ordering::SeqCst);
        now.extend_from_slice(marks);
        let extra = now.len().saturating_sub(crate::marks::MAX_MARKS);
        now.drain(..extra);
    }
    // SAFETY: posting to our own window; a closed one only drops it.
    unsafe {
        let _ = PostMessageW(Some(HWND(v as _)), WM_MARKS, WPARAM(0), LPARAM(0));
    }
}

/// The layer's window (for the screenshot check).
pub fn window() -> Option<HWND> {
    let v = LAYER.load(Ordering::SeqCst);
    (v != 0).then_some(HWND(v as _))
}

struct Fonts {
    label: HFONT,
    number: HFONT,
}

impl Drop for Fonts {
    fn drop(&mut self) {
        // SAFETY: fonts we made, no longer selected anywhere.
        unsafe {
            let _ = DeleteObject(self.label.into());
            let _ = DeleteObject(self.number.into());
        }
    }
}

/// The scale of the monitor `m` is on.
fn scale_at(m: &Mark) -> f32 {
    let (x, y) = match m {
        Mark::Point { x, y, .. } | Mark::Circle { x, y, .. } => (*x, *y),
        Mark::Arrow { x2, y2, .. } => (*x2, *y2),
        Mark::Outline { rect, .. } | Mark::Number { rect, .. } => (rect[0], rect[1]),
    };
    let (mut dx, mut dy) = (96, 96);
    // SAFETY: plain queries.
    unsafe {
        let monitor = MonitorFromPoint(
            POINT {
                x: x as i32,
                y: y as i32,
            },
            MONITOR_DEFAULTTONEAREST,
        );
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    }
    dx.max(96) as f32 / 96.0
}

fn redraw(h: HWND) {
    let marks = MARKS.lock().map(|m| m.clone()).unwrap_or_default();
    // SAFETY: plain reads.
    let screen = unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN) as f32,
            GetSystemMetrics(SM_YVIRTUALSCREEN) as f32,
            GetSystemMetrics(SM_CXVIRTUALSCREEN) as f32,
            GetSystemMetrics(SM_CYVIRTUALSCREEN) as f32,
        )
    };
    let k = marks.last().map_or(1.0, scale_at);
    let px = |v: f32| (v * k).round() as i32;
    let fonts = Fonts {
        label: ui::font(px(15.0), 600, "Segoe UI"),
        number: ui::font(px(13.0), 700, "Segoe UI"),
    };
    let font = |number: bool| if number { fonts.number } else { fonts.label };
    let picture = lay_out(&marks, k, screen, |s, number| ui::width_of(font(number), s) as f32);
    let drawn = picture.and_then(|p| {
        let mut c = p.draw();
        let saved = c.alphas();
        let mut dib = Dib::new(c.w, c.h)?;
        dib.load(&c);
        for pill in &p.pills {
            let (x, y) = (pill.rect.x - p.rect.x, pill.rect.y - p.rect.y);
            let r = RECT {
                left: x as i32,
                top: y as i32,
                right: (x + pill.rect.w) as i32,
                bottom: (y + pill.rect.h) as i32,
            };
            let ink = if pill.number { BADGE_TEXT } else { LABEL_TEXT };
            ui::text(
                dib.dc(),
                font(pill.number),
                &pill.text,
                r,
                ink,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        dib.store(&mut c);
        c.restore_alpha(&saved);
        dib.load(&c);
        ui::update_layered(h, &dib, p.rect.x as i32, p.rect.y as i32);
        Some(match BRIEF_MS.load(Ordering::SeqCst) {
            0 => p.stays_ms(),
            ms => ms,
        })
    });
    // SAFETY: our own window, on its thread.
    unsafe {
        match drawn {
            Some(ms) => {
                let _ = SetWindowPos(
                    h,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
                SetTimer(Some(h), TIMER_GONE, ms, None);
            }
            None => {
                let _ = KillTimer(Some(h), TIMER_GONE);
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }
}

unsafe extern "system" fn layer_proc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let done = std::panic::catch_unwind(|| match msg {
        WM_MARKS => {
            redraw(h);
            true
        }
        WM_TIMER if wparam.0 == TIMER_GONE => {
            if let Ok(mut m) = MARKS.lock() {
                m.clear();
            }
            redraw(h);
            true
        }
        _ => false,
    });
    match (done, msg) {
        (Ok(true), _) => LRESULT(0),
        (_, WM_NCHITTEST) => LRESULT(HTTRANSPARENT as isize),
        // SAFETY: default handling of our own window's message.
        _ => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
}
