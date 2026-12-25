//! `open "..."` on Windows: lists installed apps and open windows, lets
//! `crate::launch::resolve` pick, then starts or switches to it with
//! ShellExecute / SetForegroundWindow. Never runs a path or command line
//! that came from the request.

use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_ANY, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::UI::Shell::{
    AO_NONE, ASSOCF_IS_PROTOCOL, ASSOCSTR, ASSOCSTR_APPID, ASSOCSTR_DELEGATEEXECUTE, ASSOCSTR_EXECUTABLE,
    ApplicationActivationManager, AssocQueryStringW, BHID_EnumItems, FOLDERID_AppsFolder, FOLDERID_Desktop,
    FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Screenshots, FOLDERID_Videos,
    IApplicationActivationManager, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem,
    SHGetKnownFolderPath, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use super::{cue, probe, shell, window};
use crate::launch::{self, Browser, KnownFolder, Launch, OpenWindow, Way, WindowAction};

const MAX_SHORTCUTS: usize = 3000;
const MAX_DEPTH: usize = 6;

/// Where shortcut files are: the Start menu, then what the person pinned to
/// the taskbar (a pinned app may have no Start menu entry).
fn shortcut_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for (var, tail) in [
        ("ProgramData", r"Microsoft\Windows\Start Menu\Programs"),
        ("APPDATA", r"Microsoft\Windows\Start Menu\Programs"),
        (
            "APPDATA",
            r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar",
        ),
    ] {
        if let Some(base) = std::env::var_os(var) {
            dirs.push(Path::new(&base).join(tail));
        }
    }
    dirs
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<(String, HSTRING)>) {
    if depth > MAX_DEPTH || out.len() >= MAX_SHORTCUTS {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            walk(&path, depth + 1, out);
        } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
            let name = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            if launch::is_app_name(&name) {
                out.push((name, HSTRING::from(path.as_os_str())));
            }
        }
        if out.len() >= MAX_SHORTCUTS {
            return;
        }
    }
}

/// Every installed app as Windows itself lists it (`shell:AppsFolder`): the
/// only place Microsoft Store apps, like Claude or WhatsApp, are found by
/// name. (name, what to start.)
fn store_and_desktop_apps() -> windows::core::Result<Vec<(String, HSTRING)>> {
    let mut out = Vec::new();
    // SAFETY: a COM apartment for this thread, then shell calls on
    // interfaces that live to the end of the block; each returned string is
    // copied and freed once.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let name = |item: &IShellItem, form: SIGDN| -> windows::core::Result<String> {
            let p = item.GetDisplayName(form)?;
            let s = String::from_utf16_lossy(p.as_wide());
            CoTaskMemFree(Some(p.0 as _));
            Ok(s)
        };
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        while out.len() < MAX_SHORTCUTS {
            let mut one = [None];
            let mut got = 0u32;
            items.Next(&mut one, Some(&mut got))?;
            let Some(item) = one[0].take().filter(|_| got == 1) else {
                break;
            };
            let (Ok(shown), Ok(id)) = (
                name(&item, SIGDN_NORMALDISPLAY),
                name(&item, SIGDN_PARENTRELATIVEPARSING),
            ) else {
                continue;
            };
            if launch::is_app_name(&shown) && !launch::risky(&shown) && launch::is_app_id(&id) {
                out.push((shown, HSTRING::from(format!("{}{id}", launch::APPS_FOLDER))));
            }
        }
    }
    Ok(out)
}

/// Listing takes a moment (seconds on a PC with many Store apps), so it is
/// kept for a while and read again in the background; a name that is not
/// found is looked up in a fresh list, so a new app opens at once.
const APPS_FRESH: Duration = Duration::from_secs(300);
/// A list this new is not read again for a name it does not have.
const APPS_JUST_READ: Duration = Duration::from_secs(10);
const APPS_WAIT: Duration = Duration::from_secs(2);
/// The shell can hang on a broken extension: then another read may start.
const APPS_HUNG: Duration = Duration::from_secs(30);
type AppList = Vec<(String, HSTRING)>;

struct Apps {
    list: Option<(Instant, AppList)>,
    /// When the read that is going on now began.
    reading: Option<Instant>,
}
static APPS: Mutex<Apps> = Mutex::new(Apps {
    list: None,
    reading: None,
});
static APPS_READ: Condvar = Condvar::new();

fn kept() -> MutexGuard<'static, Apps> {
    APPS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Read the list on a thread of its own, unless that is being done. What it
/// reads is kept however long it takes: 0.9.7 dropped a list that took over
/// two seconds, and then waited two seconds for each app it opened.
fn read_apps(now: &mut Apps) {
    if now.reading.is_some_and(|t| t.elapsed() < APPS_HUNG) {
        return;
    }
    let began = Instant::now();
    now.reading = Some(began);
    std::thread::spawn(move || {
        let mut list = Vec::new();
        for dir in shortcut_dirs() {
            walk(&dir, 0, &mut list);
        }
        let store = store_and_desktop_apps();
        let mut now = kept();
        if now.reading == Some(began) {
            now.reading = None;
        }
        match store {
            Ok(more) => {
                list.extend(more);
                now.list = Some((Instant::now(), list));
            }
            // Better the shortcuts alone than nothing, but never in place
            // of a whole list.
            Err(_) if now.list.is_none() => now.list = Some((Instant::now(), list)),
            Err(_) => {}
        }
        APPS_READ.notify_all();
    });
}

/// (the installed apps, whether they were read just now).
pub fn apps(fresh: bool) -> (AppList, bool) {
    let mut now = kept();
    let since = Instant::now();
    if let Some((at, list)) = &now.list {
        let list = list.clone();
        if at.elapsed() < APPS_JUST_READ {
            return (list, true);
        }
        if !fresh {
            // Used as it is, and read again for the next request.
            if at.elapsed() >= APPS_FRESH {
                read_apps(&mut now);
            }
            return (list, false);
        }
    }
    // A read that began earlier may have missed what was installed since.
    read_apps(&mut now);
    let done = |a: &Apps| a.list.as_ref().is_some_and(|(at, _)| *at >= since);
    while !done(&now) && since.elapsed() < APPS_WAIT {
        let left = APPS_WAIT.saturating_sub(since.elapsed());
        now = APPS_READ.wait_timeout(now, left).unwrap_or_else(|p| p.into_inner()).0;
    }
    let read = done(&now);
    match &now.list {
        Some((_, list)) => (list.clone(), read),
        // Still being read: what the Start menu alone has.
        None => {
            drop(now);
            let mut list = Vec::new();
            for dir in shortcut_dirs() {
                walk(&dir, 0, &mut list);
            }
            (list, true)
        }
    }
}

/// List the installed apps ahead of the first request, off the session's
/// thread: opening one is then a lookup in memory.
pub fn warm() {
    std::thread::spawn(|| apps(false));
}

/// A name nothing has: the brain also gets the taskbar's own names.
fn with_taskbar(error: String) -> String {
    if !error.starts_with("open_not_found") {
        return error;
    }
    let names: Vec<String> = shell::taskbar().into_iter().take(20).collect();
    if names.is_empty() {
        return error;
    }
    format!("{error}; on the taskbar: {}", names.join(" | "))
}

fn shell_open_now(target: &HSTRING, args: &HSTRING) -> Result<(), String> {
    // SAFETY: a COM apartment for this thread (the shell needs one), then a
    // plain ShellExecute of a link, folder, shortcut or listed app; strings
    // live for the call.
    let r = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteW(None, w!("open"), target, args, PCWSTR::null(), SW_SHOWNORMAL)
    };
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("open: Windows could not open it (code {})", r.0 as isize))
    }
}

/// Start a Store app by its id, as the Store and the Start menu do: it does
/// not go through what is registered for files and links.
fn store_open_now(id: &HSTRING) -> Result<(), String> {
    // SAFETY: a COM apartment for this thread, then one call on an interface
    // that lives to the end of the block; the strings live for the call.
    let r = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        CoCreateInstance::<_, IApplicationActivationManager>(&ApplicationActivationManager, None, CLSCTX_ALL)
            .and_then(|m| m.ActivateApplication(id, PCWSTR::null(), AO_NONE))
    };
    r.map(|_| ())
        .map_err(|e| format!("open: Windows could not open it (code {:#010x})", e.code().0))
}

#[doc(hidden)]
pub fn store_open(id: &str, app: &str) -> Result<&'static str, String> {
    let id = HSTRING::from(id);
    open_by(move || store_open_now(&id), "open-app", app)
}

/// Open an installed app one way; when Windows refuses, the other ways it
/// has (`launch::ways`), and nothing else in its place.
fn open_app(target: &str, first: Way, app: &str) -> Result<&'static str, String> {
    let mut by = |way: &Way| match way {
        Way::Listed(s) => shell_open(&HSTRING::from(s), "", "open-app", app),
        Way::Link(s) => shell_open(&HSTRING::from(s), "", "open-link", ""),
        Way::Store(id) => store_open(id, app),
    };
    let error = match by(&first) {
        Err(e) if launch::try_another(&e) => e,
        done => return done,
    };
    let installed: Vec<(String, String)> = apps(true).0.into_iter().map(|(n, s)| (n, s.to_string())).collect();
    let (name, ways) = launch::ways(target, &installed, &answers);
    launch::open_another(name.as_deref(), &ways, (&first, error), &mut by, &mut |l| {
        super::app::log(&l)
    })
}

/// ShellExecute can take many seconds (a browser starting, a link handed to
/// a running browser): it runs on a thread of its own, and after
/// `OPEN_WAIT` the step reports success while the app keeps starting, so
/// the session is never blocked (a blocked session missed the brain's
/// keepalive and the Live conversation dropped).
const OPEN_WAIT: Duration = Duration::from_millis(1500);
/// How long to look for the window of what was opened, from the start.
const SEEN_WAIT: Duration = Duration::from_millis(2500);
/// The same for a link once Windows took it: a browser that is open already
/// may show it without anything a window list tells.
const LINK_SEEN_WAIT: Duration = Duration::from_millis(1200);
/// Between two looks.
const LOOK_EVERY: Duration = Duration::from_millis(15);

/// A program that was started and had shown no window when `open` answered
/// ("open-starting"): when, what was in front, and the windows there were.
struct Awaited {
    since: Instant,
    front: isize,
    before: Vec<(isize, String)>,
}

static AWAITED: Mutex<Option<Awaited>> = Mutex::new(None);

fn awaited() -> MutexGuard<'static, Option<Awaited>> {
    AWAITED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How long after it was started a program's window is still waited for.
const COMES: Duration = Duration::from_secs(12);

/// The commands that came with the `open` are over: a later request is not
/// held back for a program that never showed a window (one that lives in
/// the tray).
pub fn forget() {
    *awaited() = None;
}

/// Before keys or text go out: the window of the program that was started
/// by an `open` sent together with them is in front, or they do not go out.
///
/// 0.9.16 on a laptop: "open Notepad and write ..." started Notepad, which
/// took longer than `SEEN_WAIT` to show; Ctrl+N and the text went to File
/// Explorer, which was still in front. A pause of a fixed length between the
/// lines cannot know how slow a PC is; the window itself can be seen.
pub fn came() -> Result<(), String> {
    let Some(a) = awaited().take() else {
        return Ok(());
    };
    let was: Vec<isize> = a.before.iter().map(|(h, _)| *h).collect();
    loop {
        let now = window::front();
        let open: Vec<(isize, bool)> = window::list().iter().map(|(h, w)| (*h, w.minimized)).collect();
        let retitled = a.before.iter().any(|(h, t)| *h == now && *t != probe::title(now));
        match launch::came(&was, a.front, now, &open, retitled) {
            launch::Came::Window(h) => {
                if now != h && !window::seen(|| window::front() == h, Duration::from_millis(150)) {
                    let _ = window::switch_to(probe::hwnd(h));
                }
                cue::arrived(probe::hwnd(h));
                return Ok(());
            }
            // The person brought another window forward: theirs to say.
            launch::Came::Other => return Ok(()),
            launch::Came::NotYet => {}
        }
        if a.since.elapsed() > COMES {
            return Err(
                "open_not_front: the program that was opened has not shown its window, so nothing was typed".into(),
            );
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

/// Open it and see it open: `via` as soon as its window is there and in
/// front, "open-starting" when Windows took the request but no window came
/// yet. `app`: its name, to show it on the taskbar meanwhile.
fn shell_open(target: &HSTRING, args: &str, via: &'static str, app: &str) -> Result<&'static str, String> {
    let (target, args) = (target.clone(), HSTRING::from(args));
    open_by(move || shell_open_now(&target, &args), via, app)
}

/// The same for any call that asks Windows to start something.
fn open_by(
    start: impl FnOnce() -> Result<(), String> + Send + 'static,
    via: &'static str,
    app: &str,
) -> Result<&'static str, String> {
    *awaited() = None;
    let before: Vec<(isize, String)> = window::list().into_iter().map(|(h, w)| (h, w.title)).collect();
    let front = window::front();
    let since = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(start());
    });
    cue::starting(app);
    // A tab opened in a window that was in front already: its title changes.
    let in_a_tab = via != "open-app";
    let mut taken = false;
    let arrived = |h: isize| {
        cue::arrived(probe::hwnd(h));
        Ok(via)
    };
    loop {
        if !taken {
            match rx.try_recv() {
                Ok(r) => {
                    r?;
                    taken = true;
                }
                Err(TryRecvError::Disconnected) => taken = true,
                Err(TryRecvError::Empty) => {}
            }
        }
        let now = window::front();
        if now != front && window::list().iter().any(|(h, _)| *h == now) {
            return arrived(now);
        }
        if in_a_tab && taken && before.iter().any(|(h, t)| *h == now && *t != probe::title(now)) {
            return arrived(now);
        }
        // Opened behind the others: Windows keeps the front for the app
        // that had it. It gets a moment to come forward by itself.
        let new = |(h, w): &&(isize, OpenWindow)| !w.minimized && !before.iter().any(|(b, _)| b == h);
        if let Some((h, _)) = window::list().iter().find(new) {
            if !window::seen(|| window::front() == *h, Duration::from_millis(150)) {
                let _ = window::switch_to(probe::hwnd(*h));
            }
            return arrived(*h);
        }
        let wait = match (taken, via) {
            (false, _) => OPEN_WAIT,
            (true, "open-link") => LINK_SEEN_WAIT,
            _ => SEEN_WAIT,
        };
        if since.elapsed() >= wait {
            if via == "open-app" {
                // Its window is still to come: keys are held back for it.
                *awaited() = Some(Awaited {
                    since,
                    front,
                    before: before.clone(),
                });
            }
            return Ok("open-starting");
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

/// Make the folder `name` in `place` and show it selected in File Explorer.
/// One that is there already is left alone.
pub fn make_folder(place: &Path, name: &str) -> Result<&'static str, String> {
    let path = place.join(name);
    match std::fs::create_dir(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!(
                "folder_exists: there is already something named {name:?} there"
            ));
        }
        Err(e) => return Err(format!("folder_failed: {e}")),
    }
    if !shell::reveal(&path) {
        let _ = shell_open(&HSTRING::from(place.as_os_str()), "", "open-folder", "");
    }
    Ok("new-folder")
}

pub(super) fn known_folder(f: KnownFolder) -> Result<HSTRING, String> {
    let id = match f {
        KnownFolder::OneDrive => {
            // Windows names a folder for it whether anyone signed in or not;
            // the account itself tells.
            return ["Personal", "Business1"]
                .iter()
                .filter_map(|a| {
                    let key = format!(r"Software\Microsoft\OneDrive\Accounts\{a}");
                    reg_text(HKEY_CURRENT_USER, &key, "UserFolder")
                })
                .find(|p| Path::new(p).is_dir())
                .map(HSTRING::from)
                .ok_or("onedrive_off: no OneDrive account is set up on this computer".into());
        }
        KnownFolder::Screenshots => &FOLDERID_Screenshots,
        KnownFolder::Downloads => &FOLDERID_Downloads,
        KnownFolder::Documents => &FOLDERID_Documents,
        KnownFolder::Desktop => &FOLDERID_Desktop,
        KnownFolder::Pictures => &FOLDERID_Pictures,
        KnownFolder::Music => &FOLDERID_Music,
        KnownFolder::Videos => &FOLDERID_Videos,
    };
    // SAFETY: the returned string is copied, then freed by the PWSTR's owner below.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(|e| match f {
            KnownFolder::Screenshots => "files_folder: Windows has no folder of screenshots yet".to_string(),
            _ => format!("open: folder: {e}"),
        })?;
        let s = p.to_hstring();
        CoTaskMemFree(Some(p.0 as _));
        Ok(s)
    }
}

/// Has Windows an app for links of this scheme ("whatsapp", "spotify")? An
/// app registers one under HKEY_CLASSES_ROOT\<scheme> with a "URL Protocol"
/// value; without it ShellExecute would only ask which app to look for.
fn scheme_registered(scheme: &str) -> bool {
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    {
        return false;
    }
    let key = HSTRING::from(scheme);
    // SAFETY: a read of one value's presence; no buffer is passed.
    let r = unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            PCWSTR(key.as_ptr()),
            w!("URL Protocol"),
            RRF_RT_ANY,
            None,
            None,
            None,
        )
    };
    r == ERROR_SUCCESS
}

/// Does a program answer this scheme's links? The scheme can stay registered
/// after its app is gone, and Windows then refuses the link (error 31).
#[doc(hidden)]
pub fn answers(scheme: &str) -> bool {
    if !scheme_registered(scheme) {
        return false;
    }
    let ask = |what: ASSOCSTR| -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        // SAFETY: `size` is the buffer's length in characters; the strings
        // live for the call.
        let r = unsafe {
            AssocQueryStringW(
                ASSOCF_IS_PROTOCOL,
                what,
                &HSTRING::from(scheme),
                w!("open"),
                Some(PWSTR(buf.as_mut_ptr())),
                &mut size,
            )
        };
        r.is_ok().then(|| {
            let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        })
    };
    // A Store app has no program file here, only an id or a handler.
    ask(ASSOCSTR_EXECUTABLE).is_some_and(|exe| Path::new(&exe).is_file())
        || [ASSOCSTR_APPID, ASSOCSTR_DELEGATEEXECUTE]
            .into_iter()
            .any(|w| ask(w).is_some_and(|s| !s.is_empty()))
}

/// A text value of the registry ("" is the key's default value).
fn reg_text(root: HKEY, key: &str, value: &str) -> Option<String> {
    let (key, value) = (HSTRING::from(key), HSTRING::from(value));
    let mut buf = [0u16; 1024];
    let mut size = size_of_val(&buf) as u32;
    // SAFETY: `size` is the buffer's size in bytes; the strings live for the call.
    let r = unsafe {
        RegGetValueW(
            root,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as _),
            Some(&mut size),
        )
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end])).filter(|s| !s.is_empty())
}

/// What Windows opens web links with.
fn default_browser_id() -> Option<String> {
    reg_text(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
        "ProgId",
    )
}

/// A browser's program file, from where Windows registers it.
fn browser_exe(b: &Browser) -> Option<String> {
    let key = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{}", b.exe);
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(|root| reg_text(root, &key, ""))
        .map(|p| p.trim_matches('"').to_string())
        .find(|p| {
            let p = Path::new(p);
            p.is_file() && p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(b.exe))
        })
}

fn local_state(b: &Browser) -> Option<String> {
    let file = Path::new(&std::env::var_os("LOCALAPPDATA")?)
        .join(b.data)
        .join("Local State");
    (std::fs::metadata(&file).ok()?.len() < 32 * 1024 * 1024)
        .then(|| std::fs::read_to_string(&file).ok())
        .flatten()
}

/// The browser in one of its profiles; None when there is no profile to
/// choose, so it opens like any app.
fn open_profile(b: &'static Browser, asked: Option<&str>) -> Result<Option<&'static str>, String> {
    let all = local_state(b).map(|s| launch::profiles(&s)).unwrap_or_default();
    let open_now = window::list().iter().any(|(_, w)| w.exe.eq_ignore_ascii_case(b.exe));
    let Some(dir) = launch::pick_profile(b, &all, asked, open_now)? else {
        return Ok(None);
    };
    let Some(exe) = browser_exe(b) else { return Ok(None) };
    // `dir` is one of the browser's own folders, letters and digits only.
    let via = shell_open(
        &HSTRING::from(exe),
        &format!("--profile-directory=\"{dir}\""),
        "open-app",
        b.name,
    )?;
    let front = window::front();
    let came = via != "open-starting"
        && window::list()
            .iter()
            .any(|(h, w)| *h == front && w.exe.eq_ignore_ascii_case(b.exe));
    *PROFILE_OF.lock().unwrap_or_else(|p| p.into_inner()) = came.then_some((front, dir));
    Ok(Some(via))
}

/// The window of the profile opened last, and its folder. Nothing on a
/// browser's window says whose profile it is.
static PROFILE_OF: Mutex<Option<(isize, String)>> = Mutex::new(None);

/// `open TARGET` for a web page, when the window in front is that browser on
/// a new, empty page: the window, and the address to go to in it. Opening
/// the browser and then searching left the empty page beside the search
/// (0.9.18). A page with something on it is left alone.
pub fn in_blank_page(target: &str) -> Option<(isize, String)> {
    let (head, url) = launch::web_page(target)?;
    let (h, w) = window::list().into_iter().next()?;
    if h != window::front() || w.minimized || !launch::blank_page(&w.title) {
        return None;
    }
    let (name, profile) = launch::split_profile(&head);
    let b = if launch::is_any_browser(name) {
        launch::browser_by_prog_id(&default_browser_id()?)?
    } else {
        launch::browser_named(name)?
    };
    if !w.exe.eq_ignore_ascii_case(b.exe) {
        return None;
    }
    if profile.is_some() {
        let all = local_state(b).map(|s| launch::profiles(&s)).unwrap_or_default();
        let asked = launch::pick_profile(b, &all, profile, true).ok()?;
        let known = PROFILE_OF.lock().unwrap_or_else(|p| p.into_inner()).clone();
        // Whose window it is has to be known, not guessed.
        if let Some(dir) = asked
            && known != Some((h, dir))
        {
            return None;
        }
    }
    Some((h, url))
}

/// Has the page in window `h` something on it now? Waited for as long as a
/// link's page is.
pub fn page_came(h: isize) -> bool {
    window::seen(|| !launch::blank_page(&probe::title(h)), LINK_SEEN_WAIT)
}

/// `url` in the browser `head` names ("Edge", "Chrome profile Work"): a new
/// tab where it is open already, and in the profile asked for.
fn page_in(head: &str, url: &str) -> Result<&'static str, String> {
    let (name, profile) = launch::split_profile(head);
    let id = launch::is_any_browser(name).then(default_browser_id).flatten();
    let b = match id.as_deref().and_then(launch::browser_by_prog_id) {
        Some(b) => b,
        None if launch::is_any_browser(name) => return shell_open(&HSTRING::from(url), "", "open-link", ""),
        None => launch::browser_named(name).ok_or("open_not_found: no such browser")?,
    };
    let all = local_state(b).map(|s| launch::profiles(&s)).unwrap_or_default();
    let open_now = window::list().iter().any(|(_, w)| w.exe.eq_ignore_ascii_case(b.exe));
    let dir = launch::pick_profile(b, &all, profile, open_now)?;
    let exe = browser_exe(b).ok_or_else(|| format!("open_not_found: {} is not installed", b.name))?;
    // `dir` is one of the browser's own folders, letters and digits only, and
    // `browser_page` lets no quote or space into `url`.
    let args = match dir {
        Some(dir) => format!("--profile-directory=\"{dir}\" \"{url}\""),
        None => format!("\"{url}\""),
    };
    shell_open(&HSTRING::from(exe), &args, "open-link", b.name)
}

/// The default browser when it is none of `launch::BROWSERS`: its own
/// program file as Windows registers it, or a blank search page.
fn open_other_browser(id: Option<String>) -> Result<&'static str, String> {
    let exe = id
        .filter(|id| {
            id.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        })
        .and_then(|id| reg_text(HKEY_CLASSES_ROOT, &format!(r"{id}\shell\open\command"), ""))
        .and_then(|c| launch::program_of(&c))
        .filter(|p| Path::new(p).is_file());
    let Some(exe) = exe else {
        return shell_open(&HSTRING::from("https://www.google.com"), "", "open-link", "");
    };
    let file = Path::new(&exe).file_name().map(|f| f.to_string_lossy().to_string());
    if let Some((h, _)) = window::list().iter().find(|(_, w)| Some(&w.exe) == file.as_ref()) {
        return show_window(*h);
    }
    shell_open(&HSTRING::from(exe), "", "open-app", "")
}

/// Bring an open window to the front and point at it.
fn show_window(h: isize) -> Result<&'static str, String> {
    window::switch_to(probe::hwnd(h))?;
    cue::arrived(probe::hwnd(h));
    Ok("open-switch")
}

/// A folder, or a document in its own program. One that is open already
/// comes to the front.
fn open_item(path: &Path) -> Result<&'static str, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if path.is_dir() {
        // The title is "Trip", "Trip - File Explorer" or "Trip and 1 more tab";
        // which folder of that name it is, the window itself knows.
        let open = window::list()
            .into_iter()
            .find(|(h, w)| w.folder && w.title.starts_with(&name) && shell::shows(*h, path));
        if let Some((h, _)) = open {
            return show_window(h);
        }
        return shell_open(&HSTRING::from(path.as_os_str()), "", "open-folder", "");
    }
    if !launch::is_document(&name) {
        return Err("denied: Windolive opens documents, not programs or scripts, by their file".into());
    }
    shell_open(&HSTRING::from(path.as_os_str()), "", "open-file", "")
}

/// Start or switch to `target` (see `crate::launch`). Returns `observed.via`.
pub fn open(target: &str) -> Result<&'static str, String> {
    if let Some((at, words)) = launch::file_search(target) {
        let path = match at {
            Some(f) => known_folder(f)?.to_string(),
            None => std::env::var("USERPROFILE").map_err(|_| "open: no user folder".to_string())?,
        };
        let link = launch::search_link(&path, words);
        return shell_open(&HSTRING::from(link), "", "open-folder", "");
    }
    if target.trim().eq_ignore_ascii_case("last recording") {
        let video = super::record::last().ok_or("open_not_found: there is no screen recording on this computer")?;
        return open_item(&video);
    }
    if target.trim().eq_ignore_ascii_case("recordings folder") {
        // The folder the last recording is in: the one the person asks for
        // right after making it. With no recording yet, Windows' own folder.
        let folder = super::record::folder()
            .ok_or("open_not_found: there is no folder of screen recordings on this computer")?;
        return open_item(&folder);
    }
    if let Some(link) = launch::store_search(target) {
        return shell_open(&HSTRING::from(link), "", "open-app", "");
    }
    if let Some(page) = launch::browser_page(target) {
        let (head, url) = page?;
        return page_in(head, &url);
    }
    if let Some(new) = launch::new_folder(target) {
        let (at, name) = new?;
        return make_folder(&super::files::dir(&at)?, name);
    }
    if launch::inside_folder(target) {
        return open_item(&super::files::item(target)?);
    }
    // A link needs no list of what is installed or open.
    if let Some(Ok(Launch::Link(url))) = launch::direct(target) {
        return shell_open(&HSTRING::from(url), "", "open-link", "");
    }
    let (name, profile) = launch::split_profile(target);
    let mut target = target;
    let browser = if launch::is_any_browser(name) {
        let id = default_browser_id();
        match id.as_deref().and_then(launch::browser_by_prog_id) {
            Some(b) => Some(b),
            None => return open_other_browser(id),
        }
    } else {
        launch::browser_named(name)
    };
    if let Some(b) = browser {
        if let Some(via) = open_profile(b, profile)? {
            return Ok(via);
        }
        target = b.name;
    } else if profile == Some("?") {
        target = name;
    }
    let windows = window::list();
    // A folder that is open already is shown, not opened a second time.
    if let Some(i) = launch::open_folder_window(target, &windows.iter().map(|(_, w)| w.clone()).collect::<Vec<_>>()) {
        return window::act(probe::hwnd(windows[i].0), WindowAction::Front).and_then(|_| show_window(windows[i].0));
    }
    let named: Vec<(String, String)> = windows.iter().map(|(_, w)| (w.exe.clone(), w.title.clone())).collect();
    // Nor does a folder, or a refusal.
    let (mut installed, just_read) = match launch::direct(target) {
        Some(_) => (Vec::new(), true),
        None => apps(false),
    };
    let pick = |installed: &AppList| {
        let names: Vec<String> = installed.iter().map(|(n, _)| n.clone()).collect();
        launch::resolve_with(target, &named, &names, &answers)
    };
    let mut found = pick(&installed);
    if !just_read && matches!(&found, Err(e) if e.starts_with("open_not_found")) {
        installed = apps(true).0;
        found = pick(&installed);
    }
    if matches!(&found, Err(e) if e.starts_with("open_not_found"))
        && let Ok(dir) = launch::place(target).and_then(|p| super::files::dir(&p))
    {
        return open_item(&dir); // "Desktop Trip", or just the folder's name
    }
    match found.map_err(with_taskbar)? {
        Launch::Link(url) if url.starts_with("https:") => shell_open(&HSTRING::from(url), "", "open-link", ""),
        // An app by its own link.
        Launch::Link(url) => open_app(target, Way::Link(url), ""),
        Launch::Folder(f) => shell_open(&known_folder(f)?, "", "open-folder", ""),
        Launch::Shortcut(i) => open_app(target, Way::Listed(installed[i].1.to_string()), &installed[i].0),
        Launch::System(exe) => shell_open(&HSTRING::from(exe), "", "open-app", target),
        Launch::Switch(i) => show_window(windows[i].0),
    }
}
