//! The user-input monitor: WH_KEYBOARD_LL and WH_MOUSE_LL on a thread of its
//! own with a message loop. Every event is passed on (CallNextHookEx); a copy
//! goes to the session through a channel, via [`crate::hooks`]. Esc twice
//! stops everything; other user input while the agent works takes over.
//!
//! Windows may remove a low-level hook without a word (a call that runs past
//! LowLevelHooksTimeout). Input the hooks never saw is caught by comparing
//! GetLastInputInfo with the newest event they did see (`hooks::HookWatch`):
//! it counts as the user's (a working agent stops) and the hooks are put
//! back. If they cannot be, the session stops as on Esc twice.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windolive_client_core::safety::UserEvent;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
    PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP,
    WM_QUIT,
};

use crate::hooks::{self, Pumped};

static SINK: OnceLock<Mutex<Option<Sender<UserEvent>>>> = OnceLock::new();
/// Set when GetMessageW fails on the hook thread (the hooks are gone).
static LOST: AtomicBool = AtomicBool::new(false);
static CLOCK: OnceLock<Instant> = OnceLock::new();
/// The tick of the newest event a hook saw (the agent's own included).
static LAST_SEEN: AtomicU32 = AtomicU32::new(0);
/// Hooks that missed input, noticed by `user_input_count` between two
/// drains: `drain` reports it to the session.
static MISSED: AtomicBool = AtomicBool::new(false);
static WATCH: Mutex<hooks::HookWatch> = Mutex::new(hooks::HookWatch::new());
/// Thread message: unhook and hook again.
const REHOOK: u32 = WM_APP + 1;
/// Thread message, tests only: unhook and say nothing, as Windows does when
/// a hook call times out.
const DROP_HOOKS: u32 = WM_APP + 2;
/// The hook thread, for REHOOK.
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
/// The process is closing (the app's Quit, Ctrl+C in the terminal): the
/// running session stops as on Esc twice, typing stops at once, and no new
/// run starts. Never cleared.
static CLOSING: AtomicBool = AtomicBool::new(false);

/// Stop the running task as Esc twice does, because the process is about to
/// end: what the agent holds is let go and the brain is told, instead of
/// keys left down in Windows when the process goes. Safe from any thread
/// (the app's window thread, the console's Ctrl+C thread).
pub fn close() {
    CLOSING.store(true, Ordering::SeqCst);
}

/// The control bar's Stop: one stop of the running task, as Esc twice, and
/// unlike `close` it is used up by the next `drain`, so the next task runs.
/// Counted as the user's input too, so typing in progress stops at once.
static STOP_ONCE: AtomicBool = AtomicBool::new(false);

/// Stop the running task as Esc twice does. Safe from any thread; kept
/// until the task's monitor sees it, even one that has not started yet.
pub fn stop_task() {
    STOP_ONCE.store(true, Ordering::SeqCst);
    USER_INPUT.fetch_add(1, Ordering::SeqCst);
}

/// The task ended: a stop it never used must not stop the next one.
pub fn stop_used_up() {
    STOP_ONCE.store(false, Ordering::SeqCst);
}

/// A stop is waiting for the task, which has not begun to look for one.
pub fn stop_waits() -> bool {
    STOP_ONCE.load(Ordering::SeqCst) || closing()
}

pub fn closing() -> bool {
    CLOSING.load(Ordering::SeqCst)
}

/// GetLastInputInfo's tick, if it answers.
fn last_input_tick() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: a valid, sized out struct.
    unsafe { GetLastInputInfo(&mut info) }.as_bool().then_some(info.dwTime)
}

/// Did the hooks miss input? Once they did: count it as the user's, mark it
/// for `drain`, and ask the hook thread to put the hooks back.
fn check_missed() {
    let Some(last_input) = last_input_tick() else { return };
    let missed = WATCH
        .lock()
        .map(|mut w| w.missed(last_input, LAST_SEEN.load(Ordering::SeqCst), now()))
        .unwrap_or(false);
    if missed {
        // It counts as a key, though no key was seen: the log tells them apart.
        super::app::log("input: Windows had input that Windolive's own watch did not see");
        USER_INPUT.fetch_add(1, Ordering::SeqCst);
        MISSED.store(true, Ordering::SeqCst);
        // Nothing unseen is reported twice.
        LAST_SEEN.store(last_input, Ordering::SeqCst);
        let thread = HOOK_THREAD.load(Ordering::SeqCst);
        // SAFETY: a thread message to our own hook thread.
        if thread == 0 || unsafe { PostThreadMessageW(thread, REHOOK, WPARAM(0), LPARAM(0)) }.is_err() {
            LOST.store(true, Ordering::SeqCst);
        }
    }
}

/// Both hooks on this thread, or none.
unsafe fn hook() -> Option<(HHOOK, HHOOK)> {
    // SAFETY: called on the hook thread, which runs the message loop.
    unsafe {
        let module = GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0));
        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), module, 0);
        let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), module, 0);
        match (kb, ms) {
            (Ok(kb), Ok(ms)) => Some((kb, ms)),
            (kb, ms) => {
                if let Ok(h) = kb {
                    let _ = UnhookWindowsHookEx(h);
                }
                if let Ok(h) = ms {
                    let _ = UnhookWindowsHookEx(h);
                }
                None
            }
        }
    }
}

fn now() -> f64 {
    CLOCK.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Key or button presses and scrolls by the user (not the agent's own
/// tagged input), counted on the hook thread. Drive mode reads it between
/// typed characters to stop a long line at once (`keys::TypingWatch`); the
/// events still go to the session, which decides Esc twice or a takeover.
static USER_INPUT: AtomicU64 = AtomicU64::new(0);

/// The user-input count; `u64::MAX` once the hooks are lost (Esc twice can
/// no longer be seen) or the process is closing, so typing stops.
pub fn user_input_count() -> u64 {
    check_missed();
    if LOST.load(Ordering::SeqCst) || closing() {
        return u64::MAX;
    }
    USER_INPUT.load(Ordering::SeqCst)
}

fn forward(e: Option<UserEvent>) {
    if let Some(e) = &e
        && hooks::counts_as_user_input(e)
    {
        USER_INPUT.fetch_add(1, Ordering::SeqCst);
    }
    if let (Some(e), Some(sink)) = (e, SINK.get())
        && let Ok(guard) = sink.lock()
        && let Some(tx) = guard.as_ref()
    {
        let _ = tx.send(e);
    }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        LAST_SEEN.store(k.time, Ordering::SeqCst);
        forward(hooks::keyboard(wparam.0 as u32, k.vkCode, k.dwExtraInfo, now()));
    }
    // SAFETY: always pass the event on; the monitor never swallows input.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lparam points to an MSLLHOOKSTRUCT.
        let m = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        LAST_SEEN.store(m.time, Ordering::SeqCst);
        forward(hooks::mouse(wparam.0 as u32, m.dwExtraInfo, now()));
    }
    // SAFETY: as above.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

pub struct Monitor {
    rx: Receiver<UserEvent>,
    thread: u32,
}

impl Monitor {
    /// Install both hooks. One monitor per process.
    pub fn start() -> Result<Monitor, String> {
        if closing() {
            return Err("stopped: Windolive is closing".into());
        }
        let (tx, rx) = channel();
        let sink = SINK.get_or_init(|| Mutex::new(None));
        *sink.lock().map_err(|_| "monitor: poisoned")? = Some(tx);
        now();
        let (ready_tx, ready_rx) = channel::<Result<u32, String>>();
        std::thread::Builder::new()
            .name("windolive-input-monitor".into())
            .spawn(move || {
                // SAFETY: hooks are installed and removed on this thread, which
                // runs the message loop they need.
                unsafe {
                    let Some((mut kb, mut ms)) = hook() else {
                        let _ = ready_tx.send(Err("monitor: cannot install the low-level hooks".into()));
                        return;
                    };
                    let _ = ready_tx.send(Ok(GetCurrentThreadId()));
                    let mut msg = MSG::default();
                    loop {
                        match hooks::pumped(GetMessageW(&mut msg, None, 0, 0).0) {
                            Pumped::Message if msg.hwnd.0.is_null() && msg.message == REHOOK => {
                                // Windows may have dropped them already: unhooking
                                // a removed hook only fails.
                                let _ = UnhookWindowsHookEx(kb);
                                let _ = UnhookWindowsHookEx(ms);
                                match hook() {
                                    Some((k, m)) => (kb, ms) = (k, m),
                                    None => {
                                        // No hooks: Esc twice cannot be seen, stop.
                                        LOST.store(true, Ordering::SeqCst);
                                        return;
                                    }
                                }
                            }
                            Pumped::Message if msg.hwnd.0.is_null() && msg.message == DROP_HOOKS => {
                                let _ = UnhookWindowsHookEx(kb);
                                let _ = UnhookWindowsHookEx(ms);
                            }
                            Pumped::Message => {
                                let _ = TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                            Pumped::Quit => break,
                            Pumped::Failed => {
                                // Never spin on -1: end the loop and stop the session.
                                LOST.store(true, Ordering::SeqCst);
                                break;
                            }
                        }
                    }
                    let _ = UnhookWindowsHookEx(kb);
                    let _ = UnhookWindowsHookEx(ms);
                }
            })
            .map_err(|e| format!("monitor: {e}"))?;
        let thread = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "monitor: hook thread did not start")??;
        HOOK_THREAD.store(thread, Ordering::SeqCst);
        // Only input from now on is compared with what the hooks see.
        LAST_SEEN.store(last_input_tick().unwrap_or(0), Ordering::SeqCst);
        if let Ok(mut w) = WATCH.lock() {
            *w = hooks::HookWatch::default();
        }
        MISSED.store(false, Ordering::SeqCst);
        Ok(Monitor { rx, thread })
    }

    /// Everything the user did since the last call. If the hook thread died,
    /// Esc twice can no longer be seen: report it as pressed (fail-safe).
    pub fn drain(&self) -> Vec<UserEvent> {
        check_missed();
        let mut events: Vec<UserEvent> = self.rx.try_iter().collect();
        if MISSED.swap(false, Ordering::SeqCst) {
            events.push(hooks::missed_input(now()));
        }
        if LOST.swap(false, Ordering::SeqCst) {
            events.extend(hooks::hooks_lost(now()));
        }
        // `|` not `||`: a stop asked while closing is used up all the same.
        if STOP_ONCE.swap(false, Ordering::SeqCst) | closing() {
            events.extend(hooks::stop_asked(now()));
        }
        events
    }
}

impl Monitor {
    /// Tests only: take the hooks off silently, as Windows does when a hook
    /// call runs past LowLevelHooksTimeout, to check that it is noticed.
    #[doc(hidden)]
    pub fn drop_hooks_silently(&self) {
        // SAFETY: a thread message to our own hook thread.
        unsafe {
            let _ = PostThreadMessageW(self.thread, DROP_HOOKS, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(sink) = SINK.get()
            && let Ok(mut g) = sink.lock()
        {
            *g = None;
        }
        // SAFETY: ends the hook thread's message loop; it unhooks itself.
        unsafe {
            let _ = PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}
