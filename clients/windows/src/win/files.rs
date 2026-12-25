//! The user's files, moved and copied by Windows itself. A person says "put
//! this file on the desktop"; dragging it there with the mouse lands wherever
//! the mouse is let go, and nothing says whether it arrived. Here the files
//! selected in the folder in front go to one of the user's own folders with
//! the shell's file operation: a file already there is never replaced, Ctrl+Z
//! takes it back, and what arrived is looked at afterwards.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windolive_client_core::protocol::Found;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FOF_RENAMEONCOLLISION, FOF_SILENT,
    FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem, IShellItemArray,
    SHCreateItemFromParsingName, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW,
    SHQUERYRBINFO, SHQueryRecycleBinW, SIGDN_FILESYSPATH, SVGIO_ALLVIEW, SVGIO_SELECTION,
};
use windows::core::{HSTRING, PCWSTR};

use super::shell;
use crate::launch::{self, KnownFolder};

/// Windows writes a large screen's picture within a second or two.
const PICTURE: Duration = Duration::from_secs(6);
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

/// Explorer's "element not found" (HRESULT of ERROR_NOT_FOUND).
const NOT_FOUND: windows::core::HRESULT = windows::core::HRESULT(0x8007_0490_u32 as i32);

/// How often the selection emptied between its count and its fetch, since
/// the app started. Read by the Windows end-to-end test that moves a file
/// and asks again at once, to show that this is what happens there.
static EMPTIED: AtomicUsize = AtomicUsize::new(0);

pub fn emptied() -> usize {
    EMPTIED.load(Ordering::Relaxed)
}

/// `e`, with the question to Explorer that it answered.
fn at(step: &'static str) -> impl Fn(windows::core::Error) -> windows::core::Error {
    move |e| windows::core::Error::new(e.code(), format!("{step}: {}", e.message()))
}

fn selected() -> windows::core::Result<Selected> {
    let view = shell::front_folder().map_err(at("the folder's view"))?;
    // SAFETY: a live view; false: nothing selected is not the folder itself.
    let (shown, items) = unsafe {
        // Counted first: with nothing selected, Explorer answers GetSelection
        // with "element not found", which reads like a failure.
        let any = view.ItemCount(SVGIO_SELECTION).map_err(at("the selection's count"))? > 0;
        let items = match any.then(|| view.GetSelection(false)).transpose() {
            Ok(items) => items,
            // The count and the selection are two questions: a file moved
            // away a moment ago can leave the selection between them
            // (Windows CI, right after a move). Counted again, and only an
            // empty selection is taken as empty; anything else stays an error.
            Err(e) if e.code() == NOT_FOUND && view.ItemCount(SVGIO_SELECTION)? == 0 => {
                EMPTIED.fetch_add(1, Ordering::Relaxed);
                None
            }
            Err(e) => return Err(at("the selection")(e)),
        };
        (view.ItemCount(SVGIO_ALLVIEW).map_err(at("the folder's count"))?, items)
    };
    let paths = items
        .as_ref()
        .map(paths)
        .transpose()
        .map_err(at("the selected files' paths"))?
        .unwrap_or_default();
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

/// The folders a place is told by, "Pictures/Screenshots" before
/// "Screenshots".
fn named_places() -> impl Iterator<Item = KnownFolder> {
    KNOWN
        .into_iter()
        .chain([KnownFolder::Screenshots, KnownFolder::OneDrive])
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

/// The folders right inside `tops`.
fn below(tops: &[PathBuf]) -> Vec<PathBuf> {
    tops.iter()
        .flat_map(|t| names_in(t, true).into_iter().map(|n| t.join(n)))
        .take(400)
        .collect()
}

/// The one thing in `dir` that is named `name`: by its exact name, or by the
/// words of it. How many fit, when that is not one.
fn named_in(dir: &Path, name: &str) -> Result<PathBuf, usize> {
    let exact = dir.join(name);
    if launch::takes_name(name) && exact.exists() {
        return Ok(exact);
    }
    crate::names::file(name, &names_in(dir, false)).map(|n| dir.join(n))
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
    fits(&below(&tops))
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
    named_places()
        .find_map(|f| {
            let rest = dir
                .strip_prefix(known(f).ok()?)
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
        // "The pictures folder in OneDrive" is named "Pictures" on the disk.
        let on_disk = || launch::folder(&crate::names::normalize(name)).map(|f| format!("{f:?}"));
        let found = crate::names::file(name, &have);
        at = match found.or_else(|n| on_disk().filter(|d| have.contains(d)).ok_or(n)) {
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
    match named_in(&at, name) {
        Ok(found) => Ok(found),
        Err(0) => Err(format!("files_missing: nothing named {name:?} in {}", spoken(&at))),
        Err(n) => Err(format!("files_choose: {n} things have that name in {}", spoken(&at))),
    }
}

pub(super) fn remember(p: Option<PathBuf>) {
    if let (Some(p), Ok(mut last)) = (p.filter(|p| p.exists()), LAST.lock()) {
        *last = Some(p);
    }
}

/// What the last `latest_file` found, until its result is written.
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

pub fn found() -> Option<Found> {
    FOUND.lock().ok()?.take()
}

/// The newest file in `dirs` that `fits` by its name, by the time `when`
/// tells. Hidden files are left out, and every file is looked at, since the
/// newest can be listed last.
pub(super) fn newest(
    dirs: &[PathBuf],
    fits: impl Fn(&str) -> bool,
    when: impl Fn(&Metadata) -> Option<SystemTime>,
) -> Option<(SystemTime, PathBuf)> {
    use std::os::windows::fs::MetadataExt;
    dirs.iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|files| files.flatten())
        .filter(|f| fits(&f.file_name().to_string_lossy()))
        .filter_map(|f| {
            let m = f.metadata().ok()?;
            let shown = m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 == 0;
            Some((when(&m).filter(|_| shown)?, f.path()))
        })
        .max()
}

/// When a file came to be what and where it is: a copied or downloaded one
/// is new by the time it was made here, an edited one by its last change.
fn came_about(m: &Metadata) -> Option<SystemTime> {
    m.created().ok().max(m.modified().ok())
}

/// `window latest_file "Downloads/pdf"`: the newest file of that kind there
/// (else one folder down), or in all of the user's folders. Nothing is
/// touched; the result tells its name and its time (`Device::found`).
pub fn latest(target: &str) -> Result<&'static str, String> {
    let asked = launch::latest(target)?;
    let look = |dirs: &[PathBuf]| newest(dirs, |n| launch::of_kind(asked.kind, n), came_about);
    let (found, place) = match &asked.at {
        Some(at) => {
            let dir = [dir(at)?];
            (look(&dir).or_else(|| look(&below(&dir))), spoken(&dir[0]))
        }
        None => {
            let shots = known(KnownFolder::Screenshots).ok();
            let mut dirs: Vec<PathBuf> = KNOWN.iter().filter_map(|f| known(*f).ok()).chain(shots).collect();
            dirs.extend(below(&dirs));
            (look(&dirs), "the user's folders".to_string())
        }
    };
    let (at, path) = found.ok_or_else(|| format!("files_no_latest: no {} in {place}", asked.kind))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
    let found = Found {
        name: format!("{}/{name}", spoken(path.parent().unwrap_or(&path))),
        at: at.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()),
    };
    if let Ok(mut last) = FOUND.lock() {
        *last = Some(found);
    }
    Ok("files-latest")
}

/// `window select_file "Desktop/NAME"`: its folder, with the file selected
/// in it. It is not opened.
pub fn select(target: &str) -> Result<&'static str, String> {
    if shell::reveal(&item(target)?) {
        Ok("files-shown")
    } else {
        Err("files_look: File Explorer did not open the folder".into())
    }
}

/// Win+PrintScreen, by `press`: "taken" only once the picture's file is
/// there. (0.9.18 on a laptop: said four times, and no new file.)
pub fn screenshot(press: impl FnOnce() -> Result<&'static str, String>) -> Result<&'static str, String> {
    // The folder is made with the first picture.
    let last = || {
        let dir = known(KnownFolder::Screenshots).ok()?;
        newest(&[dir], |n| launch::of_kind("image", n), came_about)
    };
    let before = last();
    press()?;
    let new = || last().filter(|now| Some(now) != before.as_ref());
    if super::window::seen(|| new().is_some(), PICTURE) {
        remember(new().map(|(_, p)| p));
        return Ok("picture-saved");
    }
    Err("shot_none: Windows saved no new picture in its Screenshots folder".into())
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
            match named_in(&from, name) {
                Ok(f) => Ok(f),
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

/// What was renamed last: what it is now, and what it was.
static RENAMED: Mutex<Option<(PathBuf, PathBuf)>> = Mutex::new(None);

/// `window rename_file "Desktop/OLD > NEW"`, or `"NEW"` for the one file that
/// is selected. A name that is taken there already is never given twice, and
/// it is looked at afterwards that the thing has the new one.
pub fn rename(target: &str) -> Result<&'static str, String> {
    let (source, said) = match target.rsplit_once(" > ") {
        Some((what, said)) => (item(what.trim())?, said),
        None => {
            let mut picked = picked()?;
            if picked.len() != 1 {
                return Err(format!("files_choose: {} things are selected", picked.len()));
            }
            (picked.remove(0), target)
        }
    };
    if main_folder(&source) {
        return Err("files_kept: that is one of the user's main folders".into());
    }
    let old = source.file_name().unwrap_or_default().to_string_lossy().to_string();
    let to = source.with_file_name(launch::new_name(&old, said, source.is_dir())?);
    give_name(&source, &to)?;
    if let Ok(mut last) = RENAMED.lock() {
        *last = Some((to, source));
    }
    Ok("files-rename")
}

/// `window rename_back`: the last renamed thing gets its old name again.
pub fn rename_back() -> Result<&'static str, String> {
    let last = RENAMED.lock().ok().and_then(|l| l.clone());
    let (now, was) = last
        .filter(|(now, _)| now.exists())
        .ok_or("files_missing: nothing was renamed, or it is not there any more")?;
    give_name(&now, &was)?;
    if let Ok(mut last) = RENAMED.lock() {
        *last = None;
    }
    Ok("files-rename")
}

fn give_name(source: &Path, to: &Path) -> Result<(), String> {
    let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().to_string();
    let (old, new) = (name(source), name(to));
    if old == new {
        return Err(format!("files_named: it is named {new:?} already"));
    }
    // Windows takes "report" and "Report" for one name.
    if to.exists() && old.to_lowercase() != new.to_lowercase() {
        return Err(format!("files_taken: there is something named {new:?} there already"));
    }
    let (path, given) = (HSTRING::from(source.as_os_str()), HSTRING::from(new.as_str()));
    let done = shell::with_shell_for(WORK, move || {
        // SAFETY: documented shell interfaces, released when dropped.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&path, None)?;
            let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // No "yes to all": a name taken in this very moment fails.
            work.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOERRORUI | FOF_SILENT)?;
            work.RenameItem(&item, &given, None)?;
            work.PerformOperations()?;
            Ok(!work.GetAnyOperationsAborted()?.as_bool())
        }
    });
    let there = || {
        let have = to.parent().map(|d| names_in(d, false)).unwrap_or_default();
        have.contains(&new) && !have.contains(&old)
    };
    if done == Some(true) && there() {
        remember(Some(to.to_path_buf()));
        return Ok(());
    }
    Err("files_failed: Windows did not rename it (it may be open in a program, or protected)".into())
}

/// Is it one of the user's main folders, or above one?
fn main_folder(path: &Path) -> bool {
    named_places()
        .filter_map(|f| known(f).ok())
        .any(|root| root.starts_with(path))
}

/// `window delete_files "Desktop/NAME"`: the one thing with that name, to the
/// Recycle Bin. The user was asked, once and by that name, before this line
/// ran. Nothing is touched when nothing has the name or several have, and one
/// of the user's main folders is never deleted. "Deleted" is said only when
/// the thing is gone from where it was.
pub fn delete(target: &str) -> Result<&'static str, String> {
    let source = item(target)?;
    if main_folder(&source) {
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
