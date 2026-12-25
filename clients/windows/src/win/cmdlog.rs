//! The command log window: what Windolive heard, decided and did in this
//! session, in the app's language, newest at the bottom. Read only, with
//! Copy and Clear. The log lives in memory ([`crate::cmdlog::Log`]) and is
//! gone when the app quits; app.log keeps the technical record.

use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, DeleteObject, HBRUSH, HFONT};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Controls::{EM_SCROLLCARET, EM_SETSEL};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::ui::{self, wide};
use crate::cmdlog::Log;
use crate::i18n::{self, tr};

static LOG: Mutex<Log> = Mutex::new(Log::new());
/// The record that outlives the app (`crate::history`), open for adding.
static HISTORY: Mutex<Option<std::fs::File>> = Mutex::new(None);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static INSTANCE: AtomicIsize = AtomicIsize::new(0);
static FONT: AtomicIsize = AtomicIsize::new(0);

/// Draw the text again from the log (posted from any thread).
const WM_LOG_REFRESH: u32 = WM_APP + 1;
const ID_TEXT: i32 = 100;
const ID_COPY: i32 = 101;
const ID_CLEAR: i32 = 102;
const ID_CLOSE: i32 = 103;
const CF_UNICODETEXT: u32 = 13;

/// Registers the window class (the window is made when opened).
pub fn create(instance: HINSTANCE) -> Result<(), String> {
    INSTANCE.store(instance.0 as isize, Ordering::SeqCst);
    // SAFETY: a window class of this process.
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: instance,
            hIcon: super::app::app_icon(32),
            hIconSm: super::app::app_icon(16),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as _),
            lpszClassName: w!("WindoliveCommands"),
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return Err("command log: cannot register the window class".into());
        }
    }
    Ok(())
}

pub fn window() -> Option<HWND> {
    let v = WINDOW.load(Ordering::SeqCst);
    (v != 0).then_some(HWND(v as _))
}

/// Where the record that outlives the app is kept, next to app.log.
pub fn history_path() -> std::path::PathBuf {
    super::app::log_path().with_file_name(crate::history::FILE)
}

/// A run of the app starts: the record keeps the last few runs, and this
/// one is opened under its version, date and time. A disk that refuses
/// only means nothing is kept.
pub fn start_history(version: &str) {
    let path = history_path();
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let text = crate::history::started(&old, version, &today(), &local_time());
    let file = std::fs::write(&path, text)
        .ok()
        .and_then(|()| std::fs::OpenOptions::new().append(true).open(&path).ok());
    if let Ok(mut h) = HISTORY.lock() {
        *h = file;
    }
}

/// «آخر المشاكل», Clear: the record is emptied; this run goes on under its
/// own head.
pub fn forget_history(version: &str) {
    let _ = std::fs::remove_file(history_path());
    start_history(version);
}

/// Keeps a progress line of the run (from any thread).
pub fn remember(line: &str) {
    use std::io::Write;
    let at = local_time();
    let (added, asked, last) = LOG
        .lock()
        .map(|mut l| {
            let added = l.push(line, &at, i18n::arabic());
            (added, l.just_asked(), added.then(|| l.entries().pop()).flatten())
        })
        .unwrap_or_default();
    if let Some(e) = last
        && let Ok(mut h) = HISTORY.lock()
        && let Some(f) = h.as_mut()
    {
        let _ = writeln!(f, "{}", crate::history::line(&e));
    }
    if added && asked {
        super::bar::state(|s| s.asked = true);
    }
    if added && let Some(h) = window() {
        // SAFETY: posting to our own window; a closed one only drops it.
        unsafe {
            let _ = PostMessageW(Some(h), WM_LOG_REFRESH, WPARAM(0), LPARAM(0));
        }
    }
}

fn local_time() -> String {
    // SAFETY: a plain read.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

/// Today, local: "2026-01-31".
pub fn today() -> String {
    // SAFETY: a plain read.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

/// Where the last request starts in the log (`crate::missed`).
pub fn last_start() -> Option<usize> {
    crate::missed::last_start(&LOG.lock().ok()?.entries())
}

/// The request that starts there and what was done for it.
pub fn request_at(from: usize) -> Option<String> {
    crate::missed::request_at(&LOG.lock().ok()?.entries(), from, i18n::arabic())
}

fn text() -> String {
    LOG.lock().map(|l| l.text(i18n::arabic())).unwrap_or_default()
}

/// The language changed: an open window is made again in the new one.
pub fn relabel() {
    if let Some(h) = window() {
        // SAFETY: our own window, on its thread.
        unsafe {
            let _ = DestroyWindow(h);
        }
        open();
    }
}

/// Opens the window (or brings it to the front).
pub fn open() {
    if let Some(h) = window() {
        refresh(h);
        // SAFETY: our own window.
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    // SAFETY: windows of this thread; strings live for each call.
    unsafe {
        let instance = HINSTANCE(INSTANCE.load(Ordering::SeqCst) as _);
        let k = GetDpiForSystem().max(96) as f32 / 96.0;
        let px = |v: i32| (v as f32 * k).round() as i32;
        let title = wide(&tr("Windolive: what it did"));
        let ex = if i18n::arabic() {
            WS_EX_LAYOUTRTL
        } else {
            WINDOW_EX_STYLE(0)
        };
        let work = ui::work_area_at(0, 0);
        let (w, h) = (px(720), px(520));
        let Ok(win) = CreateWindowExW(
            ex,
            w!("WindoliveCommands"),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            work[0] + ((work[2] - work[0]) - w).max(0) / 2,
            work[1] + ((work[3] - work[1]) - h).max(0) / 2,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        ) else {
            return;
        };
        WINDOW.store(win.0 as isize, Ordering::SeqCst);
        let font: HFONT = ui::font(px(15), 400, "Segoe UI");
        FONT.store(font.0 as isize, Ordering::SeqCst);
        let child = |class: PCWSTR, text: &str, style: WINDOW_STYLE, id: i32| {
            let t = wide(&tr(text));
            let h = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                PCWSTR(t.as_ptr()),
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                10,
                10,
                Some(win),
                Some(HMENU(id as isize as _)),
                Some(instance),
                None,
            )
            .unwrap_or_default();
            SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            h
        };
        child(
            w!("EDIT"),
            "",
            WS_BORDER | WS_VSCROLL | WS_TABSTOP | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32),
            ID_TEXT,
        );
        for (label, id) in [("Copy", ID_COPY), ("Clear", ID_CLEAR), ("Close", ID_CLOSE)] {
            child(w!("BUTTON"), label, WS_TABSTOP, id);
        }
        lay_out(win);
        refresh(win);
        let _ = ShowWindow(win, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(win);
    }
}

fn lay_out(win: HWND) {
    // SAFETY: windows of this thread.
    unsafe {
        let k = GetDpiForSystem().max(96) as f32 / 96.0;
        let px = |v: i32| (v as f32 * k).round() as i32;
        let mut rc = windows::Win32::Foundation::RECT::default();
        let _ = GetClientRect(win, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        let pad = px(12);
        let bh = px(34);
        let bw = px(110);
        if let Ok(text) = GetDlgItem(Some(win), ID_TEXT) {
            let _ = MoveWindow(text, pad, pad, w - 2 * pad, h - 3 * pad - bh, true);
        }
        for (i, id) in [ID_CLOSE, ID_CLEAR, ID_COPY].iter().enumerate() {
            if let Ok(b) = GetDlgItem(Some(win), *id) {
                let x = w - pad - (i as i32 + 1) * bw - i as i32 * px(8);
                let _ = MoveWindow(b, x, h - pad - bh, bw, bh, true);
            }
        }
    }
}

fn refresh(win: HWND) {
    let t = wide(&text());
    // SAFETY: our own edit box; `t` lives for the calls.
    unsafe {
        if let Ok(edit) = GetDlgItem(Some(win), ID_TEXT) {
            let _ = SetWindowTextW(edit, PCWSTR(t.as_ptr()));
            // Newest at the bottom, in view.
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(usize::MAX >> 1)), Some(LPARAM(-1)));
            SendMessageW(edit, EM_SCROLLCARET, None, None);
        }
    }
}

fn copy_all(win: HWND) {
    copy(win, &text());
}

/// Puts `text` on the clipboard.
pub fn copy(win: HWND, text: &str) {
    let t: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the clipboard owns the memory once SetClipboardData succeeds.
    unsafe {
        if OpenClipboard(Some(win)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, t.len() * 2) {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(t.as_ptr(), p, t.len());
                let _ = GlobalUnlock(mem);
                let _ = SetClipboardData(CF_UNICODETEXT, Some(windows::Win32::Foundation::HANDLE(mem.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

unsafe extern "system" fn proc_(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match std::panic::catch_unwind(|| inner(h, msg, wparam, lparam)) {
        Ok(r) => r,
        // SAFETY: default handling.
        Err(_) => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
}

fn inner(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_LOG_REFRESH => {
            refresh(h);
            LRESULT(0)
        }
        // The read-only text: white like a page, not grey like a disabled box.
        WM_CTLCOLORSTATIC => {
            // SAFETY: the DC the control paints with, for this message.
            unsafe {
                let dc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as _);
                windows::Win32::Graphics::Gdi::SetBkColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
                LRESULT(
                    windows::Win32::Graphics::Gdi::GetStockObject(windows::Win32::Graphics::Gdi::WHITE_BRUSH).0
                        as isize,
                )
            }
        }
        WM_SIZE => {
            lay_out(h);
            LRESULT(0)
        }
        WM_COMMAND => {
            match (wparam.0 & 0xffff) as i32 {
                ID_COPY => copy_all(h),
                ID_CLEAR => {
                    if let Ok(mut l) = LOG.lock() {
                        l.clear();
                    }
                    refresh(h);
                }
                ID_CLOSE => {
                    // SAFETY: our own window.
                    unsafe {
                        let _ = DestroyWindow(h);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            WINDOW.store(0, Ordering::SeqCst);
            let f = FONT.swap(0, Ordering::SeqCst);
            if f != 0 {
                // SAFETY: the font we made; its controls are going.
                unsafe {
                    let _ = DeleteObject(HFONT(f as _).into());
                }
            }
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
}
