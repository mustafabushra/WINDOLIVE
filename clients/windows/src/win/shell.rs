//! Jobs the Windows shell does itself, asked for through its own interfaces
//! instead of clicks: show the desktop, put every window back, sort an open
//! folder, and read what is on the taskbar. Each runs on a thread of its
//! own with a time limit, so a busy Explorer never holds the session.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::{PKEY_DateModified, PKEY_ItemNameDisplay, PKEY_ItemTypeText, PKEY_Size};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IServiceProvider,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId,
    UIA_ControlTypePropertyId, UIA_NamePropertyId,
};
use windows::Win32::UI::Shell::{
    IFolderView2, ILCreateFromPathW, ILFree, IShellBrowser, IShellDispatch, IShellWindows, IWebBrowser2,
    SHOpenFolderAndSelectItems, SID_STopLevelBrowser, SORT_ASCENDING, SORT_DESCENDING, SORTCOLUMN, Shell, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetClassNameW, GetForegroundWindow, IsWindowVisible};
use windows::core::{HSTRING, Interface, w};

use crate::launch::WindowAction;
use crate::winlist::FOLDER_CLASSES;

const WAIT: Duration = Duration::from_secs(3);
/// How long sorting a folder may take: Explorer is slow right after it opens one.
const SORT_WAIT: Duration = Duration::from_secs(8);
const SORT_RETRY: Duration = Duration::from_secs(2);
const SORT_AGAIN: Duration = Duration::from_millis(100);

/// Run `job` on its own thread with a COM apartment; None when it takes too
/// long (it goes on alone and its answer is dropped).
fn with_shell<T: Send + 'static>(job: impl FnOnce() -> windows::core::Result<T> + Send + 'static) -> Option<T> {
    with_shell_for(WAIT, job)
}

/// The same with its own limit, for a job a busy Explorer answers late.
fn with_shell_for<T: Send + 'static>(
    wait: Duration,
    job: impl FnOnce() -> windows::core::Result<T> + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: a COM apartment for this new thread, once.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let _ = tx.send(job());
    });
    rx.recv_timeout(wait).ok()?.ok()
}

/// Minimize every window, or put back what that minimized.
pub fn all_windows(back: bool) -> bool {
    with_shell(move || {
        // SAFETY: documented calls on the shell's automation object.
        unsafe {
            let shell: IShellDispatch = CoCreateInstance(&Shell, None, CLSCTX_ALL)?;
            if back {
                shell.UndoMinimizeALL()
            } else {
                shell.MinimizeAll()
            }
        }
    })
    .is_some()
}

fn column(action: WindowAction) -> Option<SORTCOLUMN> {
    let (propkey, direction): (PROPERTYKEY, _) = match action {
        WindowAction::SortDate => (PKEY_DateModified, SORT_DESCENDING),
        WindowAction::SortSize => (PKEY_Size, SORT_DESCENDING),
        WindowAction::SortName => (PKEY_ItemNameDisplay, SORT_ASCENDING),
        WindowAction::SortType => (PKEY_ItemTypeText, SORT_ASCENDING),
        _ => return None,
    };
    Some(SORTCOLUMN { propkey, direction })
}

/// Sort the folder shown in the File Explorer window `hwnd`; true once the
/// folder itself says it is sorted that way.
///
/// Explorer may answer late, so one answer is given up to `SORT_WAIT`. A
/// folder that has just opened may not have its view yet: a "no" is asked
/// again, only for `SORT_RETRY`, as some folders cannot be sorted at all.
pub fn sort(hwnd: isize, action: WindowAction) -> bool {
    let Some(by) = column(action) else { return false };
    let until = Instant::now() + SORT_RETRY;
    with_shell_for(SORT_WAIT, move || {
        loop {
            let done = sort_now(hwnd, by);
            if matches!(done, Ok(true)) || Instant::now() + SORT_AGAIN >= until {
                return done;
            }
            std::thread::sleep(SORT_AGAIN);
        }
    })
    .unwrap_or(false)
}

fn sort_now(hwnd: isize, by: SORTCOLUMN) -> windows::core::Result<bool> {
    // SAFETY: documented shell interfaces; every one is released when dropped.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        for i in 0..windows.Count()? {
            let Ok(item) = windows.Item(&VARIANT::from(i)) else {
                continue;
            };
            let Ok(browser) = item.cast::<IWebBrowser2>() else {
                continue;
            };
            if browser.HWND().map(|h| h.0).unwrap_or(0) != hwnd {
                continue;
            }
            let top: IShellBrowser = item.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
            let view = top.QueryActiveShellView()?;
            // Tabs share one window: only the one that shows counts.
            if !IsWindowVisible(view.GetWindow()?).as_bool() {
                continue;
            }
            let view: IFolderView2 = view.cast()?;
            view.SetSortColumns(&[by])?;
            let mut now = [SORTCOLUMN::default()];
            view.GetSortColumns(&mut now)?;
            return Ok(now[0] == by);
        }
    }
    Ok(false)
}

/// Show `path` selected in a File Explorer window of its folder.
pub fn reveal(path: &std::path::Path) -> bool {
    let path = HSTRING::from(path.as_os_str());
    with_shell(move || {
        // SAFETY: the list is made from a NUL-ended path and freed once.
        unsafe {
            let item = ILCreateFromPathW(&path);
            if item.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            let shown = SHOpenFolderAndSelectItems(item, None, 0);
            ILFree(Some(item));
            shown
        }
    })
    .is_some()
}

/// Is File Explorer or the desktop in front, so keys act on the user's files?
pub fn files_in_front() -> bool {
    // SAFETY: plain reads of the window in front.
    let class = unsafe {
        let mut name = [0u16; 64];
        let n = GetClassNameW(GetForegroundWindow(), &mut name).max(0) as usize;
        String::from_utf16_lossy(&name[..n])
    };
    FOLDER_CLASSES.contains(&class.as_str()) || ["Progman", "WorkerW"].contains(&class.as_str())
}

/// The names on the taskbar's buttons (pinned and running apps), read from
/// its UI Automation tree: what "the one on the taskbar" can mean.
pub fn taskbar() -> Vec<String> {
    let mut names = Vec::new();
    for (name, _) in taskbar_buttons() {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The taskbar's buttons, each with where it is on the screen.
pub fn taskbar_buttons() -> Vec<(String, crate::cue::Area)> {
    with_shell(|| {
        let mut buttons_seen = Vec::new();
        // SAFETY: read-only UI Automation calls on the taskbar's window.
        unsafe {
            let bar = FindWindowW(w!("Shell_TrayWnd"), None)?;
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let buttons =
                uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_ButtonControlTypeId.0))?;
            // Read in one call: asking for each button apart is slow.
            let read = uia.CreateCacheRequest()?;
            read.AddProperty(UIA_NamePropertyId)?;
            read.AddProperty(UIA_BoundingRectanglePropertyId)?;
            let found = uia
                .ElementFromHandle(bar)?
                .FindAllBuildCache(TreeScope_Descendants, &buttons, &read)?;
            for i in 0..found.Length()?.min(60) {
                let (name, r) = (
                    found.GetElement(i)?.CachedName()?,
                    found.GetElement(i)?.CachedBoundingRectangle()?,
                );
                let name = name.to_string();
                if !name.trim().is_empty() {
                    let at = [r.left, r.top, r.right - r.left, r.bottom - r.top];
                    buttons_seen.push((name, at));
                }
            }
        }
        Ok(buttons_seen)
    })
    .unwrap_or_default()
}
