//! The Windows app: an icon next to the clock, hold Ctrl+Space and speak (or
//! click the icon and type), a small bar at the top of the screen says what
//! Windolive heard and does. Every decision lives in [`crate::app`]; this
//! module only draws, listens and asks.
//!
//! Threads: the UI thread owns the windows, the tray icon, the hotkey and the
//! microphone. One worker thread owns the bundled brain and runs one task at a
//! time with the real backends (`run_on_desktop`), posting what happens to
//! the UI thread.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windolive_client_core::consent::{self, Gate};
use windolive_client_core::door::{self, Entry};
use windolive_client_core::lane::Voice;
use windolive_client_core::runner::Typed;
use windolive_client_core::transport::Wanted;
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, CreateFontW, DEFAULT_CHARSET, HBRUSH, OUT_DEFAULT_PRECIS,
};
use windows::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEIN, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE, waveInAddBuffer,
    waveInClose, waveInOpen, waveInPrepareHeader, waveInReset, waveInStart, waveInStop, waveInUnprepareHeader,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, SetFocus, UnregisterHotKey,
    VK_CONTROL, VK_MENU, VK_SPACE,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFY_ICON_MESSAGE,
    NOTIFYICONDATAW, Shell_NotifyIconW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, PSTR, w};

use super::settings::{self as look, SettingsUi, *};
use super::store;
use crate::app::{self, Hotkey, Request, Settings};
use crate::bar::{self as barlogic, Phase};
use crate::echo::{Echo, Levels};
use crate::i18n::{self, tr};

const WM_TRAY: u32 = WM_APP + 1;
const WM_OVERLAY: u32 = WM_APP + 2;
const WM_DONE: u32 = WM_APP + 3;
const WM_TAUGHT: u32 = WM_APP + 41;
/// "دروسي" was asked for (`window lessons`).
const WM_LESSONS: u32 = WM_APP + 42;
/// Another start of the same version asks the running one to open Settings.
const WM_OPEN_SETTINGS: u32 = WM_APP + 4;
/// From another thread: hide the bar after `wparam` ms.
const WM_HIDE_LATER: u32 = WM_APP + 5;
/// Make the Settings window again in the language just chosen.
const WM_REBUILD_SETTINGS: u32 = WM_APP + 6;
/// From the update thread: a verified update is ready (Windows notification).
const WM_UPDATE_READY: u32 = WM_APP + 7;
/// The hidden main window's title names the version, so a newer start can
/// tell an older Windolive is still running and take its place.
const MAIN_TITLE: &str = concat!("Windolive ", env!("CARGO_PKG_VERSION"));

const HOTKEY_ID: i32 = 1;
const TIMER_TALK: usize = 1;
const TIMER_HIDE: usize = 2;
/// Quit asked during a task: quit now even if the task has not ended.
const TIMER_QUIT: usize = 3;
const TIMER_MISSED: usize = 4;

const ID_TYPE: usize = 10;
const ID_DRIVE: usize = 11;
const ID_SETTINGS: usize = 12;
const ID_LOG: usize = 13;
const ID_QUIT: usize = 14;
const ID_TEACH: usize = 15;
const ID_MEMORY: usize = 16;
const ID_UPDATE: usize = 17;
const ID_CHECK_UPDATE: usize = 18;
const ID_CMDLOG: usize = 19;
const ID_MISSED_COPY: usize = 40;
const ID_MISSED_CLEAR: usize = 41;
const ID_LESSONS: usize = 43;
const ID_TOUR: usize = 20;
const ID_EDIT: i32 = 100;
const TITLE: PCWSTR = w!("Windolive");

/// The Live microphone is muted (the bar's microphone button).
static MUTED: AtomicBool = AtomicBool::new(false);
/// A task runs (the worker owns it).
static BUSY: AtomicBool = AtomicBool::new(false);
/// A Live conversation is on (the worker runs it).
static LIVE_ON: AtomicBool = AtomicBool::new(false);
/// The person pressed the shortcut again: end the Live conversation.
static LIVE_STOP: AtomicBool = AtomicBool::new(false);
/// Windolive's voice is not played: answers are text on the bar only.
static SILENT: AtomicBool = AtomicBool::new(false);
/// Silent was turned on mid-answer: the live loop flushes the speaker.
static STOP_VOICE: AtomicBool = AtomicBool::new(false);
/// Quit was asked while a task ran: quit once it has stopped (WM_DONE).
static QUIT_AFTER_TASK: AtomicBool = AtomicBool::new(false);
/// A verified update with its rollback copy, waiting for "Update now".
static PENDING: Mutex<Option<super::update::Ready>> = Mutex::new(None);
/// "Check for updates now" wakes the update thread (None: checks are off).
static CHECK_NOW: OnceLock<Sender<()>> = OnceLock::new();
/// The ready update was told on the bar (a task was running when it arrived).
static UPDATE_TOLD: AtomicBool = AtomicBool::new(false);
/// `window teach "NAME"` was asked for: watch once the running task or
/// conversation has ended ("" asks for the name first).
static TEACH_AFTER: Mutex<Option<String>> = Mutex::new(None);
/// The conversation that asked for it goes on after the lesson.
static LIVE_AGAIN: AtomicBool = AtomicBool::new(false);
/// The ask box is asking for the name of a job to teach, not a request.
/// On-device speech model: 0 not checked, 1 downloading, 2 ready, 3 failed.
static SPEECH: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Download progress of the speech model, in percent.
static SPEECH_PCT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static ASK_TEACH: AtomicBool = AtomicBool::new(false);
/// The process id of the brain this app started (0: none).
static BRAIN_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The UI thread's main window, for the worker's posts.
static MAIN: OnceLock<isize> = OnceLock::new();
static LOG: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();
/// WINDOLIVE_APP_TRACE=1: log every window message (the install check sets it).
static TRACE: AtomicBool = AtomicBool::new(false);
/// When the app started (log timestamps count from here).
static START: OnceLock<Instant> = OnceLock::new();

enum Job {
    /// Start the brain early, so the first request does not wait for it.
    Warm,
    /// Keys or the model changed in Settings: start the brain again with them.
    Restart,
    Run(Request, bool),
    /// A Live conversation with this live model; `bool`: real control. The
    /// microphone is open already.
    Live(Option<String>, bool, Voice),
}

struct Ui {
    main: HWND,
    ask: HWND,
    edit: HWND,
    jobs: Sender<Job>,
    recorder: Option<Recorder>,
    /// The talk shortcut in use (None: every choice is taken).
    hotkey: Option<Hotkey>,
    settings: SettingsUi,
    taskbar_created: u32,
    icon: HICON,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// `f` with the environment the app goes by: keys saved in Settings first,
/// then the Windows environment (setx).
fn with_env<R>(f: impl FnOnce(&dyn Fn(&str) -> Option<String>) -> R) -> R {
    let keys = store::load_keys();
    let all = app::merged(&keys, &env);
    f(&all)
}

fn load_settings() -> Settings {
    settings_path().map(|p| Settings::load(&p)).unwrap_or_default()
}

/// The talk shortcut's label, readable from any thread (the Live bar is
/// written on the worker thread, where `UI` is empty).
static HOTKEY_LABEL: Mutex<&'static str> = Mutex::new("");

fn hotkey_label() -> &'static str {
    HOTKEY_LABEL.lock().map_or("", |l| *l)
}

fn set_hotkey_label(hotkey: Option<Hotkey>) {
    if let Ok(mut l) = HOTKEY_LABEL.lock() {
        *l = hotkey.map_or("", |h| h.label);
    }
}

fn home() -> Option<PathBuf> {
    consent::default_path().and_then(|p| p.parent()?.parent().map(PathBuf::from))
}

fn settings_path() -> Option<PathBuf> {
    home().map(|h| app::settings_path(&h))
}

pub(super) fn log_path() -> PathBuf {
    let base = env("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Windolive").join("app.log")
}

pub(super) fn log(line: &str) {
    let file = LOG.get_or_init(|| {
        let path = log_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // The runs before this one stay beside it (`runlog`).
        crate::runlog::make_room(&path);
        Mutex::new(std::fs::File::create(path).ok())
    });
    if let Ok(mut f) = file.lock()
        && let Some(f) = f.as_mut()
    {
        // Seconds since the app started, so the log shows where time goes.
        let t = START.get_or_init(Instant::now).elapsed().as_secs_f64();
        let _ = writeln!(f, "[{t:9.3}] {line}");
    }
}

fn message(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    log(&format!("dialog: {}", text.lines().next().unwrap_or_default()));
    message_over(None, text, style)
}

/// [`message`] over `owner`, which waits for the answer; not in app.log.
fn message_over(owner: Option<HWND>, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    super::ask::note_opened();
    let text = wide(&tr(text));
    let style = if crate::i18n::arabic() {
        style | MB_RTLREADING | MB_RIGHT
    } else {
        style
    };
    // SAFETY: both strings outlive the call.
    unsafe {
        MessageBoxW(
            owner,
            PCWSTR(text.as_ptr()),
            TITLE,
            style | MB_TOPMOST | MB_SETFOREGROUND,
        )
    }
}

fn yes(text: &str, style: MESSAGEBOX_STYLE) -> bool {
    message(text, MB_YESNO | style) == IDYES
}

/// Show `text` on the bar in `phase` (from any thread).
fn show(text: &str, phase: Phase) {
    log(&format!("bar: {text}"));
    show_unlogged(text, phase);
}

/// [`show`] for what app.log must not keep: words the person typed.
fn show_unlogged(text: &str, phase: Phase) {
    let shown = tr(text);
    let shown = if phase == Phase::Problem && i18n::arabic() {
        app::arabic_problem(shown)
    } else {
        shown
    };
    super::bar::set(&shown, phase);
    if let Some(&main) = MAIN.get() {
        // SAFETY: posting to our own window; a closed window only drops it.
        unsafe {
            let _ = PostMessageW(Some(HWND(main as _)), WM_OVERLAY, WPARAM(0), LPARAM(0));
        }
    }
}

/// A progress line of the run: on the bar (in its state's color), in the
/// command log, and in app.log.
fn progress(line: &str) {
    if let Some((count, next)) = barlogic::queue_of(line) {
        // The words stay on the bar; the log keeps only how many wait.
        log(&format!("queue: {count} waiting"));
        super::bar::next(&barlogic::next_line(count, next, i18n::arabic()));
        return;
    }
    log(line);
    remember(line);
    if let Some(text) = app::bar_line(line, i18n::arabic()) {
        let phase = barlogic::phase_of(line).unwrap_or(Phase::Thinking);
        show(&text, phase);
    } else if let Some(phase) = barlogic::phase_of(line) {
        super::bar::set_phase(phase);
    }
}

fn remember(line: &str) {
    super::cmdlog::remember(line);
}

/// The app's icon at `size` pixels (made once per size).
pub fn app_icon(size: i32) -> HICON {
    load_icon(size)
}

/// The app. Returns the process exit code.
pub fn run() -> i32 {
    // The planner's steps and model switches reach app.log as they happen.
    crate::brain::forward_progress(log);
    // SAFETY: process-wide setting, before any window.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    // One Windolive at a time: a second one would start a second brain.
    // SAFETY: a named mutex; the handle lives until the process exits.
    let mut single: Option<HANDLE> = None;
    for attempt in 0..2 {
        // SAFETY: a named mutex; the handle lives until the process exits.
        match unsafe { CreateMutexW(None, true, w!("Local\\WindoliveApp")) } {
            Ok(h) if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS => {
                single = Some(h);
                break;
            }
            Ok(h) => {
                // SAFETY: our own handle to the mutex the other one owns.
                unsafe {
                    let _ = windows::Win32::Foundation::CloseHandle(h);
                }
            }
            Err(_) => {}
        }
        if attempt == 0 && hand_over_to_running() {
            return 0;
        }
    }
    if single.is_none() {
        message(
            "Windolive is already running. Look for its icon next to the clock (click the ^ arrow), \
right-click it and choose Quit, then start Windolive again.",
            MB_ICONINFORMATION,
        );
        return 0;
    }
    log(&format!("Windolive app {}", env!("CARGO_PKG_VERSION")));
    log(&super::package::describe());
    super::cmdlog::start_history(env!("CARGO_PKG_VERSION"));
    TRACE.store(env("WINDOLIVE_APP_TRACE").as_deref() == Some("1"), Ordering::Relaxed);
    // No console: a panic's message goes to the log instead.
    std::panic::set_hook(Box::new(|info| log(&format!("panic: {info}"))));
    match start() {
        Ok(()) => {}
        Err(e) => {
            log(&format!("cannot start: {e}"));
            message(&format!("Windolive cannot start: {e}"), MB_ICONERROR);
            return 1;
        }
    }
    let mut msg = MSG::default();
    // SAFETY: the standard message loop of this thread's windows.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let dialogs = UI.with(|ui| ui.borrow().as_ref().map(|u| [u.ask, u.settings.window]));
            if let Some(dialogs) = dialogs
                && dialogs
                    .into_iter()
                    .chain(super::lessons::window())
                    .any(|d| IsDialogMessageW(d, &msg).as_bool())
            {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Quit: the worker may be in the middle of a task, so its brain (and
    // anything the brain started) is stopped here, not left running.
    let pid = BRAIN_PID.load(Ordering::SeqCst);
    if pid != 0 {
        use std::os::windows::process::CommandExt;
        log(&format!("quit: stopping the brain ({pid})"));
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status();
    }
    0
}

fn start() -> Result<(), String> {
    // SAFETY: window classes and windows of this thread; every pointer
    // passed lives for the call.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).map_err(|e| e.to_string())?.into();
        let icon = load_icon(32);
        let small = load_icon(16);
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let procs: [(PCWSTR, WNDPROC, HBRUSH); 3] = [
            (
                w!("WindoliveMain"),
                Some(main_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
                HBRUSH::default(),
            ),
            (
                w!("WindoliveAsk"),
                Some(ask_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
                HBRUSH((COLOR_BTNFACE.0 + 1) as isize as _),
            ),
            (
                w!("WindoliveSettings"),
                Some(settings_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
                HBRUSH::default(),
            ),
        ];
        for (name, proc_, bg) in procs {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: proc_,
                hInstance: instance,
                hIcon: icon,
                hIconSm: small,
                hCursor: cursor,
                hbrBackground: bg,
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                return Err("cannot register the window class".into());
            }
        }
        let main_title = wide(MAIN_TITLE);
        let main = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("WindoliveMain"),
            PCWSTR(main_title.as_ptr()),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(|e| format!("main window: {e}"))?;
        let _ = MAIN.set(main.0 as isize);
        let (ask, edit, go) = ask_window(instance)?;
        let font = CreateFontW(
            -scaled(main, 17),
            0,
            0,
            0,
            500,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        for control in [edit, go] {
            SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        }
        apply_language(&load_settings());
        let first = load_settings();
        super::bar::create(instance, main, first.bar_at).map_err(|e| format!("bar: {e}"))?;
        super::marks::create(instance)?;
        super::bar::ring_wanted(!first.plain_pointer);
        SILENT.store(first.silent, Ordering::SeqCst);
        super::bar::state(|s| s.silent = first.silent);
        let settings = look::create(instance, &version_label())?;
        super::cmdlog::create(instance)?;
        super::lessons::create(instance)?;
        super::tour::create(instance)?;
        super::tour::notify(main);
        // 0.7.0, once: the planner becomes the strong model (split brain).
        if let Some(path) = settings_path() {
            let mut saved = Settings::load(&path);
            if path.is_file() && app::upgrade(&mut saved) {
                log(&format!("settings: split brain, planner {:?}", saved.model));
                if let Err(e) = saved.save(&path) {
                    log(&e);
                }
            }
        }
        let chosen = load_settings().hotkey;
        let hotkey = register_hotkey(main, chosen.as_deref());
        let (jobs, rx) = channel();
        std::thread::Builder::new()
            .name("windolive-worker".into())
            .spawn(move || worker(rx))
            .map_err(|e| format!("worker: {e}"))?;
        // Pictures only: no brain, no update check, no download.
        let shots = std::env::var_os("WINDOLIVE_APP_SHOTS").is_some();
        if !shots {
            let _ = jobs.send(Job::Warm);
            // Listens for the browser extension from the start: it asks for the app
            // every half minute, so the page is known by the first request.
            crate::win::listen_for_pages();
            start_update_checks();
            prepare_speech(false);
        }
        if let Some(r) = super::update::take_result() {
            show(&r, Phase::Done);
            hide_later_any(15000);
        }
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        set_hotkey_label(hotkey);
        UI.with(|ui| {
            *ui.borrow_mut() = Some(Ui {
                main,
                ask,
                edit,
                jobs,
                recorder: None,
                hotkey,
                settings,
                taskbar_created,
                icon: small,
            })
        });
        tray(NIM_ADD, true);
        log(&format!("ready: hotkey {:?}", hotkey.map(|h| h.label)));
        log(if drive_allowed() {
            "real control: on (clicks and types)"
        } else {
            "real control: off (preview: only shows the steps)"
        });
        if let (Some(chosen), Some(used)) = (chosen.as_deref(), hotkey)
            && chosen != used.label
        {
            show(
                &format!("{chosen} is taken by another program. Using {} instead.", used.label),
                Phase::Problem,
            );
            hide_later(8000);
        }
    }
    // The first start: a short welcome tour, then Settings (where the app
    // lives, a key, the mouse and keyboard question) before any task.
    // Later starts with no key go straight to Settings.
    if let Some(dir) = std::env::var_os("WINDOLIVE_APP_SHOTS") {
        take_shots(std::path::Path::new(&dir));
        // SAFETY: our own window: closing it ends the app as Quit does.
        unsafe {
            let _ = DestroyWindow(main_window());
        }
        return Ok(());
    }
    let now = load_settings();
    if !now.toured {
        super::tour::open(hotkey_label(), now.welcomed && with_env(|e| app::model_ready(e)));
    } else if !now.welcomed || !with_env(|e| app::model_ready(e)) {
        show_settings();
    }
    Ok(())
}

/// Windolive is already running. The same version opens its Settings (the
/// person clicked the Start menu entry again: they want to see the app).
/// An older one, still running after an update, is asked to quit, and
/// this start waits for it and takes its place. Returns true when this
/// start has nothing left to do.
fn hand_over_to_running() -> bool {
    // SAFETY: finds and messages a window of another process by class.
    unsafe {
        let Ok(other) = FindWindowW(w!("WindoliveMain"), PCWSTR::null()) else {
            return false;
        };
        let mut buf = [0u16; 64];
        let n = GetWindowTextW(other, &mut buf).max(0) as usize;
        let title = String::from_utf16_lossy(&buf[..n]);
        if title == MAIN_TITLE {
            let _ = PostMessageW(Some(other), WM_OPEN_SETTINGS, WPARAM(0), LPARAM(0));
            return true;
        }
        log(&format!("an older Windolive ({title}) is running: asking it to quit"));
        let _ = PostMessageW(Some(other), WM_CLOSE, WPARAM(0), LPARAM(0));
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(200));
            if FindWindowW(w!("WindoliveMain"), PCWSTR::null()).is_err() {
                // Its brain stops with it; give the port a moment.
                std::thread::sleep(Duration::from_millis(800));
                break;
            }
        }
        false
    }
}

/// Register the first free talk shortcut, the person's choice first.
fn register_hotkey(main: HWND, chosen: Option<&str>) -> Option<Hotkey> {
    for h in app::hotkey_order(chosen) {
        let mut mods = MOD_NOREPEAT;
        if h.ctrl {
            mods |= MOD_CONTROL;
        }
        if h.alt {
            mods |= MOD_ALT;
        }
        // SAFETY: a hotkey on our own window.
        if unsafe { RegisterHotKey(Some(main), HOTKEY_ID, mods, h.vk as u32) }.is_ok() {
            return Some(h);
        }
        log(&format!("hotkey {} is taken by another program", h.label));
    }
    None
}

/// The app icon at `size` pixels, from the icon file built into the app.
fn load_icon(size: i32) -> HICON {
    let Some(image) = app::ico_image(app::ICON, size as u32) else {
        return HICON::default();
    };
    // SAFETY: reads `image` for the call only.
    unsafe { CreateIconFromResourceEx(image, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR).unwrap_or_default() }
}

fn scaled(hwnd: HWND, px: i32) -> i32 {
    // SAFETY: a window of this thread.
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
    px * dpi / 96
}

/// Add, refresh or remove the tray icon. `hello`: say how to start, once.
fn tray(message: NOTIFY_ICON_MESSAGE, hello: bool) {
    UI.with(|ui| {
        let ui = ui.borrow();
        let Some(ui) = ui.as_ref() else { return };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: ui.main,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: ui.icon,
            ..Default::default()
        };
        let tip = match (pending_version(), ui.hotkey) {
            (Some(v), _) => format!("Windolive {v} is ready. Right-click the icon and choose Update now."),
            (None, None) => "Windolive: click to type a request".to_string(),
            (None, Some(h)) => format!("Windolive: hold {} and speak, or click to type", h.label),
        };
        copy(&mut data.szTip, &tr(&tip));
        if hello {
            data.uFlags |= NIF_INFO;
            data.dwInfoFlags = NIIF_INFO;
            copy(&mut data.szInfoTitle, &tr("Windolive is ready"));
            let how = match ui.hotkey {
                None => "Click this icon and type what you want done.".to_string(),
                Some(h) => format!(
                    "Hold {} and say what you want done, or click this icon and type it. Esc twice stops a task.",
                    h.label
                ),
            };
            copy(&mut data.szInfo, &tr(&how));
        }
        // SAFETY: `data` lives for the call.
        unsafe {
            let _ = Shell_NotifyIconW(message, &data);
        }
    });
}

/// The version of the verified update waiting for "Update now".
fn pending_version() -> Option<String> {
    PENDING.lock().ok().and_then(|p| p.as_ref().map(|r| r.version.clone()))
}

/// A Windows notification from the tray icon (it stays in the notification
/// center), and the icon's tooltip says an update is ready.
fn tray_notice(title: &str, text: &str) {
    tray(NIM_MODIFY, false);
    UI.with(|ui| {
        let ui = ui.borrow();
        let Some(ui) = ui.as_ref() else { return };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: ui.main,
            uID: 1,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_INFO,
            ..Default::default()
        };
        copy(&mut data.szInfoTitle, &tr(title));
        copy(&mut data.szInfo, &tr(text));
        // SAFETY: `data` lives for the call.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    });
}

fn copy(dst: &mut [u16], s: &str) {
    let src: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..src.len()].copy_from_slice(&src);
    dst[src.len()] = 0;
}

fn ask_window(instance: HINSTANCE) -> Result<(HWND, HWND, HWND), String> {
    // SAFETY: windows of this thread.
    unsafe {
        let k = |px: i32| px * GetDpiForSystem().max(96) as i32 / 96;
        let (w, h) = (k(520), k(110));
        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let ask = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("WindoliveAsk"),
            w!("Windolive: what should I do?"),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            (sx - w) / 2,
            sy / 3,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(|e| format!("type window: {e}"))?;
        let edit = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            w!("EDIT"),
            None,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            k(12),
            k(16),
            k(400),
            k(32),
            Some(ask),
            Some(HMENU(ID_EDIT as isize as _)),
            Some(instance),
            None,
        )
        .map_err(|e| format!("type box: {e}"))?;
        let go = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            w!("Go"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            k(420),
            k(16),
            k(80),
            k(32),
            Some(ask),
            Some(HMENU(IDOK.0 as isize as _)),
            Some(instance),
            None,
        )
        .map_err(|e| format!("type button: {e}"))?;
        Ok((ask, edit, go))
    }
}

/// A window procedure body that panics must not take the app down (a panic
/// cannot unwind out of a window procedure): it is logged, and Windows'
/// default handling answers the message.
fn guarded(
    name: &str,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    body: fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) -> LRESULT {
    let trace = TRACE.load(Ordering::Relaxed);
    if trace {
        log(&format!("trace: {name} {msg:#x} w={:#x} l={:#x}", wparam.0, lparam.0));
    }
    match std::panic::catch_unwind(|| body(hwnd, msg, wparam, lparam)) {
        Ok(r) => {
            if trace {
                log(&format!("trace: {name} {msg:#x} done"));
            }
            r
        }
        Err(_) => {
            log(&format!("{name}: message {msg:#x} failed (panic above)"));
            // SAFETY: default handling of our own window's message.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

/// Whether a request may use the mouse and keyboard (asked in Settings;
/// preview until the person said yes there).
fn drive_allowed() -> bool {
    load_settings().drive == Some(true)
}

fn submit(request: Request) {
    if let Request::Text(text) = &request
        && LIVE_ON.load(Ordering::SeqCst)
        && !LIVE_STOP.load(Ordering::SeqCst)
    {
        // The conversation goes on: what is typed is part of it.
        progress(&format!("you: {text}"));
        say_into_live(Typed::Text(text.clone()));
        return;
    }
    if BUSY.load(Ordering::SeqCst) {
        // A typed request while another runs waits its turn (each is a run
        // of its own; in a conversation the brain keeps the line).
        if let Request::Text(text) = &request
            && RUNNING.load(Ordering::SeqCst)
            && let Ok(mut waiting) = TYPED_NEXT.lock()
        {
            match waiting.push(text) {
                Ok(_) => {
                    log(&format!("queue: a typed request waits ({} waiting)", waiting.len()));
                    super::bar::next(&waiting.line(i18n::arabic()));
                }
                Err(_) => {
                    show(
                        "Too many requests are waiting. Wait for one to finish, or press Esc twice to stop them all.",
                        Phase::Problem,
                    );
                    hide_later(4000);
                }
            }
            return;
        }
        show(
            "Still working on the last task. Press Esc twice to stop it.",
            Phase::Problem,
        );
        hide_later(4000);
        return;
    }
    let drive = drive_allowed();
    BUSY.store(true, Ordering::SeqCst);
    super::bar::state(|s| s.busy = true);
    show("Starting…", Phase::Thinking);
    UI.with(|ui| {
        if let Some(ui) = ui.borrow().as_ref() {
            let _ = ui.jobs.send(Job::Run(request, drive));
        }
    });
}

/// `window teach`, from the brain: teach mode starts when this task (or
/// conversation) is over, so nothing else moves the mouse or talks.
pub fn teach_next(name: &str) -> Result<&'static str, String> {
    if MAIN.get().is_none() {
        return Err("teach: only the Windolive app can watch a job".into());
    }
    *TEACH_AFTER.lock().map_err(|_| "teach: busy")? = Some(name.trim().to_string());
    if LIVE_ON.load(Ordering::SeqCst) {
        LIVE_AGAIN.store(true, Ordering::SeqCst);
        LIVE_STOP.store(true, Ordering::SeqCst);
    }
    Ok("teach")
}

/// Teach mode, once nothing runs: at once when the job has a name.
fn teach_now(name: String) {
    if name.is_empty() {
        ASK_TEACH.store(true, Ordering::SeqCst);
        show(
            "Name the job you will show me (e.g. weekly ads report), then press Enter.",
            Phase::Teaching,
        );
        open_ask();
    } else {
        start_teach(name);
    }
}

/// The lesson is over (or was not started): back to the conversation it
/// was asked for in, if any.
fn after_teaching() {
    if LIVE_AGAIN.swap(false, Ordering::SeqCst)
        && let app::Talk::Live(provider) = with_env(|e| app::talk(&load_settings(), e))
    {
        live_start(provider);
    }
}

fn hide_later(ms: u32) {
    UI.with(|ui| {
        if let Some(ui) = ui.borrow().as_ref() {
            // SAFETY: a timer on our own window.
            unsafe {
                SetTimer(Some(ui.main), TIMER_HIDE, ms, None);
            }
        }
    });
}

/// Push to talk is recording.
fn recording() -> bool {
    UI.with(|ui| ui.borrow().as_ref().is_some_and(|u| u.recorder.is_some()))
}

/// "Version 0.9.6", for Settings' side panel.
fn version_label() -> String {
    format!("{} {}", tr("Version"), env!("CARGO_PKG_VERSION"))
}

/// Open the type box once the running task has stopped ("it got me wrong"
/// pressed while it ran).
static TYPE_AFTER: AtomicBool = AtomicBool::new(false);

/// What was typed or pressed during a Live conversation, for its session.
static TYPED: Mutex<VecDeque<Typed>> = Mutex::new(VecDeque::new());
/// "It got me wrong" was pressed since the last request: the next one says so.
static WRONG: AtomicBool = AtomicBool::new(false);

fn say_into_live(t: Typed) {
    if let Ok(mut q) = TYPED.lock() {
        q.push_back(t);
    }
}

/// Where the request marked "it got me wrong" starts in the command log,
/// until it is written down; NONE_MISSED when none waits.
static MISSED_AT: AtomicUsize = AtomicUsize::new(NONE_MISSED);
static MISSED_DONE: AtomicUsize = AtomicUsize::new(NONE_MISSED);
const NONE_MISSED: usize = usize::MAX;
const MISSED_AFTER_MS: u32 = 2500;

/// Tell the brain's door what the app did by itself. Never waited for by the
/// window: a brain that is not running yet has nothing to be told.
fn tell_door(entry: Entry) {
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        return;
    };
    let Some(port) = door::port_of(app::brain_url()) else {
        return;
    };
    if let Err(e) = door::tell(&door::control_file(&home, port), entry) {
        log(&format!("door: {} not told ({e})", entry.name()));
    }
}

/// Write the marked request down now (its timer, a new mark, or quitting).
fn keep_missed() {
    let at = MISSED_AT.swap(NONE_MISSED, Ordering::SeqCst);
    if at == NONE_MISSED {
        return;
    }
    let Some(one) = super::cmdlog::request_at(at) else {
        return;
    };
    MISSED_DONE.store(at, Ordering::SeqCst);
    match crate::missed::save(&missed_path(), &super::cmdlog::today(), &one) {
        Ok(n) => {
            log(&format!("got me wrong: {n} kept on this PC"));
            std::thread::spawn(|| tell_door(Entry::Missed));
        }
        Err(e) => log(&e),
    }
}

/// «آخر المشاكل»: how many requests were marked "it got me wrong".
pub fn missed_count() -> usize {
    crate::missed::count(&crate::missed::read(&missed_path()))
}

/// «آخر المشاكل»: the marked requests go to the clipboard (never sent).
pub fn missed_copy(over: HWND) {
    keep_missed();
    let s = load_settings();
    let all = crate::missed::read(&missed_path());
    let report = crate::missed::report(&all, env!("CARGO_PKG_VERSION"), s.model.as_deref().unwrap_or("auto"));
    super::cmdlog::copy(over, &report);
}

/// «آخر المشاكل»: the marked requests are deleted from this PC.
pub fn missed_clear() -> bool {
    match std::fs::remove_file(missed_path()) {
        Ok(()) => true,
        Err(e) => {
            log(&format!("got me wrong: could not delete the list: {e}"));
            false
        }
    }
}

fn missed_path() -> PathBuf {
    log_path().with_file_name("missed.txt")
}

/// The bar's "it got me wrong": the last request is written down on this PC
/// (never sent anywhere), it does not run that way again, and the person is
/// asked for it in other words.
fn got_me_wrong() {
    let Some(at) = super::cmdlog::last_start() else {
        return;
    };
    // Written down a moment later, with the step it is about: the button is
    // often pressed before that step has come back.
    // Pressed twice for one request: still one record.
    if MISSED_AT.load(Ordering::SeqCst) != at {
        keep_missed();
    }
    if MISSED_DONE.load(Ordering::SeqCst) != at {
        MISSED_AT.store(at, Ordering::SeqCst);
    }
    if let Some(&main) = MAIN.get() {
        // SAFETY: a timer on our own window.
        unsafe {
            SetTimer(Some(HWND(main as _)), TIMER_MISSED, MISSED_AFTER_MS, None);
        }
    }
    let again = "Noted, on this PC only. Say it another way, or type it.";
    if LIVE_ON.load(Ordering::SeqCst) {
        say_into_live(Typed::Wrong);
        show(again, Phase::Listening);
        return;
    }
    WRONG.store(true, Ordering::SeqCst);
    if BUSY.load(Ordering::SeqCst) {
        TYPE_AFTER.store(true, Ordering::SeqCst);
        super::monitor::stop_task();
        show("Stopping now…", Phase::Problem);
    } else {
        show(again, Phase::Idle);
        show_ask();
    }
}

/// The report the person may share themselves, on the clipboard.
fn copy_missed(hwnd: HWND) {
    let s = load_settings();
    let all = crate::missed::read(&missed_path());
    let report = crate::missed::report(&all, env!("CARGO_PKG_VERSION"), s.model.as_deref().unwrap_or("auto"));
    super::cmdlog::copy(hwnd, &report);
    show("Copied. Nothing was sent: paste it wherever you like.", Phase::Done);
    hide_later(6000);
}

/// The talk shortcut, pressed or clicked on the bar's microphone.
fn talk_pressed(hwnd: HWND) {
    if super::teach::recording() {
        super::teach::stop(); // the job was shown
        return;
    }
    if LIVE_ON.load(Ordering::SeqCst) {
        // Pressed again: end the conversation.
        LIVE_STOP.store(true, Ordering::SeqCst);
        show("Ending the conversation…", Phase::Thinking);
        return;
    }
    let talk = with_env(|e| app::talk(&load_settings(), e));
    match talk {
        app::Talk::Live(provider) => live_start(provider),
        app::Talk::Hold if !recording() => talk_start(hwnd),
        app::Talk::Hold => {
            // Tapped to start, tapped again: send.
            UI.with(|ui| {
                if let Some(rec) = ui.borrow_mut().as_mut().and_then(|u| u.recorder.as_mut())
                    && rec.tap
                {
                    rec.tap_done = true;
                }
            });
        }
    }
}

/// Drops a push-to-talk recording without sending it.
fn cancel_recording(hwnd: HWND) {
    let rec = UI.with(|ui| ui.borrow_mut().as_mut().and_then(|u| u.recorder.take()));
    if rec.is_some() {
        // SAFETY: our own timer.
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_TALK);
        }
        super::bar::state(|s| s.recording = false);
        log("recording cancelled");
        show("Cancelled: nothing was sent.", Phase::Done);
        hide_later(2500);
    }
}

/// A click on one of the bar's buttons.
fn bar_button(hwnd: HWND, b: barlogic::Button) {
    use barlogic::Button;
    log(&format!("bar button: {b:?}"));
    let live = LIVE_ON.load(Ordering::SeqCst);
    if super::teach::recording() {
        match b {
            Button::Stop => super::teach::stop(),
            Button::End => super::teach::cancel(),
            Button::Mic => super::teach::pause(),
            Button::Missed => super::teach::undo(),
            Button::Voice | Button::Type => {}
        }
        return;
    }
    match b {
        Button::Mic if live => {
            let muted = !MUTED.load(Ordering::SeqCst);
            MUTED.store(muted, Ordering::SeqCst);
            super::bar::state(|s| s.muted = muted);
            show(
                if muted {
                    "Microphone muted. Windolive does not hear you until you unmute it."
                } else {
                    "Microphone on. Talk to me."
                },
                if muted { Phase::Idle } else { Phase::Listening },
            );
        }
        Button::Mic if recording() => {
            // Send what was said, as a second press of the shortcut does.
            UI.with(|ui| {
                if let Some(rec) = ui.borrow_mut().as_mut().and_then(|u| u.recorder.as_mut()) {
                    rec.tap = true;
                    rec.tap_done = true;
                }
            });
        }
        Button::Mic => talk_pressed(hwnd),
        Button::Voice => {
            let silent = !SILENT.load(Ordering::SeqCst);
            set_silent(silent);
            if let Some(path) = settings_path() {
                let mut s = Settings::load(&path);
                s.silent = silent;
                if let Err(e) = s.save(&path) {
                    log(&e);
                }
            }
            show(
                if silent {
                    "Working silently: answers appear here as text."
                } else {
                    "Answering out loud again."
                },
                super::bar::phase(),
            );
        }
        Button::Missed => got_me_wrong(),
        Button::Stop => {
            if recording() {
                cancel_recording(hwnd);
            } else if BUSY.load(Ordering::SeqCst) {
                // Esc twice: lets go of every key and button at once.
                super::monitor::stop_task();
                LIVE_STOP.store(true, Ordering::SeqCst);
                RUN_STOPPED.store(true, Ordering::SeqCst); // what waits is dropped too
                show("Stopping now…", Phase::Problem);
            }
        }
        Button::Type => {
            if recording() {
                cancel_recording(hwnd);
                show_ask();
            } else if live || !BUSY.load(Ordering::SeqCst) || RUNNING.load(Ordering::SeqCst) {
                show_ask(); // while a request runs, the next one waits its turn
            }
        }
        Button::End => {
            if live {
                LIVE_STOP.store(true, Ordering::SeqCst);
                show("Ending the conversation…", Phase::Thinking);
            } else if recording() {
                cancel_recording(hwnd);
                super::bar::hide();
            } else if BUSY.load(Ordering::SeqCst) {
                super::monitor::stop_task();
                show("Stopping now…", Phase::Problem);
                hide_later(3000);
            } else {
                super::bar::hide();
            }
        }
    }
}

/// Windolive's voice on or off, at once: what is already playing stops.
fn set_silent(on: bool) {
    SILENT.store(on, Ordering::SeqCst);
    super::bar::state(|s| s.silent = on);
    if on {
        STOP_VOICE.store(true, Ordering::SeqCst);
    }
}

/// The welcome tour ended (`finished`: read to the end; else skipped). It
/// is not shown again; Settings opens when a key or the first choices are
/// still missing.
fn tour_done(finished: bool) {
    log(&format!("tour: {}", if finished { "finished" } else { "skipped" }));
    if let Some(path) = settings_path() {
        let mut s = Settings::load(&path);
        if !s.toured {
            s.toured = true;
            if let Err(e) = s.save(&path) {
                log(&e);
            }
        }
    }
    let s = load_settings();
    if !s.welcomed || !with_env(|e| app::model_ready(e)) {
        show_settings();
    }
}

fn show_ask() {
    ASK_TEACH.store(false, Ordering::SeqCst);
    open_ask();
}

fn open_ask() {
    UI.with(|ui| {
        if let Some(ui) = ui.borrow().as_ref() {
            // SAFETY: windows of this thread.
            unsafe {
                // In the app's language, which may have changed since.
                let title = wide(&tr("Windolive: what should I do?"));
                let _ = SetWindowTextW(ui.ask, PCWSTR(title.as_ptr()));
                if let Ok(go) = GetDlgItem(Some(ui.ask), IDOK.0) {
                    let _ = SetWindowTextW(go, PCWSTR(wide(&tr("Go")).as_ptr()));
                }
                let _ = SetWindowTextW(ui.edit, w!(""));
                let _ = ShowWindow(ui.ask, SW_SHOW);
                let _ = SetForegroundWindow(ui.ask);
                let _ = SetFocus(Some(ui.edit));
            }
        }
    });
}

fn menu(hwnd: HWND) {
    let drive = drive_allowed();
    // SAFETY: a menu of this thread, destroyed after use.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        // Five entries (0.9.11): everything else is in Settings, under More.
        let _ = AppendMenuW(menu, MF_STRING, ID_TYPE, PCWSTR(wide(&tr("Type a request…")).as_ptr()));
        if !drive {
            // Preview only: nothing is clicked or typed until this is on. Shown
            // only while it is off, so the person is never left wondering.
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                ID_DRIVE,
                PCWSTR(wide(&tr("Real control (mouse and keyboard)")).as_ptr()),
            );
        }
        if super::teach::recording() {
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                ID_TEACH,
                PCWSTR(wide(&tr("Stop watching (save the job)")).as_ptr()),
            );
        } else {
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                ID_TEACH,
                PCWSTR(wide(&tr("Teach a job (watch me do it once)…")).as_ptr()),
            );
        }
        let _ = AppendMenuW(menu, MF_STRING, ID_LESSONS, PCWSTR(wide(&tr("My lessons…")).as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS, PCWSTR(wide(&tr("Settings…")).as_ptr()));
        if let Some(v) = pending_version() {
            // A newer version is waiting: one press away, only then.
            let label = wide(&tr(&format!("Update now to {v}")));
            let _ = AppendMenuW(menu, MF_STRING, ID_UPDATE, PCWSTR(label.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, PCWSTR(wide(&tr("Quit Windolive")).as_ptr()));
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // The menu closes when clicked elsewhere only if we are in front.
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, at.x, at.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
    }
}

fn command(hwnd: HWND, id: usize) {
    match id {
        ID_TYPE => show_ask(),
        ID_TEACH => {
            if super::teach::recording() {
                super::teach::stop();
            } else if BUSY.load(Ordering::SeqCst) {
                show(
                    "Still working on the last task. Press Esc twice to stop it.",
                    Phase::Problem,
                );
                hide_later(4000);
            } else {
                teach_now(String::new());
            }
        }
        ID_MEMORY => open_memory(),
        ID_CMDLOG => open_command_log(),
        ID_LESSONS => super::lessons::open(lessons_on_disk()),
        ID_MISSED_COPY => {
            keep_missed();
            copy_missed(hwnd)
        }
        ID_MISSED_CLEAR => {
            if let Err(e) = std::fs::remove_file(missed_path()) {
                log(&format!("got me wrong: could not delete the list: {e}"));
            } else {
                show("Deleted.", Phase::Done);
                hide_later(3000);
            }
        }
        ID_TOUR => super::tour::open(hotkey_label(), true),
        ID_CHECK_UPDATE => check_updates_now(),
        ID_UPDATE => {
            if BUSY.load(Ordering::SeqCst) {
                show(
                    "Still working on the last task. Press Esc twice to stop it.",
                    Phase::Problem,
                );
                hide_later(4000);
                return;
            }
            let ready = PENDING.lock().ok().and_then(|p| p.clone());
            if let Some(r) = ready {
                match super::update::launch(&r, env!("CARGO_PKG_VERSION")) {
                    Ok(()) => {
                        log(&format!("update: handing over to the updater for {}", r.version));
                        // SAFETY: our own window; quitting lets the install replace this app.
                        unsafe {
                            let _ = DestroyWindow(hwnd);
                        }
                    }
                    Err(e) => {
                        message(&format!("The update could not start: {e}"), MB_ICONERROR);
                    }
                }
            }
        }
        ID_DRIVE => {
            if let Some(path) = settings_path() {
                let mut s = Settings::load(&path);
                s.drive = Some(s.drive != Some(true));
                if let Err(e) = s.save(&path) {
                    message(&e, MB_ICONERROR);
                }
                show(
                    if s.drive == Some(true) {
                        "Real control is on: Windolive clicks and types. Esc twice stops it."
                    } else {
                        "Preview only: Windolive shows each step and does nothing."
                    },
                    Phase::Done,
                );
                hide_later(4000);
            }
        }
        ID_SETTINGS => show_settings(),
        ID_LOG => open_problems(),
        ID_QUIT => match crate::stop::on_quit(BUSY.load(Ordering::SeqCst)) {
            crate::stop::Quit::Now => {
                // SAFETY: our own window.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            crate::stop::Quit::AfterStop => {
                // Stop the task as Esc twice does, so it lets go of the keys
                // and the button it holds before the process ends.
                log("quit: stopping the running task first");
                QUIT_AFTER_TASK.store(true, Ordering::SeqCst);
                LIVE_STOP.store(true, Ordering::SeqCst);
                super::monitor::close();
                show("Stopping the task, then quitting…", Phase::Thinking);
                // SAFETY: a timer on our own window.
                unsafe {
                    SetTimer(Some(hwnd), TIMER_QUIT, crate::stop::CLOSE_WAIT_MS as u32, None);
                }
            }
        },
        _ => {}
    }
}

fn talk_start(hwnd: HWND) {
    if BUSY.load(Ordering::SeqCst) {
        show(
            "Still working on the last task. Press Esc twice to stop it.",
            Phase::Problem,
        );
        hide_later(4000);
        return;
    }
    if !with_env(|e| app::voice_ready(e)) {
        show(app::NO_VOICE, Phase::Problem);
        hide_later(8000);
        show_settings();
        return;
    }
    if with_env(|e| app::local_speech(e)) {
        match SPEECH.load(Ordering::SeqCst) {
            // Checked or still downloading: say so, and how far.
            0 | 1 => {
                let pct = SPEECH_PCT.load(Ordering::SeqCst);
                prepare_speech(true);
                let text = if pct == 0 {
                    app::SPEECH_DOWNLOADING.to_string()
                } else {
                    format!("{} {pct}%", app::SPEECH_DOWNLOADING)
                };
                show(&text, Phase::Thinking);
                hide_later(6000);
                return;
            }
            // The check or the download failed: record anyway, so the brain
            // says what is wrong with speech instead of this bar repeating
            // "getting ready" forever; and try again in the background.
            3 => prepare_speech(false),
            _ => {}
        }
    }
    if load_settings().drive.is_none() {
        // Asked in Settings before the first recording, never in the middle
        // of one (a dialog here would eat the press).
        show(
            "First choose in Settings, then hold the keys again and speak.",
            Phase::Problem,
        );
        hide_later(8000);
        show_settings();
        return;
    }
    match Recorder::start() {
        Ok(r) => {
            UI.with(|ui| {
                if let Some(ui) = ui.borrow_mut().as_mut() {
                    ui.recorder = Some(r);
                    super::bar::state(|s| s.recording = true);
                }
            });
            show(
                "Listening… press the shortcut again when you are done (or hold it while you talk).",
                Phase::Listening,
            );
            // SAFETY: a timer on our own window.
            unsafe {
                SetTimer(Some(hwnd), TIMER_TALK, 40, None);
                let _ = KillTimer(Some(hwnd), TIMER_HIDE);
            }
        }
        Err(e) => {
            show(&e, Phase::Problem);
            hide_later(6000);
        }
    }
}

/// Start a Live conversation (the shortcut, in Live mode).
fn live_start(provider: Option<String>) {
    if BUSY.load(Ordering::SeqCst) {
        show(
            "Still working on the last task. Press Esc twice to stop it.",
            Phase::Problem,
        );
        hide_later(4000);
        return;
    }
    if load_settings().drive.is_none() {
        show("First choose in Settings, then press the keys again.", Phase::Problem);
        hide_later(8000);
        show_settings();
        return;
    }
    let drive = drive_allowed();
    BUSY.store(true, Ordering::SeqCst);
    if let Ok(mut q) = TYPED.lock() {
        q.clear();
    }
    LIVE_STOP.store(false, Ordering::SeqCst);
    LIVE_ON.store(true, Ordering::SeqCst);
    MUTED.store(false, Ordering::SeqCst);
    super::bar::state(|s| {
        s.busy = true;
        s.live = true;
        s.muted = false;
    });
    TAKEN_BACK.store(false, Ordering::SeqCst);
    show("Connecting the live conversation…", Phase::Listening);
    // The microphone opens now, next to the connection and not after it.
    let voice = Voice::open(
        Box::new(|| {
            let audio = DeskAudio::open()?;
            if live_wanted() {
                show("I can hear you, go ahead. Still connecting…", Phase::Listening);
            }
            Ok(Box::new(audio) as _)
        }),
        Box::new(live_wanted),
    );
    let voice = match voice {
        Ok(voice) => voice,
        Err(e) => return live_over(&Err(e)),
    };
    UI.with(|ui| {
        if let Some(ui) = ui.borrow().as_ref() {
            // SAFETY: a timer on our own window.
            unsafe {
                let _ = KillTimer(Some(ui.main), TIMER_HIDE);
            }
            let _ = ui.jobs.send(Job::Live(provider, drive, voice));
        }
    });
}

/// The person has not ended the conversation.
fn live_wanted() -> bool {
    !LIVE_STOP.load(Ordering::SeqCst)
}

/// The conversation is over, or never started: the bar says how it went.
fn live_over(result: &Result<(), String>) {
    LIVE_ON.store(false, Ordering::SeqCst);
    let (text, phase) = match result {
        Ok(()) => ("Conversation ended".to_string(), Phase::Done),
        Err(e) => (
            app::fit(&app::plain_problem(e.lines().next().unwrap_or("Live mode stopped"))),
            Phase::Problem,
        ),
    };
    show(&text, phase);
    if let Some(&main) = MAIN.get() {
        // SAFETY: posting to our own window.
        unsafe {
            let _ = PostMessageW(Some(HWND(main as _)), WM_DONE, WPARAM(0), LPARAM(0));
        }
    }
}

fn talk_tick(hwnd: HWND) {
    // Recording lasts until every key of the shortcut is up. A request sent
    // while Ctrl is still down tells the brain Ctrl is held, and its first
    // "press space" would then be Ctrl+Space: the app's own shortcut.
    // SAFETY: reads the key state.
    let down = |vk: u16| unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0;
    let hotkey = UI.with(|ui| ui.borrow().as_ref().and_then(|u| u.hotkey));
    let key = hotkey.map_or(VK_SPACE.0, |h| h.vk);
    let space = down(key);
    let held = space
        || (hotkey.is_none_or(|h| h.ctrl) && down(VK_CONTROL.0))
        || (hotkey.is_some_and(|h| h.alt) && down(VK_MENU.0));
    // A quick tap (keys up within TAP) starts a recording that runs until the
    // shortcut is pressed again: people press once and talk, as in Live.
    let tapping = UI.with(|ui| {
        let mut ui = ui.borrow_mut();
        let Some(rec) = ui.as_mut().and_then(|u| u.recorder.as_mut()) else {
            return false;
        };
        if !held && !rec.tap && rec.started.elapsed() < TAP {
            rec.tap = true;
            show(
                "Listening… press the shortcut again when you are done.",
                Phase::Listening,
            );
        }
        if rec.tap && !rec.tap_done && rec.started.elapsed() < Duration::from_millis(app::MAX_SPEECH_MS) {
            rec.poll();
            return true;
        }
        false
    });
    if tapping {
        return;
    }
    // Speech ends when Space goes up; a modifier still down only delays the send.
    UI.with(|ui| {
        if let Some(rec) = ui.borrow_mut().as_mut().and_then(|ui| ui.recorder.as_mut())
            && !space
            && !rec.space_up
        {
            rec.space_up = true;
            rec.stop_capture();
        }
    });
    let finished = UI.with(|ui| {
        let mut ui = ui.borrow_mut();
        let rec = ui.as_mut()?.recorder.as_mut()?;
        if !rec.space_up {
            rec.poll();
        }
        let too_long = rec.started.elapsed() >= Duration::from_millis(app::MAX_SPEECH_MS);
        if held && !too_long {
            return None;
        }
        let rec = ui.as_mut()?.recorder.take()?;
        super::bar::state(|s| s.recording = false);
        let silent = rec.started.elapsed() >= Duration::from_secs(1) && !rec.heard;
        Some((rec.finish(), silent))
    });
    let Some((pcm, silent)) = finished else { return };
    if silent {
        // SAFETY: our own timer.
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_TALK);
        }
        log("microphone: the recording was only digital silence");
        open_mic_settings();
        show(app::MIC_SILENT, Phase::Problem);
        hide_later(15000);
        return;
    }
    // SAFETY: our own timer.
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_TALK);
    }
    log(&format!(
        "recorded {} ms",
        pcm.len() as u64 * 1000 / 2 / app::SAMPLE_RATE as u64
    ));
    if app::speech_long_enough(&pcm) {
        submit(Request::Speech(pcm));
    } else {
        show(
            "I did not catch that. Press the shortcut, talk, then press it again.",
            Phase::Problem,
        );
        hide_later(3000);
    }
}

extern "system" fn main_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    guarded("main_proc", hwnd, msg, wparam, lparam, main_proc_inner)
}

fn main_proc_inner(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar_created = UI.with(|ui| ui.borrow().as_ref().map(|u| u.taskbar_created));
    match msg {
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID => {
            talk_pressed(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_TALK => {
            talk_tick(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_QUIT => {
            log("quit: the task did not stop in time; quitting anyway");
            // SAFETY: our own window.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_QUIT);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_MISSED => {
            // SAFETY: our own timer.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_MISSED);
            }
            keep_missed();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_HIDE => {
            // SAFETY: our own timer.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_HIDE);
            }
            // A Live conversation or a task keeps its bar.
            if !BUSY.load(Ordering::SeqCst) && !recording() {
                super::bar::hide();
            }
            LRESULT(0)
        }
        WM_TRAY => {
            match (lparam.0 & 0xffff) as u32 {
                WM_LBUTTONUP => show_ask(),
                WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            command(hwnd, wparam.0 & 0xffff);
            LRESULT(0)
        }
        WM_REBUILD_SETTINGS => {
            rebuild_settings();
            LRESULT(0)
        }
        WM_OVERLAY => {
            // Something new on the bar: it stays until told to hide again.
            // SAFETY: our own timer.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_HIDE);
            }
            LRESULT(0)
        }
        super::bar::WM_BAR_BUTTON => {
            if let Some(b) = barlogic::BUTTONS.get(wparam.0) {
                bar_button(hwnd, *b);
            }
            LRESULT(0)
        }
        super::bar::WM_BAR_MOVED => {
            let at = (wparam.0 as isize as i32, lparam.0 as i32);
            if let Some(path) = settings_path() {
                let mut s = Settings::load(&path);
                s.bar_at = Some(at);
                if let Err(e) = s.save(&path) {
                    log(&e);
                }
            }
            LRESULT(0)
        }
        super::tour::WM_TOUR_DONE => {
            tour_done(wparam.0 == 1);
            LRESULT(0)
        }
        WM_OPEN_SETTINGS => {
            show_settings();
            LRESULT(0)
        }
        WM_LESSONS => {
            match wparam.0 {
                1 => show_settings(),
                2 => open_memory(),
                3 => open_problems(),
                _ => super::lessons::open(lessons_on_disk()),
            }
            LRESULT(0)
        }
        WM_TAUGHT => {
            after_teaching();
            LRESULT(0)
        }
        WM_HIDE_LATER => {
            hide_later(wparam.0 as u32);
            LRESULT(0)
        }
        WM_DONE => {
            BUSY.store(false, Ordering::SeqCst);
            super::monitor::stop_used_up();
            // What waited in a conversation ended with it; a typed request
            // that waited for a run starts now, unless that run was stopped.
            let stopped = RUN_STOPPED.swap(false, Ordering::SeqCst) || QUIT_AFTER_TASK.load(Ordering::SeqCst);
            let next = TYPED_NEXT.lock().ok().and_then(|mut waiting| {
                if stopped {
                    let n = waiting.clear();
                    if n > 0 {
                        log(&format!("queue: {n} waiting request(s) dropped (stopped)"));
                    }
                    None
                } else {
                    waiting.pop()
                }
            });
            super::bar::next(&TYPED_NEXT.lock().map(|w| w.line(i18n::arabic())).unwrap_or_default());
            if let Some(text) = next
                && TEACH_AFTER.lock().map(|t| t.is_none()).unwrap_or(true)
            {
                super::bar::state(|s| {
                    s.live = false;
                    s.muted = false;
                });
                submit(Request::Text(text));
                return LRESULT(0);
            }
            super::bar::state(|s| {
                s.busy = false;
                s.live = false;
                s.muted = false;
            });
            MUTED.store(false, Ordering::SeqCst);
            super::bar::talking(false);
            let lesson = TEACH_AFTER.lock().ok().and_then(|mut t| t.take());
            if let Some(name) = lesson
                && !QUIT_AFTER_TASK.load(Ordering::SeqCst)
            {
                teach_now(name);
                return LRESULT(0);
            }
            if TYPE_AFTER.swap(false, Ordering::SeqCst) && !QUIT_AFTER_TASK.load(Ordering::SeqCst) {
                show_ask();
            }
            if QUIT_AFTER_TASK.load(Ordering::SeqCst) {
                log("quit: the task stopped");
                // SAFETY: our own window.
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_QUIT);
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            // An update that arrived during the task is told now.
            if let Some(v) = pending_version()
                && !UPDATE_TOLD.swap(true, Ordering::SeqCst)
            {
                show(&update_ready_text(&v), Phase::Done);
                hide_later(15000);
            } else {
                hide_later(7000);
            }
            LRESULT(0)
        }
        WM_UPDATE_READY => {
            if let Some(v) = pending_version() {
                tray_notice(
                    &format!("Windolive {v} is ready."),
                    "Right-click the icon and choose Update now.",
                );
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            keep_missed();
            tray(NIM_DELETE, false);
            // A video that is not finished cannot be played.
            let _ = super::film::stop();
            // SAFETY: our own hotkey.
            unsafe {
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        m if Some(m) == taskbar_created => {
            // Explorer restarted: the tray icon must be added again.
            tray(NIM_ADD, false);
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

extern "system" fn ask_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    guarded("ask_proc", hwnd, msg, wparam, lparam, ask_proc_inner)
}

fn ask_proc_inner(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if (wparam.0 & 0xffff) as i32 == IDOK.0 => {
            let edit = UI.with(|ui| ui.borrow().as_ref().map(|u| u.edit));
            if let Some(edit) = edit {
                let mut buf = vec![0u16; 2048];
                // SAFETY: our own edit control; `buf` lives for the call.
                let n = unsafe { GetWindowTextW(edit, &mut buf) }.max(0) as usize;
                let text = String::from_utf16_lossy(&buf[..n]).trim().to_string();
                // SAFETY: our own window.
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                if ASK_TEACH.swap(false, Ordering::SeqCst) {
                    if text.is_empty() {
                        show("Nothing to teach without a name.", Phase::Problem);
                        hide_later(4000);
                        after_teaching();
                    } else {
                        start_teach(text);
                    }
                } else if !text.is_empty() {
                    submit(Request::Text(text));
                }
            }
            LRESULT(0)
        }
        WM_COMMAND if (wparam.0 & 0xffff) as i32 == IDCANCEL.0 => {
            // SAFETY: our own window.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            no_lesson();
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: our own window.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            no_lesson();
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The worker: owns the bundled brain, runs one task at a time.
fn worker(rx: Receiver<Job>) {
    if let Err(e) = super::init() {
        log(&format!("init: {e}"));
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let mut brain: Option<crate::brain::Ensured> = None;
    log("worker: started");
    for job in rx {
        let (request, drive) = match job {
            Job::Restart => {
                if brain.as_ref().is_some_and(|b| b.started.is_some()) {
                    log("brain: restarting with the new settings");
                }
                brain = None; // dropping our brain stops it
                match ensure_brain(&exe, &mut brain) {
                    Ok(b) => {
                        log(&format!("brain: ready at {}", b.url));
                        tell_door(Entry::Settings);
                    }
                    Err(e) => log(&format!("brain: {e}")),
                }
                continue;
            }
            Job::Warm => {
                match ensure_brain(&exe, &mut brain) {
                    Ok(b) => {
                        log(&format!("brain: ready at {}", b.url));
                        // A waiting updater learns this version works.
                        super::update::mark_healthy(env!("CARGO_PKG_VERSION"));
                        start_count();
                    }
                    Err(e) => log(&format!("brain: {e}")),
                }
                continue;
            }
            Job::Run(request, drive) => (request, drive),
            Job::Live(provider, drive, voice) => {
                let result = match reach_brain(&exe, &mut brain, Arc::new(live_wanted)) {
                    Err(_) if !live_wanted() => Ok(()), // ended while the brain was waited for
                    reached => reached.and_then(|(url, brain)| run_live(&url, brain, provider, drive, voice)),
                };
                LIVE_ON.store(false, Ordering::SeqCst);
                if let Some(b) = brain.as_ref().and_then(|b| b.started.as_ref()) {
                    for t in b.take_timings() {
                        log(&format!("brain: {t}"));
                    }
                }
                if let Err(e) = &result {
                    log(&format!("error: {e}"));
                    if let Some(b) = brain.as_mut().and_then(|b| b.started.as_mut())
                        && let Some(why) = b.exited()
                    {
                        log(&why);
                        brain = None;
                    }
                }
                live_over(&result);
                continue;
            }
        };
        TAKEN_BACK.store(false, Ordering::SeqCst);
        RUNNING.store(true, Ordering::SeqCst);
        super::bar::state(|s| s.running = true);
        let wanted = Arc::new(|| !super::monitor::stop_waits());
        let result = reach_brain(&exe, &mut brain, wanted).and_then(|(url, brain)| {
            let a = app::args(&url, request, drive);
            let gate = Gate::new(consent::default_path(), false, Box::new(ask_consent));
            let confirmer = confirmer();
            let progress: Box<dyn FnMut(String)> = Box::new(|line: String| progress(&line));
            crate::run_on_desktop(
                &a,
                brain,
                gate,
                Some(confirmer),
                Some(progress),
                WRONG.swap(false, Ordering::SeqCst),
                |line| {
                    if line.starts_with("stopped:") {
                        RUN_STOPPED.store(true, Ordering::SeqCst); // Esc twice
                    }
                    log(&line)
                },
            )
        });
        RUNNING.store(false, Ordering::SeqCst);
        super::bar::state(|s| s.running = false);
        if matches!(&result, Err(e) if e.starts_with("task stopped")) {
            RUN_STOPPED.store(true, Ordering::SeqCst); // the person took over, or said stop
        }
        if let Err(e) = &result {
            log(&format!("error: {e}"));
            // A brain that died is started again on the next request.
            if let Some(b) = brain.as_mut().and_then(|b| b.started.as_mut())
                && let Some(why) = b.exited()
            {
                log(&why);
                brain = None;
            }
        }
        let phase = if result.is_ok() { Phase::Done } else { Phase::Problem };
        show(&app::finished_line(&result, drive), phase);
        if let Some(&main) = MAIN.get() {
            // SAFETY: posting to our own window.
            unsafe {
                let _ = PostMessageW(Some(HWND(main as _)), WM_DONE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Asks the person about a risky step, in plain words (win/ask.rs).
fn confirmer() -> windolive_client_core::session::Confirmer {
    Box::new(|r| {
        let front = super::probe::front_title();
        let (question, arabic) = match &r.question {
            Some(q) => (q.clone(), q.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c))),
            None => (
                tr(&format!("Windolive wants to: {}\n\nAllow this step?", r.summary)),
                i18n::arabic(),
            ),
        };
        log("dialog: a step needs the person's yes");
        // A moment longer than the brain waits, which then knows that nobody
        // answered instead of hearing a no.
        let most = Duration::from_secs_f64(r.countdown_s.clamp(5.0, 600.0)) + Duration::from_millis(500);
        let stop =
            || super::monitor::closing() || LIVE_STOP.load(Ordering::SeqCst) || TAKEN_BACK.load(Ordering::SeqCst);
        let yes = super::ask::ask(&question, &front, arabic, most, stop);
        log(&format!("dialog: answered {}", if yes { "yes" } else { "no" }));
        yes
    })
}

/// The brain is not waiting for the answer to the question on screen any
/// more (the user said "stop"): the question goes away, as a no.
static TAKEN_BACK: AtomicBool = AtomicBool::new(false);
/// A typed or spoken request runs (not a conversation, teaching or an update).
static RUNNING: AtomicBool = AtomicBool::new(false);
/// That run was stopped by the person: what waited for it is dropped.
static RUN_STOPPED: AtomicBool = AtomicBool::new(false);
/// Typed requests that wait for the run to end (`barlogic::Pending`).
static TYPED_NEXT: Mutex<barlogic::Pending> = Mutex::new(barlogic::Pending(std::collections::VecDeque::new()));

/// The microphone and the speaker of a Live conversation, on the voice
/// lane's own thread: no command and no dialog makes the voice wait.
struct DeskAudio {
    recorder: Recorder,
    player: Option<super::audio::Player>,
    cushion: app::Cushion,
    /// Takes the agent's voice out of the microphone's sound. None: it
    /// failed, and `gate` tells the two apart by loudness, as before 0.9.19.
    echo: Option<Echo>,
    levels: Levels,
    gate: app::MicGate,
}

impl DeskAudio {
    fn open() -> Result<DeskAudio, String> {
        // The microphone first: the person is talking already.
        let recorder = Recorder::start()?;
        Ok(DeskAudio {
            recorder,
            player: super::audio::Player::open().map_err(|e| log(&e)).ok(),
            cushion: app::Cushion::default(),
            echo: Some(Echo::new(Instant::now())),
            levels: Levels::default(),
            gate: app::MicGate::default(),
        })
    }

    /// The microphone's sound without the agent's voice; None when the echo
    /// canceller is out.
    fn without_echo(&mut self, pcm: &[u8], talking: bool, now: Instant) -> Option<Vec<u8>> {
        match self.echo.as_mut()?.hears(pcm, now) {
            Ok(clean) => {
                if talking {
                    self.levels.add(pcm, &clean);
                } else if let Some(line) = self.levels.line() {
                    log(&line);
                }
                Some(clean)
            }
            Err(e) => {
                log(&format!(
                    "microphone: {e}; while the agent talks only a loud voice is heard"
                ));
                self.echo = None;
                None
            }
        }
    }
}

impl windolive_client_core::lane::LiveAudio for DeskAudio {
    fn question(&mut self, waiting: bool) {
        TAKEN_BACK.store(!waiting, Ordering::SeqCst);
    }
    fn mic(&mut self) -> Vec<u8> {
        let now = Instant::now();
        // Silent was just turned on: what is still playing stops now.
        if STOP_VOICE.swap(false, Ordering::SeqCst) {
            self.flush();
        }
        let mut talking = false;
        if let Some(p) = &mut self.player {
            if let Some(pcm) = self.cushion.ready(p.playing(), now) {
                p.say(&pcm);
            }
            for given in p.keep_on() {
                if let Some(echo) = &mut self.echo {
                    echo.plays(&given.pcm, given.afresh, now);
                }
            }
            talking = self.cushion.holds() || p.playing();
        }
        super::bar::talking(talking);
        let pcm = self.recorder.drain();
        if self.recorder.silent_too_long() {
            show(app::MIC_SILENT, Phase::Problem);
        }
        // Also while muted: the canceller stays in step with the speaker.
        let clean = self.without_echo(&pcm, talking, now);
        if MUTED.load(Ordering::SeqCst) {
            // Muted on the bar: the live model hears silence, not nothing,
            // so its stream keeps its timing.
            return vec![0u8; pcm.len()];
        }
        let deaf = super::ask::just_opened(Duration::from_millis(1500));
        if let Some(clean) = clean {
            // Everything is sent, and the live model hears for itself when
            // the person breaks in. Windows' ding for our own question is not
            // the person: silence instead.
            return if talking && deaf { vec![0u8; clean.len()] } else { clean };
        }
        let heard = self.gate.chunk(pcm, talking, deaf, now);
        if !talking && let Some(line) = self.gate.unsent_line() {
            log(&line);
        }
        if heard.barge_in {
            self.flush();
        }
        heard.send
    }

    fn play(&mut self, pcm: &[u8]) {
        // Silent: the answer is still on the bar, as text.
        if SILENT.load(Ordering::SeqCst) {
            return;
        }
        if let Some(p) = &mut self.player {
            let playing = p.playing();
            if let Some(pcm) = self.cushion.push(pcm, playing, Instant::now()) {
                p.say(&pcm);
            }
        }
    }

    fn flush(&mut self) {
        self.cushion.clear();
        if let Some(p) = &mut self.player {
            p.flush();
        }
    }
}

/// One Live conversation on the worker thread: the microphone (open since
/// the shortcut) streams to the brain's live model, its voice plays on the speakers, the bar shows
/// the conversation, and real control follows the Settings choice.
fn run_live(
    url: &str,
    brain: crate::Reached,
    provider: Option<String>,
    drive: bool,
    voice: Voice,
) -> Result<(), String> {
    let mut a = app::args(url, Request::Text(String::new()), drive);
    a.text = None;
    let gate = Gate::new(consent::default_path(), false, Box::new(ask_consent));
    let hotkey = hotkey_label().to_string();
    let progress: Box<dyn FnMut(String)> = Box::new(move |line: String| {
        if line == "live: on" {
            log(&line);
            show(&app::live_bar(&hotkey, drive), Phase::Listening);
        } else {
            progress(&line);
        }
    });
    let live = windolive_client_core::runner::LiveHooks {
        provider,
        speak: true,
        voice,
        keep_going: Box::new(live_wanted),
        typed: Box::new(|| TYPED.lock().ok()?.pop_front()),
    };
    crate::live_on_desktop(&a, brain, gate, Some(confirmer()), Some(progress), live, |line| {
        log(&line)
    })
}

/// What a brain this user's Windolive starts goes by, the app's and the
/// command line's alike: the keys saved in Settings, the speech-to-text and
/// checker they allow, the "careful" safety setting, the proxy set in
/// Windows and the planner model picked in Settings. `log` gets each choice.
pub fn brain_env(log: &dyn Fn(&str)) -> Vec<(String, String)> {
    let keys = store::load_keys();
    let all = app::merged(&keys, &env);
    let mut extra = keys.env_pairs();
    if let Some((spec, company)) = app::speech_service(&all) {
        log(&format!("push to talk uses {company} speech-to-text ({spec})"));
        extra.push((app::STT_ENV.to_string(), spec));
    }
    let saved = load_settings();
    let (name, value) = app::ask_unknown_focus(&saved);
    extra.push((name.to_string(), value.to_string()));
    for (name, value) in app::live_style(&saved, &all) {
        log(&format!("live voice: {name}={value}"));
        extra.push((name, value));
    }
    if let Some(spec) = app::verifier(&all) {
        log(&format!("live checker: {spec}"));
        extra.push(("WINDOLIVE_VERIFIER".to_string(), spec.to_string()));
    }
    // A proxy set in Windows (offices, some ISPs) works for the brain too,
    // unless the person set proxy variables themselves.
    if env("HTTPS_PROXY").is_none()
        && env("HTTP_PROXY").is_none()
        && let Some(server) = store::system_proxy()
    {
        log("network: using the proxy set in Windows");
        extra.extend(app::proxy_env(&server));
    }
    if let Some(spec) = app::planner(load_settings().model.as_deref(), &all) {
        log(&format!("planner: {spec}"));
        if let Some(backups) = app::planner_fallbacks(&spec) {
            extra.push(("WINDOLIVE_PROVIDER_FALLBACKS".to_string(), backups));
        }
        extra.push(("WINDOLIVE_PROVIDER".to_string(), spec));
    }
    extra
}

fn ensure_brain<'a>(
    exe: &std::path::Path,
    brain: &'a mut Option<crate::brain::Ensured>,
) -> Result<&'a crate::brain::Ensured, String> {
    if brain.is_none() {
        *brain = Some(start_brain(exe)?);
    }
    Ok(brain.as_ref().expect("set above"))
}

fn start_brain(exe: &std::path::Path) -> Result<crate::brain::Ensured, String> {
    let extra = brain_env(&|line| log(line));
    if BUSY.load(Ordering::SeqCst) {
        show(
            "Starting the Windolive brain (the first start can take a minute)…",
            Phase::Thinking,
        );
    }
    let ensured = crate::brain::ensure_for_app(app::brain_url(), exe, crate::brain::START_WAIT, &extra)?;
    BRAIN_PID.store(ensured.started.as_ref().map_or(0, |b| b.pid()), Ordering::SeqCst);
    if let Some(b) = &ensured.started {
        for note in b.notes() {
            log(&format!("brain: {note}"));
        }
    }
    Ok(ensured)
}

/// The brain with a connection to it, for one request or conversation: a
/// brain of ours that does not answer is started again, once. Its address,
/// and what the run needs of it.
fn reach_brain(
    exe: &std::path::Path,
    brain: &mut Option<crate::brain::Ensured>,
    wanted: Wanted,
) -> Result<(String, crate::Reached), String> {
    let (ensured, link) = crate::brain::answering(
        brain,
        &mut || start_brain(exe),
        &mut |url| windolive_client_core::runner::reach(url, wanted.clone()),
        &log,
    )?;
    let reached = crate::Reached {
        owner_token: ensured.owner_token.clone(),
        link: Some(link),
        wanted: wanted.clone(),
    };
    Ok((ensured.url.clone(), reached))
}

/// The consent question as a dialog. Answers "y" or "n" as the terminal would.
fn ask_consent(question: &str) -> Option<String> {
    let question = question.split(" Press Enter").next().unwrap_or(question);
    let text = format!(
        "{question}\n\nWindows draws a yellow border around what is shared. Press Esc twice at any time to stop.\n\nAllow?"
    );
    Some(if yes(&text, MB_ICONQUESTION) { "y" } else { "n" }.into())
}

/// The microphone, PCM16 mono at the brain's rate, through the wave mapper
/// (Windows converts from the device's own format). Polled by the UI timer.
struct Recorder {
    handle: HWAVEIN,
    /// Buffers in the order Windows fills them.
    queue: VecDeque<(Box<WAVEHDR>, Vec<u8>)>,
    pcm: Vec<u8>,
    started: Instant,
    /// Space went up: speech is over, the send waits for Ctrl and Alt.
    space_up: bool,
    /// Any sample that was not exactly zero (a real mic always hisses).
    heard: bool,
    /// The "only silence" message was shown once.
    warned: bool,
    /// Started by a quick tap: records until the shortcut is pressed again.
    tap: bool,
    /// The shortcut was pressed again.
    tap_done: bool,
}

/// Keys up sooner than this after the press: a tap, not a hold.
const TAP: Duration = Duration::from_millis(450);

/// 3 s: nothing said is lost while the speaker opens after the microphone.
const BUFFERS: usize = 30;
const BUFFER_BYTES: usize = 4800; // 100 ms

impl Recorder {
    fn start() -> Result<Recorder, String> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: app::SAMPLE_RATE,
            nAvgBytesPerSec: app::SAMPLE_RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        if store::mic_blocked() {
            log("microphone: blocked by Windows privacy settings");
            open_mic_settings();
            return Err(app::MIC_BLOCKED.into());
        }
        let mut handle = HWAVEIN::default();
        // SAFETY: `format` and `handle` live for the call.
        let r = unsafe { waveInOpen(Some(&mut handle), WAVE_MAPPER, &format, None, None, CALLBACK_NULL) };
        if r != 0 {
            log(&format!("microphone: waveInOpen failed with {r}"));
            return Err(app::mic_open_error(r));
        }
        let mut rec = Recorder {
            handle,
            queue: VecDeque::new(),
            pcm: Vec::new(),
            space_up: false,
            started: Instant::now(),
            heard: false,
            warned: false,
            tap: false,
            tap_done: false,
        };
        for _ in 0..BUFFERS {
            let mut data = vec![0u8; BUFFER_BYTES];
            let mut header = Box::new(WAVEHDR {
                lpData: PSTR(data.as_mut_ptr()),
                dwBufferLength: BUFFER_BYTES as u32,
                ..Default::default()
            });
            // SAFETY: the header and its data are boxed/heap and live in
            // `queue` until `finish` unprepares them.
            unsafe {
                let size = size_of::<WAVEHDR>() as u32;
                if waveInPrepareHeader(handle, &mut *header, size) != 0
                    || waveInAddBuffer(handle, &mut *header, size) != 0
                {
                    return Err("The microphone did not start.".into());
                }
            }
            rec.queue.push_back((header, data));
        }
        // SAFETY: an open device with buffers queued.
        if unsafe { waveInStart(handle) } != 0 {
            return Err("The microphone did not start.".into());
        }
        Ok(rec)
    }

    /// True once, when two seconds of recording held only exact zeros:
    /// Windows hands the app a muted microphone.
    fn silent_too_long(&mut self) -> bool {
        if self.heard || self.warned || self.started.elapsed() < Duration::from_secs(2) {
            return false;
        }
        self.warned = true;
        log("microphone: only digital silence for 2 s");
        open_mic_settings();
        true
    }

    /// Take the filled buffers, in order, and give them back to Windows.
    fn poll(&mut self) {
        self.take(true);
    }

    /// What was heard since the last call (Live streams it).
    fn drain(&mut self) -> Vec<u8> {
        self.poll();
        std::mem::take(&mut self.pcm)
    }

    fn take(&mut self, requeue: bool) {
        for _ in 0..self.queue.len() {
            let done = self.queue.front().is_some_and(|(h, _)| h.dwFlags & WHDR_DONE != 0);
            if !done {
                break;
            }
            let (mut header, data) = self.queue.pop_front().expect("checked");
            let got = &data[..header.dwBytesRecorded as usize];
            if !self.heard && !app::digital_silence(got) && !got.is_empty() {
                self.heard = true;
            }
            self.pcm.extend_from_slice(got);
            header.dwFlags &= !WHDR_DONE;
            header.dwBytesRecorded = 0;
            if requeue {
                // SAFETY: a prepared header of this device.
                unsafe {
                    waveInAddBuffer(self.handle, &mut *header, size_of::<WAVEHDR>() as u32);
                }
            }
            self.queue.push_back((header, data));
        }
    }

    /// Stops recording and keeps what was heard. Safe to call again.
    fn stop_capture(&mut self) {
        // SAFETY: stops the device; reset returns every queued buffer as done.
        unsafe {
            waveInStop(self.handle);
            waveInReset(self.handle);
        }
        self.take(false);
    }

    fn finish(mut self) -> Vec<u8> {
        self.stop_capture();
        std::mem::take(&mut self.pcm)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // SAFETY: the device is stopped and reset before its buffers go.
        unsafe {
            waveInReset(self.handle);
            for (header, _) in self.queue.iter_mut() {
                waveInUnprepareHeader(self.handle, &mut **header, size_of::<WAVEHDR>() as u32);
            }
            waveInClose(self.handle);
        }
    }
}

/// When the only key has no speech of its own (Claude, OpenRouter), make
/// sure the on-device Whisper model is there, downloading it once in the
/// background (about 250 MB) with progress on the bar when `loud`.
fn prepare_speech(loud: bool) {
    use std::sync::atomic::Ordering::SeqCst;
    let keys = store::load_keys();
    if !app::local_speech(&app::merged(&keys, &env)) {
        return;
    }
    if SPEECH.compare_exchange(0, 1, SeqCst, SeqCst).is_err() && SPEECH.compare_exchange(3, 1, SeqCst, SeqCst).is_err()
    {
        return; // ready, or already downloading
    }
    std::thread::spawn(move || {
        let ok = speech_model(loud);
        SPEECH.store(if ok { 2 } else { 3 }, SeqCst);
    });
}

/// Runs the brain's `speech-model status`, then `install` if needed. True
/// when the model is ready.
fn speech_model(loud: bool) -> bool {
    use std::io::BufRead as _;
    use std::os::windows::process::CommandExt;
    let Some(python) = std::env::current_exe()
        .ok()
        .and_then(|e| crate::brain::bundled_python(&e))
    else {
        log("speech: the brain is not installed next to the app");
        return false;
    };
    let run = |action: &str| {
        let mut cmd = std::process::Command::new(&python);
        cmd.args([
            "-I",
            "-B",
            "-m",
            "windolive.cli",
            "speech-model",
            action,
            app::LOCAL_STT,
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .creation_flags(0x0800_0000); // no console window
        cmd.spawn()
    };
    let status = match run("status").and_then(|c| c.wait_with_output()) {
        Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
        Err(e) => {
            log(&format!("speech: status failed: {e}"));
            return false;
        }
    };
    if status.lines().any(|l| l.trim() == format!("{} ready", app::LOCAL_STT)) {
        log("speech: on-device model ready");
        return true;
    }
    if !status.lines().any(|l| l.starts_with(app::LOCAL_STT)) {
        log(&format!("speech: on-device speech unavailable: {}", status.trim()));
        return false;
    }
    log("speech: downloading the on-device model");
    if loud {
        show(app::SPEECH_DOWNLOADING, Phase::Thinking);
    }
    let mut child = match run("install") {
        Ok(c) => c,
        Err(e) => {
            log(&format!("speech: install failed to start: {e}"));
            return false;
        }
    };
    let mut done = false;
    if let Some(out) = child.stdout.take() {
        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            let line = line.trim().to_string();
            if let Some(p) = line.strip_prefix("progress ").and_then(|p| p.parse::<f32>().ok()) {
                let pct = (p * 100.0).clamp(0.0, 100.0) as u8;
                if pct / 10 != SPEECH_PCT.swap(pct, std::sync::atomic::Ordering::SeqCst) / 10 && loud {
                    show(&format!("{} {pct}%", app::SPEECH_DOWNLOADING), Phase::Thinking);
                }
            } else if line == "ready" {
                done = true;
            } else if let Some(why) = line.strip_prefix("error ") {
                log(&format!("speech: download failed: {why}"));
            }
        }
    }
    let _ = child.wait();
    log(if done {
        "speech: on-device model ready"
    } else {
        "speech: download did not finish"
    });
    if loud {
        if done {
            show(app::SPEECH_READY, Phase::Done);
        } else {
            show(app::SPEECH_FAILED, Phase::Problem);
        }
        hide_later_any(8000);
    }
    done
}

/// Windows' microphone privacy page, where "Let desktop apps access your
/// microphone" lives.
fn open_mic_settings() {
    // SAFETY: a constant URI; ShellExecute copies it.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:privacy-microphone"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Windows shows its menus in Arabic.
fn windows_arabic() -> bool {
    // SAFETY: no arguments.
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    id & 0x3ff == 0x01
}

fn apply_language(settings: &Settings) {
    let on = i18n::wants_arabic(settings.lang.as_deref(), windows_arabic());
    i18n::set_arabic(on);
    log(&format!("language: {}", if on { "Arabic" } else { "English" }));
}

fn selected(combo: HWND) -> Option<usize> {
    // SAFETY: our own combo box.
    let i = unsafe { SendMessageW(combo, CB_GETCURSEL, None, None) }.0;
    (i >= 0).then_some(i as usize)
}

fn select(combo: HWND, i: usize) {
    // SAFETY: our own combo box.
    unsafe {
        SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(i)), None);
    }
}

fn set_text(hwnd: HWND, text: &str) {
    let text = wide(&tr(text));
    // SAFETY: our own control; `text` lives for the call.
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(text.as_ptr()));
    }
}

/// The provider's models in the model box, `chosen` selected when it is one.
fn fill(combo: HWND, items: impl IntoIterator<Item = String>) {
    // SAFETY: our own combo box; strings live for each call.
    unsafe {
        SendMessageW(combo, CB_RESETCONTENT, None, None);
        for item in items {
            let item = wide(&item);
            SendMessageW(combo, CB_ADDSTRING, None, Some(LPARAM(item.as_ptr() as isize)));
        }
    }
}

fn fill_models(s: &SettingsUi, provider: &app::Provider, chosen: Option<&str>) {
    fill(s.model, provider.models.iter().map(|(_, name)| tr(name)));
    let at = provider
        .models
        .iter()
        .position(|(spec, _)| Some(*spec) == chosen)
        .unwrap_or(0);
    select(s.model, at);
    model_changed(s);
}

/// The note under the model box, for the model picked in it.
fn model_changed(s: &SettingsUi) {
    let spec = selected(s.provider)
        .and_then(|i| app::PROVIDERS.get(i))
        .and_then(|p| selected(s.model).and_then(|m| p.models.get(m)))
        .map(|(spec, _)| *spec);
    set_text(s.model_note, spec.map(app::model_note).unwrap_or_default());
}

/// The key status and models for the company picked in the box.
fn provider_changed(s: &SettingsUi, chosen_model: Option<&str>) {
    let Some(p) = selected(s.provider).and_then(|i| app::PROVIDERS.get(i)) else {
        return;
    };
    let keys = store::load_keys();
    set_text(s.status, &app::key_status(p, &keys, &env));
    set_text(s.key, "");
    fill_models(s, p, chosen_model);
}

/// The voices the saved keys allow, the saved one picked.
fn fill_voices(s: &SettingsUi, chosen: Option<&str>) {
    let voices = with_env(|e| app::voices(e));
    // SAFETY: our own control.
    unsafe {
        let _ = EnableWindow(s.voice, !voices.is_empty());
    }
    if voices.is_empty() {
        fill(s.voice, [tr("Default voice")]);
        select(s.voice, 0);
        set_text(s.voice_note, app::NO_VOICE_CHOICE);
        return;
    }
    fill(s.voice, voices.iter().map(|(_, label)| tr(label)));
    let at = voices.iter().position(|(id, _)| Some(*id) == chosen).unwrap_or(0);
    select(s.voice, at);
    set_text(s.voice_note, app::VOICE_NOTE);
}

fn show_settings() {
    let settings = load_settings();
    let keys = store::load_keys();
    let hotkey = hotkey_label();
    UI.with(|ui| {
        let ui = ui.borrow();
        let Some(ui) = ui.as_ref() else { return };
        let s = &ui.settings;
        // The company of the chosen model, else the first with a key, else Gemini.
        let all = app::merged(&keys, &env);
        let has = |p: &app::Provider| all(p.env).is_some_and(|v| !v.trim().is_empty());
        let at = settings
            .model
            .as_deref()
            .and_then(|m| {
                app::PROVIDERS
                    .iter()
                    .position(|p| p.models.iter().any(|(s, _)| *s == m))
            })
            .or_else(|| app::PROVIDERS.iter().position(has))
            .unwrap_or(0);
        select(s.provider, at);
        provider_changed(s, settings.model.as_deref());
        // Unanswered: off, so nothing is clicked until the person ticks it.
        look::check(s.drive, settings.drive == Some(true));
        // First time: on (people expect the app back after a restart).
        look::check(s.login, !settings.welcomed || store::starts_with_windows());
        let hk = app::HOTKEYS.iter().position(|h| h.label == hotkey).unwrap_or(0);
        select(s.hotkey, hk);
        // Live unless push to talk was chosen (Live needs its key, said on Save).
        select(s.talk, usize::from(settings.talk.as_deref() == Some("hold")));
        fill_voices(s, settings.voice.as_deref());
        let speed = settings.speed.as_deref().unwrap_or("normal");
        select(s.speed, app::SPEEDS.iter().position(|(v, _)| *v == speed).unwrap_or(1));
        look::check(s.careful, settings.careful);
        look::check(s.pointer, !settings.plain_pointer);
        look::check(s.silent, settings.silent);
        look::check(s.mic, !store::mic_blocked());
        // Unanswered: off, so nothing is sent before a yes.
        look::check(s.count, settings.count == Some(true));
        let lang = settings.lang.as_deref().unwrap_or("auto");
        select(
            s.lang,
            i18n::LANGUAGES.iter().position(|(v, _)| *v == lang).unwrap_or(0),
        );
        // No key yet: the AI section first, with the cursor in the key box.
        let no_key = !with_env(|e| app::model_ready(e));
        if no_key {
            look::show_page(0);
        }
        // SAFETY: windows of this thread.
        unsafe {
            let _ = ShowWindow(s.window, SW_SHOW);
            // Started from the Start menu, Windows may leave it behind the
            // window that was in front.
            let _ = super::window::switch_to(s.window);
            if look::current_page() == 0 {
                let _ = SetFocus(Some(s.key));
            }
        }
    });
}

fn checked(hwnd: HWND) -> bool {
    look::checked(hwnd)
}

fn window_text(hwnd: HWND) -> String {
    let mut buf = vec![0u16; 4096];
    // SAFETY: our own control; `buf` lives for the call.
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// Save: keep what was chosen, start the brain again when the key or the
/// model changed, and say how to start.
fn save_settings() {
    let Some(path) = settings_path() else { return };
    let mut settings = Settings::load(&path);
    let (provider, pasted, model, drive, hotkey, login, talk, careful, main, mic, lang, count) = UI.with(|ui| {
        let ui = ui.borrow();
        let ui = ui.as_ref().expect("settings belong to the app");
        let s = &ui.settings;
        (
            selected(s.provider).and_then(|i| app::PROVIDERS.get(i)).copied(),
            window_text(s.key),
            selected(s.model),
            checked(s.drive),
            selected(s.hotkey).and_then(|i| app::HOTKEYS.get(i)).copied(),
            checked(s.login),
            selected(s.talk)
                .and_then(|i| app::TALK_CHOICES.get(i))
                .map(|(id, _)| id.to_string()),
            checked(s.careful),
            ui.main,
            checked(s.mic),
            selected(s.lang)
                .and_then(|i| i18n::LANGUAGES.get(i))
                .map(|(v, _)| v.to_string()),
            checked(s.count),
        )
    });
    // Windolive's voice: the voice and speed picked, and the pointer ring.
    let (voice, speed, ring, silent) = UI.with(|ui| {
        let ui = ui.borrow();
        let ui = ui.as_ref().expect("settings belong to the app");
        let s = &ui.settings;
        let voices = with_env(|e| app::voices(e));
        let voice = if voices.is_empty() {
            settings.voice.clone() // nothing to pick from: keep what was saved
        } else {
            selected(s.voice)
                .and_then(|i| voices.get(i))
                .map(|(id, _)| id.to_string())
                .filter(|id| !id.is_empty())
        };
        (
            voice,
            selected(s.speed)
                .and_then(|i| app::SPEEDS.get(i))
                .map(|(id, _)| id.to_string()),
            checked(s.pointer),
            checked(s.silent),
        )
    });
    let mut restart = false;
    if voice != settings.voice || speed != settings.speed {
        restart = true; // the brain reads them at start
        settings.voice = voice;
        settings.speed = speed;
    }
    settings.plain_pointer = !ring;
    super::bar::ring_wanted(ring);
    settings.silent = silent;
    set_silent(silent);
    if let Some(p) = provider {
        if !pasted.trim().is_empty() {
            let mut keys = store::load_keys();
            if let Some(warning) = app::key_mismatch(&p, &pasted)
                && !yes(&format!("{warning}\n\nSave it anyway?"), MB_ICONWARNING)
            {
                return;
            }
            if !keys.set(p.env, &pasted) {
                message(
                    &format!(
                        "That does not look like a {} key. Copy the whole key (a long line of letters and \
numbers, no spaces) and paste it again.",
                        p.name
                    ),
                    MB_ICONWARNING,
                );
                return;
            }
            if let Err(e) = store::save_keys(&keys) {
                message(&e, MB_ICONERROR);
                return;
            }
            log(&format!("settings: a {} key was saved", p.name));
            restart = true;
        }
        let spec = model.and_then(|i| p.models.get(i)).map(|(s, _)| s.to_string());
        if spec != settings.model {
            restart = true;
            settings.model = spec;
        }
    }
    settings.drive = Some(drive);
    settings.welcomed = true;
    // Saving answers the count's question, either way.
    let count_changed = settings.count != Some(count);
    settings.count = Some(count);
    let mut mic_note = None;
    if mic && store::mic_blocked() {
        match store::allow_mic() {
            Ok(()) => {
                log("settings: microphone turned on");
                mic_note = Some("The microphone is on.");
            }
            Err(e) => {
                log(&format!("settings: {e}"));
                open_mic_settings();
                mic_note = Some(if super::package::packaged() {
                    "Windows has the microphone turned off for Windolive. Turn it on in the Settings page that just opened."
                } else {
                    "Windows still blocks the microphone for the whole PC. Turn it on in the Settings page that just opened."
                });
            }
        }
    }
    // "auto" and nothing saved are the same choice; the window is made again
    // only when the language it shows really changes.
    let was_arabic = i18n::arabic();
    if let Some(l) = lang.filter(|l| Some(l.as_str()) != settings.lang.as_deref().or(Some("auto"))) {
        settings.lang = Some(l);
        apply_language(&settings);
    }
    let lang_changed = i18n::arabic() != was_arabic;
    if talk.is_some() {
        settings.talk = talk;
    }
    if careful != settings.careful {
        settings.careful = careful;
        restart = true; // the brain reads it at start
    }
    let exe = std::env::current_exe().unwrap_or_default();
    match store::set_starts_with_windows(login, &exe) {
        Ok(()) => log(&format!(
            "settings: start with Windows is {}",
            if login { "on" } else { "off" }
        )),
        Err(e) => log(&format!("settings: {e}")),
    }
    if let Some(h) = hotkey
        && settings.hotkey.as_deref() != Some(h.label)
    {
        settings.hotkey = Some(h.label.to_string());
        // SAFETY: our own hotkey.
        unsafe {
            let _ = UnregisterHotKey(Some(main), HOTKEY_ID);
        }
        let used = register_hotkey(main, Some(h.label));
        set_hotkey_label(used);
        UI.with(|ui| {
            if let Some(ui) = ui.borrow_mut().as_mut() {
                ui.hotkey = used;
            }
        });
        tray(NIM_MODIFY, false);
        if used.map(|u| u.label) != Some(h.label) {
            message(
                &format!(
                    "{} is taken by another program. Windolive uses {} instead.",
                    h.label,
                    used.map_or("no shortcut (click the icon to type)", |u| u.label)
                ),
                MB_ICONWARNING,
            );
        }
    }
    if let Err(e) = settings.save(&path) {
        message(&e, MB_ICONERROR);
        return;
    }
    if count_changed {
        apply_count(count);
    }
    UI.with(|ui| {
        if let Some(ui) = ui.borrow().as_ref() {
            // SAFETY: our own window.
            unsafe {
                let _ = ShowWindow(ui.settings.window, SW_HIDE);
            }
            if restart {
                let _ = ui.jobs.send(Job::Restart);
            }
        }
    });
    if !with_env(|e| app::model_ready(e)) {
        show(
            "Saved. Windolive still needs a key: open Settings from its icon.",
            Phase::Problem,
        );
    } else {
        let label = hotkey_label();
        let live = with_env(|e| app::talk(&settings, e));
        let how = if label.is_empty() {
            "Saved. Click the Windolive icon next to the clock and type a request.".to_string()
        } else if matches!(live, app::Talk::Live(_)) {
            format!("Saved. Press {label} once and talk to me. Press it again to end.")
        } else if !with_env(|e| app::voice_ready(e)) {
            // A Claude or OpenRouter key alone: the work runs, the voice
            // does not. Say so plainly, with what to do, so it never reads
            // as an error (a customer took the old line for one).
            format!("Saved. {}", app::NO_VOICE_YET)
        } else if settings.talk.as_deref() != Some("hold") {
            format!("Saved. Press {label}, talk, then press it again. {}", app::NO_LIVE)
        } else {
            format!("Saved. Hold {label}, say what you want done, then let go.")
        };
        let how = match mic_note {
            Some(note) => format!("{how} {note}"),
            None => how,
        };
        show(&how, Phase::Done);
    }
    if lang_changed {
        // After this click is handled: the window is replaced, not edited.
        // SAFETY: posting to our own window.
        unsafe {
            let _ = PostMessageW(Some(main), WM_REBUILD_SETTINGS, WPARAM(0), LPARAM(0));
        }
    }
    // In the background and silently: a bar line only if the person talks
    // before it is ready.
    prepare_speech(false);
    hide_later(9000);
}

/// The Settings window again, in the language just chosen (its words are
/// set when it is made).
fn rebuild_settings() {
    // SAFETY: our own module handle.
    let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let page = look::current_page();
    // Made outside the borrow: making it sends messages to its window proc.
    let new = match look::create(module.into(), &version_label()) {
        Ok(new) => new,
        Err(e) => return log(&e),
    };
    let old = UI.with(|ui| {
        ui.borrow_mut()
            .as_mut()
            .map(|u| std::mem::replace(&mut u.settings, new))
    });
    if let Some(old) = old {
        // SAFETY: our own window, replaced above.
        unsafe {
            let _ = DestroyWindow(old.window);
        }
    }
    look::show_page(page);
    super::cmdlog::relabel();
    super::lessons::relabel();
    tray(NIM_MODIFY, false);
}

extern "system" fn settings_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    guarded("settings_proc", hwnd, msg, wparam, lparam, settings_proc_inner)
}

fn settings_proc_inner(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if let Some(r) = look::handle(hwnd, msg, wparam, lparam) {
        return r;
    }
    let id = (wparam.0 & 0xffff) as i32;
    let code = ((wparam.0 >> 16) & 0xffff) as u32;
    match msg {
        WM_COMMAND if look::is_echo(wparam) => LRESULT(0),
        WM_COMMAND if id == ID_S_MODEL && code == CBN_SELCHANGE => {
            UI.with(|ui| {
                if let Some(ui) = ui.borrow().as_ref() {
                    model_changed(&ui.settings);
                }
            });
            LRESULT(0)
        }
        WM_COMMAND if id == ID_S_TOUR => {
            super::tour::open(hotkey_label(), true);
            LRESULT(0)
        }
        WM_COMMAND if id == ID_S_CMDLOG => {
            open_command_log();
            LRESULT(0)
        }
        WM_COMMAND if id == ID_S_MEMORY => {
            open_memory();
            LRESULT(0)
        }
        WM_COMMAND if id == ID_S_PROBLEMS => {
            open_problems();
            LRESULT(0)
        }
        WM_COMMAND if id == ID_S_UPDATE => {
            check_updates_now();
            LRESULT(0)
        }
        WM_COMMAND if id == IDOK.0 => {
            save_settings();
            LRESULT(0)
        }
        WM_COMMAND if id == ID_S_PROVIDER && code == CBN_SELCHANGE => {
            let chosen = load_settings().model;
            UI.with(|ui| {
                if let Some(ui) = ui.borrow().as_ref() {
                    provider_changed(&ui.settings, chosen.as_deref());
                }
            });
            LRESULT(0)
        }
        WM_COMMAND if id == ID_S_GETKEY => {
            let url = UI.with(|ui| {
                let ui = ui.borrow();
                let ui = ui.as_ref()?;
                selected(ui.settings.provider)
                    .and_then(|i| app::PROVIDERS.get(i))
                    .map(|p| p.url)
            });
            if let Some(url) = url {
                let url = wide(url);
                // SAFETY: strings live for the call.
                unsafe {
                    ShellExecuteW(None, w!("open"), PCWSTR(url.as_ptr()), None, None, SW_SHOWNORMAL);
                }
            }
            LRESULT(0)
        }
        WM_COMMAND if id == IDCANCEL.0 => {
            // SAFETY: our own window.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: our own window.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The command log window, with what this session did so far.
/// The main (hidden) window.
fn main_window() -> HWND {
    HWND(MAIN.get().copied().unwrap_or(0) as _)
}

/// WINDOLIVE_APP_SHOTS: pictures of every new window, as shown on this
/// screen, into `dir`: Settings' sections, the control bar in each state,
/// the welcome tour and the command log, in Arabic, then Settings in
/// English. Each failure is logged and the rest still taken.
fn take_shots(dir: &std::path::Path) {
    use super::shots::{grab, pump, rect_of};
    // SAFETY: WIC needs COM on this thread; already on is fine.
    unsafe {
        let _ =
            windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    let _ = std::fs::create_dir_all(dir);
    let shot = |hwnd: Option<HWND>, margin: i32, name: &str| {
        let Some(h) = hwnd else {
            return log(&format!("shots: no window for {name}"));
        };
        pump(700);
        match grab(rect_of(h, margin), &dir.join(format!("{name}.png"))) {
            Ok(()) => log(&format!("shots: {name}.png")),
            Err(e) => log(&e),
        }
    };
    let settings_window = || UI.with(|ui| ui.borrow().as_ref().map(|u| u.settings.window));
    let hide = |h: Option<HWND>| {
        if let Some(h) = h {
            // SAFETY: our own window.
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    };
    for (lang, pages) in [(true, &[0usize, 1, 2, 3, 4, 5][..]), (false, &[0, 3][..])] {
        i18n::set_arabic(lang);
        rebuild_settings();
        show_settings();
        let tag = if lang { "ar" } else { "en" };
        for &p in pages {
            look::show_page(p);
            shot(settings_window(), 0, &format!("settings-{tag}-{p}"));
        }
        hide(settings_window());
        if !lang {
            break;
        }
        // The control bar in each state. A few samples for the log first.
        for line in [
            "you: افتح المفكرة واكتب مرحبا",
            "task: Open Notepad and type hello",
            "step 1: open notepad (done)",
            "step 2: type مرحبا (done)",
            "say: كتبت مرحبا في المفكرة.",
        ] {
            remember(line);
        }
        let bar = super::bar::window;
        super::bar::state(|s| {
            *s = barlogic::State {
                live: true,
                ..Default::default()
            }
        });
        show(
            "Live: I'm listening. Talk to me. (Ctrl+Space or Esc twice to end)",
            Phase::Listening,
        );
        shot(bar(), 16, "bar-listening");
        super::bar::state(|s| s.busy = true);
        show("افتح المفكرة واكتب مرحبا", Phase::Thinking);
        shot(bar(), 16, "bar-thinking");
        // The ring follows the pointer while Windolive works.
        // SAFETY: moves the pointer of this test desktop.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetCursorPos(420, 300);
        }
        show("Typing: مرحبا", Phase::Acting);
        shot(bar(), 16, "bar-working");
        // Two more requests wait their turn.
        super::bar::next(&barlogic::next_line(2, "افتح الوورد", true));
        shot(bar(), 16, "bar-next");
        super::bar::next("");
        super::bar::state(|s| {
            *s = barlogic::State {
                teaching: true,
                ..Default::default()
            }
        });
        let mut watch = super::teach::Watch {
            steps: 3,
            last: Some("type \"مرحبا\"".into()),
            paused: false,
        };
        teach_shows(&watch);
        shot(bar(), 16, "bar-teaching");
        watch.paused = true;
        teach_shows(&watch);
        shot(bar(), 16, "bar-teaching-paused");
        super::bar::state(|s| {
            *s = barlogic::State {
                live: true,
                busy: true,
                ..Default::default()
            }
        });
        show("Typing: مرحبا", Phase::Acting);
        let around = windows::Win32::Foundation::RECT {
            left: 420 - 70,
            top: 300 - 70,
            right: 420 + 70,
            bottom: 300 + 70,
        };
        pump(300);
        if let Err(e) = grab(around, &dir.join("pointer-ring.png")) {
            log(&e);
        }
        super::bar::state(|s| s.muted = true);
        show(
            "Microphone muted. Windolive does not hear you until you unmute it.",
            Phase::Idle,
        );
        shot(bar(), 16, "bar-muted");
        super::bar::state(|s| {
            s.muted = false;
            s.silent = true;
        });
        show("Working silently: answers appear here as text.", Phase::Listening);
        shot(bar(), 16, "bar-silent");
        super::bar::state(|s| *s = barlogic::State::default());
        show("كتبت مرحبا في المفكرة.", Phase::Done);
        shot(bar(), 16, "bar-done");
        show(
            "The model chosen in Settings is not available. Pick another one in Settings.",
            Phase::Problem,
        );
        shot(bar(), 16, "bar-problem");
        super::bar::hide();
        // What it draws when asked "where?", and the numbers on controls.
        {
            use windolive_client_core::marks::Mark;
            super::marks::show(&[
                Mark::Outline {
                    rect: [420.0, 260.0, 160.0, 44.0],
                    label: "اضغط هنا عشان تحفظ".into(),
                },
                Mark::Arrow {
                    x1: 250.0,
                    y1: 420.0,
                    x2: 412.0,
                    y2: 300.0,
                },
                Mark::Circle {
                    x: 700.0,
                    y: 380.0,
                    r: 45.0,
                },
            ]);
            shot(super::marks::window(), 0, "marks-where");
            super::marks::show(&[]);
            let numbers: Vec<Mark> = (0..24u32)
                .map(|i| Mark::Number {
                    n: i + 1,
                    rect: [
                        300.0 + 60.0 * f64::from(i % 8),
                        250.0 + 40.0 * f64::from(i / 8),
                        56.0,
                        36.0,
                    ],
                })
                .collect();
            super::marks::show(&numbers);
            shot(super::marks::window(), 0, "marks-numbers");
            super::marks::show(&[]);
        }
        // The welcome tour, every page.
        for (setup, pages) in [(false, 0..5usize), (true, 4..5)] {
            super::tour::open("Ctrl+Space", setup);
            for p in pages {
                super::tour::page(p);
                let name = if setup {
                    format!("tour-{p}-ready")
                } else {
                    format!("tour-{p}")
                };
                shot(super::tour::window(), 0, &name);
            }
            hide(super::tour::window());
        }
        {
            use crate::lessons::{Lesson, What};
            let shown = |name: &str, steps: &[&str]| Lesson {
                name: name.into(),
                what: What::Shown(steps.iter().map(|s| s.to_string()).collect()),
            };
            let samples = vec![
                shown(
                    "تقرير الإعلانات",
                    &[
                        "open \"Chrome\"",
                        "click @\"شريط العنوان والبحث\"",
                        "type \"ads.example.com\"",
                        "press return",
                        "click @\"تنزيل التقرير\"",
                    ],
                ),
                Lesson {
                    name: "وقت الشغل".into(),
                    what: What::Said("افتح التنزيلات".into()),
                },
                shown(
                    "رسالة الصباح",
                    &["open \"Outlook\"", "click @\"رسالة جديدة\"", "type \"صباح الخير\""],
                ),
            ];
            super::lessons::open(samples);
            shot(super::lessons::window(), 0, "lessons");
            super::lessons::press("rename", 0);
            shot(super::lessons::window(), 0, "lessons-rename");
            super::lessons::press("drop", 0);
            pump(200);
            super::lessons::press("edit", 0);
            pump(200);
            super::lessons::press("change", 2);
            shot(super::lessons::window(), 0, "lessons-edit");
            super::lessons::open(Vec::new());
            shot(super::lessons::window(), 0, "lessons-empty");
            super::lessons::close();
            // «ذاكرتي» and «آخر المشاكل», with made-up entries.
            use crate::cmdlog::{Entry, Kind, Outcome};
            use crate::mine::Item;
            let word = |say: &str, mean: &str, uses| Item::Means {
                say: say.into(),
                mean: mean.into(),
                uses,
            };
            super::lessons::open_memory(vec![
                Item::Prefer {
                    what: "browser".into(),
                    mean: "Edge".into(),
                    uses: 12,
                },
                word("شغلي", "مجلد المشاريع", 4),
                word("المفكرة", "Notepad++", 0),
                Item::Pick {
                    what: "profile".into(),
                    say: "Google Chrome".into(),
                    mean: "العمل".into(),
                    uses: 6,
                },
                Item::Person {
                    say: "سامي".into(),
                    mean: "sami@example.com".into(),
                    uses: 2,
                },
                Item::Note {
                    text: "أحب الخط الكبير في المستندات".into(),
                },
            ]);
            shot(super::lessons::window(), 0, "memory");
            super::lessons::scroll(100_000);
            pump(200);
            shot(super::lessons::window(), 0, "memory-learned");
            super::lessons::scroll(-100_000);
            pump(200);
            super::lessons::press("word", 0);
            pump(200);
            shot(super::lessons::window(), 0, "memory-new-word");
            let e = |at: &str, kind: Kind, text: &str| Entry {
                at: at.into(),
                kind,
                text: text.into(),
            };
            let run = |version: &str, day: &str, entries: Vec<Entry>| crate::history::Run {
                version: version.into(),
                day: day.into(),
                at: "21:40:02".into(),
                entries,
            };
            super::lessons::open_problems(vec![
                run(
                    "0.9.10",
                    "2026-12-21",
                    vec![
                        e("18:02:11", Kind::Task, "سجّل الشاشة"),
                        e(
                            "18:02:13",
                            Kind::Step(Outcome::Failed),
                            "بدء تسجيل الشاشة (ما تمّت: ما لقيت مسجّل يشتغل على هالجهاز)",
                        ),
                    ],
                ),
                run(
                    env!("CARGO_PKG_VERSION"),
                    "2026-12-22",
                    vec![
                        e("21:44:29", Kind::Task, "افتح التنزيلات"),
                        e("21:44:30", Kind::Step(Outcome::Done), "فتح: التنزيلات"),
                        e("21:50:26", Kind::Task, "نقّص السطوع إلى 10%"),
                        e(
                            "21:50:27",
                            Kind::Step(Outcome::Failed),
                            "ضبط سطوع الشاشة: 10 (ما تمّت: هذي الشاشة ما تخلي ويندوز يغيّر سطوعها)",
                        ),
                        e("21:53:20", Kind::Task, "افتح ملف التقرير الشهري"),
                        e(
                            "21:53:22",
                            Kind::Step(Outcome::Failed),
                            "فتح: \"التقرير الشهري\" (ما تمّت: ما فيه برنامج أو مجلد بهذا الاسم على جهازك)",
                        ),
                    ],
                ),
            ]);
            shot(super::lessons::window(), 0, "problems");
            super::lessons::press("everything", 0);
            pump(200);
            shot(super::lessons::window(), 0, "problems-everything");
            super::lessons::open_problems(Vec::new());
            shot(super::lessons::window(), 0, "problems-empty");
            super::lessons::close();
        }
        super::cmdlog::open();
        shot(super::cmdlog::window(), 0, "command-log");
        hide(super::cmdlog::window());
    }
}

fn open_command_log() {
    super::cmdlog::open();
}

/// The memory file (the brain's data folder, `%USERPROFILE%\\.windolive`).
fn memory_path() -> Option<std::path::PathBuf> {
    std::env::var_os("WINDOLIVE_DATA_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join(".windolive")))
        .map(|d| d.join("memory.json"))
}

/// What the person taught, as the files on this PC hold it now.
pub fn lessons_on_disk() -> Vec<crate::lessons::Lesson> {
    let Some(path) = memory_path() else { return Vec::new() };
    let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap_or_default();
    crate::lessons::read(&read(&path), &read(&path.with_file_name("fast-phrases.json")))
}

/// The app's own pages the brain can open by name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Lessons = 0,
    Settings = 1,
    Memory = 2,
    Problems = 3,
}

/// `window lessons|settings|memory|problems`, from the brain: "وريني دروسي",
/// "افتح ويندو لايف".
pub fn open_page(page: Page) -> Result<&'static str, String> {
    let Some(&main) = MAIN.get() else {
        return Err("lessons: only the Windolive app has this page".into());
    };
    // SAFETY: posting to our own window; the UI thread opens the page.
    unsafe {
        PostMessageW(Some(HWND(main as _)), WM_LESSONS, WPARAM(page as usize), LPARAM(0)).map_err(|e| e.to_string())?;
    }
    Ok(match page {
        Page::Lessons => "lessons",
        Page::Settings => "settings",
        Page::Memory => "memory",
        Page::Problems => "problems",
    })
}

/// A yes or no question about a lesson, over its page. Enter is No.
pub fn sure(question: &str) -> bool {
    let style = MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2;
    message_over(super::lessons::window(), question, style) == IDYES
}

fn still_working() -> bool {
    let busy = BUSY.load(Ordering::SeqCst);
    if busy {
        show(
            "Still working on the last task. Press Esc twice to stop it.",
            Phase::Problem,
        );
        hide_later(4000);
    }
    busy
}

/// From "دروسي": teach mode for `name` ("" asks for the name first). False
/// while something runs.
pub fn teach_lesson(name: String) -> bool {
    if still_working() {
        return false;
    }
    teach_now(name);
    true
}

/// From "دروسي": the lesson, asked for by its name as if it was typed.
pub fn run_lesson(name: String) -> bool {
    if still_working() {
        return false;
    }
    submit(Request::Text(name));
    true
}

/// What went wrong lately, for the person to read.
fn open_problems() {
    super::lessons::open_problems(history_on_disk());
}

/// The runs the record holds now (`crate::history`).
pub fn history_on_disk() -> Vec<crate::history::Run> {
    crate::history::read(&std::fs::read_to_string(super::cmdlog::history_path()).unwrap_or_default())
}

/// «ذاكرتي» as the files on this PC hold it now.
pub fn mine_on_disk() -> Vec<crate::mine::Item> {
    let Some(path) = memory_path() else { return Vec::new() };
    let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap_or_default();
    crate::mine::read(&read(&path.with_file_name("my-memory.json")), &read(&path))
}

/// The technical file (app.log), for support: internals, in English.
pub fn open_technical_log() {
    let path = wide(&log_path().to_string_lossy());
    // SAFETY: strings live for the call.
    unsafe {
        ShellExecuteW(None, w!("open"), PCWSTR(path.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

/// «ذاكرتي»: what the person told Windolive about their own words.
fn open_memory() {
    super::lessons::open_memory(mine_on_disk());
}

/// The box that asks for a job's name was closed without one.
fn no_lesson() {
    if ASK_TEACH.swap(false, Ordering::SeqCst) {
        show("Not saved.", Phase::Done);
        hide_later(3000);
        after_teaching();
    }
}

/// Watch the person do the job `name` once, then save its steps to memory
/// (after they see them and say yes). Runs on its own thread.
fn start_teach(name: String) {
    BUSY.store(true, Ordering::SeqCst);
    UI.with(|ui| {
        if let Some(ui) = ui.borrow().as_ref() {
            // SAFETY: a timer on our own window.
            unsafe {
                let _ = KillTimer(Some(ui.main), TIMER_HIDE);
            }
        }
    });
    super::bar::state(|s| (s.teaching, s.paused, s.steps) = (true, false, false));
    show(WATCHING, Phase::Teaching);
    std::thread::spawn(move || {
        tell_door(Entry::TeachStart); // no other program acts while they show the job
        let result = super::teach::record(teach_shows);
        let (text, phase, ms) = taught(&name, result);
        tell_door(Entry::TeachEnd);
        super::bar::state(|s| (s.teaching, s.paused, s.steps) = (false, false, false));
        BUSY.store(false, Ordering::SeqCst);
        show(&text, phase);
        hide_later_any(ms);
        if LIVE_AGAIN.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(4)); // time to read it
            if let Some(&main) = MAIN.get() {
                // SAFETY: posting to our own window; a closed window only drops it.
                unsafe {
                    let _ = PostMessageW(Some(HWND(main as _)), WM_TAUGHT, WPARAM(0), LPARAM(0));
                }
            }
        }
    });
}

const WATCHING: &str = "Watching only: do the job now.";

/// The bar during a lesson: the last step in plain words, or the pause.
fn teach_shows(w: &super::teach::Watch) {
    super::bar::state(|s| (s.paused, s.steps) = (w.paused, w.steps > 0));
    let phase = if w.paused { Phase::Paused } else { Phase::Teaching };
    match &w.last {
        Some(step) => {
            let step = crate::teach::plain(step, i18n::arabic());
            show_unlogged(&format!("{}. {step}", w.steps), phase);
        }
        None => show(WATCHING, phase),
    }
}

/// The end of a lesson: the steps are read back, saved on a yes, and only
/// then called learned. What the bar says, its state, and for how long.
fn taught(name: &str, result: Result<Vec<crate::teach::Ev>, String>) -> (String, Phase, u32) {
    let events = match result {
        Ok(e) => e,
        Err(e) => return (e, Phase::Problem, 6000),
    };
    if super::teach::cancelled() {
        return ("Not saved.".into(), Phase::Done, 3000);
    }
    let steps = crate::teach::steps(&events);
    log(&format!("teach: {} events, {} steps", events.len(), steps.len()));
    if steps.is_empty() {
        let none = "I did not see any clicks or typing, so nothing was saved.";
        return (none.into(), Phase::Problem, 6000);
    }
    if steps.len() > crate::teach::MAX_STEPS {
        let long = "That was a long job, so nothing was saved. Teach it to me in smaller parts.";
        return (long.into(), Phase::Problem, 8000);
    }
    let listing: Vec<String> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {}", i + 1, crate::teach::plain(s, i18n::arabic())))
        .collect();
    let question = format!(
        "{}\n\n{}\n\n{}",
        tr(&format!("This is what I learned for \"{name}\":")),
        listing.join("\n"),
        tr("Save it? Next time, ask for it by name."),
    );
    if !yes(&question, MB_ICONQUESTION) {
        return ("Not saved.".into(), Phase::Done, 3000);
    }
    match save_way(name, &steps) {
        Ok(()) => {
            tell_door(Entry::LessonSaved);
            (
                format!("Learned: \"{name}\". Ask for it by name and I will do it."),
                Phase::Done,
                9000,
            )
        }
        Err(e) => {
            log(&format!("teach: not saved: {e}"));
            (
                "It was not saved, so I did not learn it. Try again.".into(),
                Phase::Problem,
                8000,
            )
        }
    }
}

/// `windolive memory learn NAME` with the steps on stdin, with the bundled brain.
fn save_way(name: &str, steps: &[String]) -> Result<(), String> {
    let json = serde_json::to_string(steps).map_err(|e| e.to_string())?;
    brain_cli(&["memory", "learn", name, "--shown"], &json)
}

/// Runs the bundled brain's command line with `input` on its stdin. Err:
/// what it said on stderr.
pub fn brain_cli(args: &[&str], input: &str) -> Result<(), String> {
    use std::io::Write as _;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let python = crate::brain::bundled_python(&exe).ok_or("the brain is not installed next to the app")?;
    let mut cmd = std::process::Command::new(python);
    cmd.args(["-I", "-B", "-m", "windolive.cli"])
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(input.as_bytes())
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    log(&format!(
        "{} {}: {}",
        args.first().unwrap_or(&""),
        args.get(1).unwrap_or(&""),
        if out.status.success() { "saved" } else { "refused" }
    ));
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().chars().take(200).collect())
    }
}

/// `hide_later` from any thread (timers belong to the UI thread).
fn hide_later_any(ms: u32) {
    if let Some(&main) = MAIN.get() {
        // SAFETY: posting to our own window; a closed window only drops it.
        unsafe {
            let _ = PostMessageW(Some(HWND(main as _)), WM_HIDE_LATER, WPARAM(ms as usize), LPARAM(0));
        }
    }
}

/// In the background: 2 minutes after start, then every 12 hours, and when
/// the person picks "Check for updates now", look for a signed newer release
/// and download it with the copy to go back to. A ready update is told with
/// a Windows notification, on the bar (now, or when the running task ends)
/// and in the icon's menu and tooltip. WINDOLIVE_NO_UPDATE=1 turns it off.
/// The Microsoft Store copy never checks: the Store updates it, and its
/// folder cannot be written by an installer of ours.
fn start_update_checks() {
    if super::package::packaged() {
        log("update: checks are off (the Microsoft Store updates this copy)");
        return;
    }
    if env("WINDOLIVE_NO_UPDATE").as_deref() == Some("1") {
        log("update: checks are off (WINDOLIVE_NO_UPDATE=1)");
        return;
    }
    let (tx, rx) = channel::<()>();
    let _ = CHECK_NOW.set(tx);
    let _ = std::thread::Builder::new().name("windolive-updates".into()).spawn(move || {
        let mut wait = Duration::from_secs(120);
        loop {
            // The person asked: say what came of it on the bar.
            let asked = rx.recv_timeout(wait).is_ok();
            while rx.try_recv().is_ok() {} // clicks made while checking
            wait = Duration::from_secs(12 * 3600);
            let exe = std::env::current_exe().unwrap_or_default();
            let Some(python) = crate::brain::bundled_python(&exe) else {
                log("update: no bundled brain, so no update check");
                if asked {
                    tell_update("This copy of Windolive cannot check for updates. Download new versions from the releases page.", Phase::Problem);
                }
                continue;
            };
            match super::update::prepare(&python, env!("CARGO_PKG_VERSION")) {
                Ok(super::update::Found::Ready(r)) => {
                    log(&format!(
                        "update: {} downloaded and verified, with the rollback copy",
                        r.version
                    ));
                    let v = r.version.clone();
                    let new = pending_version().as_deref() != Some(v.as_str());
                    if let Ok(mut p) = PENDING.lock() {
                        *p = Some(r);
                    }
                    if new || asked {
                        UPDATE_TOLD.store(false, Ordering::SeqCst);
                        if let Some(&main) = MAIN.get() {
                            // SAFETY: posting to our own window; a closed window only drops it.
                            unsafe {
                                let _ = PostMessageW(Some(HWND(main as _)), WM_UPDATE_READY, WPARAM(0), LPARAM(0));
                            }
                        }
                        if !BUSY.load(Ordering::SeqCst) {
                            UPDATE_TOLD.store(true, Ordering::SeqCst);
                            tell_update(&update_ready_text(&v), Phase::Done);
                        }
                    }
                }
                Ok(super::update::Found::UpToDate) => {
                    log("update: up to date");
                    if asked {
                        tell_update(
                            &format!("Windolive is up to date ({}).", env!("CARGO_PKG_VERSION")),
                            Phase::Done,
                        );
                    }
                }
                Ok(super::update::Found::Skipped(v)) => {
                    log(&format!("update: {v} did not start here before, so it is not offered"));
                    if asked {
                        tell_update(
                            &format!("Windolive {v} did not start on this PC before, so it is not offered again. Wait for the next version."),
                            Phase::Problem,
                        );
                    }
                }
                Err(e) => {
                    log(&format!("update: {e}"));
                    if asked {
                        tell_update(&format!("Could not check for updates: {e}"), Phase::Problem);
                    }
                }
            }
        }
    });
}

/// The anonymous version count (src/windolive/count.py), once the app
/// works: only when the person ticked it in Settings. No dialog ever asks.
/// WINDOLIVE_NO_COUNT=1 turns it off for the whole PC.
fn start_count() {
    if env("WINDOLIVE_NO_COUNT").as_deref() == Some("1") {
        log("count: off (WINDOLIVE_NO_COUNT=1)");
        return;
    }
    if app::count_on(&load_settings()) {
        apply_count(true);
    }
}

fn apply_count(on: bool) {
    if on && env("WINDOLIVE_NO_COUNT").as_deref() == Some("1") {
        return;
    }
    super::count::set(on, env!("CARGO_PKG_VERSION"), log);
}

fn update_ready_text(v: &str) -> String {
    format!("Windolive {v} is ready. Right-click the icon and choose Update now.")
}

/// A line about updates on the bar, unless a task is using it.
fn tell_update(text: &str, phase: Phase) {
    if BUSY.load(Ordering::SeqCst) {
        log(&format!("update (not shown, a task is running): {text}"));
        return;
    }
    show(text, phase);
    hide_later_any(15000);
}

/// The Microsoft Store's own page of downloads and updates.
fn open_store_updates() {
    // SAFETY: a constant URI; ShellExecute copies it.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-windows-store://downloadsandupdates"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// "Check for updates now" in the icon's menu.
fn check_updates_now() {
    if super::package::packaged() {
        log("update: the Microsoft Store's updates page was opened");
        open_store_updates();
        show(
            "The Microsoft Store updates Windolive. Its updates page just opened.",
            Phase::Done,
        );
        hide_later(8000);
        return;
    }
    let Some(tx) = CHECK_NOW.get() else {
        show(
            "Update checks are off on this PC (WINDOLIVE_NO_UPDATE=1).",
            Phase::Problem,
        );
        hide_later(8000);
        return;
    };
    let _ = tx.send(());
    show(
        "Checking for updates. A new version is downloaded and checked before it is offered, which can take a few minutes.",
        Phase::Thinking,
    );
}
