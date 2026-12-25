//! `window ACTION "Name"`: the other apps' windows, minimized ones too, and
//! what a person does to them with the title bar buttons. Each change is
//! looked at afterwards: what did not happen is reported, never assumed.

use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_ESCAPE,
    VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
    PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SWP_ASYNCWINDOWPOS, SWP_NOZORDER, SetForegroundWindow,
    SetWindowPos, ShowWindow, ShowWindowAsync, WM_CLOSE, WS_EX_TOPMOST,
};

use super::{probe, shell};
use crate::keys::EXTRA_INFO;
use crate::launch::{self, OpenWindow, WindowAction};
use crate::winlist;

/// The window in front, whoever owns it.
pub fn front() -> isize {
    // SAFETY: no arguments; null (0) while none is.
    unsafe { GetForegroundWindow() }.0 as isize
}

/// The window in front belongs to a program for writing
/// (`launch::writes`): Return there is a new line, and sends nothing.
pub fn writing() -> bool {
    let pid = probe::pid_of(probe::hwnd(front()));
    pid != 0
        && probe::image_path(pid).is_some_and(|p| {
            std::path::Path::new(&p)
                .file_name()
                .is_some_and(|n| crate::launch::writes(&n.to_string_lossy()))
        })
}

/// Other apps' open windows, the one in front first, minimized ones too.
/// The desktop, the taskbar, tool windows, hidden Store frames and
/// Windolive's own windows are left out.
pub fn list() -> Vec<(isize, OpenWindow)> {
    let me = std::process::id();
    let front = front();
    let mut out: Vec<(isize, OpenWindow)> = probe::raw_windows()
        .into_iter()
        .filter(|w| {
            w.visible
                && !w.cloaked
                && !w.tool
                && w.pid != me
                && !winlist::is_shell_window(&w.class)
                && (w.iconic || w.on_screen())
        })
        .filter_map(|w| {
            let title = probe::title(w.hwnd);
            let exe = probe::image_path(winlist::owner(&w).0)?;
            let exe = Path::new(&exe).file_name()?.to_string_lossy().to_string();
            (!title.is_empty()).then(|| {
                let folder = winlist::FOLDER_CLASSES.contains(&w.class.as_str());
                let minimized = w.iconic;
                (
                    w.hwnd,
                    OpenWindow {
                        exe,
                        title,
                        folder,
                        minimized,
                    },
                )
            })
        })
        .collect();
    // An always-on-top helper (a picture in picture, a meter) is listed
    // first by Windows without being the window the person works in.
    // SAFETY: a read of a style; a stale handle yields 0.
    let above = |h: isize| unsafe { GetWindowLongPtrW(probe::hwnd(h), GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
    out.sort_by_key(|(h, _)| if *h == front { 0 } else { 1 + u8::from(above(*h)) });
    out
}

/// Bring `h` to the front. Windows lets only the foreground app do that, so
/// a tagged Alt tap (ignored by Windolive's own takeover check) unlocks it.
pub fn switch_to(h: HWND) -> Result<(), String> {
    // SAFETY: plain window calls on a window listed a moment ago.
    unsafe {
        let key = |vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        };
        let tap = |vk: VIRTUAL_KEY| {
            SendInput(
                &[key(vk, KEYBD_EVENT_FLAGS(0)), key(vk, KEYEVENTF_KEYUP)],
                size_of::<INPUT>() as i32,
            )
        };
        let switcher = || winlist::SWITCHER_CLASSES.contains(&probe::class_name(GetForegroundWindow()).as_str());
        if switcher() {
            // Task View keeps the front to itself until it is closed.
            tap(VK_ESCAPE);
            seen(|| !switcher(), Duration::from_millis(800));
        }
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        if GetForegroundWindow() == h || SetForegroundWindow(h).as_bool() {
            return Ok(());
        }
        tap(VK_MENU);
        if SetForegroundWindow(h).as_bool() {
            Ok(())
        } else {
            Err("open: Windows did not bring the window to the front".into())
        }
    }
}

/// Wait until `done`, a short while.
pub(super) fn seen(done: impl Fn() -> bool, wait: Duration) -> bool {
    let since = Instant::now();
    loop {
        if done() {
            return true;
        }
        if since.elapsed() >= wait {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The part of its screen a window may cover (not the taskbar).
fn work_area(h: HWND) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a valid out structure with its size set.
    unsafe { GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut info) }
        .as_bool()
        .then_some(info.rcWork)
}

/// (the window's rectangle, the part of it that is seen: Windows 10 and 11
/// keep an invisible border around a window).
fn rects(h: HWND) -> (RECT, RECT) {
    let (mut outer, mut shown) = (RECT::default(), RECT::default());
    // SAFETY: valid out structures; on failure they stay empty or equal.
    unsafe {
        let _ = GetWindowRect(h, &mut outer);
        if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut shown as *mut RECT as _,
            size_of::<RECT>() as u32,
        )
        .is_err()
        {
            shown = outer;
        }
    }
    (outer, shown)
}

fn half(h: HWND, left: bool) -> bool {
    let Some(area) = work_area(h) else { return false };
    let middle = area.left + (area.right - area.left) / 2;
    let (from, to) = if left {
        (area.left, middle)
    } else {
        (middle, area.right)
    };
    // SAFETY: plain window calls on a window listed a moment ago.
    unsafe {
        if IsIconic(h).as_bool() || IsZoomed(h).as_bool() {
            let _ = ShowWindowAsync(h, SW_RESTORE);
            if !seen(
                || !IsIconic(h).as_bool() && !IsZoomed(h).as_bool(),
                Duration::from_secs(1),
            ) {
                return false;
            }
        }
        let (outer, shown) = rects(h);
        let border = [
            shown.left - outer.left,
            shown.top - outer.top,
            outer.right - shown.right,
            outer.bottom - shown.bottom,
        ];
        let (x, y) = (from - border[0], area.top - border[1]);
        let _ = SetWindowPos(
            h,
            None,
            x,
            y,
            to + border[2] - x,
            area.bottom + border[3] - y,
            SWP_NOZORDER | SWP_ASYNCWINDOWPOS,
        );
    }
    // A window may refuse to be that narrow; where it starts is enough.
    seen(|| (rects(h).1.left - from).abs() <= 24, Duration::from_secs(1))
}

/// Do it and look: the `observed.via` value once it is so.
pub fn act(h: HWND, action: WindowAction) -> Result<&'static str, String> {
    let second = Duration::from_secs(1);
    // SAFETY: plain window calls on a window listed a moment ago; a window
    // that went away in between makes them fail harmlessly.
    let (done, via) = unsafe {
        let iconic = || IsIconic(h).as_bool();
        let zoomed = || IsZoomed(h).as_bool();
        match action {
            WindowAction::Minimize => {
                let _ = ShowWindowAsync(h, SW_MINIMIZE);
                (seen(iconic, second), "window-minimize")
            }
            WindowAction::Maximize => {
                let _ = ShowWindowAsync(h, SW_MAXIMIZE);
                let done = seen(zoomed, second);
                let _ = switch_to(h);
                (done, "window-maximize")
            }
            WindowAction::Restore => {
                let was_iconic = iconic();
                let _ = ShowWindowAsync(h, SW_RESTORE);
                let done = seen(|| !iconic() && (was_iconic || !zoomed()), second);
                let _ = switch_to(h);
                (done, "window-restore")
            }
            WindowAction::Front => {
                switch_to(h).map_err(|_| "window_unchanged: Windows did not bring it to the front".to_string())?;
                (seen(|| front() == h.0 as isize, second), "window-front")
            }
            WindowAction::Left | WindowAction::Right => {
                let done = half(h, action == WindowAction::Left);
                let _ = switch_to(h);
                (done, "window-half")
            }
            WindowAction::SortDate | WindowAction::SortName | WindowAction::SortSize | WindowAction::SortType => {
                if iconic() {
                    let _ = switch_to(h);
                }
                (shell::sort(h.0 as isize, action), "window-sort")
            }
            // Keys, not a window change: see `WinInput::window`.
            WindowAction::UndoFiles
            | WindowAction::Brighter
            | WindowAction::Dimmer
            | WindowAction::Brightness
            | WindowAction::Volume
            | WindowAction::Mute
            | WindowAction::Unmute
            | WindowAction::MoveFiles
            | WindowAction::CopyFiles
            | WindowAction::RenameFile
            | WindowAction::LatestFile
            | WindowAction::SelectFile
            | WindowAction::RenameBack
            | WindowAction::DeleteFiles
            | WindowAction::EmptyBin
            | WindowAction::RecordStart
            | WindowAction::RecordStop
            | WindowAction::HideIcons
            | WindowAction::ShowIcons
            | WindowAction::ShowMoved
            | WindowAction::Teach
            | WindowAction::Lessons
            | WindowAction::OwnSettings
            | WindowAction::Memory
            | WindowAction::Problems
            | WindowAction::BluetoothOn
            | WindowAction::BluetoothOff
            | WindowAction::SaveAs => {
                return Err("bad_command: this takes no window".into());
            }
            // Every window, not one: see `run`.
            WindowAction::Desktop | WindowAction::RestoreAll => return all(action == WindowAction::RestoreAll),
            WindowAction::Close => {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                let gone = || !IsWindow(Some(h)).as_bool() || !IsWindowVisible(h).as_bool();
                if !seen(gone, 2 * second) {
                    return Err("window_unchanged: the window is still open (it may be asking whether to save)".into());
                }
                (true, "window-close")
            }
        }
    };
    if done {
        Ok(via)
    } else {
        Err("window_unchanged: the window did not change (it may belong to an app running as administrator)".into())
    }
}

/// Show the desktop, or put the windows back. Unlike Win+D, asking for the
/// desktop twice never brings the windows back.
fn all(back: bool) -> Result<&'static str, String> {
    let open = || list().iter().filter(|(_, w)| !w.minimized).count();
    let before = open();
    if back {
        shell::all_windows(true);
        return if seen(|| open() > before, Duration::from_secs(1)) || before > 0 {
            Ok("window-restore")
        } else {
            Err("window_unchanged: there was nothing to bring back".into())
        };
    }
    if before == 0 {
        return Ok("window-desktop");
    }
    shell::all_windows(false);
    if !seen(|| open() == 0, Duration::from_millis(700)) {
        // What the shell leaves up is asked one by one.
        for (h, w) in list() {
            if !w.minimized {
                // SAFETY: a plain window call on a window listed just now.
                unsafe {
                    let _ = ShowWindowAsync(probe::hwnd(h), SW_MINIMIZE);
                }
            }
        }
    }
    let _ = seen(|| open() == 0, Duration::from_millis(700));
    if open() < before {
        Ok("window-desktop")
    } else {
        Err("window_unchanged: the windows did not go away".into())
    }
}

/// Windows' own panels that Esc closes: Start and search.
const START_PANELS: [&str; 3] = ["startmenuexperiencehost.exe", "searchhost.exe", "searchapp.exe"];

pub fn start_open() -> bool {
    // SAFETY: a plain read of the window in front.
    let h = unsafe { GetForegroundWindow() };
    let path = probe::image_path(probe::pid_of(h)).unwrap_or_default();
    let exe = path.rsplit('\\').next().unwrap_or("").to_lowercase();
    START_PANELS.contains(&exe.as_str())
}

/// `window close "Start"`. Esc, and only while Start is in front: in any
/// other window Esc would cancel something of the person's. The Win key is a
/// switch and would open Start when it was closed.
pub fn close_start(mut press: impl FnMut(&[&str]) -> Result<&'static str, String>) -> Result<&'static str, String> {
    if !start_open() {
        return Ok("start-closed");
    }
    press(&["escape"])?;
    if seen(|| !start_open(), Duration::from_secs(1)) {
        Ok("start-close")
    } else {
        Err("window_unchanged: the Start menu is still open".into())
    }
}

/// `window ACTION "Name"`; "" is the window in front.
pub fn run(action: WindowAction, name: &str) -> Result<&'static str, String> {
    if matches!(action, WindowAction::Desktop | WindowAction::RestoreAll) {
        return all(action == WindowAction::RestoreAll);
    }
    let mut windows = list();
    if name.trim().starts_with('#') {
        // Counted as Task View shows them, without Task View itself.
        windows.retain(|(h, _)| !winlist::SWITCHER_CLASSES.contains(&probe::class_name(probe::hwnd(*h)).as_str()));
    }
    let known: Vec<OpenWindow> = windows.iter().map(|(_, w)| w.clone()).collect();
    let i = if action.sorts() && name.contains('/') {
        // "Pictures/Screenshots": the window that shows that very folder.
        let dir = super::files::dir(&launch::place(name)?)?;
        windows
            .iter()
            .position(|(h, w)| w.folder && super::shell::shows(*h, &dir))
            .ok_or_else(|| format!("window_not_found: no open window shows {name:?}"))?
    } else {
        launch::find_window(name, action, &known)?
    };
    if !matches!(action, WindowAction::Minimize | WindowAction::Close) && !launch::may_front(&known[i]) {
        return Err("denied: Windolive does not bring shells and script hosts to the front".into());
    }
    let h = probe::hwnd(windows[i].0);
    let shown = super::cue::before(h, action);
    let done = act(h, action)?;
    // It was behind another window or minimized: shown where it is now.
    if !shown && !matches!(action, WindowAction::Minimize | WindowAction::Close) {
        super::cue::arrived(h);
    }
    Ok(done)
}
