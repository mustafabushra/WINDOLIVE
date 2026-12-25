//! Recording the screen: with Windolive's own recorder (`film`), and only
//! where Windows has no video encoder with Windows' Game Bar. Its shortcut
//! (Win+Alt+R) is a switch: pressed a second time "to be sure", it stops the
//! recording that had just begun. So the state is looked at before each press:
//! while Game Bar records, it holds the video it writes open.

use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use crate::launch::KnownFolder;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_AppCaptures, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

/// The shortcut was pressed and no recording was seen: it is not pressed again,
/// in either direction. This is no proof that anything records.
static UNSEEN: AtomicBool = AtomicBool::new(false);
const GAME_BAR: [&str; 3] = ["cmd", "option", "r"];
const SHOWS: Duration = Duration::from_secs(5);
const PICKS: Duration = Duration::from_secs(4);
const ENDS: Duration = Duration::from_secs(6);

fn captures() -> Option<PathBuf> {
    // SAFETY: the returned string is copied, then freed once.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_AppCaptures, KF_FLAG_DEFAULT, None).ok()?;
        let path = PathBuf::from(p.to_hstring().to_os_string());
        CoTaskMemFree(Some(p.0 as _));
        Some(path)
    }
}

/// Is a video in `dir` being written now: changed lately, and held open?
pub fn writing_in(dir: &std::path::Path) -> bool {
    let Ok(files) = std::fs::read_dir(dir) else {
        return false;
    };
    let lately = |t: SystemTime| t.elapsed().is_ok_and(|d| d < Duration::from_secs(4 * 3600)) || t.elapsed().is_err();
    files.flatten().any(|f| {
        let path = f.path();
        path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
            && f.metadata().and_then(|m| m.modified()).is_ok_and(lately)
            // 32: another program has it open to write. A player only reads
            // it, and reading is shared (FILE_SHARE_READ | FILE_SHARE_DELETE).
            && std::fs::OpenOptions::new().read(true).share_mode(1 | 4).open(&path)
                .is_err_and(|e| e.raw_os_error() == Some(32))
    })
}

fn recording() -> bool {
    captures().is_some_and(|dir| writing_in(&dir))
}

/// Where recordings are: Videos, and the folders in it. The Snipping Tool's
/// has a name in the user's language, so it is not looked for by name.
fn places() -> Vec<PathBuf> {
    let videos = super::launch::known_folder(KnownFolder::Videos).map(|p| PathBuf::from(p.to_os_string()));
    let mut all: Vec<PathBuf> = videos.into_iter().collect();
    if let Some(inside) = all.first().and_then(|v| std::fs::read_dir(v).ok()) {
        all.extend(inside.flatten().map(|f| f.path()).filter(|p| p.is_dir()).take(200));
    }
    if let Some(c) = captures().filter(|c| !all.contains(c)) {
        all.push(c);
    }
    all
}

/// The newest video in `dirs`, by when it was made.
pub fn newest(dirs: &[PathBuf]) -> Option<PathBuf> {
    let video = |n: &str| n.to_ascii_lowercase().ends_with(".mp4");
    super::files::newest(dirs, video, |m| m.created().ok()).map(|(_, path)| path)
}

/// The last recording there is.
pub fn last() -> Option<PathBuf> {
    newest(&places())
}

/// The folder the last recording is in; with no recording yet, the first
/// place recordings go to.
pub fn folder() -> Option<PathBuf> {
    last()
        .and_then(|video| video.parent().map(PathBuf::from))
        .or_else(|| places().into_iter().find(|d| d.is_dir()))
}

/// Another program than Game Bar writes a recording now.
fn other() -> bool {
    snipping() || places().iter().any(|d| Some(d) != captures().as_ref() && writing_in(d))
}

/// Why it did not work, for the log: the kind of window, never its title.
fn front() -> String {
    let h = super::window::front();
    super::probe::class_name(super::probe::hwnd(h))
}

/// Windows' own Snipping Tool is up: it records a part of the screen.
fn snipping() -> bool {
    super::window::list().iter().any(|(_, w)| {
        let exe = w.exe.to_ascii_lowercase();
        !w.minimized && (exe.starts_with("snippingtool") || exe.starts_with("screenclippinghost"))
    })
}

/// Start or stop; `press` presses a shortcut once.
pub fn switch(
    on: bool,
    mut press: impl FnMut(&[&str]) -> Result<&'static str, String>,
) -> Result<&'static str, String> {
    if on {
        match super::film::start() {
            Ok(via) => return Ok(via),
            Err(e) => super::app::log(&format!("recorder: {e}")),
        }
        if super::shell::files_in_front() && snipping() {
            return Err("recording_pick: the recorder is open and waits for the user".into());
        }
    } else if let Some(ended) = super::film::stop() {
        return ended;
    }
    let now = recording();
    if on {
        if now {
            UNSEEN.store(false, Ordering::Relaxed);
            return Ok("record-already");
        }
        if super::shell::files_in_front() {
            // Game Bar records an app, never the desktop or a folder. The
            // Snipping Tool does, once the user has marked the part they want.
            super::app::log(&format!("recorder: in front: {}", front()));
            press(&["cmd", "shift", "r"])?;
            return Err(if super::window::seen(snipping, PICKS) {
                "recording_pick: the user marks the part of the screen to record, then presses Start".into()
            } else {
                "recording_unseen: Windows records an app, and none is in front".into()
            });
        }
        if UNSEEN.swap(false, Ordering::Relaxed) {
            // The shortcut is a switch: a second press would stop it.
            return Err("recording_unseen: the shortcut was pressed already and is not pressed again".into());
        }
        press(&GAME_BAR)?;
        if super::window::seen(recording, SHOWS) {
            return Ok("record-start");
        }
        super::app::log(&format!("recorder: nothing seen, in front: {}", front()));
        UNSEEN.store(true, Ordering::Relaxed);
        return Err("recording_unseen: the shortcut was pressed once, and no recording was seen to begin".into());
    }
    if !now {
        // Nothing is pressed for a recording that is not seen: the shortcut
        // would start one, and "stopped" would be a guess.
        return Err(if other() {
            "recording_other: another program records; only its own Stop button ends that".into()
        } else {
            "recording_none: nothing is being recorded".into()
        });
    }
    press(&GAME_BAR)?;
    if super::window::seen(|| !recording(), ENDS) {
        Ok("record-stop")
    } else {
        Err("recording_unseen: the shortcut was pressed once, and the recording was not seen to end".into())
    }
}
