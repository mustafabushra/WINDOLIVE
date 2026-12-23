//! `window save_as "Desktop/Report"`: the document in front, saved under a
//! name in one of the user's folders. A person says it in one breath; by
//! mouse it is five steps through a program's own pages, and typing the name
//! twice or a Return too many ends in the wrong place. Here the program's
//! "Save as" shortcut opens Windows' own dialog, the whole path goes into
//! its name field, and the file is looked for on the disk afterwards.
//! A file that is there already is never replaced.

use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, EnumChildWindows, GetClassNameW, GetDlgCtrlID, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
    SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_CLOSE, WM_GETTEXT, WM_SETTEXT,
};
use windows::core::{BOOL, HSTRING};

use super::{probe, window};
use crate::launch;

const OPENS: Duration = Duration::from_secs(6);
const WRITES: Duration = Duration::from_secs(8);
/// The name field and the Save button of Windows' "Save as" dialog.
const NAME: i32 = 1001;
const SAVE: i32 = 1;

fn class(h: HWND) -> String {
    let mut name = [0u16; 64];
    // SAFETY: a valid buffer.
    let n = unsafe { GetClassNameW(h, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..n])
}

fn process(h: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: a valid out value.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

/// The visible control `id` of class `kind` inside `dialog`.
fn control(dialog: HWND, id: i32, kind: &str) -> Option<HWND> {
    unsafe extern "system" fn each(h: HWND, all: LPARAM) -> BOOL {
        // SAFETY: `all` is the vector below, alive during the call.
        unsafe { (*(all.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only runs during this call.
    unsafe {
        let _ = EnumChildWindows(Some(dialog), Some(each), LPARAM(&mut all as *mut Vec<HWND> as isize));
        all.into_iter()
            .find(|h| GetDlgCtrlID(*h) == id && class(*h) == kind && IsWindowVisible(*h).as_bool())
    }
}

/// Put `text` into a field of another program and read it back.
fn fill(field: HWND, text: &str) -> bool {
    let text = HSTRING::from(text);
    let mut back = vec![0u16; text.len() + 2];
    // SAFETY: Windows copies both texts between the programs; the buffers
    // outlive the calls, which give up on a program that hangs.
    unsafe {
        SendMessageTimeoutW(
            field,
            WM_SETTEXT,
            WPARAM(0),
            LPARAM(text.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1500,
            None,
        );
        let mut n = 0usize;
        SendMessageTimeoutW(
            field,
            WM_GETTEXT,
            WPARAM(back.len()),
            LPARAM(back.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1500,
            Some(&mut n),
        );
        back.get(..n).is_some_and(|b| b == &text[..])
    }
}

/// What a small window of the program says, when one is in front after the
/// save ("the path does not exist", "replace the file?"): the words of its
/// labels, so the person hears the reason and not a guess. "" when there is
/// none. (0.9.13 on a laptop: "saved" was said three times over such a
/// window.)
fn says(pid: u32) -> String {
    unsafe extern "system" fn each(h: HWND, all: LPARAM) -> BOOL {
        // SAFETY: `all` is the vector below, alive during the call.
        unsafe { (*(all.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let front = probe::hwnd(window::front());
    if process(front) != pid || class(front) != "#32770" || control(front, NAME, "Edit").is_some() {
        return String::new();
    }
    let mut all: Vec<HWND> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    // SAFETY: the callback only runs during this call; the buffer outlives
    // each message, which gives up on a program that hangs.
    unsafe {
        let _ = EnumChildWindows(Some(front), Some(each), LPARAM(&mut all as *mut Vec<HWND> as isize));
        for h in all {
            if class(h) != "Static" || !IsWindowVisible(h).as_bool() {
                continue;
            }
            let mut text = [0u16; 300];
            let mut n = 0usize;
            SendMessageTimeoutW(
                h,
                WM_GETTEXT,
                WPARAM(text.len()),
                LPARAM(text.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                500,
                Some(&mut n),
            );
            let line = String::from_utf16_lossy(text.get(..n).unwrap_or_default());
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            if !line.is_empty() {
                words.push(line);
            }
        }
    }
    words.join(" ").chars().take(200).collect()
}

/// A file called `name`, with any ending, in `dir`.
fn there(dir: &Path, name: &str) -> bool {
    let name = name.to_lowercase();
    std::fs::read_dir(dir).is_ok_and(|files| {
        files.flatten().any(|f| {
            let path = f.path();
            let full = f.file_name().to_string_lossy().to_lowercase();
            path.is_file()
                && (full == name
                    || full
                        .rsplit_once('.')
                        .is_some_and(|(stem, ending)| stem == name && !ending.is_empty()))
        })
    })
}

fn dialog_of(pid: u32) -> Option<HWND> {
    let h = probe::hwnd(window::front());
    (process(h) == pid && class(h) == "#32770").then_some(h)
}

/// `press` presses a shortcut once, in the window in front.
pub fn save_as(
    target: &str,
    mut press: impl FnMut(&[&str]) -> Result<&'static str, String>,
) -> Result<&'static str, String> {
    let (place, name) = launch::save_name(target)?;
    let dir = super::files::dir(&place)?;
    let front = window::front();
    let exe = window::list()
        .into_iter()
        .find(|(h, _)| *h == front)
        .map(|(_, w)| w.exe)
        .unwrap_or_default();
    let keys = launch::save_keys(&exe).ok_or("save_app: this program's Save as is not known")?;
    if there(&dir, name) {
        return Err("save_exists: a file with that name is there already".into());
    }
    if dir.join(name).is_dir() {
        // The dialog would open that folder instead of saving, and the
        // window stays open (0.9.14 on a laptop: "not saved" twice).
        return Err("save_folder: a folder with that name is there, so no file was saved under it".into());
    }
    let pid = process(probe::hwnd(front));
    press(keys)?;
    let until = Instant::now() + OPENS;
    let (dialog, field) = loop {
        if let Some(d) = dialog_of(pid)
            && let Some(f) = control(d, NAME, "Edit")
        {
            break (d, f);
        }
        if Instant::now() > until {
            return Err("save_unseen: the program did not open its Save as window".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let path = dir.join(name);
    // The dialog fills in a name of its own just after it opens.
    std::thread::sleep(Duration::from_millis(250));
    let button = control(dialog, SAVE, "Button").ok_or("save_unseen: the Save as window has no Save button")?;
    if !fill(field, &path.to_string_lossy()) {
        return Err("save_unseen: the name could not be written into the Save as window".into());
    }
    // SAFETY: a click message for the button found a moment ago.
    unsafe { PostMessageW(Some(button), BM_CLICK, WPARAM(0), LPARAM(0)) }
        .map_err(|e| format!("save_unseen: Save could not be pressed ({e})"))?;
    if window::seen(|| there(&dir, name), WRITES) {
        Ok("save-as")
    } else {
        let said = says(pid);
        if dialog_of(pid) == Some(dialog) {
            // Windows did not take the name and asks nothing: the window is
            // closed again, so the next try does not start inside it.
            // SAFETY: a close message for the dialog this call opened.
            let _ = unsafe { PostMessageW(Some(dialog), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            Err("save_asks: Windows did not save under that name there, and I closed its Save as window again".into())
        } else if said.is_empty() {
            Err("save_asks: the file is not there yet; the program may be asking something".into())
        } else {
            Err(format!("save_asks: the file is not there; the program says: {said}"))
        }
    }
}
