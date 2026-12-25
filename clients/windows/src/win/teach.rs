//! Teach mode's recorder (see `crate::teach`): low-level hooks on a thread of
//! their own pass the person's own input (never injected input) to a worker,
//! which looks up the element under each click with UI Automation and turns
//! keys into characters with the keyboard layout of the app in front.
//! Esc twice ends the recording; so does [`stop`], or 10 minutes.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, GetKeyState, GetKeyboardLayout, ToUnicodeEx, VK_CAPITAL, VK_CONTROL, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GA_ROOT, GetAncestor, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId,
    HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEWHEEL, WM_QUIT, WM_SYSKEYDOWN, WindowFromPoint,
};

use super::probe;
use crate::teach::{Ev, Surface, app_name, key_name, shortcut_char, titled};
use crate::winlist::{FOLDER_CLASSES, FRAME_HOST_CLASS};

const MAX_TIME: Duration = Duration::from_secs(600);
/// A pause this long was forgotten: the recording ends with what it has.
const MAX_PAUSE: Duration = Duration::from_secs(1800);
const MAX_EVENTS: usize = 600;
const ESC_TWICE: Duration = Duration::from_millis(800);

enum Raw {
    Click(i32, i32),
    Wheel(i32, i32, i32),
    Key(u32, u32),
    /// The bar's buttons, in line with the input before them.
    Undo,
    Pause,
}

/// What the bar shows of a running recording.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Watch {
    pub steps: usize,
    /// The last step, as a command line.
    pub last: Option<String>,
    /// Nothing is watched until the person goes on.
    pub paused: bool,
}

static SINK: OnceLock<Mutex<Option<Sender<Raw>>>> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);
static CANCELLED: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
/// Only the Windows tests, whose keys and clicks are all sent by a program.
static INJECTED_TOO: AtomicBool = AtomicBool::new(false);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);

fn send(r: Raw) {
    if let Some(sink) = SINK.get()
        && let Ok(g) = sink.lock()
        && let Some(tx) = g.as_ref()
    {
        let _ = tx.send(r);
    }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN;
        if down && ((k.flags.0 & LLKHF_INJECTED.0) == 0 || INJECTED_TOO.load(Ordering::SeqCst)) {
            send(Raw::Key(k.vkCode, k.scanCode));
        }
    }
    // SAFETY: always pass the event on.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lparam points to an MSLLHOOKSTRUCT.
        let m = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if (m.flags & LLMHF_INJECTED) == 0 || INJECTED_TOO.load(Ordering::SeqCst) {
            match wparam.0 as u32 {
                WM_LBUTTONDOWN => send(Raw::Click(m.pt.x, m.pt.y)),
                WM_MOUSEWHEEL => {
                    let delta = (m.mouseData >> 16) as i16 as i32;
                    send(Raw::Wheel(m.pt.x, m.pt.y, -delta / 120));
                }
                _ => {}
            }
        }
    }
    // SAFETY: always pass the event on.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// For the Windows tests: watch input a program sent as if a person did it.
#[doc(hidden)]
pub fn watch_injected(on: bool) {
    INJECTED_TOO.store(on, Ordering::SeqCst);
}

/// Whether a recording is running.
pub fn recording() -> bool {
    ON.load(Ordering::SeqCst)
}

/// End the running recording (the tray's "Stop teaching").
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
}

/// End the recording and keep nothing of it.
pub fn cancel() {
    CANCELLED.store(true, Ordering::SeqCst);
    stop();
}

/// Forget the last step.
pub fn undo() {
    send(Raw::Undo);
}

/// Stop watching for now, or go on.
pub fn pause() {
    send(Raw::Pause);
}

/// The last recording was ended by [`cancel`].
pub fn cancelled() -> bool {
    CANCELLED.load(Ordering::SeqCst)
}

fn held(vk: u16) -> bool {
    // SAFETY: plain key-state query.
    (unsafe { GetKeyState(vk as i32) }) < 0
}

/// What the program says it is ("Microsoft Outlook"), from its file.
fn description(path: &str) -> Option<String> {
    let path = windows::core::HSTRING::from(path);
    // SAFETY: documented calls on a buffer of the size Windows asked for; the
    // returned pointers point into that buffer and are read while it lives.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr() as _).ok()?;
        let read = |key: &str| -> Option<(*mut core::ffi::c_void, u32)> {
            let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
            let key = windows::core::HSTRING::from(key);
            let ok = VerQueryValueW(data.as_ptr() as _, &key, &mut at, &mut len).as_bool();
            (ok && !at.is_null() && len > 0).then_some((at, len))
        };
        let (codes, len) = read("\\VarFileInfo\\Translation")?;
        if len < 4 {
            return None;
        }
        let code = std::slice::from_raw_parts(codes as *const u16, 2);
        let key = format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", code[0], code[1]);
        let (text, len) = read(&key)?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(text as *const u16, len as usize));
        Some(text.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string())
    }
}

/// Windows' own panels: Start, search, Quick Settings.
const PANELS: [&str; 4] = [
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "shellexperiencehost.exe",
];

/// What a top-level window is: part of the shell, or an app by the name
/// `open` takes ("" for a dialog of the shell).
fn what_is(h: HWND) -> (Surface, String) {
    let class = probe::class_name(h);
    if class == "Progman" || class == "WorkerW" {
        return (Surface::Desktop, String::new());
    }
    let title = || probe::title(h.0 as isize);
    if class == FRAME_HOST_CLASS {
        return (Surface::App, titled(&title(), false));
    }
    let path = probe::image_path(probe::pid_of(h)).unwrap_or_default();
    let exe = path.rsplit('\\').next().unwrap_or("").to_lowercase();
    if PANELS.contains(&exe.as_str()) {
        return (Surface::Shell, String::new());
    }
    if exe == "explorer.exe" {
        if FOLDER_CLASSES.contains(&class.as_str()) {
            return (Surface::App, titled(&title(), true));
        }
        let dialog = class == "#32770";
        return (if dialog { Surface::App } else { Surface::Shell }, String::new());
    }
    let stem = std::path::Path::new(&path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    (Surface::App, app_name(&description(&path).unwrap_or_default(), &stem))
}

/// The app in front, as a lesson names it ("" for the shell).
pub fn app_in_front() -> String {
    // SAFETY: plain query.
    what_is(unsafe { GetForegroundWindow() }).1
}

/// Windows seen in this recording, each under the name it had first (a
/// folder window's title changes as one walks through it).
#[derive(Default)]
struct Seen(std::collections::HashMap<isize, (Surface, String)>);

impl Seen {
    fn name(&mut self, h: HWND) -> (Surface, String) {
        self.0.entry(h.0 as isize).or_insert_with(|| what_is(h)).clone()
    }
}

struct Look {
    uia: IUIAutomation,
    me: u32,
}

impl Look {
    /// (name, kind, password) of the element at a screen point; None for
    /// Windolive's own windows.
    fn at(&self, x: i32, y: i32) -> Option<(String, String, bool)> {
        // SAFETY: COM calls on this thread's apartment; strings are copied out.
        unsafe {
            let e = self.uia.ElementFromPoint(POINT { x, y }).ok()?;
            let pid = e.CurrentProcessId().unwrap_or(0) as u32;
            if pid == self.me {
                return None;
            }
            let name = e.CurrentName().map(|b| b.to_string()).unwrap_or_default();
            let kind = e
                .CurrentLocalizedControlType()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let password = e.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false);
            Some((name, kind, password))
        }
    }
}

/// The characters a key makes with the layout of the app in front.
fn chars_of(vk: u32, scan: u32) -> String {
    let mut state = [0u8; 256];
    if held(VK_SHIFT.0) {
        state[VK_SHIFT.0 as usize] = 0x80;
    }
    // SAFETY: plain key-state query.
    if (unsafe { GetKeyState(VK_CAPITAL.0 as i32) }) & 1 == 1 {
        state[VK_CAPITAL.0 as usize] = 0x01;
    }
    let mut buf = [0u16; 8];
    // SAFETY: valid buffers; flag 4 keeps the keyboard's dead-key state as is.
    let n = unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        ToUnicodeEx(vk, scan, &state, &mut buf, 4, Some(GetKeyboardLayout(thread)))
    };
    if n > 0 {
        String::from_utf16_lossy(&buf[..n as usize])
    } else {
        String::new()
    }
}

const MODIFIER_KEYS: [u16; 12] = [
    VK_SHIFT.0,
    VK_LSHIFT.0,
    VK_RSHIFT.0,
    VK_CONTROL.0,
    VK_LCONTROL.0,
    VK_RCONTROL.0,
    VK_MENU.0,
    VK_LMENU.0,
    VK_RMENU.0,
    VK_LWIN.0,
    VK_RWIN.0,
    VK_CAPITAL.0,
];

/// Record until Esc twice, [`stop`] or 10 minutes (pauses not counted);
/// `progress` is told of each change. Blocks the calling thread.
pub fn record(progress: impl Fn(&Watch)) -> Result<Vec<Ev>, String> {
    if ON.swap(true, Ordering::SeqCst) {
        return Err("Already watching.".into());
    }
    STOP.store(false, Ordering::SeqCst);
    CANCELLED.store(false, Ordering::SeqCst);
    let out = record_inner(progress);
    ON.store(false, Ordering::SeqCst);
    out
}

fn record_inner(progress: impl Fn(&Watch)) -> Result<Vec<Ev>, String> {
    // SAFETY: a COM apartment for UI Automation on this thread.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    // SAFETY: creating the UI Automation object.
    let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("UI Automation: {e}"))?;
    let look = Look {
        uia,
        me: std::process::id(),
    };
    let (tx, rx) = channel();
    *SINK.get_or_init(|| Mutex::new(None)).lock().map_err(|_| "poisoned")? = Some(tx);
    let (ready_tx, ready_rx) = channel::<Result<(), String>>();
    let hooks = std::thread::spawn(move || {
        // SAFETY: hooks installed and removed on this thread, which runs their message loop.
        unsafe {
            HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let module = GetModuleHandleW(None)
                .ok()
                .map(|m| windows::Win32::Foundation::HINSTANCE(m.0));
            let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), module, 0);
            let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), module, 0);
            let (Ok(kb), Ok(ms)) = (kb, ms) else {
                let _ = ready_tx.send(Err("Could not watch the keyboard and mouse.".into()));
                return;
            };
            let _ = ready_tx.send(Ok(()));
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(kb);
            let _ = UnhookWindowsHookEx(ms);
        }
    });
    ready_rx.recv().map_err(|_| "the watcher did not start".to_string())??;
    // SAFETY: plain query.
    let dbl = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
    let mut start = Instant::now();
    let mut paused: Option<Instant> = None;
    let mut events: Vec<Ev> = Vec::new();
    let mut last_click: Option<(Instant, i32, i32)> = None;
    let mut esc_at: Option<Instant> = None;
    let mut shown = Watch::default();
    let (mut seen, mut front, mut win_down) = (Seen::default(), 0isize, false);
    while !STOP.load(Ordering::SeqCst) && events.len() < MAX_EVENTS {
        match paused {
            Some(t) if t.elapsed() >= MAX_PAUSE => break,
            None if start.elapsed() >= MAX_TIME => break,
            _ => {}
        }
        // A single Esc that was not followed by a second one is a real key.
        if let Some(t) = esc_at
            && t.elapsed() > ESC_TWICE
        {
            if paused.is_none() {
                events.push(Ev::Key {
                    name: "escape".into(),
                    mods: vec![],
                });
            }
            esc_at = None;
        }
        let Ok(raw) = rx.recv_timeout(Duration::from_millis(100)) else {
            // Nothing pressed just now: which window is in front?
            // SAFETY: plain query.
            let h = unsafe { GetForegroundWindow() };
            if paused.is_none() && !h.is_invalid() && h.0 as isize != front && probe::pid_of(h) != look.me {
                front = h.0 as isize;
                win_down = false;
                match seen.name(h) {
                    (Surface::App, name) if !name.is_empty() => events.push(Ev::App(name)),
                    (Surface::App, _) => {}
                    _ => events.push(Ev::Shell),
                }
            }
            continue;
        };
        // Paused: only Esc twice and the bar's own buttons count.
        let ours = matches!(raw, Raw::Undo | Raw::Pause | Raw::Key(0x1B, _));
        if paused.is_some() && !ours {
            continue;
        }
        match raw {
            Raw::Undo => {
                crate::teach::undo(&mut events);
                (last_click, esc_at, win_down) = (None, None, false);
                front = 0; // told again: the person is where they are
            }
            Raw::Pause => {
                paused = match paused {
                    Some(t) => {
                        start += t.elapsed();
                        None
                    }
                    None => Some(Instant::now()),
                };
                (last_click, esc_at, win_down) = (None, None, false);
                front = 0;
            }
            Raw::Click(x, y) => {
                let double = last_click
                    .is_some_and(|(t, lx, ly)| t.elapsed() <= dbl && (lx - x).abs() <= 4 && (ly - y).abs() <= 4);
                last_click = if double { None } else { Some((Instant::now(), x, y)) };
                // SAFETY: plain queries about the window under the point.
                let window = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
                let (on, app) = seen.name(window);
                if let Some((name, kind, password)) = look.at(x, y) {
                    events.push(Ev::Click {
                        name,
                        kind,
                        app,
                        password,
                        double,
                        on,
                    });
                }
            }
            Raw::Wheel(x, y, dy) => {
                if dy != 0
                    && let Some((name, kind, _)) = look.at(x, y)
                {
                    events.push(Ev::Scroll { name, kind, dy });
                }
            }
            Raw::Key(vk, scan) => {
                if vk == VK_LWIN.0 as u32 || vk == VK_RWIN.0 as u32 {
                    win_down = true;
                    continue;
                }
                // Start was opened with its key, and this is typed there: its
                // window may not be in front yet.
                if std::mem::take(&mut win_down) && !(held(VK_LWIN.0) || held(VK_RWIN.0)) {
                    events.push(Ev::Shell);
                }
                if MODIFIER_KEYS.contains(&(vk as u16)) {
                    continue;
                }
                if vk == 0x1B {
                    if esc_at.is_some_and(|t| t.elapsed() <= ESC_TWICE) {
                        break; // Esc twice: done
                    }
                    esc_at = Some(Instant::now());
                    continue;
                }
                let mut mods: Vec<&'static str> = Vec::new();
                if held(VK_CONTROL.0) {
                    mods.push("ctrl");
                }
                if held(VK_MENU.0) {
                    mods.push("alt");
                }
                if held(VK_LWIN.0) || held(VK_RWIN.0) {
                    mods.push("win");
                }
                if !mods.is_empty() {
                    if held(VK_SHIFT.0) {
                        mods.push("shift");
                    }
                    if let Some(c) = shortcut_char(vk) {
                        events.push(Ev::Key {
                            name: c.to_string(),
                            mods,
                        });
                    } else if let Some(n) = key_name(vk) {
                        events.push(Ev::Key { name: n.into(), mods });
                    }
                } else if let Some(n) = key_name(vk) {
                    let mods = if held(VK_SHIFT.0) && n != "backspace" {
                        vec!["shift"]
                    } else {
                        vec![]
                    };
                    events.push(Ev::Key { name: n.into(), mods });
                } else {
                    events.extend(chars_of(vk, scan).chars().map(Ev::Char));
                }
            }
        }
        let mut lines = crate::teach::steps(&events);
        let now = Watch {
            steps: lines.len(),
            last: lines.pop(),
            paused: paused.is_some(),
        };
        if now != shown {
            progress(&now);
            shown = now;
        }
    }
    let t = HOOK_THREAD.load(Ordering::SeqCst);
    // SAFETY: ends the hook thread's message loop.
    unsafe {
        let _ = PostThreadMessageW(t, WM_QUIT, WPARAM(0), LPARAM(0));
    }
    let _ = hooks.join();
    if let Some(sink) = SINK.get()
        && let Ok(mut g) = sink.lock()
    {
        *g = None;
    }
    Ok(events)
}
