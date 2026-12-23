//! The user's files, moved and copied by Windows itself. A person says "put
//! this file on the desktop"; dragging it there with the mouse lands wherever
//! the mouse is let go, and nothing says whether it arrived. Here the files
//! selected in the folder in front go to one of the user's own folders with
//! the shell's file operation: a file already there is never replaced, Ctrl+Z
//! takes it back, and what arrived is looked at afterwards.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FOF_RENAMEONCOLLISION, FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE,
    FOLDERID_RecycleBinFolder, FileOperation, IContextMenu, IEnumShellItems, IFileOperation, IShellItem,
    IShellItemArray, KF_FLAG_DEFAULT, SHCreateItemFromParsingName, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI,
    SHERB_NOSOUND, SHEmptyRecycleBinW, SHGetKnownFolderItem, SHQUERYRBINFO, SHQueryRecycleBinW, SIGDN_FILESYSPATH,
    SIGDN_NORMALDISPLAY, SVGIO_ALLVIEW, SVGIO_SELECTION,
};
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR, s};

use super::shell;
use crate::launch::{self, KnownFolder};

/// Looking at a selection.
const LOOK: Duration = Duration::from_secs(4);
/// A large file to another disk takes a while; Windows shows its progress.
const WORK: Duration = Duration::from_secs(40);

/// The files in `items`, by their full path. Things that are no files (This
/// PC, a phone's pictures) have none and are refused with the rest.
fn paths(items: &IShellItemArray) -> windows::core::Result<Vec<PathBuf>> {
    // SAFETY: documented calls; each name is copied, then freed once.
    unsafe {
        (0..items.GetCount()?)
            .map(|i| {
                let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let path = PathBuf::from(name.to_hstring().to_os_string());
                CoTaskMemFree(Some(name.0 as _));
                Ok(path)
            })
            .collect()
    }
}

/// What is selected in the folder in front (or on the desktop, when that is
/// in front, or no folder is open), and how many things that folder shows.
struct Selected {
    items: Option<IShellItemArray>,
    paths: Vec<PathBuf>,
    shown: i32,
}

fn selected() -> windows::core::Result<Selected> {
    let view = shell::front_folder()?;
    // SAFETY: a live view; false: nothing selected is not the folder itself.
    let (shown, items) = unsafe {
        // Counted first: with nothing selected, Explorer answers GetSelection
        // with "element not found", which reads like a failure.
        let any = view.ItemCount(SVGIO_SELECTION)? > 0;
        (
            view.ItemCount(SVGIO_ALLVIEW)?,
            any.then(|| view.GetSelection(false)).transpose()?,
        )
    };
    let paths = items.as_ref().map(paths).transpose()?.unwrap_or_default();
    Ok(Selected { items, paths, shown })
}

/// The files that are selected. A folder that could not be read is said to
/// be that, never "nothing is selected".
fn picked() -> Result<Vec<PathBuf>, String> {
    match shell::with_shell_for(LOOK, || Ok(selected().map(|s| (s.paths, s.shown)))) {
        None => Err("files_look: File Explorer did not answer in time".into()),
        Some(Err(e)) => Err(format!("files_look: the folder in front could not be read ({e})")),
        // Explorer goes on listing a file for a moment after it was moved away:
        // one that is gone is not selected.
        Some(Ok((paths, shown))) if !paths.iter().any(|p| p.exists()) => Err(format!(
            "files_none: no file is selected in the folder in front ({} in it)",
            shown
        )),
        Some(Ok((paths, _))) => Ok(paths),
    }
}

/// What the last move or copy put where, for "where is it?".
static LAST: Mutex<Option<PathBuf>> = Mutex::new(None);

const KNOWN: [KnownFolder; 6] = [
    KnownFolder::Desktop,
    KnownFolder::Downloads,
    KnownFolder::Documents,
    KnownFolder::Pictures,
    KnownFolder::Music,
    KnownFolder::Videos,
];
/// A folder with more than this in it is not looked through to the end.
const LOOK_AMONG: usize = 5000;

fn known(f: KnownFolder) -> Result<PathBuf, String> {
    Ok(PathBuf::from(super::launch::known_folder(f)?.to_os_string()))
}

/// The names in `dir`; only its folders when `dirs`. Hidden things are left
/// out: the user does not see them.
fn names_in(dir: &Path, dirs: bool) -> Vec<String> {
    use std::os::windows::fs::MetadataExt;
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .take(LOOK_AMONG)
        .filter(|e| {
            e.metadata()
                .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 == 0 && (!dirs || m.is_dir()))
        })
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect()
}

/// Every thing named `name` in the user's folders: right in them, else one
/// folder down.
fn anywhere(name: &str, dirs: bool, not_in: Option<&Path>) -> Vec<PathBuf> {
    let tops: Vec<PathBuf> = KNOWN.iter().filter_map(|f| known(*f).ok()).collect();
    let fits = |among: &[PathBuf]| -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = Vec::new();
        for dir in among.iter().filter(|d| Some(d.as_path()) != not_in) {
            let have = names_in(dir, dirs);
            // Several in one folder: each counts, so nobody guesses.
            let hits = match crate::names::file(name, &have) {
                Ok(one) => vec![one],
                Err(0) => vec![],
                Err(_) => have
                    .into_iter()
                    .filter(|h| crate::names::file(name, std::slice::from_ref(h)).is_ok())
                    .collect(),
            };
            for path in hits.iter().map(|h| dir.join(h)) {
                if !found.contains(&path) {
                    found.push(path);
                }
            }
        }
        found
    };
    let found = fits(&tops);
    if !found.is_empty() {
        return found;
    }
    let below: Vec<PathBuf> = tops
        .iter()
        .flat_map(|t| names_in(t, true).into_iter().map(|n| t.join(n)))
        .take(400)
        .collect();
    fits(&below)
}

fn only(mut found: Vec<PathBuf>, name: &str, missing: &str) -> Result<PathBuf, String> {
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(format!("{missing}: nothing named {name:?} in the user's folders")),
        n => {
            let at: Vec<String> = found.iter().take(6).map(|p| spoken(p.parent().unwrap_or(p))).collect();
            Err(format!(
                "files_choose: {n} things have that name, in: {}",
                at.join(" | ")
            ))
        }
    }
}

/// A folder as the lines name it: "Desktop/Trip".
fn spoken(dir: &Path) -> String {
    KNOWN
        .iter()
        .find_map(|f| {
            let rest = dir
                .strip_prefix(known(*f).ok()?)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            Some(if rest.is_empty() {
                format!("{f:?}")
            } else {
                format!("{f:?}/{rest}")
            })
        })
        .unwrap_or_else(|| {
            dir.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        })
}

/// The folder on disk that `place` means.
pub fn dir(place: &launch::Place) -> Result<PathBuf, String> {
    let mut inside = place.inside.iter();
    let mut at = match place.root {
        Some(f) => known(f)?,
        None => {
            let name = inside.next().ok_or("files_place: which folder?")?;
            only(anywhere(name, true, None), name, "files_folder")?
        }
    };
    for name in inside {
        let have = names_in(&at, true);
        at = match crate::names::file(name, &have) {
            Ok(found) => at.join(found),
            Err(0) => return Err(format!("files_folder: no folder named {name:?} in {}", spoken(&at))),
            Err(n) => return Err(format!("files_choose: {n} folders have that name in {}", spoken(&at))),
        };
    }
    Ok(at)
}

/// The folder or file `target` names: "Desktop/Trip", "Files/Report".
pub fn item(target: &str) -> Result<PathBuf, String> {
    let (at, name) = target
        .trim_end_matches('/')
        .rsplit_once('/')
        .ok_or("files_place: a folder and a name")?;
    if crate::names::normalize(at) == "files" {
        return only(anywhere(name, false, None), name, "files_missing");
    }
    let at = dir(&launch::place(at)?)?;
    match crate::names::file(name, &names_in(&at, false)) {
        Ok(found) => Ok(at.join(found)),
        Err(0) => Err(format!("files_missing: nothing named {name:?} in {}", spoken(&at))),
        Err(n) => Err(format!("files_choose: {n} things have that name in {}", spoken(&at))),
    }
}

pub(super) fn remember(p: Option<PathBuf>) {
    if let (Some(p), Ok(mut last)) = (p.filter(|p| p.exists()), LAST.lock()) {
        *last = Some(p);
    }
}

/// `window show_moved`: the folder the files went to, with the file selected.
pub fn show_moved() -> Result<&'static str, String> {
    let last = LAST.lock().ok().and_then(|l| l.clone()).filter(|p| p.exists());
    let last = last.ok_or("files_missing: nothing was moved, or it is not there any more")?;
    if shell::reveal(&last) {
        Ok("files-shown")
    } else {
        Err("files_look: File Explorer did not open the folder".into())
    }
}

/// `window move_files "Desktop/NAME > Downloads"`: the one thing in that
/// folder with that name, whatever is selected or in front. Without a folder
/// it is looked for in all of the user's. Nothing is moved when nothing has
/// the name, or several have.
fn send_named(what: &str, to: &str, copy: bool) -> Result<&'static str, String> {
    let dest = dir(&launch::place(to)?)?;
    let look = |dir: &Path| names_in(dir, false);
    let named = what.rsplit_once('/').map_or(what, |(_, n)| n).trim();
    let there = || crate::names::file(named, &look(&dest)).ok();
    let found = match what.rsplit_once('/') {
        Some((from, name)) if crate::names::normalize(from) != "files" => {
            let from = dir(&launch::place(from)?)?;
            if from == dest {
                return Err(format!("files_same: it is in {} already", spoken(&dest)));
            }
            match crate::names::file(name, &look(&from)) {
                Ok(f) => Ok(from.join(f)),
                Err(0) => Err(format!("files_missing: nothing named {name:?} in {}", spoken(&from))),
                Err(n) => Err(format!("files_choose: {n} things in {} have that name", spoken(&from))),
            }
        }
        _ => only(anywhere(named, false, Some(&dest)), named, "files_missing"),
    };
    let source = match found {
        Ok(f) => f,
        Err(e) => {
            if e.starts_with("files_missing")
                && let Some(file) = there()
            {
                remember(Some(dest.join(file)));
                return Err(format!("files_same: it is in {} already", spoken(&dest)));
            }
            return Err(e);
        }
    };
    if dest == source || dest.starts_with(&source) {
        return Err("files_place: a folder cannot go into itself".into());
    }
    let before = look(&dest);
    let (item, folder) = (HSTRING::from(source.as_os_str()), HSTRING::from(dest.as_os_str()));
    let done = shell::with_shell_for(WORK, move || {
        // SAFETY: documented shell interfaces, released when dropped.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&item, None)?;
            let folder: IShellItem = SHCreateItemFromParsingName(&folder, None)?;
            let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            work.SetOperationFlags(
                FOF_ALLOWUNDO | FOF_RENAMEONCOLLISION | FOF_NOCONFIRMATION | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI,
            )?;
            if copy {
                work.CopyItem(&item, &folder, PCWSTR::null(), None)?;
            } else {
                work.MoveItem(&item, &folder, PCWSTR::null(), None)?;
            }
            work.PerformOperations()?;
            Ok(!work.GetAnyOperationsAborted()?.as_bool())
        }
    });
    // A taken name got another one: what is new there is what arrived.
    let new = look(&dest).into_iter().find(|n| !before.contains(n));
    match (done, new) {
        (Some(true), Some(new)) if copy || !source.exists() => {
            remember(Some(dest.join(new)));
            Ok(if copy { "files-copy" } else { "files-move" })
        }
        _ => Err("files_failed: Windows did not finish it (the file may be open, large or protected)".into()),
    }
}

/// `window move_files "desktop"` and `window copy_files "desktop"`.
pub fn send(to: &str, copy: bool) -> Result<&'static str, String> {
    if let Some((what, to)) = to.rsplit_once(" > ") {
        return send_named(what.trim(), to.trim(), copy);
    }
    let dest = dir(&launch::place(to)?)?;
    let picked = picked()?;
    if !copy && picked.iter().all(|p| p.parent() == Some(dest.as_path())) {
        return Err(format!("files_same: it is in {} already", spoken(&dest)));
    }
    let (want, folder) = (picked.clone(), HSTRING::from(dest.as_os_str()));
    let done = shell::with_shell_for(WORK, move || {
        let now = selected()?;
        let Some(items) = now.items.filter(|_| now.paths == want) else {
            return Ok(false); // the selection changed in between: not these
        };
        // SAFETY: documented shell interfaces, released when dropped.
        unsafe {
            let folder: IShellItem = SHCreateItemFromParsingName(&folder, None)?;
            let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // A name that is taken gets another one ("a (2).txt"), so "yes to
            // all" never replaces anything.
            work.SetOperationFlags(
                FOF_ALLOWUNDO | FOF_RENAMEONCOLLISION | FOF_NOCONFIRMATION | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI,
            )?;
            if copy {
                work.CopyItems(&items, &folder)?;
            } else {
                work.MoveItems(&items, &folder)?;
            }
            work.PerformOperations()?;
            Ok(!work.GetAnyOperationsAborted()?.as_bool())
        }
    });
    let there = |p: &Path| p.file_name().is_some_and(|n| dest.join(n).exists());
    match done {
        Some(true)
            if picked
                .iter()
                .all(|p| there(p) && (copy || !p.exists() || p.parent() == Some(&dest))) =>
        {
            remember(picked[0].file_name().map(|n| dest.join(n)));
            Ok(if copy { "files-copy" } else { "files-move" })
        }
        _ => Err("files_failed: Windows did not finish it (the file may be open, large or protected)".into()),
    }
}

/// `window delete_files "Desktop/NAME"`: the one thing with that name, to the
/// Recycle Bin. The user was asked, once and by that name, before this line
/// ran. Nothing is touched when nothing has the name or several have, and one
/// of the user's main folders is never deleted. "Deleted" is said only when
/// the thing is gone from where it was.
pub fn delete(target: &str) -> Result<&'static str, String> {
    let source = item(target)?;
    if KNOWN
        .iter()
        .filter_map(|f| known(*f).ok())
        .any(|root| root.starts_with(&source))
    {
        return Err("files_kept: that is one of the user's main folders, which is never deleted".into());
    }
    let path = HSTRING::from(source.as_os_str());
    let done = shell::with_shell_for(WORK, move || {
        // SAFETY: documented shell interfaces, released when dropped.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&path, None)?;
            let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // To the Recycle Bin. Where a drive has none, Windows itself asks
            // before it destroys the file (the nuke warning).
            work.SetOperationFlags(
                FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE,
            )?;
            work.DeleteItem(&item, None)?;
            work.PerformOperations()?;
            Ok(!work.GetAnyOperationsAborted()?.as_bool())
        }
    });
    match done {
        Some(true) if !source.exists() => Ok("files-delete"),
        _ => Err("files_failed: Windows did not delete it (it may be open in a program, or protected)".into()),
    }
}

/// Is `shown`, a name as the Recycle Bin lists it, the thing called `name`?
/// The whole name, or the name without its ending on either side (Windows
/// hides endings for most people). Never a part of a name.
fn bin_name(shown: &str, name: &str) -> bool {
    let (shown, name) = (shown.trim().to_lowercase(), name.trim().to_lowercase());
    let stem = |s: &str| s.rsplit_once('.').map(|(a, _)| a.to_string());
    !name.is_empty() && (shown == name || stem(&shown).as_deref() == Some(&name) || stem(&name) == Some(shown))
}

/// The things in the Recycle Bin called `name`.
///
/// # Safety
/// On a thread with a COM apartment.
unsafe fn bin_items(name: &str) -> windows::core::Result<Vec<IShellItem>> {
    // SAFETY: documented shell interfaces; each name is copied, then freed once.
    unsafe {
        let bin: IShellItem = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        let all: IEnumShellItems = bin.BindToHandler(None, &BHID_EnumItems)?;
        let mut found = Vec::new();
        loop {
            let (mut one, mut got) = ([None], 0u32);
            all.Next(&mut one, Some(&mut got))?;
            let Some(item) = one[0].take().filter(|_| got == 1) else {
                return Ok(found);
            };
            let shown = item.GetDisplayName(SIGDN_NORMALDISPLAY)?;
            let text = shown.to_string().unwrap_or_default();
            CoTaskMemFree(Some(shown.0 as _));
            if bin_name(&text, name) {
                found.push(item);
            }
        }
    }
}

/// Windows' own "do it without a window" flag for a menu command.
const NO_WINDOW: u32 = 0x400;

/// `window undelete "NAME"`: the one thing with that name in the Recycle
/// Bin, back where it was deleted from, by the bin's own Restore command.
/// Nothing is touched when nothing has the name or several have, and
/// "restored" is said only when it has left the bin.
pub fn undelete(target: &str) -> Result<&'static str, String> {
    let name = target.rsplit_once('/').map_or(target, |(_, n)| n).trim().to_string();
    if name.is_empty() {
        return Err("bad_command: undelete needs a name".into());
    }
    let wanted = name.clone();
    let done = shell::with_shell_for(WORK, move || {
        // SAFETY: a COM apartment (with_shell_for); documented shell interfaces.
        unsafe {
            let found = bin_items(&wanted)?;
            if found.len() != 1 {
                return Ok(Err(found.len()));
            }
            let menu: IContextMenu = found[0].BindToHandler(None, &BHID_SFUIObject)?;
            let popup = CreatePopupMenu()?;
            let ran = menu
                .QueryContextMenu(popup, 0, 1, 0x7fff, CMF_NORMAL)
                .ok()
                .and_then(|()| {
                    menu.InvokeCommand(&CMINVOKECOMMANDINFO {
                        cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                        fMask: NO_WINDOW,
                        lpVerb: s!("undelete"),
                        nShow: SW_SHOWNORMAL.0,
                        ..Default::default()
                    })
                });
            let _ = DestroyMenu(popup);
            ran?;
            let until = std::time::Instant::now() + Duration::from_secs(4);
            loop {
                if bin_items(&wanted)?.is_empty() {
                    return Ok(Ok(true));
                }
                if std::time::Instant::now() > until {
                    return Ok(Ok(false));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
    match done {
        Some(Ok(true)) => Ok("files-undelete"),
        Some(Err(0)) => Err(format!("bin_missing: nothing named {name:?} is in the Recycle Bin")),
        Some(Err(_)) => Err(format!(
            "bin_choose: several things named {name:?} are in the Recycle Bin"
        )),
        _ => Err("bin_failed: Windows did not bring it back from the Recycle Bin".into()),
    }
}

/// How many things are in the Recycle Bin.
pub fn in_bin() -> Option<i64> {
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: a valid out structure with its size set; every drive.
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.ok()?;
    Some(info.i64NumItems)
}

/// Empty the Recycle Bin. The user was asked, once, before this line ran.
pub fn empty_bin() -> Result<&'static str, String> {
    if in_bin() == Some(0) {
        return Ok("bin-was-empty");
    }
    let quiet = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
    // SAFETY: no window, every drive.
    let _ = shell::with_shell_for(WORK, move || unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), quiet) });
    if in_bin() == Some(0) {
        Ok("bin-empty")
    } else {
        Err("bin: Windows did not empty the Recycle Bin".into())
    }
}
