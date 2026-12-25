//! Typed text as one paste (0.9.17, his choice on the card).
//!
//! Keys sent one after another reach the app through a queue, and Windows 11
//! Notepad on a busy PC read some as a later one: 15 ms between them
//! (`keys::TYPE_GAP_MS`) and waiting for the window to answer (0.9.13) both
//! depend on how fast the app is, and both failed on the owner's laptop. A
//! paste hands the text over whole, so there is no order to lose.
//!
//! The clipboard is the person's: what it held is read first and put back
//! after the paste, and the pasted text is marked so that Windows keeps it
//! out of the clipboard history (Win+V) and off the cloud clipboard. When
//! what it held cannot be kept whole, nothing is pasted and the text is
//! typed with keys as before.
//!
//! 0.9.19, in Word: the page's text read the same before and after a paste,
//! and every paste of a long text then waited its full 3 s without knowing
//! whether the text went in. So the text is only offered ([`Offer`]):
//! Windows asks this process for it at the moment a program reads it
//! (`WM_RENDERFORMAT`), which says that the paste was taken whatever the
//! program shows, and that it was not when nobody asked.

use std::cell::RefCell;
use std::sync::Once;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetOpenClipboardWindow, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage,
    RegisterClassExW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_DESTROY, WM_RENDERFORMAT, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

use crate::keys::{CF_UNICODETEXT, KEEP_MOST, keeps_format};

/// What the clipboard held: each format with its bytes.
pub struct Kept(Vec<(u32, Vec<u8>)>);

impl Kept {
    /// The plain text among what was held, if there is any.
    pub fn text(&self) -> Option<String> {
        let (_, bytes) = self.0.iter().find(|(format, _)| *format == CF_UNICODETEXT)?;
        let units: Vec<u16> = bytes
            .as_chunks()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .take_while(|&u| u != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }
}

/// The clipboard, open; closed when dropped.
struct Open;

impl Open {
    /// Another program may hold it for a moment: tried for a fifth of a second.
    /// `owner` is the window of this thread that owns what is set.
    fn new(owner: Option<HWND>) -> Option<Open> {
        for _ in 0..10 {
            // SAFETY: closed by Drop.
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this thread opened it.
        let _ = unsafe { CloseClipboard() };
    }
}

/// Everything on the clipboard now. None: it cannot be opened, or it holds
/// more than [`KEEP_MOST`] bytes, or a part of it cannot be copied; the
/// caller then leaves the clipboard alone.
pub fn keep() -> Option<Kept> {
    let _open = Open::new(None)?;
    let mut out = Vec::new();
    let mut total = 0usize;
    let mut format = 0u32;
    loop {
        // SAFETY: the clipboard is open; 0 ends the list.
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            break;
        }
        if !keeps_format(format) {
            continue; // a handle Windows makes again from another format (a bitmap from its DIB)
        }
        // SAFETY: the clipboard is open; the handle is the clipboard's and is
        // only read, locked for the copy and unlocked again.
        unsafe {
            let handle = GetClipboardData(format).ok()?;
            let mem = HGLOBAL(handle.0);
            let size = GlobalSize(mem);
            total += size;
            if total > KEEP_MOST {
                return None;
            }
            let p = GlobalLock(mem) as *const u8;
            if p.is_null() {
                return None;
            }
            out.push((format, std::slice::from_raw_parts(p, size).to_vec()));
            let _ = GlobalUnlock(mem);
        }
    }
    Some(Kept(out))
}

/// Hands one block of bytes to the open clipboard.
fn give(format: u32, bytes: &[u8]) -> bool {
    // SAFETY: the clipboard is open, or this is the answer to
    // WM_RENDERFORMAT, for which its reader has it open. The block is
    // allocated here, filled and handed to the clipboard, which owns it once
    // SetClipboardData succeeds; one it refuses is freed.
    unsafe {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else {
            return false;
        };
        let p = GlobalLock(mem) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(mem));
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(mem);
        let given = SetClipboardData(format, Some(HANDLE(mem.0))).is_ok();
        if !given {
            let _ = GlobalFree(Some(mem));
        }
        given
    }
}

/// Replaces what the clipboard holds with `formats`. False: it was not set.
fn set(formats: &[(u32, Vec<u8>)]) -> bool {
    let Some(_open) = Open::new(None) else {
        return false;
    };
    // SAFETY: the clipboard is open.
    if unsafe { EmptyClipboard() }.is_err() {
        return false;
    }
    // Every format is tried, also after one that was refused.
    formats
        .iter()
        .fold(true, |ok, (format, bytes)| give(*format, bytes) && ok)
}

/// `text` as the clipboard holds it: UTF-16 with its closing zero.
fn units(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// The marks of a text that is not to be kept: the three formats Windows'
/// clipboard history and cloud sync look for. None: one has no number, and
/// without the marks the text would be kept, so it is not pasted at all.
fn marks() -> Option<Vec<(u32, Vec<u8>)>> {
    [
        w!("ExcludeClipboardContentFromMonitorProcessing"),
        w!("CanIncludeInClipboardHistory"),
        w!("CanUploadToCloudClipboard"),
    ]
    .into_iter()
    // SAFETY: constant, null-terminated names.
    .map(|name| match unsafe { RegisterClipboardFormatW(name) } {
        0 => None,
        format => Some((format, 0u32.to_le_bytes().to_vec())),
    })
    .collect()
}

/// Puts `text` on the clipboard as a copy does, marked as not to be kept.
pub fn put(text: &str) -> bool {
    let Some(mut formats) = marks() else {
        return false;
    };
    formats.push((CF_UNICODETEXT, units(text)));
    set(&formats)
}

/// A text offered for one paste. The clipboard says that there is text, and
/// the text itself is handed over when a program reads it.
pub struct Offer {
    window: isize,
    reads: Receiver<u32>,
    thread: Option<JoinHandle<()>>,
}

thread_local! {
    /// The offered text and where its reader's process id goes (0: Windows
    /// does not say who reads).
    static OFFERED: RefCell<Option<(Vec<u8>, Sender<u32>)>> = const { RefCell::new(None) };
}

unsafe extern "system" fn offer_proc(win: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_RENDERFORMAT if wp.0 as u32 == CF_UNICODETEXT => {
            OFFERED.with(|o| {
                if let Some((bytes, reads)) = &*o.borrow() {
                    // SAFETY: a plain read; the reader has the clipboard open.
                    let reader = unsafe { GetOpenClipboardWindow() }.map_or(0, super::probe::pid_of);
                    if give(CF_UNICODETEXT, bytes) {
                        let _ = reads.send(reader);
                    }
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: the default for every other message of this window.
        _ => unsafe { DefWindowProcW(win, msg, wp, lp) },
    }
}

/// The window that owns the offer, on the thread that calls this.
fn offer_window() -> Option<HWND> {
    static CLASS: Once = Once::new();
    // SAFETY: a class of this module, registered once, and a window without
    // a picture (message-only) made and used on this thread.
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        CLASS.call_once(|| {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(offer_proc),
                hInstance: instance.into(),
                lpszClassName: w!("WindolivePaste"),
                ..Default::default()
            };
            RegisterClassExW(&class);
        });
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("WindolivePaste"),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
        .ok()
    }
}

/// Puts the offer on the clipboard, owned by `window`.
fn place(window: HWND) -> bool {
    let (Some(marks), Some(_open)) = (marks(), Open::new(Some(window))) else {
        return false;
    };
    // SAFETY: the clipboard is open and `window`, of this thread, owns it.
    // A null handle is the promise to hand the text over when it is read;
    // the call answers null for it, so its result says nothing.
    unsafe {
        if EmptyClipboard().is_err() {
            return false;
        }
        let _ = SetClipboardData(CF_UNICODETEXT, None);
    }
    marks.iter().all(|(format, bytes)| give(*format, bytes))
}

impl Offer {
    /// None: the clipboard could not be taken (what it held may be gone: the
    /// caller puts it back).
    pub fn new(text: &str) -> Option<Offer> {
        let bytes = units(text);
        let (reads_in, reads) = channel();
        let (ready_in, ready) = channel();
        // Windows asks the window's own thread, and the caller's is busy
        // pressing the keys and waiting for the program.
        let thread = std::thread::spawn(move || {
            OFFERED.with(|o| *o.borrow_mut() = Some((bytes, reads_in)));
            let window = offer_window();
            let placed = window.is_some_and(place);
            let _ = ready_in.send((window.map_or(0, |w| w.0 as isize), placed));
            if window.is_none() {
                return;
            }
            let mut msg = MSG::default();
            // SAFETY: this thread's own message loop, ended by WM_DESTROY.
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
            }
        });
        let (window, placed) = ready.recv().unwrap_or((0, false));
        let offer = Offer {
            window,
            reads,
            thread: Some(thread),
        };
        placed.then_some(offer)
    }

    /// Waits until the program in front (`reader`, its process) has taken
    /// the paste, so that the person's own clipboard is not put back under
    /// it. False: nobody read the text, so it is written nowhere.
    ///
    /// A program may read a text more than once for one paste, so after its
    /// first read it is given until its field shows the text, or
    /// [`READ_SETTLE`]. A read by somebody else, or by a reader Windows does
    /// not name, proves nothing about the program in front: the field is
    /// then watched as before. Whether the text is right is checked by the
    /// caller afterwards, as for typed keys.
    pub fn taken(&self, before: Option<&str>, reader: u32) -> bool {
        let began = Instant::now();
        let mut by_front: Option<Instant> = None;
        let mut by_any = false;
        loop {
            let step = Duration::from_millis(30);
            match self.reads.recv_timeout(step) {
                Ok(pid) => {
                    by_any = true;
                    if pid != 0 && pid == reader {
                        by_front = Some(Instant::now());
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(step),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
            if by_any && before.is_some() && super::ax::focused_text().as_deref() != before {
                // The field shows it; the program's own read is over.
                std::thread::sleep(step);
                return true;
            }
            if by_front.is_some_and(|at| at.elapsed() >= READ_SETTLE) {
                return true;
            }
            let most = if by_any && before.is_none() {
                UNREAD_WAIT
            } else {
                SHOWN_MOST
            };
            if began.elapsed() >= most {
                return by_any;
            }
        }
    }
}

impl Drop for Offer {
    fn drop(&mut self) {
        if self.window != 0 {
            // SAFETY: the window of the thread below, which destroys it.
            let _ = unsafe { PostMessageW(Some(HWND(self.window as _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Puts back what the clipboard held.
pub fn restore(kept: &Kept) -> bool {
    set(&kept.0)
}

/// How long the program in front has to read the paste, or to show it when
/// the reader is not known; how long one whose field cannot be read is given
/// then; and how long after its own read it may read again.
const SHOWN_MOST: Duration = Duration::from_secs(3);
const UNREAD_WAIT: Duration = Duration::from_millis(700);
const READ_SETTLE: Duration = Duration::from_millis(250);

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the text as a program with a window does.
    fn read_as_a_program() -> Option<String> {
        let window = offer_window()?;
        let _open = Open::new(Some(window))?;
        // SAFETY: the clipboard is open; the handle is only read, locked.
        unsafe {
            let mem = HGLOBAL(GetClipboardData(CF_UNICODETEXT).ok()?.0);
            let p = GlobalLock(mem) as *const u8;
            let bytes = std::slice::from_raw_parts(p, GlobalSize(mem)).to_vec();
            let _ = GlobalUnlock(mem);
            Kept(vec![(CF_UNICODETEXT, bytes)]).text()
        }
    }

    /// One test: there is one clipboard.
    #[test]
    fn a_paste_is_taken_when_the_program_reads_it_and_not_before() {
        let me = std::process::id();
        assert!(put("what the person copied"));
        let kept = keep().expect("the clipboard could not be read");

        // Nobody reads it: it was written nowhere, whatever a field shows.
        let offer = Offer::new("نص طويل").expect("no offer");
        let began = Instant::now();
        assert!(!offer.taken(None, me));
        assert!(began.elapsed() >= SHOWN_MOST);
        assert!(restore(&kept));
        drop(offer);

        // The program in front reads it: known at once, with no look at
        // what it shows (0.9.19: 3 s for every paste in Word).
        let offer = Offer::new("نص طويل").expect("no offer");
        assert_eq!(read_as_a_program().as_deref(), Some("نص طويل"));
        let began = Instant::now();
        assert!(offer.taken(None, me));
        let took = began.elapsed();
        assert!(took >= READ_SETTLE && took < UNREAD_WAIT, "{took:?}");
        assert!(restore(&kept));
        drop(offer);

        // Somebody else reads it: the program is given its time, as before.
        let offer = Offer::new("نص طويل").expect("no offer");
        assert!(read_as_a_program().is_some());
        let began = Instant::now();
        assert!(offer.taken(None, me + 1));
        assert!(began.elapsed() >= UNREAD_WAIT);
        assert!(restore(&kept));
        drop(offer);

        let holds = keep().and_then(|k| k.text());
        assert_eq!(holds.as_deref(), Some("what the person copied"));
    }
}
