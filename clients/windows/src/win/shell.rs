//! Jobs the Windows shell does itself, asked for through its own interfaces
//! instead of clicks: show the desktop, put every window back, sort an open
//! folder, and read what is on the taskbar. Each runs on a thread of its
//! own with a time limit, so a busy Explorer never holds the session.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{POINT, PROPERTYKEY};
use windows::Win32::Storage::EnhancedStorage::{PKEY_DateModified, PKEY_ItemNameDisplay, PKEY_ItemTypeText, PKEY_Size};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    IServiceProvider,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationSelectionItemPattern, TreeScope_Descendants,
    UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId, UIA_ListItemControlTypeId,
    UIA_NamePropertyId, UIA_SelectionItemPatternId, UIA_TextControlTypeId,
};
use windows::Win32::UI::Shell::{
    FWF_NOICONS, IFolderView2, ILCreateFromPathW, ILFree, IShellBrowser, IShellDispatch, IShellItem, IShellWindows,
    IWebBrowser2, SHOpenFolderAndSelectItems, SID_STopLevelBrowser, SIGDN_FILESYSPATH, SORT_ASCENDING, SORT_DESCENDING,
    SORTCOLUMN, SVGIO_ALLVIEW, SVGIO_SELECTION, SVSI_DESELECTOTHERS, SVSI_ENSUREVISIBLE, SVSI_FOCUSED, SVSI_SELECT,
    SWC_DESKTOP, SWFO_NEEDDISPATCH, Shell, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetClassNameW, GetForegroundWindow, IsWindowVisible};
use windows::core::{HSTRING, Interface, w};

use crate::launch::WindowAction;
use crate::winlist::FOLDER_CLASSES;

const WAIT: Duration = Duration::from_secs(3);
/// How long a folder may take to come up: the first window after Windows
/// starts is slow.
const OPEN_WAIT: Duration = Duration::from_secs(8);
/// How long sorting a folder may take: Explorer is slow right after it opens one.
const SORT_WAIT: Duration = Duration::from_secs(8);
const SORT_RETRY: Duration = Duration::from_secs(2);
/// How long a folder that opens may take to show the item to select in it.
const SELECT_FOR: Duration = Duration::from_millis(2500);
/// A folder with more than this is not searched to the end.
const SELECT_AMONG: i32 = 2000;
const SORT_AGAIN: Duration = Duration::from_millis(100);

/// Run `job` on its own thread with a COM apartment; None when it takes too
/// long (it goes on alone and its answer is dropped).
pub(super) fn with_shell<T: Send + 'static>(
    job: impl FnOnce() -> windows::core::Result<T> + Send + 'static,
) -> Option<T> {
    with_shell_for(WAIT, job)
}

/// The same with its own limit, for a job a busy Explorer answers late.
pub(super) fn with_shell_for<T: Send + 'static>(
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
    let Some(view) = folder_view(hwnd)? else {
        return Ok(false);
    };
    // SAFETY: a live view.
    unsafe {
        view.SetSortColumns(&[by])?;
        let mut now = [SORTCOLUMN::default()];
        view.GetSortColumns(&mut now)?;
        Ok(now[0] == by)
    }
}

/// The folder shown in the File Explorer window `hwnd`.
fn folder_view(hwnd: isize) -> windows::core::Result<Option<IFolderView2>> {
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
            return view.cast().map(Some);
        }
    }
    Ok(None)
}

/// The folder a person means by "this file": the desktop when it is in front,
/// else the topmost open folder, else the desktop.
pub(super) fn front_folder() -> windows::core::Result<IFolderView2> {
    let folder = super::window::list()
        .into_iter()
        .find(|(_, w)| w.folder && !w.minimized)
        .map(|(h, _)| h);
    if let Some(h) = folder.filter(|_| !desktop_in_front())
        && let Some(view) = folder_view(h)?
    {
        return Ok(view);
    }
    desktop_view()
}

/// The desktop itself, as the folder view that holds its icons.
fn desktop_view() -> windows::core::Result<IFolderView2> {
    // SAFETY: documented shell interfaces; every one is released when dropped.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        let (none, mut hwnd) = (VARIANT::default(), 0);
        let desktop = windows.FindWindowSW(&none, &none, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
        let top: IShellBrowser = desktop
            .cast::<IServiceProvider>()?
            .QueryService(&SID_STopLevelBrowser)?;
        top.QueryActiveShellView()?.cast()
    }
}

/// `window hide_icons` and `window show_icons`: the same switch as "Show
/// desktop icons" in the desktop's menu, set to the state that was asked for
/// and read back. Asking twice changes nothing.
pub fn icons(show: bool) -> Result<&'static str, String> {
    let none = FWF_NOICONS.0 as u32;
    let done = with_shell(move || {
        let view = desktop_view()?;
        // SAFETY: a live view of this thread.
        unsafe {
            view.SetCurrentFolderFlags(none, if show { 0 } else { none })?;
            Ok((view.GetCurrentFolderFlags()? & none == 0) == show)
        }
    });
    match done {
        Some(true) => Ok("desktop-icons"),
        _ => Err("icons: Windows did not change the desktop icons".into()),
    }
}

/// Select `path` in the folder in front, once that folder shows it. Windows
/// opens the folder but does not always select the item (seen on Windows
/// Server 2025), and "move it" right after needs the selection.
fn select(path: &std::path::Path) -> windows::core::Result<bool> {
    let long = |p: &std::path::Path| std::fs::canonicalize(p).ok(); // RUNNER~1 and its long name are one folder
    let want = long(path);
    let until = Instant::now() + SELECT_FOR;
    while want.is_some() && Instant::now() < until {
        std::thread::sleep(SORT_AGAIN);
        // The window may still be opening: look again until it is there.
        let Ok(view) = front_folder() else { continue };
        // SAFETY: a live view of this thread; each name is copied, then freed once.
        unsafe {
            for i in 0..view.ItemCount(SVGIO_ALLVIEW).unwrap_or(0).min(SELECT_AMONG) {
                let Ok(name) = view
                    .GetItem::<IShellItem>(i)
                    .and_then(|item| item.GetDisplayName(SIGDN_FILESYSPATH))
                else {
                    continue;
                };
                let shown = std::path::PathBuf::from(name.to_hstring().to_os_string());
                CoTaskMemFree(Some(name.0 as _));
                if shown.file_name() == path.file_name() && long(&shown) == want {
                    let how = SVSI_SELECT.0 | SVSI_DESELECTOTHERS.0 | SVSI_FOCUSED.0 | SVSI_ENSUREVISIBLE.0;
                    view.SelectItem(i, how as u32)?;
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

/// Does the File Explorer window `hwnd` show the folder `path`?
pub fn shows(hwnd: isize, path: &std::path::Path) -> bool {
    let want = std::fs::canonicalize(path).ok();
    with_shell(move || {
        let Some(view) = folder_view(hwnd)? else {
            return Ok(false);
        };
        // SAFETY: a live view of this thread; the name is copied, then freed once.
        unsafe {
            let folder: IShellItem = view.GetFolder()?;
            let name = folder.GetDisplayName(SIGDN_FILESYSPATH)?;
            let shown = std::path::PathBuf::from(name.to_hstring().to_os_string());
            CoTaskMemFree(Some(name.0 as _));
            Ok(want.is_some() && std::fs::canonicalize(shown).ok() == want)
        }
    }) == Some(true)
}

/// Is what lies at this point of a folder (or the desktop) one file that is
/// selected already? A second click on it starts renaming it.
pub fn selected_at(x: i32, y: i32) -> bool {
    if !files_in_front() {
        return false;
    }
    with_shell(move || {
        // SAFETY: documented UI Automation calls on this thread's apartment.
        unsafe {
            // Among several, a click selects that one alone.
            if front_folder()?.ItemCount(SVGIO_SELECTION)? != 1 {
                return Ok(false);
            }
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)?;
            let walk = uia.ControlViewWalker()?;
            let mut e = uia.ElementFromPoint(POINT { x, y })?;
            for _ in 0..3 {
                if e.CurrentControlType()? == UIA_ListItemControlTypeId {
                    let item: IUIAutomationSelectionItemPattern = e.GetCurrentPatternAs(UIA_SelectionItemPatternId)?;
                    return Ok(item.CurrentIsSelected()?.as_bool());
                }
                e = walk.GetParentElement(&e)?;
            }
            Ok(false)
        }
    }) == Some(true)
}

/// Show `path` selected in a File Explorer window of its folder.
///
/// Windows' own call for it can stay busy for many seconds after the window
/// is up (seen with the first folder window of a session), so it runs on its
/// own and the folder is looked for meanwhile. True once the item is
/// selected, or the folder is there without it.
pub fn reveal(path: &std::path::Path) -> bool {
    let folders = || -> Vec<isize> {
        super::window::list()
            .into_iter()
            .filter(|(_, w)| w.folder)
            .map(|(h, _)| h)
            .collect()
    };
    let before = folders();
    let (tx, opened) = std::sync::mpsc::channel();
    let at = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(open_at(&at));
    });
    let until = Instant::now() + OPEN_WAIT;
    let mut done = None;
    loop {
        let item = path.to_path_buf();
        // One look at a time: a folder that has just come up is read again.
        if with_shell(move || select(&item)) == Some(true) {
            return true;
        }
        if done.is_none() {
            done = opened.try_recv().ok();
        } else {
            break; // it had its answer, and a look after it
        }
        if done == Some(false) || Instant::now() >= until {
            break;
        }
    }
    done == Some(true) || folders().iter().any(|h| !before.contains(h))
}

fn open_at(path: &std::path::Path) -> bool {
    let path = HSTRING::from(path.as_os_str());
    // SAFETY: a COM apartment for this thread; the list is made from a
    // NUL-ended path and freed once.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let item = ILCreateFromPathW(&path);
        if item.is_null() {
            return false;
        }
        let shown = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        shown.is_ok()
    }
}

/// The kind of window in front.
pub fn front_class() -> String {
    // SAFETY: plain reads of the window in front.
    unsafe {
        let mut name = [0u16; 64];
        let n = GetClassNameW(GetForegroundWindow(), &mut name).max(0) as usize;
        String::from_utf16_lossy(&name[..n])
    }
}

fn desktop_in_front() -> bool {
    ["Progman", "WorkerW"].contains(&front_class().as_str())
}

/// Is File Explorer or the desktop in front, so keys act on the user's files?
pub fn files_in_front() -> bool {
    FOLDER_CLASSES.contains(&front_class().as_str()) || desktop_in_front()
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

/// The words shown in the window `h`, read as a screen reader does: for a
/// question whose text is no control of its own.
pub fn texts(h: windows::Win32::Foundation::HWND) -> Vec<String> {
    let h = h.0 as isize;
    with_shell(move || {
        let mut said = Vec::new();
        // SAFETY: read-only UI Automation calls on a window of another
        // program; a stale handle is an error.
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let text =
                uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_TextControlTypeId.0))?;
            let read = uia.CreateCacheRequest()?;
            read.AddProperty(UIA_NamePropertyId)?;
            let found =
                uia.ElementFromHandle(super::probe::hwnd(h))?
                    .FindAllBuildCache(TreeScope_Descendants, &text, &read)?;
            for i in 0..found.Length()?.min(10) {
                let name = found.GetElement(i)?.CachedName()?.to_string();
                let line = name.split_whitespace().collect::<Vec<_>>().join(" ");
                if !line.is_empty() && !said.contains(&line) {
                    said.push(line);
                }
            }
        }
        Ok(said)
    })
    .unwrap_or_default()
}
