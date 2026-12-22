//! The question before a risky step: what will be done, in plain words, and
//! two buttons in the app's language.
//!
//! A message box was not enough on a real PC: it did not always have the
//! keyboard, so Enter meant for its Yes went to whatever flyout was open and
//! switched the Wi-Fi off; it stayed on screen after the brain had given up;
//! and its warning sound was heard by the microphone, which cut the agent's
//! voice. This one takes the keyboard and keeps it while it appears, ignores
//! keys for the first moment, closes itself when its time is over or the
//! task is stopped, and makes no sound.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS, TASKDIALOGCONFIG, TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER,
    TDF_RTL_LAYOUT, TDF_SIZE_TO_CONTENT, TDM_CLICK_BUTTON, TDM_ENABLE_BUTTON, TDN_BUTTON_CLICKED, TDN_CREATED,
    TDN_TIMER,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumChildWindows, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, HWND_TOPMOST,
    IDNO, IDYES, MB_ICONWARNING, MB_RIGHT, MB_RTLREADING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW,
    SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetForegroundWindow, SetWindowPos, WM_NEXTDLGCTL,
};
use windows::core::{BOOL, HRESULT, PCWSTR, s, w};

use crate::app::question_parts;

/// Keys and clicks already on their way when the question appears are not
/// its answer.
pub const NOT_YET_MS: usize = 700;
/// For this long the question takes the keyboard back if something (a
/// flyout closing, a window opening) takes it.
const HOLD_FOCUS_MS: usize = 3000;

/// When the last question opened (ms on `clock`): its sound, if any, is not
/// the person talking.
static OPENED: AtomicU64 = AtomicU64::new(0);

fn clock() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// A dialog of ours opened less than `within` ago.
pub fn just_opened(within: Duration) -> bool {
    let at = OPENED.load(Ordering::SeqCst);
    at != 0 && clock().saturating_sub(at) < within.as_millis() as u64
}

pub fn note_opened() {
    OPENED.store(clock(), Ordering::SeqCst);
}

struct State {
    /// Our own clock. The dialog's (`wparam` of TDN_TIMER) starts again at
    /// zero whenever the callback answers S_FALSE, which left Yes disabled
    /// and the question open for good (0.9.7).
    opened: Instant,
    most_ms: usize,
    enabled: bool,
    /// The question is closing itself: that is no early key.
    closing: bool,
    /// The Yes button's text.
    yes: *const u16,
    stop: fn() -> bool,
}

/// Bring `h` in front with the keyboard, also when another program has it:
/// Windows lets a thread that shares the front window's input do so.
fn take_keyboard(h: HWND) {
    // SAFETY: plain window calls; the threads are detached again.
    unsafe {
        let front = GetForegroundWindow();
        if front == h {
            return;
        }
        let me = GetCurrentThreadId();
        let theirs = if front.0.is_null() {
            0
        } else {
            GetWindowThreadProcessId(front, None)
        };
        let joined = theirs != 0 && theirs != me && AttachThreadInput(me, theirs, true).as_bool();
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = BringWindowToTop(h);
        let _ = SetForegroundWindow(h);
        if joined {
            let _ = AttachThreadInput(me, theirs, false);
        }
    }
}

/// Yes was off while the dialog opened, so the keyboard went to No: give it
/// to Yes, so that Enter is a yes and Esc a no, as the question shows.
unsafe fn focus_yes(h: HWND, text: *const u16) {
    unsafe extern "system" fn find(child: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the pair below, alive during EnumChildWindows.
        unsafe {
            let (want, found) = &mut *(data.0 as *mut (Vec<u16>, HWND));
            let mut text = [0u16; 64];
            let n = GetWindowTextW(child, &mut text) as usize;
            if text[..n] == want[..] {
                *found = child;
            }
            BOOL::from(found.0.is_null())
        }
    }
    // SAFETY: `text` is the NUL-ended button text on `ask`'s stack; the
    // messages go to the dialog itself, on its own thread.
    unsafe {
        let mut look = (PCWSTR(text).as_wide().to_vec(), HWND::default());
        let _ = EnumChildWindows(Some(h), Some(find), LPARAM(&raw mut look as isize));
        if !look.1.0.is_null() {
            SendMessageW(h, WM_NEXTDLGCTL, Some(WPARAM(look.1.0 as usize)), Some(LPARAM(1)));
        }
    }
}

unsafe extern "system" fn on_event(
    h: HWND,
    what: TASKDIALOG_NOTIFICATIONS,
    _: WPARAM,
    _: LPARAM,
    data: isize,
) -> HRESULT {
    // SAFETY: `data` is the State on `ask`'s stack, which outlives the dialog;
    // the messages go to the dialog itself, on its own thread.
    unsafe {
        let state = &mut *(data as *mut State);
        let enable = |on: bool| {
            SendMessageW(
                h,
                TDM_ENABLE_BUTTON.0 as u32,
                Some(WPARAM(IDYES.0 as usize)),
                Some(LPARAM(isize::from(on))),
            );
        };
        if what == TDN_BUTTON_CLICKED {
            // S_FALSE keeps the question open. While Yes is off the keyboard
            // is on No, so an Enter meant for another window answered it.
            return if state.enabled || state.closing { S_OK } else { S_FALSE };
        }
        if what == TDN_CREATED {
            enable(false);
            take_keyboard(h);
        } else if what == TDN_TIMER {
            let ms = state.opened.elapsed().as_millis() as usize;
            if ms >= state.most_ms || (state.stop)() {
                state.closing = true;
                SendMessageW(
                    h,
                    TDM_CLICK_BUTTON.0 as u32,
                    Some(WPARAM(IDNO.0 as usize)),
                    Some(LPARAM(0)),
                );
                return S_OK;
            }
            if ms < HOLD_FOCUS_MS {
                take_keyboard(h);
            }
            if !state.enabled && ms >= NOT_YET_MS {
                state.enabled = true;
                enable(true);
                focus_yes(h, state.yes);
            }
        }
    }
    S_OK
}

type Indirect = unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;

/// Ask `question` (its first line is the step, the rest explains it) for at
/// most `most`. `front`: the program the step is for. True only for Yes.
pub fn ask(question: &str, front: &str, arabic: bool, most: Duration, stop: fn() -> bool) -> bool {
    note_opened();
    let p = question_parts(question, front, arabic);
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (step, more, front) = (wide(&p.step), wide(&p.more), wide(&p.front));
    let (yes, no) = (wide(p.yes), wide(p.no));
    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: IDYES.0,
            pszButtonText: PCWSTR(yes.as_ptr()),
        },
        TASKDIALOG_BUTTON {
            nButtonID: IDNO.0,
            pszButtonText: PCWSTR(no.as_ptr()),
        },
    ];
    let mut state = State {
        opened: Instant::now(),
        most_ms: most.as_millis() as usize,
        enabled: false,
        closing: false,
        yes: yes.as_ptr(),
        stop,
    };
    let mut flags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_CALLBACK_TIMER | TDF_SIZE_TO_CONTENT;
    if arabic {
        flags |= TDF_RTL_LAYOUT;
    }
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: flags,
        pszWindowTitle: w!("WINDOLIVE"),
        pszMainInstruction: PCWSTR(step.as_ptr()),
        pszContent: PCWSTR(more.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDYES.0,
        pszFooter: if p.front.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(front.as_ptr())
        },
        pfCallback: Some(on_event),
        lpCallbackData: &raw mut state as isize,
        ..Default::default()
    };
    // Only comctl32 version 6 (the app's manifest) has it: looked up, so a
    // program without the manifest still starts.
    // SAFETY: the signature is the documented one; every string, the buttons
    // and the state outlive the call.
    let answer = unsafe {
        LoadLibraryW(w!("comctl32.dll"))
            .ok()
            .and_then(|lib| GetProcAddress(lib, s!("TaskDialogIndirect")))
            .and_then(|f| {
                let show: Indirect = std::mem::transmute(f);
                let mut pressed = 0;
                show(
                    &raw const config,
                    &raw mut pressed,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
                .is_ok()
                .then_some(pressed)
            })
    };
    if let Some(pressed) = answer {
        return pressed == IDYES.0;
    }
    let text = wide(question);
    let mut style = MB_YESNO | MB_ICONWARNING | MB_TOPMOST | MB_SETFOREGROUND;
    if arabic {
        style |= MB_RTLREADING | MB_RIGHT;
    }
    // SAFETY: both strings outlive the call.
    unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("WINDOLIVE"), style) == IDYES }
}
