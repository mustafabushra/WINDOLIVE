//! `window save_as "Desktop/Report"`: the document in front, saved under a
//! name in one of the user's folders. A person says it in one breath; by
//! mouse it is five steps through a program's own pages, and typing the name
//! twice or a Return too many ends in the wrong place. Here the program's
//! "Save as" shortcut opens Windows' own dialog, the whole path is typed
//! into its name field, and the file is looked for on the disk afterwards.
//! A file that is there already is never replaced.

use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, EnumChildWindows, EnumWindows, GetClassNameW, GetDlgCtrlID, GetWindowThreadProcessId, IsWindowVisible,
    PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_CHAR, WM_GETTEXT,
};
use windows::core::BOOL;

use super::{probe, shell, window};
use crate::launch;

const OPENS: Duration = Duration::from_secs(6);
const WRITES: Duration = Duration::from_secs(8);
/// The name field and the Save button of Windows' "Save as" dialog.
const NAME: i32 = 1001;
const SAVE: i32 = 1;
const CANCEL: i32 = 2;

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

/// Everything inside `parent`.
fn children(parent: HWND) -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, all: LPARAM) -> BOOL {
        // SAFETY: `all` is the vector below, alive during the call.
        unsafe { (*(all.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only runs during this call.
    unsafe {
        let _ = EnumChildWindows(Some(parent), Some(each), LPARAM(&mut all as *mut Vec<HWND> as isize));
    }
    all
}

fn shown(h: HWND) -> bool {
    // SAFETY: a plain read; a stale handle is not visible.
    unsafe { IsWindowVisible(h) }.as_bool()
}

/// The visible control `id` of class `kind` inside `dialog`.
fn control(dialog: HWND, id: i32, kind: &str) -> Option<HWND> {
    children(dialog)
        .into_iter()
        // SAFETY: a plain read of a window listed a moment ago.
        .find(|h| unsafe { GetDlgCtrlID(*h) } == id && class(*h) == kind && shown(*h))
}

/// The text of a control of another program, on one line.
fn text_of(h: HWND) -> String {
    let mut text = [0u16; 300];
    let mut n = 0usize;
    // SAFETY: Windows copies the text between the programs; the buffer
    // outlives the call, which gives up on a program that hangs.
    unsafe {
        SendMessageTimeoutW(
            h,
            WM_GETTEXT,
            WPARAM(text.len()),
            LPARAM(text.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut n),
        );
    }
    let line = String::from_utf16_lossy(text.get(..n).unwrap_or_default());
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The ending of the kind of file that is chosen in the Save as window.
fn ending(dialog: HWND) -> Option<String> {
    children(dialog)
        .into_iter()
        .filter(|h| class(*h) == "ComboBox" && shown(*h))
        .find_map(|h| launch::ending_of(&text_of(h)))
}

/// Close the Save as window as its Cancel does: nothing is saved, and the
/// document stays open.
fn cancel(dialog: HWND) {
    if let Some(cancel) = control(dialog, CANCEL, "Button") {
        // SAFETY: a click message for the button found a moment ago.
        let _ = unsafe { PostMessageW(Some(cancel), BM_CLICK, WPARAM(0), LPARAM(0)) };
    }
}

/// Write `text` into the name field the way a person's keys do, one
/// character at a time, each one taken before the next is sent, and read
/// the field back.
///
/// Setting the field's text in one message looked right and was not used:
/// a Save as window that opens with a name of its own in the field (the
/// Notepad of Windows 11 puts the note's first line there) saved under that
/// name, on a real PC in 0.9.16 and in the test that repeats it. Typed
/// characters are what the window is made to read.
fn fill(field: HWND, text: &str) -> bool {
    let send = |message: u32, w: usize, l: isize| {
        // SAFETY: a message to a field of another program; the call gives up
        // on a program that hangs.
        unsafe {
            SendMessageTimeoutW(field, message, WPARAM(w), LPARAM(l), SMTO_ABORTIFHUNG, 1500, None);
        }
    };
    // Everything in the field is selected, so the first character replaces it.
    send(EM_SETSEL, 0, -1);
    let units: Vec<u16> = text.encode_utf16().collect();
    for unit in &units {
        send(WM_CHAR, *unit as usize, 1);
    }
    let read = |field: HWND| {
        let mut back = vec![0u16; units.len() + 64];
        let mut n = 0usize;
        // SAFETY: Windows copies the text between the programs; the buffer
        // outlives the call.
        unsafe {
            SendMessageTimeoutW(
                field,
                WM_GETTEXT,
                WPARAM(back.len()),
                LPARAM(back.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                1500,
                Some(&mut n),
            );
        }
        back.truncate(n.min(back.len()));
        back
    };
    let mut back = read(field);
    if back.len() > units.len() && back.starts_with(&units) {
        // The field completed the name with one it knows and left its
        // addition selected: Backspace takes exactly that away.
        send(WM_CHAR, 0x08, 1);
        back = read(field);
    }
    back == units
}

/// The small window with a question or a reason that the program shows over
/// its Save as window (`dialog`) or its document after the save.
fn question(pid: u32, dialog: HWND) -> Option<HWND> {
    let front = probe::hwnd(window::front());
    (front != dialog && process(front) == pid && class(front) == "#32770" && control(front, NAME, "Edit").is_none())
        .then_some(front)
}

/// What that window says ("the path does not exist", "replace the file?"):
/// its own words, so the person hears the reason and not a guess. (0.9.13 on
/// a laptop: "saved" was said three times over such a window.) The newer
/// kind has no labels of its own, and is read as a screen reader does.
fn says(asks: HWND) -> String {
    let labels = children(asks)
        .into_iter()
        .filter(|h| class(*h) == "Static" && shown(*h));
    let mut words: Vec<String> = labels.map(text_of).filter(|t| !t.is_empty()).collect();
    if words.is_empty() {
        words = shell::texts(asks);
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

/// What is there when the Save as window was not seen: whose window is in
/// front, and the kinds of windows the program has. Kinds only, never a
/// title: a title can hold the document's name. It tells a shortcut that
/// never arrived from a dialog that opened behind something.
fn seen(pid: u32) -> String {
    unsafe extern "system" fn each(h: HWND, all: LPARAM) -> BOOL {
        // SAFETY: `all` is the vector below, alive during the call.
        unsafe { (*(all.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let front = probe::hwnd(window::front());
    // Another program's window is not described at all.
    let whose = if process(front) == pid {
        format!("a {} window of this program", class(front))
    } else {
        "a window of another program".to_string()
    };
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only runs during this call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut all as *mut Vec<HWND> as isize)) };
    let own: Vec<String> = all
        .into_iter()
        // SAFETY: a window handle from the enumeration above.
        .filter(|h| process(*h) == pid && unsafe { IsWindowVisible(*h) }.as_bool())
        .map(class)
        .take(8)
        .collect();
    format!(
        "in front: {whose}; this program shows: {}",
        if own.is_empty() {
            "nothing".into()
        } else {
            own.join(", ")
        }
    )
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
    let pid = process(probe::hwnd(front));
    press(keys)?;
    let began = Instant::now();
    let mut again = false;
    let (dialog, field) = loop {
        if let Some(d) = dialog_of(pid)
            && let Some(f) = control(d, NAME, "Edit")
        {
            break (d, f);
        }
        if began.elapsed() > OPENS {
            return Err(format!(
                "save_unseen: the program did not open its Save as window, asked {} ({})",
                if again { "twice" } else { "once" },
                seen(pid)
            ));
        }
        // A key Windows accepted is not always one the program read (seen
        // twice on the test machine, cause not known). The shortcut is
        // pressed once more only while the very same window is still in
        // front and no window of the program has opened: a Save as window
        // that is on its way takes no second one, so this cannot save twice.
        if !again && began.elapsed() > OPENS / 2 && window::front() == front {
            again = true;
            press(keys)?;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // The dialog fills in a name of its own just after it opens.
    std::thread::sleep(Duration::from_millis(250));
    let button = control(dialog, SAVE, "Button").ok_or("save_unseen: the Save as window has no Save button")?;
    let path = dir.join(launch::with_ending(name, ending(dialog).as_deref()));
    if path.is_dir() {
        // Windows would open that folder and save nothing.
        cancel(dialog);
        return Err("save_folder: a folder with that name is there".into());
    }
    if !fill(field, &path.to_string_lossy()) {
        // Nothing is left half done.
        cancel(dialog);
        return Err("save_unseen: the name could not be written into the Save as window".into());
    }
    // SAFETY: a click message for the button found a moment ago.
    unsafe { PostMessageW(Some(button), BM_CLICK, WPARAM(0), LPARAM(0)) }
        .map_err(|e| format!("save_unseen: Save could not be pressed ({e})"))?;
    if window::seen(|| there(&dir, name), WRITES) {
        Ok("save-as")
    } else {
        if let Some(asks) = question(pid, dialog) {
            // The person's to answer: it stays as it is.
            let said = says(asks);
            return Err(if said.is_empty() {
                "save_asks: the file is not there yet; the program may be asking something".into()
            } else {
                format!("save_asks: the file is not there; the program says: {said}")
            });
        }
        if shown(dialog) {
            // The window this step opened is not left behind.
            cancel(dialog);
            return Err("save_not: the Save as window did not save it and was closed; the document is open".into());
        }
        Err("save_asks: the file is not there yet; the program may be asking something".into())
    }
}
