//! Shows where the next window change happens ([`crate::cue`]): the real
//! pointer glides there and a ring is drawn. It never clicks, and it gives
//! way: to the person's own hand, and to the agent's next input.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use windolive_client_core::marks::Mark;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetWindowLongPtrW, GetWindowRect, IsIconic, WS_EX_LAYOUTRTL, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX,
};

use super::{input, marks, monitor, shell};
use crate::cue::{self, Area, Frame};
use crate::launch::WindowAction;

/// On for full-screen sessions with real control only.
static ON: AtomicBool = AtomicBool::new(false);
/// The newest cue. An older one stops at its next step.
static LATEST: AtomicU64 = AtomicU64::new(0);
/// Held for each pointer step, so no step lands after `stop` returned.
static HAND: Mutex<()> = Mutex::new(());

fn hand() -> MutexGuard<'static, ()> {
    HAND.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn set_on(on: bool) {
    ON.store(on, Ordering::SeqCst);
}

/// End any glide. Called before the agent's own input: a late step would
/// move the pointer between its move and its click.
pub fn stop() -> u64 {
    let _hand = hand();
    LATEST.fetch_add(1, Ordering::SeqCst) + 1
}

/// Glide to `to`, unless a newer cue, the agent's input or the person's
/// takes over on the way.
fn glide(id: u64, to: (i32, i32)) {
    let hands = monitor::user_input_count();
    let mut p = POINT::default();
    // SAFETY: plain reads of the pointer and the mouse buttons.
    let free = unsafe { GetCursorPos(&mut p).is_ok() && (1..=2).all(|b| GetAsyncKeyState(b) >= 0) };
    if !free || hands == u64::MAX {
        return;
    }
    for (x, y) in cue::path((p.x as f64, p.y as f64), (to.0 as f64, to.1 as f64)) {
        {
            let _hand = hand();
            if LATEST.load(Ordering::SeqCst) != id || monitor::user_input_count() != hands {
                return;
            }
            if !input::move_pointer(x, y) {
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(cue::STEP_MS));
    }
}

fn ring(at: (i32, i32), scale: f64) {
    let mark = Mark::Circle {
        x: at.0 as f64,
        y: at.1 as f64,
        r: 20.0 * scale,
    };
    marks::show_for(&[mark], cue::RING_MS);
}

fn area(r: &RECT) -> Area {
    [r.left, r.top, r.right - r.left, r.bottom - r.top]
}

fn frame(h: HWND) -> Option<Frame> {
    let (mut outer, mut shown, mut buttons) = (RECT::default(), RECT::default(), RECT::default());
    let size = size_of::<RECT>() as u32;
    // SAFETY: valid out structures of the size given; a stale window fails.
    unsafe {
        if IsIconic(h).as_bool() || GetWindowRect(h, &mut outer).is_err() {
            return None;
        }
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut shown as *mut RECT as _, size).is_err() {
            shown = outer;
        }
        // Counted from the window's own corner, its unseen border included.
        let known = DwmGetWindowAttribute(h, DWMWA_CAPTION_BUTTON_BOUNDS, &mut buttons as *mut RECT as _, size).is_ok();
        let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
        let [x, y, w, hh] = area(&buttons);
        Some(Frame {
            window: area(&shown),
            buttons: known.then_some([outer.left + x, outer.top + y, w, hh]),
            three: style & (WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0) != 0,
            mirrored: GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_LAYOUTRTL.0 != 0,
            scale: GetDpiForWindow(h).max(96) as f64 / 96.0,
        })
    }
}

/// Where to point for `action` on `h`, when that spot of it can be seen.
fn seen_spot(h: HWND, action: WindowAction) -> Option<((i32, i32), f64)> {
    let f = frame(h)?;
    let at = cue::spot(action, &f)?;
    (input::root_at(at.0 as f64, at.1 as f64) == h.0 as isize).then_some((at, f.scale))
}

/// Point at what is about to be done to `h`. Returns once the pointer is
/// there (under 0.1 s); false when the spot cannot be seen.
pub fn before(h: HWND, action: WindowAction) -> bool {
    if !ON.load(Ordering::SeqCst) {
        return false;
    }
    let Some((at, scale)) = seen_spot(h, action) else {
        return false;
    };
    let id = stop();
    ring(at, scale);
    glide(id, at);
    true
}

/// Point at a window that has just come to the front, without waiting.
pub fn arrived(h: HWND) {
    if !ON.load(Ordering::SeqCst) {
        return;
    }
    let (id, raw) = (stop(), h.0 as isize);
    std::thread::spawn(move || {
        if let Some((at, scale)) = seen_spot(super::probe::hwnd(raw), WindowAction::Front) {
            if LATEST.load(Ordering::SeqCst) == id {
                ring(at, scale);
            }
            glide(id, at);
        }
    });
}

/// Point at the app's button on the taskbar while Windows starts it. The
/// pointer stops just above the bar: resting on a button opens a preview.
pub fn starting(app: &str) {
    if app.is_empty() || !ON.load(Ordering::SeqCst) {
        return;
    }
    let (id, app) = (stop(), app.to_string());
    std::thread::spawn(move || {
        let Some(b) = cue::taskbar_button(&app, &shell::taskbar_buttons()) else {
            return;
        };
        if LATEST.load(Ordering::SeqCst) != id {
            return; // it is open already
        }
        let x = b[0] + b[2] / 2;
        ring((x, b[1] + b[3] / 2), b[3] as f64 / 48.0);
        glide(id, (x, b[1] - 6));
    });
}
