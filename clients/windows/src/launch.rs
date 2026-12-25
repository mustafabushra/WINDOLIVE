//! `open "..."`: what a name means on Windows, decided without the OS so it
//! is tested on any OS. The Win32 side (`win::launch`) only lists Start menu
//! shortcuts and running windows, and starts or switches to what this picks.
//!
//! Allowed: web and mail links (`https:`, `http:`, `mailto:`), Windows
//! Settings pages (`ms-settings:`), the user's known folders, apps in the
//! Start menu, and a few built-in apps by their System32 name. Never a path,
//! a script, a command line or a shell: `open` cannot run arbitrary code.

use windolive_client_core::plan::PlannedEvent;

use crate::names::{Pick, choose, normalize, pick, same, score};

/// What `open` will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// A link the default browser or mail app opens.
    Link(String),
    /// One of the user's folders, opened in File Explorer.
    Folder(KnownFolder),
    /// A running app's window to bring to the front (by its index in the
    /// list the caller gave).
    Switch(usize),
    /// A Start menu shortcut (by its index in the list the caller gave).
    Shortcut(usize),
    /// A built-in app in System32, by file name.
    System(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownFolder {
    Downloads,
    Documents,
    Desktop,
    Pictures,
    Music,
    Videos,
    /// Where Windows keeps its own screenshots: inside Pictures, or wherever
    /// the user moved it.
    Screenshots,
    /// The user's OneDrive, when an account is set up on this PC.
    OneDrive,
}

/// Built-in apps reachable by name even without a shortcut (Windows 11's
/// Notepad and Calculator are Store apps whose System32 stub starts them).
/// No shell, terminal or script host is here on purpose.
const SYSTEM_APPS: [(&[&str], &str); 5] = [
    (&["notepad"], "notepad.exe"),
    (&["calculator", "calc"], "calc.exe"),
    (&["paint", "mspaint"], "mspaint.exe"),
    (&["file explorer", "explorer", "files"], "explorer.exe"),
    (&["snipping tool", "snippingtool"], "SnippingTool.exe"),
];

/// Names that never start anything: shells and script hosts.
const REFUSED: [&str; 8] = [
    "cmd",
    "command prompt",
    "powershell",
    "windows powershell",
    "terminal",
    "windows terminal",
    "wscript",
    "regedit",
];

/// Words that mark a shell, script host or system editor, whatever the
/// rest of the name ("PowerShell 7 (x64)", "Developer Command Prompt for
/// VS", "Ubuntu" under WSL is caught by "wsl" and "bash" only if named so).
const RISKY_WORDS: [&str; 14] = [
    "cmd",
    "command prompt",
    "powershell",
    "pwsh",
    "terminal",
    "wscript",
    "cscript",
    "mshta",
    "regedit",
    "registry editor",
    "wsl",
    "bash",
    "git bash",
    "native tools",
];

/// A name that starts or is a shell (see RISKY_WORDS): never opened or
/// switched to, so a misheard request cannot land in a command line.
pub fn risky(name: &str) -> bool {
    let name = normalize(name);
    RISKY_WORDS.iter().any(|w| {
        name == *w
            || name.starts_with(&format!("{w} "))
            || name.ends_with(&format!(" {w}"))
            || name.contains(&format!(" {w} "))
            || (w.len() >= 5 && name.contains(w))
    })
}

/// Windows Settings pages by name ("wifi settings"): fast commands and the
/// planner open them without a `ms-settings:` link of their own.
const SETTINGS_PAGES: [(&[&str], &str); 40] = [
    (&["wifi settings", "wi fi settings", "wifi"], "ms-settings:network-wifi"),
    (&["bluetooth settings", "bluetooth"], "ms-settings:bluetooth"),
    (&["sound settings", "audio settings"], "ms-settings:sound"),
    (
        &["display settings", "brightness settings", "screen settings"],
        "ms-settings:display",
    ),
    (&["windows update", "update settings"], "ms-settings:windowsupdate"),
    (&["network settings", "internet settings"], "ms-settings:network"),
    (&["apps settings", "installed apps"], "ms-settings:appsfeatures"),
    (&["battery settings", "power settings"], "ms-settings:batterysaver"),
    (&["notification settings"], "ms-settings:notifications"),
    (&["microphone settings"], "ms-settings:privacy-microphone"),
    (&["camera settings"], "ms-settings:privacy-webcam"),
    (&["privacy settings"], "ms-settings:privacy"),
    (&["location settings"], "ms-settings:privacy-location"),
    (
        &["background settings", "wallpaper settings"],
        "ms-settings:personalization-background",
    ),
    (&["theme settings", "themes"], "ms-settings:themes"),
    (&["color settings", "dark mode settings"], "ms-settings:colors"),
    (&["lock screen settings"], "ms-settings:lockscreen"),
    (&["taskbar settings"], "ms-settings:taskbar"),
    (&["personalization settings"], "ms-settings:personalization"),
    (
        &["language settings", "keyboard language settings"],
        "ms-settings:regionlanguage",
    ),
    (&["date settings", "time settings"], "ms-settings:dateandtime"),
    (&["storage settings"], "ms-settings:storagesense"),
    (&["mouse settings"], "ms-settings:mousetouchpad"),
    (&["touchpad settings"], "ms-settings:devices-touchpad"),
    (&["keyboard settings"], "ms-settings:typing"),
    (&["printer settings", "printers"], "ms-settings:printers"),
    (&["vpn settings", "vpn"], "ms-settings:network-vpn"),
    (
        &["hotspot settings", "mobile hotspot"],
        "ms-settings:network-mobilehotspot",
    ),
    (&["airplane mode settings"], "ms-settings:network-airplanemode"),
    (&["startup apps"], "ms-settings:startupapps"),
    (&["default apps"], "ms-settings:defaultapps"),
    (&["about this pc", "about settings"], "ms-settings:about"),
    (&["account settings"], "ms-settings:yourinfo"),
    (&["sign in options"], "ms-settings:signinoptions"),
    (&["night light settings"], "ms-settings:nightlight"),
    (&["focus settings"], "ms-settings:quiethours"),
    (&["accessibility settings"], "ms-settings:easeofaccess"),
    (&["multitasking settings"], "ms-settings:multitasking"),
    (&["recovery settings"], "ms-settings:recovery"),
    (&["troubleshoot settings"], "ms-settings:troubleshoot"),
];

/// Windows places by name, by their own fixed address (never from the request).
const PLACES: [(&[&str], &str); 4] = [
    (&["recycle bin", "trash"], "shell:RecycleBinFolder"),
    (&["this pc", "my computer"], "shell:MyComputerFolder"),
    (&["control panel"], "shell:ControlPanelFolder"),
    (&["printers folder"], "shell:PrintersFolder"),
];

/// Apps that live inside another one, used when no app of that name is
/// installed: the Claude desktop app is where Claude Code opens.
const INSIDE: [(&str, &str, &str); 2] = [
    ("claude code", "claude", "https://claude.ai/code"),
    ("claude cowork", "claude", "https://claude.ai"),
];

/// The program file of an app named differently ("Visual Studio Code" is
/// Code.exe). For any other app its file is its name without spaces, or the
/// first word of it that is not a company: matching any word would take
/// "Claude Code" for Code.exe, which is VS Code.
const EXES: [(&str, &str); 14] = [
    ("visual studio code", "code"),
    ("vs code", "code"),
    ("microsoft edge", "msedge"),
    ("word", "winword"),
    ("microsoft word", "winword"),
    ("powerpoint", "powerpnt"),
    ("microsoft powerpoint", "powerpnt"),
    ("microsoft teams", "ms teams"),
    ("file explorer", "explorer"),
    ("calculator", "calculatorapp"),
    ("paint", "mspaint"),
    ("obs studio", "obs64"),
    ("visual studio", "devenv"),
    ("task manager", "taskmgr"),
];
const COMPANIES: [&str; 5] = ["google", "microsoft", "mozilla", "adobe", "the"];

/// Is `exe` the program file of the app called `want` (normalized)?
pub fn exe_is(want: &str, exe: &str) -> bool {
    let exe = normalize(exe);
    if want.is_empty() || exe.is_empty() {
        return false;
    }
    if exe == want || exe.replace(' ', "") == want.replace(' ', "") {
        return true;
    }
    if let Some((_, file)) = EXES.iter().find(|(app, _)| *app == want) {
        return exe == *file;
    }
    want.split(' ')
        .find(|w| !COMPANIES.contains(w))
        .is_some_and(|w| w.len() >= 4 && exe == w)
}

/// Apps that are often installed from the Microsoft Store (no Start menu
/// shortcut file to find) or not installed at all: their own link scheme,
/// used only when Windows has it registered, else their website. Both are
/// fixed text here, never taken from the request.
const STORE_APPS: [(&[&str], Option<&str>, Option<&str>); 18] = [
    (&["whatsapp"], Some("whatsapp:"), Some("https://web.whatsapp.com")),
    (&["telegram"], Some("tg:"), Some("https://web.telegram.org")),
    (&["spotify"], Some("spotify:"), Some("https://open.spotify.com")),
    (&["discord"], Some("discord:"), Some("https://discord.com/app")),
    (&["steam"], Some("steam:"), Some("https://store.steampowered.com")),
    (
        &["epic games launcher", "epic games"],
        Some("com.epicgames.launcher:"),
        Some("https://store.epicgames.com"),
    ),
    (&["minecraft"], Some("minecraft:"), Some("https://www.minecraft.net")),
    (&["roblox"], None, Some("https://www.roblox.com")),
    (&["capcut"], None, Some("https://www.capcut.com")),
    (&["zoom"], None, Some("https://app.zoom.us")),
    (
        &["microsoft teams", "teams"],
        Some("msteams:"),
        Some("https://teams.microsoft.com"),
    ),
    (&["claude"], None, Some("https://claude.ai")),
    (&["camera"], Some("microsoft.windows.camera:"), None),
    (&["photos"], Some("ms-photos:"), None),
    (&["clock", "alarms"], Some("ms-clock:"), None),
    (&["microsoft store", "store"], Some("ms-windows-store:"), None),
    (&["xbox"], Some("xbox:"), None),
    (&["microsoft edge", "edge"], Some("microsoft-edge:"), None),
];

/// Office apps not installed: their web versions.
const WEB_ONLY: [(&[&str], &str); 4] = [
    (&["word"], "https://www.office.com/launch/word"),
    (&["excel"], "https://www.office.com/launch/excel"),
    (&["powerpoint"], "https://www.office.com/launch/powerpoint"),
    (&["outlook"], "https://outlook.live.com"),
];

/// Spoken or common names for apps whose shortcut is named differently.
const ALIASES: [(&str, &str); 14] = [
    // As speech recognition writes "كلاود كود".
    ("cloud code", "claude code"),
    ("cloudcode", "claude code"),
    ("cloudcodes", "claude code"),
    ("cloud codes", "claude code"),
    ("vs code", "visual studio code"),
    ("vscode", "visual studio code"),
    ("edge", "microsoft edge"),
    ("chrome", "google chrome"),
    ("firefox", "firefox"),
    ("word", "word"),
    ("excel", "excel"),
    ("powerpoint", "powerpoint"),
    ("outlook", "outlook"),
    ("teams", "microsoft teams"),
];

pub const MAX_OPEN_CHARS: usize = 512;
/// A link may be as long as the command line lets it be.
pub const MAX_LINK_CHARS: usize = 2000;

fn link(target: &str) -> Option<Result<Launch, String>> {
    let lower = target.to_lowercase();
    let scheme = ["https://", "http://", "mailto:", "ms-settings:"]
        .into_iter()
        .find(|s| lower.starts_with(s))?;
    let ok = target.len() > scheme.len()
        && target.len() <= MAX_LINK_CHARS
        && !target.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"');
    Some(if ok {
        Ok(Launch::Link(target.to_string()))
    } else {
        Err(format!(
            "bad_command: {scheme} link with spaces or quotes (encode spaces as %20)"
        ))
    })
}

/// The user's folders: how they are asked for, and what File Explorer calls
/// them in English and Arabic Windows.
const FOLDERS: [(KnownFolder, &[&str]); 8] = [
    (
        KnownFolder::Downloads,
        &["downloads", "download", "التنزيلات", "التحميلات"],
    ),
    (KnownFolder::Documents, &["documents", "my documents", "المستندات"]),
    (KnownFolder::Desktop, &["desktop", "سطح المكتب"]),
    (KnownFolder::Pictures, &["pictures", "photos folder", "مجلد الصور"]),
    (KnownFolder::Music, &["music", "الموسيقي"]),
    (KnownFolder::Videos, &["videos", "الفيديوهات", "مقاطع الفيديو"]),
    (KnownFolder::Screenshots, &["screenshots", "لقطات الشاشه"]),
    (KnownFolder::OneDrive, &["onedrive", "one drive", "ون درايف"]),
];

/// `Downloads search CV`: the folder (None: all the user's files) and the
/// words File Explorer looks for in it.
pub fn file_search(target: &str) -> Option<(Option<KnownFolder>, &str)> {
    let (place, words) = target.split_once(" search ")?;
    let (place, words) = (normalize(place), words.trim());
    let at = match folder(&place) {
        Some(f) => Some(f),
        None if place == "files" => None,
        None => return None,
    };
    (!words.is_empty() && words.chars().count() <= 200 && !words.chars().any(char::is_control)).then_some((at, words))
}

/// A folder of the user's: `Desktop`, `Desktop/Trip/Photos` (inside one of
/// the known ones), or `Files/Trip` for one of that name in any of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// None: in whichever known folder it is.
    pub root: Option<KnownFolder>,
    /// The folders on the way, as they were written.
    pub inside: Vec<String>,
}

impl From<KnownFolder> for Place {
    fn from(f: KnownFolder) -> Place {
        Place {
            root: Some(f),
            inside: Vec::new(),
        }
    }
}

/// `Downloads/pdf`, `Files/image`: which latest file is looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Latest {
    /// None: in all of the user's folders.
    pub at: Option<Place>,
    pub kind: &'static str,
}

/// The kinds of file a person asks the latest of, by their endings. `file`
/// is any.
const LATEST_KINDS: [(&str, &[&str]); 8] = [
    ("file", &[]),
    (
        "image",
        &["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "tif", "tiff"],
    ),
    ("video", &["mp4", "mov", "mkv", "avi", "webm", "wmv", "m4v"]),
    ("audio", &["mp3", "wav", "m4a", "flac", "ogg", "wma", "aac"]),
    (
        "document",
        &[
            "doc", "docx", "odt", "rtf", "txt", "md", "pdf", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp", "epub",
        ],
    ),
    ("pdf", &["pdf"]),
    ("word", &["doc", "docx"]),
    ("excel", &["xls", "xlsx", "csv"]),
];

pub fn latest(target: &str) -> Result<Latest, String> {
    let (at, kind) = target.rsplit_once('/').unwrap_or(("Files", target));
    let kind = normalize(kind);
    let (kind, at) = match kind.as_str() {
        // The one kind that a place tells, not an ending.
        "screenshot" if normalize(at) == "files" => ("image", "Screenshots"),
        "screenshot" => ("image", at),
        k => (k, at),
    };
    let kind = LATEST_KINDS
        .iter()
        .find(|(k, _)| *k == kind)
        .ok_or("files_place: the latest what? file, image, screenshot, video, audio, document, pdf, word or excel")?
        .0;
    let at = (normalize(at) != "files").then(|| place(at)).transpose()?;
    Ok(Latest { at, kind })
}

/// Is a file named `name` of this kind? One that is still being downloaded,
/// and what a program keeps beside an open document, is of none.
pub fn of_kind(kind: &str, name: &str) -> bool {
    let ending = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_lowercase());
    let unfinished = ["crdownload", "part", "partial", "tmp", "download", "opdownload"].contains(&ending.as_str());
    let kinds = LATEST_KINDS.iter().find(|(k, _)| *k == kind).map(|(_, e)| *e);
    !unfinished && !name.starts_with("~$") && kinds.is_some_and(|k| k.is_empty() || k.contains(&ending.as_str()))
}

/// The folder `target` names. The words may be apart by a space as well
/// ("Desktop Trip"). Never a path: `..`, drives and backslashes are refused.
pub fn place(target: &str) -> Result<Place, String> {
    let mut parts: Vec<&str> = target.trim().trim_end_matches('/').split('/').map(str::trim).collect();
    let first = parts[0];
    let mut root = folder(&normalize(first));
    if root.is_some() || normalize(first) == "files" {
        parts.remove(0);
    } else if let Some((f, rest)) = after_known(first) {
        root = Some(f);
        parts[0] = rest;
    }
    if (root.is_none() && parts.is_empty()) || parts.len() > 8 || !parts.iter().all(|p| takes_name(p)) {
        return Err(
            "files_place: files go to Desktop, Downloads, Documents, Pictures, Music or Videos, or to a \
                    folder in one of them: \"Desktop/Trip\""
                .into(),
        );
    }
    Ok(Place {
        root,
        inside: parts.into_iter().map(String::from).collect(),
    })
}

/// `Desktop Trip`: the known folder, and the rest as it was written.
fn after_known(name: &str) -> Option<(KnownFolder, &str)> {
    let words: Vec<&str> = name.split_whitespace().collect();
    (1..words.len().min(4)).rev().find_map(|n| {
        let f = folder(&normalize(&words[..n].join(" ")))?;
        let at = words[n].as_ptr() as usize - name.as_ptr() as usize;
        Some((f, name[at..].trim_end()))
    })
}

/// Does `open target` name something inside the user's folders?
pub fn inside_folder(target: &str) -> bool {
    target.split_once('/').is_some_and(|(first, rest)| {
        let first = normalize(first);
        !rest.trim().is_empty() && (first == "files" || folder(&first).is_some())
    })
}

/// A document that opens in its own program. Programs, scripts, shortcuts
/// and everything unknown are not opened by their file.
pub fn is_document(name: &str) -> bool {
    const KINDS: [&str; 38] = [
        "doc", "docx", "odt", "rtf", "txt", "md", "pdf", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp", "epub",
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "tif", "tiff", "psd", "ai", "mp4", "mov", "mkv", "avi",
        "webm", "wmv", "mp3", "wav", "m4a", "flac", "ogg", "zip",
    ];
    name.rsplit_once('.')
        .is_some_and(|(_, ending)| KINDS.contains(&ending.trim().to_ascii_lowercase().as_str()))
}

/// `Desktop new folder Trip`, `Desktop/Work new folder Trip`: where, and the
/// new folder's name. None when `target` is about something else; an error
/// when Windows takes no such name.
pub fn new_folder(target: &str) -> Option<Result<(Place, &str), String>> {
    let (at, name) = target.split_once(" new folder ")?;
    if folder(&normalize(at)).is_none() && !inside_folder(at) {
        return None;
    }
    let name = name.trim();
    Some(place(at).and_then(|at| {
        if takes_name(name) {
            Ok((at, name))
        } else {
            Err(format!("folder_name: Windows takes no folder named {name:?}"))
        }
    }))
}

/// Does Windows take a file or folder with this name?
pub fn takes_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    !(name.is_empty()
        || name.chars().count() > 100
        || name.ends_with('.')
        || device
        || name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c) || ('\u{202a}'..='\u{202e}').contains(&c)))
}

/// What the file `old` is called once it is renamed to what was said: its
/// ending stays, since it says which program opens it.
pub fn new_name(old: &str, said: &str, folder: bool) -> Result<String, String> {
    let said = said.trim();
    let ending = old
        .rsplit_once('.')
        .map(|(stem, e)| if stem.is_empty() || folder { "" } else { e })
        .unwrap_or("");
    let has_it = said
        .rsplit_once('.')
        .is_some_and(|(_, e)| e.eq_ignore_ascii_case(ending));
    let name = if ending.is_empty() || has_it {
        said.to_string()
    } else {
        format!("{said}.{ending}")
    };
    if takes_name(said) && takes_name(&name) {
        Ok(name)
    } else {
        Err(format!("folder_name: Windows takes nothing named {said:?}"))
    }
}

/// `Desktop/Report` of `window save_as`: where, and the file's name.
pub fn save_name(target: &str) -> Result<(Place, &str), String> {
    let (at, name) = target.rsplit_once('/').ok_or("bad_command: a folder and a name")?;
    let at = place(at)?;
    let name = name.trim();
    if takes_name(name) {
        Ok((at, name))
    } else {
        Err(format!("folder_name: Windows takes no file named {name:?}"))
    }
}

/// The ending a Save as window gives a file, from the kind that is chosen in
/// it: "Text Documents (*.txt)" is `txt`. None when it does not say one.
pub fn ending_of(kind: &str) -> Option<String> {
    let (_, after) = kind.rsplit_once("*.")?;
    // Several, as in "(*.jpg;*.jpeg)": the first is the one it writes.
    let first = kind.split_once("*.").map_or(after, |(_, rest)| rest);
    let ending: String = first.chars().take_while(char::is_ascii_alphanumeric).collect();
    (!ending.is_empty() && !first[ending.len()..].starts_with('*')).then(|| ending.to_ascii_lowercase())
}

/// The file's whole name in a Save as window: with its ending, so that a
/// folder of the same name is never what is meant (Windows opened the folder
/// and saved nothing, 0.9.18). An ending that was said stays.
pub fn with_ending(name: &str, ending: Option<&str>) -> String {
    let said = name.rsplit_once('.').is_some_and(|(stem, e)| {
        !stem.is_empty()
            && (2..=5).contains(&e.len())
            && e.chars().all(|c| c.is_ascii_alphanumeric())
            && e.chars().any(|c| c.is_ascii_alphabetic())
    });
    match ending {
        Some(e) if !said => format!("{name}.{e}"),
        _ => name.to_string(),
    }
}

/// The shortcut that opens "Save as" in a program that is known to have one.
/// In any other the same keys may do something else: None.
pub fn save_keys(exe: &str) -> Option<&'static [&'static str]> {
    match exe.to_ascii_lowercase().trim_end_matches(".exe") {
        "winword" | "excel" | "powerpnt" | "mspaint" => Some(&["f12"]),
        "notepad" => Some(&["control", "shift", "s"]),
        "notepad++" => Some(&["control", "option", "s"]),
        _ => None,
    }
}

/// A browser the Windolive extension runs in: its pages can be read from
/// inside. Chrome and Edge are the two the installer registers the bridge for.
pub fn page_browser(exe: &str) -> bool {
    ["chrome.exe", "msedge.exe"].iter().any(|b| exe.eq_ignore_ascii_case(b))
}

/// A program for writing, where Return on its page is a new line and never
/// sends: the only kind `type #N` may write into with keys (`win/ax.rs`).
pub fn writes(exe: &str) -> bool {
    let exe = exe.to_ascii_lowercase();
    matches!(exe.trim_end_matches(".exe"), "winword" | "wordpad" | "notepad")
}

/// What became of a program that was started before its window showed.
#[derive(Debug, PartialEq, Eq)]
pub enum Came {
    /// Its window is there: this one.
    Window(isize),
    /// No window of its own yet, and the person put another one in front.
    Other,
    NotYet,
}

/// `before`: the windows there were when it was started, `front`: the one
/// in front then, `now`: the one in front now, `open`: every window now with
/// whether it is minimized.
/// `retitled`: the window in front is one of `before` under another title
/// (the program opened as a tab of its own window, as Windows 11 Notepad
/// does).
pub fn came(before: &[isize], front: isize, now: isize, open: &[(isize, bool)], retitled: bool) -> Came {
    if let Some((h, _)) = open.iter().find(|(h, min)| !min && !before.contains(h)) {
        return Came::Window(*h);
    }
    if retitled || (now != front && open.iter().any(|(h, _)| *h == now)) {
        return Came::Other;
    }
    Came::NotYet
}

/// `Microsoft Store search WhatsApp`: what to look for in the Store.
pub fn store_search(target: &str) -> Option<String> {
    let (place, words) = target.split_once(" search ")?;
    let words = words.trim();
    let ok = ["microsoft store", "store"].contains(&normalize(place).as_str())
        && !words.is_empty()
        && words.chars().count() <= 100
        && !words.chars().any(char::is_control);
    ok.then(|| format!("ms-windows-store://search/?query={}", encode(words)))
}

/// Do `events` press Ctrl+Z or Ctrl+Y? In File Explorer that takes back (or
/// does again) the last move, copy, rename or delete of the user's files,
/// which may be from hours ago.
pub fn undoes(events: &[PlannedEvent], held: &[String]) -> bool {
    let mut down: Vec<&str> = held.iter().map(String::as_str).collect();
    for e in events {
        match e {
            PlannedEvent::KeyDown { key } => {
                down.push(key);
                if ["z", "y"].iter().any(|k| down.contains(k)) && ["control", "ctrl"].iter().any(|k| down.contains(k)) {
                    return true;
                }
            }
            PlannedEvent::KeyUp { key } => down.retain(|k| k != key),
            _ => {}
        }
    }
    false
}

/// Is `events` the shortcut that opens File Explorer (Win+E), and nothing
/// else? What it opens is looked for afterwards.
pub fn opens_explorer(events: &[PlannedEvent], held: &[String]) -> bool {
    held.is_empty() && matches!(pressed(events)[..], ["cmd" | "win", "e"])
}

/// Is it the shortcut with which Windows saves a picture of the screen
/// (Win+PrintScreen)? The file is looked for afterwards.
pub fn saves_screen(events: &[PlannedEvent], held: &[String]) -> bool {
    held.is_empty() && matches!(pressed(events)[..], ["cmd" | "win", "printscreen"])
}

/// The keys `events` presses, in order; none when it is more than keys.
fn pressed(events: &[PlannedEvent]) -> Vec<&str> {
    let mut down: Vec<&str> = Vec::new();
    for e in events {
        match e {
            PlannedEvent::KeyDown { key } => down.push(key),
            PlannedEvent::KeyUp { .. } => {}
            _ => return Vec::new(),
        }
    }
    down
}

/// File Explorer's own link for a search in `path`. Everything but letters
/// and digits is encoded, so the words can add nothing to the link.
pub fn search_link(path: &str, words: &str) -> String {
    format!("search-ms:query={}&crumb=location:{}", encode(words), encode(path))
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// The known folder `name` (normalized) means.
pub fn folder(name: &str) -> Option<KnownFolder> {
    FOLDERS.iter().find(|(_, names)| names.contains(&name)).map(|(f, _)| *f)
}

/// Does a File Explorer window with this title show `f`? "Downloads",
/// "Downloads - File Explorer", "Downloads and 1 more tab".
pub fn shows_folder(title: &str, f: KnownFolder) -> bool {
    let title = normalize(title);
    let shown = |n: &str| title == n || title.strip_prefix(n).is_some_and(|rest| rest.starts_with(' '));
    FOLDERS
        .iter()
        .any(|(have, names)| *have == f && names.iter().any(|n| shown(n)))
        || (f == KnownFolder::Pictures && shown("الصور"))
}

/// A running window whose title names `want` (switch to it), refused when
/// it is a shell.
fn title_switch(want: &str, running: &[(String, String)]) -> Option<Result<Launch, String>> {
    let i = running
        .iter()
        .position(|(_, title)| want.len() >= 4 && score(want, &normalize(title)) >= 2)?;
    Some(if risky(&running[i].0) || risky(&running[i].1) {
        Err(format!(
            "denied: Windolive does not open {want} (shells and script hosts)"
        ))
    } else {
        Ok(Launch::Switch(i))
    })
}

/// Pick what `open target` does. `running`: names of apps with a window now
/// (their exe stem, e.g. "chrome", and window title); `shortcuts`: Start
/// menu shortcut names. A running app is switched to rather than started
/// again; a weak match is refused rather than starting the wrong app.
pub fn resolve(target: &str, running: &[(String, String)], shortcuts: &[String]) -> Result<Launch, String> {
    resolve_with(target, running, shortcuts, &|_| false)
}

/// What needs no look at the installed apps or the open windows: a link, a
/// page of Settings, a folder, and every refusal. None: an app's name.
pub fn direct(target: &str) -> Option<Result<Launch, String>> {
    let target = target.trim();
    if target.is_empty() {
        return Some(Err("bad_command: open needs an app, folder or link".into()));
    }
    if let Some(l) = link(target) {
        return Some(l);
    }
    if target.chars().count() > MAX_OPEN_CHARS {
        return Some(Err("bad_command: open needs an app, folder or link".into()));
    }
    if target.contains(['\\', '/', ':', '%', '&', '|', '<', '>', '^']) {
        return Some(Err(
            "bad_command: open takes an app or folder name or a link, not a path or command".into(),
        ));
    }
    let want = normalize(target);
    if want == "settings" || want == "windows settings" {
        return Some(Ok(Launch::Link("ms-settings:".into())));
    }
    if let Some((_, page)) = SETTINGS_PAGES.iter().find(|(names, _)| names.contains(&want.as_str())) {
        return Some(Ok(Launch::Link((*page).into())));
    }
    if REFUSED.contains(&want.as_str()) || risky(&want) {
        return Some(Err(format!(
            "denied: Windolive does not open {target} (shells and script hosts)"
        )));
    }
    if let Some(f) = folder(&want) {
        return Some(Ok(Launch::Folder(f)));
    }
    if let Some((_, place)) = PLACES.iter().find(|(names, _)| names.contains(&want.as_str())) {
        return Some(Ok(Launch::Link((*place).into())));
    }
    None
}

/// The name as the lists here spell it ("vscode" is Visual Studio Code).
fn wanted(target: &str) -> String {
    let want = normalize(target);
    ALIASES
        .iter()
        .find(|(a, _)| *a == want)
        .map_or(want.clone(), |(_, full)| full.to_string())
}

/// Where Windows lists an installed app: `shell:AppsFolder\<id>`.
pub const APPS_FOLDER: &str = r"shell:AppsFolder\";

/// One way to start an app that is on the computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    /// By its shortcut or its entry in the list of installed apps.
    Listed(String),
    /// As the Store itself starts it, by the app's id.
    Store(String),
    /// By its own link.
    Link(String),
}

/// Every way to start `target`, in the order they are tried after Windows
/// refused one: what the list of installed apps has under exactly that
/// app's name, then the Store's way, then its link. `installed`: (name, what
/// to start). Never another app and never a website. The app's name in the
/// list comes with it, or None when the list does not have it.
pub fn ways(
    target: &str,
    installed: &[(String, String)],
    answers: &dyn Fn(&str) -> bool,
) -> (Option<String>, Vec<Way>) {
    let want = wanted(target.trim());
    let names: Vec<String> = installed.iter().map(|(n, _)| n.clone()).collect();
    let name = match pick(&want, &names) {
        Pick::One(i) if !risky(&names[i]) => Some(names[i].clone()),
        _ => None,
    };
    let entries: Vec<&String> = installed
        .iter()
        .filter(|(n, _)| name.as_ref().is_some_and(|name| normalize(n) == normalize(name)))
        .map(|(_, start)| start)
        .collect();
    let mut out: Vec<Way> = entries.iter().map(|s| Way::Listed(s.to_string())).collect();
    // Only a packaged app has an id with "!" in it.
    out.extend(
        entries
            .iter()
            .filter_map(|s| s.strip_prefix(APPS_FOLDER))
            .filter(|id| id.contains('!'))
            .map(|id| Way::Store(id.into())),
    );
    let scheme = STORE_APPS
        .iter()
        .find(|(names, _, _)| names.contains(&want.as_str()))
        .and_then(|(_, scheme, _)| *scheme);
    if let Some(s) = scheme.filter(|s| answers(s.trim_end_matches(':'))) {
        out.push(Way::Link(s.into()));
    }
    (name, out)
}

/// Is another way worth trying after this refusal? Not after "access denied"
/// (code 5): that is also what Windows says when the person answered No to
/// its own question.
pub fn try_another(error: &str) -> bool {
    error.starts_with("open:") && !error.contains("(code 5)")
}

/// Go through `ways` until one works, and log each with what Windows said.
/// `first`: the way that was refused already, and its error.
pub fn open_another(
    name: Option<&str>,
    ways: &[Way],
    first: (&Way, String),
    open: &mut dyn FnMut(&Way) -> Result<&'static str, String>,
    log: &mut dyn FnMut(String),
) -> Result<&'static str, String> {
    let kind = |w: &Way| match w {
        Way::Listed(_) => "the list of apps",
        Way::Store(_) => "the Store's way",
        Way::Link(_) => "its link",
    };
    let (tried, error) = first;
    log(format!("open: {}: {error}", kind(tried)));
    for way in ways.iter().filter(|w| *w != tried) {
        match open(way) {
            Ok(via) => {
                log(format!("open: {}: opened", kind(way)));
                return Ok(via);
            }
            Err(e) => {
                log(format!("open: {}: {e}", kind(way)));
                if !try_another(&e) {
                    return Err(e);
                }
            }
        }
    }
    match name {
        Some(name) => {
            let why = error.trim_start_matches("open: ");
            Err(format!("app_refused: {name:?} is on this computer, but {why}"))
        }
        None => Err(error),
    }
}

/// `resolve`, also knowing which link schemes Windows has an app for
/// (`registered("whatsapp")`): a Store app opens through its own scheme, an
/// app that is not installed through its website (STORE_APPS, WEB_ONLY).
pub fn resolve_with(
    target: &str,
    running: &[(String, String)],
    shortcuts: &[String],
    registered: &dyn Fn(&str) -> bool,
) -> Result<Launch, String> {
    if let Some(found) = direct(target) {
        return found;
    }
    let target = target.trim();
    let want = wanted(target);
    let refuse = || {
        Err(format!(
            "denied: Windolive does not open {target} (shells and script hosts)"
        ))
    };
    // A window already open: switch to it, by its program file.
    if let Some(i) = running.iter().position(|(exe, _)| exe_is(&want, exe)) {
        return if risky(&running[i].0) || risky(&running[i].1) {
            refuse()
        } else {
            Ok(Launch::Switch(i))
        };
    }
    // Windows' own app, before an installed one whose name only starts the
    // same ("Paint" with Paint 3D).
    if let Some((_, exe)) = SYSTEM_APPS.iter().find(|(names, _)| names.contains(&want.as_str()))
        && !shortcuts.iter().any(|s| normalize(s) == want)
    {
        return Ok(Launch::System(exe));
    }
    // An installed app, by its words or (in Arabic letters) by its sound.
    match pick(&want, shortcuts) {
        Pick::One(i) => {
            let name = normalize(&shortcuts[i]);
            if risky(&shortcuts[i]) {
                return refuse();
            }
            // Asked for by a part of its name or by its sound: it may be
            // running under its full name.
            if name != want
                && let Some(w) = running.iter().position(|(exe, _)| exe_is(&name, exe))
                && !risky(&running[w].0)
                && !risky(&running[w].1)
            {
                return Ok(Launch::Switch(w));
            }
            return Ok(Launch::Shortcut(i));
        }
        Pick::Many(names) => {
            // A shell is never offered as a choice.
            let safe: Vec<String> = names.into_iter().filter(|n| !risky(n)).collect();
            return match &safe[..] {
                [] => refuse(),
                [one] => match shortcuts.iter().position(|s| s == one) {
                    Some(i) => Ok(Launch::Shortcut(i)),
                    None => refuse(),
                },
                _ => Err(choose("choose_app", &safe)),
            };
        }
        Pick::None => {}
    }
    if let Some((_, host, web)) = INSIDE.iter().find(|(name, ..)| same(&want, name)) {
        // Without the app, its website opens at the part asked for.
        return match resolve_with(host, running, shortcuts, registered)? {
            Launch::Link(_) => Ok(Launch::Link((*web).into())),
            app => Ok(app),
        };
    }
    if let Some((_, scheme, web)) = STORE_APPS.iter().find(|(names, _, _)| names.contains(&want.as_str())) {
        if let Some(scheme) = scheme.filter(|s| registered(s.trim_end_matches(':'))) {
            return Ok(Launch::Link(scheme.into()));
        }
        // A window of it is open (a Store app runs under another exe name).
        if let Some(i) = title_switch(&want, running) {
            return i;
        }
        if let Some(web) = web {
            return Ok(Launch::Link((*web).into()));
        }
    }
    if let Some(i) = title_switch(&want, running) {
        return i;
    }
    if let Some((_, web)) = WEB_ONLY.iter().find(|(names, _)| names.contains(&want.as_str())) {
        return Ok(Launch::Link((*web).into()));
    }
    Err(format!(
        "open_not_found: no app or folder named {target:?} on this computer"
    ))
}

/// An app's name in a list of installed apps, not its uninstaller, help
/// file or website.
pub fn is_app_name(name: &str) -> bool {
    let n = normalize(name);
    !n.is_empty()
        && ![
            "uninstall",
            "readme",
            "read me",
            "release notes",
            "user guide",
            "الغاء تثبيت",
            "ازاله تثبيت",
        ]
        .iter()
        .any(|w| n.contains(w))
}

/// The id Windows starts an installed app by. Links and documents are left
/// out, and so is every shell: in another language its name does not give
/// it away ("موجه الأوامر"), its program file does.
pub fn is_app_id(id: &str) -> bool {
    let lower = id.to_lowercase();
    !id.is_empty()
        && id.len() <= 512
        && !id.chars().any(|c| c.is_control() || c == '"')
        && !lower.contains("://")
        && ![
            ".url", ".html", ".htm", ".txt", ".chm", ".pdf", ".rtf", ".msc", ".bat", ".cmd", ".ps1",
        ]
        .iter()
        .any(|x| lower.ends_with(x))
        && !risky(id)
}

/// The program file in a registered command: `"C:\\a b\\x.exe" -- "%1"`.
pub fn program_of(command: &str) -> Option<String> {
    let c = command.trim();
    let path = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => c.split(' ').next()?,
    };
    path.to_lowercase().ends_with(".exe").then(|| path.to_string())
}

/// The open File Explorer window of the known folder `target` names.
pub fn open_folder_window(target: &str, windows: &[OpenWindow]) -> Option<usize> {
    folder(&normalize(target))?;
    find_window(target, WindowAction::Front, windows).ok()
}

// ----------------------------------------------------------------- browsers

/// A browser that keeps several people's profiles, all in the Chromium way.
#[derive(Debug, PartialEq, Eq)]
pub struct Browser {
    pub name: &'static str,
    pub exe: &'static str,
    /// Its profiles' folder under %LOCALAPPDATA%.
    pub data: &'static str,
    /// How Windows names it as the default browser (the start of the ProgId).
    prog_id: &'static str,
    said: &'static [&'static str],
}

pub const BROWSERS: [Browser; 4] = [
    Browser {
        name: "Google Chrome",
        exe: "chrome.exe",
        data: r"Google\Chrome\User Data",
        prog_id: "ChromeHTML",
        said: &["chrome", "google chrome", "كروم", "جوجل كروم", "قوقل كروم"],
    },
    Browser {
        name: "Microsoft Edge",
        exe: "msedge.exe",
        data: r"Microsoft\Edge\User Data",
        prog_id: "MSEdge",
        said: &["edge", "microsoft edge", "ايدج"],
    },
    Browser {
        name: "Brave",
        exe: "brave.exe",
        data: r"BraveSoftware\Brave-Browser\User Data",
        prog_id: "Brave",
        said: &["brave", "بريف"],
    },
    Browser {
        name: "Vivaldi",
        exe: "vivaldi.exe",
        data: r"Vivaldi\User Data",
        prog_id: "Vivaldi",
        said: &["vivaldi"],
    },
];

pub fn browser_named(name: &str) -> Option<&'static Browser> {
    let name = normalize(name);
    BROWSERS.iter().find(|b| b.said.contains(&name.as_str()))
}

/// The default browser from the ProgId Windows keeps for https links.
pub fn browser_by_prog_id(id: &str) -> Option<&'static Browser> {
    BROWSERS.iter().find(|b| id.starts_with(b.prog_id))
}

/// The browser's name, and the profile asked for: `Chrome profile Mustafa`.
/// `Chrome profile ?` asks which one whenever there are several.
pub fn split_profile(target: &str) -> (&str, Option<&str>) {
    match target.split_once(" profile ") {
        Some((browser, profile)) if !profile.trim().is_empty() => (browser.trim(), Some(profile.trim())),
        _ => (target.trim(), None),
    }
}

/// `Edge search WORDS`, `Chrome profile Work search WORDS`: the browser (with
/// its profile) and the words to look up. None when it names no browser.
pub fn browser_search(target: &str) -> Option<(&str, &str)> {
    let (head, words) = target.split_once(" search ")?;
    let (name, _) = split_profile(head);
    let words = words.trim();
    ((is_any_browser(name) || browser_named(name).is_some()) && !words.is_empty()).then_some((head.trim(), words))
}

/// `Edge search WORDS`, `Edge link https://...`: the browser and the page.
pub fn browser_page(target: &str) -> Option<Result<(&str, String), String>> {
    if let Some((head, words)) = browser_search(target) {
        return Some(Ok((head, web_search_link(words))));
    }
    let (head, url) = target.split_once(" link ")?;
    let (name, _) = split_profile(head);
    if !(is_any_browser(name) || browser_named(name).is_some()) {
        return None;
    }
    let url = url.trim();
    let web = url.to_lowercase();
    Some(match link(url) {
        Some(Ok(_)) if web.starts_with("https://") || web.starts_with("http://") => Ok((head.trim(), url.to_string())),
        Some(Err(e)) => Err(e),
        _ => Err("bad_command: a browser opens https links only".into()),
    })
}

/// The web page `target` opens, and the browser it names ("browser": the one
/// that opens links). None for anything that is not a page.
pub fn web_page(target: &str) -> Option<(String, String)> {
    if let Some(page) = browser_page(target) {
        return page.ok().map(|(head, url)| (head.to_string(), url));
    }
    match direct(target) {
        Some(Ok(Launch::Link(url))) if url.starts_with("https://") || url.starts_with("http://") => {
            Some(("browser".into(), url))
        }
        _ => None,
    }
}

/// What browsers call a page with nothing on it yet, in the title of its
/// window ("New Tab - Google Chrome", "New tab - Personal - Microsoft Edge").
const BLANK_PAGES: [&str; 6] = [
    "new tab",
    "علامة تبويب جديدة",
    "تبويب جديد",
    "صفحة تبويب جديدة",
    "untitled",
    "about:blank",
];

/// Is this window's page new and empty? By the page's name alone, which
/// comes first: a page that says more than that has something on it.
pub fn blank_page(title: &str) -> bool {
    let page = title.split(" - ").next().unwrap_or(title).trim().to_lowercase();
    // Edge counts its other tabs there: "New tab and 2 more pages".
    let page = page.split(" and ").next().unwrap_or("").trim();
    title.contains(" - ") && BLANK_PAGES.contains(&page)
}

/// The web search for `words`. Every byte but plain letters and digits is
/// encoded, so nothing in it can end the link or start another argument.
pub fn web_search_link(words: &str) -> String {
    let mut url = "https://www.google.com/search?q=".to_string();
    for b in words.bytes() {
        match b {
            b if b.is_ascii_alphanumeric() => url.push(b as char),
            b' ' => url.push('+'),
            b => url.push_str(&format!("%{b:02X}")),
        }
    }
    url
}

/// Programs that are web browsers, by their file name.
const BROWSER_EXES: [&str; 8] = ["chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc", "zen"];

/// "browser" and its like: the default browser, whichever it is.
pub fn is_any_browser(name: &str) -> bool {
    ["browser", "default browser", "web browser", "المتصفح", "متصفح"].contains(&normalize(name).as_str())
}

/// One profile: its folder ("Profile 1") and the name its owner gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub dir: String,
    pub name: String,
}

/// The profiles in a browser's `Local State` file, in folder order. Only the
/// folder and the name are read: no address, picture or account.
pub fn profiles(local_state: &str) -> Vec<Profile> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(local_state) else {
        return Vec::new();
    };
    let Some(cache) = v.pointer("/profile/info_cache").and_then(|c| c.as_object()) else {
        return Vec::new();
    };
    // The folder goes on the browser's command line: plain names only.
    let plain = |d: &str| {
        !d.is_empty()
            && d.len() <= 64
            && d.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-'))
    };
    let mut out: Vec<Profile> = cache
        .iter()
        .filter(|(dir, _)| plain(dir))
        .map(|(dir, info)| {
            let name = info.get("name").and_then(|n| n.as_str()).unwrap_or("").trim();
            Profile {
                dir: dir.clone(),
                name: if name.is_empty() { dir.clone() } else { name.to_string() },
            }
        })
        .collect();
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    // Two profiles with one name are told apart by their folder.
    let names: Vec<String> = out.iter().map(|p| normalize(&p.name)).collect();
    for (i, p) in out.iter_mut().enumerate() {
        if names.iter().filter(|n| **n == names[i]).count() > 1 {
            p.name = format!("{} ({})", p.name, p.dir);
        }
    }
    out
}

/// Which profile to open: Some(folder), or None to open the browser as it
/// is. `asked`: the name in the request, "?" for "ask me", None when the
/// request named no profile. `open_now`: the browser already has a window.
pub fn pick_profile(
    browser: &Browser,
    all: &[Profile],
    asked: Option<&str>,
    open_now: bool,
) -> Result<Option<String>, String> {
    let names: Vec<String> = all.iter().map(|p| p.name.clone()).collect();
    let ask = |names: &[String]| Err(choose(&format!("choose_profile: {}", browser.name), names));
    match asked {
        None | Some("?") if all.len() < 2 => Ok(None),
        None if open_now => Ok(None),
        None | Some("?") => ask(&names),
        Some(name) => {
            if let Some(p) = all.iter().find(|p| p.dir.eq_ignore_ascii_case(name)) {
                return Ok(Some(p.dir.clone()));
            }
            // "العمل" for a profile called Work.
            let work = ["work", "العمل", "عمل", "الشغل", "شغل", "الدوام"];
            let home = ["personal", "الشخصي", "شخصي", "البيت", "home"];
            let said = normalize(name);
            let mut found = pick(name, &names);
            for group in [&work[..], &home[..]] {
                if found == Pick::None && group.contains(&said.as_str()) {
                    let hits: Vec<usize> = (0..names.len())
                        .filter(|i| normalize(&names[*i]).split(' ').any(|w| group.contains(&w)))
                        .collect();
                    if let [one] = hits[..] {
                        found = Pick::One(one);
                    }
                }
            }
            match found {
                Pick::One(i) => Ok(Some(all[i].dir.clone())),
                Pick::Many(some) => ask(&some),
                Pick::None if all.is_empty() => Err(format!("open_not_found: no {} profile {name:?}", browser.name)),
                Pick::None => ask(&names),
            }
        }
    }
}

// ------------------------------------------------------------------ windows

/// `window ACTION "Name"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    Minimize,
    Maximize,
    Restore,
    Front,
    Close,
    Left,
    Right,
    /// Every window: show the desktop, or put them back.
    Desktop,
    RestoreAll,
    /// An open folder's order (newest, largest, or first name first).
    SortDate,
    SortName,
    SortSize,
    SortType,
    /// Ctrl+Z in File Explorer: the last move, copy, rename or delete.
    UndoFiles,
    /// The screen, not a window: its brightness.
    Brighter,
    Dimmer,
    Brightness,
    /// The sound of the whole PC.
    Volume,
    Mute,
    Unmute,
    /// The selected files, to one of the user's folders.
    MoveFiles,
    CopyFiles,
    RenameFile,
    RenameBack,
    /// One file or folder, by its name, to the Recycle Bin.
    DeleteFiles,
    /// The newest file of a kind, by its own time: only its name is told.
    LatestFile,
    /// One file, shown selected in its folder and not opened.
    SelectFile,
    /// Where the last files that were moved or copied are now.
    ShowMoved,
    EmptyBin,
    /// The screen, as a video.
    RecordStart,
    RecordStop,
    /// The icons on the desktop.
    HideIcons,
    ShowIcons,
    /// The document in front, under a name in one of the user's folders.
    SaveAs,
    BluetoothOn,
    BluetoothOff,
    /// Teach mode: the app watches a job the person does.
    Teach,
    /// The app's own page of what it was taught.
    Lessons,
    /// The app's own windows: its settings, what it remembers, what failed.
    OwnSettings,
    Memory,
    Problems,
}

impl WindowAction {
    pub fn parse(s: &str) -> Option<WindowAction> {
        Some(match s {
            "minimize" => WindowAction::Minimize,
            "maximize" => WindowAction::Maximize,
            "restore" => WindowAction::Restore,
            "front" => WindowAction::Front,
            "close" => WindowAction::Close,
            "left" => WindowAction::Left,
            "right" => WindowAction::Right,
            "desktop" => WindowAction::Desktop,
            "restore_all" => WindowAction::RestoreAll,
            "sort_date" => WindowAction::SortDate,
            "sort_name" => WindowAction::SortName,
            "sort_size" => WindowAction::SortSize,
            "sort_type" => WindowAction::SortType,
            "undo_files" => WindowAction::UndoFiles,
            "brighter" => WindowAction::Brighter,
            "dimmer" => WindowAction::Dimmer,
            "brightness" => WindowAction::Brightness,
            "volume" => WindowAction::Volume,
            "mute" => WindowAction::Mute,
            "unmute" => WindowAction::Unmute,
            "move_files" => WindowAction::MoveFiles,
            "rename_file" => WindowAction::RenameFile,
            "rename_back" => WindowAction::RenameBack,
            "copy_files" => WindowAction::CopyFiles,
            "delete_files" => WindowAction::DeleteFiles,
            "latest_file" => WindowAction::LatestFile,
            "select_file" => WindowAction::SelectFile,
            "empty_bin" => WindowAction::EmptyBin,
            "record_start" => WindowAction::RecordStart,
            "record_stop" => WindowAction::RecordStop,
            "hide_icons" => WindowAction::HideIcons,
            "show_icons" => WindowAction::ShowIcons,
            "save_as" => WindowAction::SaveAs,
            "bluetooth_on" => WindowAction::BluetoothOn,
            "bluetooth_off" => WindowAction::BluetoothOff,
            "teach" => WindowAction::Teach,
            "lessons" => WindowAction::Lessons,
            "settings" => WindowAction::OwnSettings,
            "memory" => WindowAction::Memory,
            "problems" => WindowAction::Problems,
            "show_moved" => WindowAction::ShowMoved,
            _ => return None,
        })
    }

    /// The PC's own sound or screen: no window is touched.
    pub fn of_the_pc(self) -> bool {
        use WindowAction::*;
        matches!(self, Brighter | Dimmer | Brightness | Volume | Mute | Unmute)
    }

    pub fn sorts(self) -> bool {
        use WindowAction::*;
        matches!(self, SortDate | SortName | SortSize | SortType)
    }
}

/// An open window (minimized ones too), topmost first in every list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenWindow {
    pub exe: String,
    pub title: String,
    /// A File Explorer folder window.
    pub folder: bool,
    pub minimized: bool,
}

/// The name a person would give the program of a window, for the list of
/// open windows the planner is told ("Edge", not "msedge.exe").
pub fn window_app(w: &OpenWindow) -> String {
    if w.folder {
        return "File Explorer".into();
    }
    let stem = w.exe.rsplit_once('.').map_or(w.exe.as_str(), |(s, _)| s).to_lowercase();
    let known = match stem.as_str() {
        "msedge" => "Edge",
        "chrome" => "Chrome",
        "firefox" => "Firefox",
        "winword" => "Word",
        "excel" => "Excel",
        "powerpnt" => "PowerPoint",
        "outlook" | "olk" => "Outlook",
        "mspaint" => "Paint",
        "notepad" => "Notepad",
        "explorer" => "File Explorer",
        "code" => "Visual Studio Code",
        "windowsterminal" => "Terminal",
        "systemsettings" => "Settings",
        "calculatorapp" => "Calculator",
        // A Store app's window belongs to a host: its own name ends the title.
        "applicationframehost" => return crate::teach::titled(&w.title, false),
        _ => return crate::teach::app_name("", &stem),
    };
    known.into()
}

/// The name `window close` and its like take for the folder window in front
/// (src/windolive/commands.py writes it).
pub const FOLDER_IN_FRONT: &str = "folder in front";

/// The window `name` means; "" is the one in front. A known folder's name
/// is only ever that folder's window, so `window close "Downloads"` cannot
/// reach anything else.
pub fn find_window(name: &str, action: WindowAction, windows: &[OpenWindow]) -> Result<usize, String> {
    let missing = || format!("window_not_found: no open window named {name:?}");
    // `#2`: the second window, counted from the one in front.
    if let Some(n) = name.trim().strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
        return n
            .checked_sub(1)
            .filter(|i| *i < windows.len())
            .ok_or_else(|| format!("window_not_found: {} windows are open, not {n}", windows.len()));
    }
    if name.trim().is_empty() && action.sorts() {
        return windows
            .iter()
            .position(|w| w.folder && !w.minimized)
            .ok_or_else(|| "window_not_found: no folder is open".to_string());
    }
    if name.trim().is_empty() {
        return windows
            .iter()
            .position(|w| !w.minimized)
            .ok_or_else(|| "window_not_found: no window is open".to_string());
    }
    if name.trim() == FOLDER_IN_FRONT {
        // "Close the folder": the window in front, and only when it is one.
        return windows
            .iter()
            .position(|w| !w.minimized)
            .filter(|i| windows[*i].folder)
            .ok_or_else(|| "window_not_found: the window in front is not a folder".to_string());
    }
    let want = normalize(name);
    let want = ALIASES
        .iter()
        .find(|(a, _)| *a == want)
        .map_or(want.clone(), |(_, full)| full.to_string());
    let host = INSIDE.iter().find(|(n, ..)| same(&want, n)).map(|(_, h, _)| *h);
    let all =
        |f: &dyn Fn(&OpenWindow) -> bool| -> Vec<usize> { (0..windows.len()).filter(|i| f(&windows[*i])).collect() };
    let listed = all(&|w| crate::names::as_listed(name, &w.title));
    let mut hits = if !listed.is_empty() {
        // One of the titles this app named itself, picked by the person.
        listed
    } else if is_any_browser(name) {
        // "the browser", whichever it is.
        all(&|w| BROWSER_EXES.contains(&w.exe.to_lowercase().trim_end_matches(".exe")))
    } else if let Some(f) = folder(&want) {
        all(&|w| w.folder && shows_folder(&w.title, f))
    } else if ["file explorer", "explorer", "files"].contains(&want.as_str()) {
        all(&|w| w.folder)
    } else {
        let by_exe = all(&|w| exe_is(&want, &w.exe));
        if !by_exe.is_empty() {
            by_exe
        } else {
            // A name found only in a browser's title is a page in one of
            // its tabs: closing "ChatGPT" must never close the browser.
            // (The window's whole title, as a "which one?" answer gives it,
            // is that window.)
            let tab = |w: &OpenWindow| {
                action == WindowAction::Close
                    && BROWSER_EXES.contains(&w.exe.to_lowercase().trim_end_matches(".exe"))
                    && normalize(&w.title) != want
            };
            all(&|w| want.len() >= 3 && !tab(w) && score(&want, &normalize(&w.title)) >= 2)
        }
    };
    if hits.is_empty() && folder(&want).is_none() {
        if let Some(host) = host {
            return find_window(host, action, windows);
        }
        if crate::names::arabic(name) {
            // By sound: the program's name, then the app part of the title.
            let app = |t: &str| t.rsplit(" - ").next().unwrap_or(t).to_string();
            for list in [
                windows
                    .iter()
                    .map(|w| w.exe.trim_end_matches(".exe").to_string())
                    .collect::<Vec<_>>(),
                windows.iter().map(|w| app(&w.title)).collect(),
            ] {
                match pick(name, &list) {
                    Pick::One(i) => {
                        hits = all(&|w| w.exe == windows[i].exe);
                        break;
                    }
                    Pick::Many(names) => return Err(choose("choose_window", &names)),
                    Pick::None => {}
                }
            }
        }
    }
    if action == WindowAction::Minimize && hits.len() > 1 {
        // The one that can still be minimized.
        hits.retain(|i| !windows[*i].minimized);
    }
    match hits[..] {
        [] => Err(missing()),
        [one] => Ok(one),
        // The topmost is the one on screen; closing is not undone, so ask.
        [first, ..] if action != WindowAction::Close => Ok(first),
        // The same folder open twice: nothing tells them apart, so a question
        // could not be answered, and closing one loses nothing.
        [first, ..]
            if hits
                .iter()
                .all(|i| windows[*i].folder && windows[*i].title == windows[first].title) =>
        {
            Ok(first)
        }
        _ => {
            let exact: Vec<usize> = hits
                .iter()
                .copied()
                .filter(|i| normalize(&windows[*i].title) == want)
                .collect();
            if let [one] = exact[..] {
                return Ok(one);
            }
            let names: Vec<String> = hits.iter().map(|i| windows[*i].title.clone()).collect();
            Err(choose("choose_window", &names))
        }
    }
}

/// `window close "Start"`: the Start menu, which is no window with a name.
pub fn is_start(name: &str) -> bool {
    matches!(name.trim().to_lowercase().as_str(), "start" | "start menu")
}

/// Bringing a shell to the front is refused, as `open` refuses it: what is
/// typed next would land in a command line.
pub fn may_front(w: &OpenWindow) -> bool {
    !(risky(&w.exe) || risky(&w.title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_wait_for_the_window_of_the_program_that_was_started() {
        // Started with windows 1 and 2 open and 1 in front.
        let before = [1, 2];
        // Nothing new yet, the same window in front: wait.
        assert_eq!(came(&before, 1, 1, &[(1, false), (2, false)], false), Came::NotYet);
        // Its window is there, behind the others or in front: that one.
        assert_eq!(
            came(&before, 1, 1, &[(1, false), (2, false), (7, false)], false),
            Came::Window(7)
        );
        assert_eq!(
            came(&before, 1, 7, &[(7, false), (1, false), (2, false)], false),
            Came::Window(7)
        );
        // A new window that is minimized is not one to type into.
        assert_eq!(
            came(&before, 1, 1, &[(1, false), (2, false), (7, true)], false),
            Came::NotYet
        );
        // The person put another of their windows in front meanwhile.
        assert_eq!(came(&before, 1, 2, &[(2, false), (1, false)], false), Came::Other);
        // The front is something that is no window of an app (the desktop).
        assert_eq!(came(&before, 1, 99, &[(1, false), (2, false)], false), Came::NotYet);
        // It opened as a tab of its own window, which was in front already.
        assert_eq!(came(&before, 1, 1, &[(1, false), (2, false)], true), Came::Other);
    }

    fn run(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }
    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn links_open_and_paths_never_do() {
        assert_eq!(
            resolve("https://adsmanager.facebook.com", &[], &[]),
            Ok(Launch::Link("https://adsmanager.facebook.com".into()))
        );
        assert!(resolve("mailto:a@example.com?subject=Hi%20there", &[], &[]).is_ok());
        assert!(resolve("https://a.b/with space", &[], &[]).is_err());
        assert_eq!(resolve("Settings", &[], &[]), Ok(Launch::Link("ms-settings:".into())));
        for bad in [
            r"C:\Windows\System32\cmd.exe",
            "file:///C:/x.bat",
            "notepad & calc",
            "%COMSPEC%",
            "javascript:alert(1)",
        ] {
            assert!(resolve(bad, &[], &[]).is_err(), "{bad}");
        }
        // A short or partial name must not reach a shell through a fuzzy match.
        let start = names(&[
            "Windows PowerShell",
            "PowerShell 7 (x64)",
            "Developer Command Prompt for VS 2022",
            "Git Bash",
            "Registry Editor",
            "Paint",
        ]);
        for ask in ["power", "PowerShell 7", "developer command", "git", "registry", "pwsh"] {
            assert!(resolve(ask, &[], &start).unwrap_err().starts_with("denied"), "{ask}");
        }
        assert!(resolve("paint", &[], &start).is_ok());
        let term = run(&[("WindowsTerminal", "Administrator: Windows PowerShell")]);
        assert!(
            resolve("windowsterminal", &term, &[])
                .unwrap_err()
                .starts_with("denied")
        );
        assert!(resolve("administrator", &term, &[]).unwrap_err().starts_with("denied"));
        for shell in ["cmd", "PowerShell", "Windows Terminal", "regedit.exe"] {
            assert!(
                resolve(shell, &[], &names(&["Windows PowerShell"]))
                    .unwrap_err()
                    .starts_with("denied")
            );
        }
    }

    #[test]
    fn a_running_app_is_switched_to_not_started_again() {
        let running = run(&[
            ("explorer.exe", "Downloads"),
            ("chrome.exe", "Inbox - Gmail - Google Chrome"),
        ]);
        let shortcuts = names(&["Google Chrome", "Microsoft Edge"]);
        assert_eq!(resolve("Chrome", &running, &shortcuts), Ok(Launch::Switch(1)));
        assert_eq!(resolve("Google Chrome", &running, &shortcuts), Ok(Launch::Switch(1)));
        assert_eq!(resolve("Edge", &running, &shortcuts), Ok(Launch::Shortcut(1)));
    }

    #[test]
    fn start_menu_names_folders_and_built_in_apps() {
        let shortcuts = names(&["Word", "Excel", "Microsoft Teams (work or school)", "WhatsApp"]);
        assert_eq!(resolve("whatsapp", &[], &shortcuts), Ok(Launch::Shortcut(3)));
        assert_eq!(resolve("Teams", &[], &shortcuts), Ok(Launch::Shortcut(2)));
        assert_eq!(
            resolve("Downloads", &[], &shortcuts),
            Ok(Launch::Folder(KnownFolder::Downloads))
        );
        assert_eq!(resolve("Notepad", &[], &shortcuts), Ok(Launch::System("notepad.exe")));
        assert_eq!(resolve("calculator", &[], &[]), Ok(Launch::System("calc.exe")));
        assert!(
            resolve("Photoshop", &[], &shortcuts).is_err(),
            "no guess at the wrong app"
        );
    }

    #[test]
    fn settings_pages_open_by_name() {
        for (name, page) in [
            ("wifi settings", "ms-settings:network-wifi"),
            ("Bluetooth settings", "ms-settings:bluetooth"),
            ("sound settings", "ms-settings:sound"),
            ("display settings", "ms-settings:display"),
            ("Windows Update", "ms-settings:windowsupdate"),
        ] {
            assert_eq!(resolve(name, &[], &[]), Ok(Launch::Link(page.into())), "{name}");
        }
    }

    fn on_pc(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn an_app_windows_refused_is_tried_the_other_ways_and_never_replaced() {
        let store = r"shell:AppsFolder\5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App";
        let list = on_pc(&[("WhatsApp", store), ("WhatsApp Helper", "x.lnk"), ("Edge", "edge.lnk")]);
        let link = Way::Link("whatsapp:".into());
        let (name, all) = ways("WhatsApp", &list, &|_| true);
        let id = Way::Store("5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App".into());
        assert_eq!(name.as_deref(), Some("WhatsApp"));
        assert_eq!(all, [Way::Listed(store.into()), id.clone(), link.clone()]);
        // A leftover link nothing answers is not used; nor is a website.
        assert_eq!(ways("whatsapp", &list, &|_| false).1.len(), 2);
        assert_eq!(ways("whatsapp", &[], &|_| false), (None, vec![]));

        let refused = "open: Windows could not open it (code 31)".to_string();
        let mut tried = Vec::new();
        let mut log = Vec::new();
        let r = open_another(
            name.as_deref(),
            &all,
            (&link, refused.clone()),
            &mut |w| {
                tried.push(w.clone());
                if *w == id { Ok("open-app") } else { Err(refused.clone()) }
            },
            &mut |l| log.push(l),
        );
        assert_eq!(r, Ok("open-app"));
        assert_eq!(tried, all[..2], "the refused way is not tried a second time");
        assert!(log[0].contains("its link: open: Windows could not open it (code 31)"));
        assert_eq!(log.len(), 3);

        let none = open_another(
            name.as_deref(),
            &all,
            (&link, refused.clone()),
            &mut |_| Err(refused.clone()),
            &mut |_| {},
        );
        assert_eq!(
            none.unwrap_err(),
            "app_refused: \"WhatsApp\" is on this computer, but Windows could not open it (code 31)"
        );
    }

    #[test]
    fn no_to_windows_own_question_is_not_asked_again() {
        assert!(!try_another("open: Windows could not open it (code 5)"));
        assert!(try_another("open: Windows could not open it (code 31)"));
        assert!(!try_another("app_busy: not started"));
    }

    #[test]
    fn store_apps_open_through_their_scheme_or_their_website() {
        let none = |_: &str| false;
        let all = |_: &str| true;
        // Installed from the Store: no shortcut file, but the scheme is registered.
        assert_eq!(
            resolve_with("WhatsApp", &[], &[], &all),
            Ok(Launch::Link("whatsapp:".into()))
        );
        assert_eq!(
            resolve_with("Camera", &[], &[], &all),
            Ok(Launch::Link("microsoft.windows.camera:".into()))
        );
        // Not installed: the website, never a "look for an app" prompt.
        assert_eq!(
            resolve_with("WhatsApp", &[], &[], &none),
            Ok(Launch::Link("https://web.whatsapp.com".into()))
        );
        assert_eq!(
            resolve_with("Spotify", &[], &[], &none),
            Ok(Launch::Link("https://open.spotify.com".into()))
        );
        assert_eq!(
            resolve_with("Word", &[], &[], &none),
            Ok(Launch::Link("https://www.office.com/launch/word".into()))
        );
        // A Start menu shortcut still wins (the desktop installer's app).
        let shortcuts = names(&["WhatsApp"]);
        assert_eq!(resolve_with("whatsapp", &[], &shortcuts, &all), Ok(Launch::Shortcut(0)));
        // An open window of a Store app (another exe name) is switched to.
        let running = run(&[("ApplicationFrameHost.exe", "WhatsApp")]);
        assert_eq!(resolve_with("WhatsApp", &running, &[], &none), Ok(Launch::Switch(0)));
        // Camera with no scheme and no website: not guessed.
        assert!(resolve_with("Camera", &[], &[], &none).is_err());
        // Only names: a scheme or a path in the request is still refused.
        assert!(resolve_with("whatsapp:send?phone=1", &[], &[], &all).is_err());
    }

    #[test]
    fn claude_code_is_never_vs_code() {
        // The log of 0.9.6: Claude is a Store app, and Code.exe is VS Code.
        let apps = names(&["Google Chrome", "Visual Studio Code", "Claude", "Antigravity"]);
        for ask in ["Claude Code", "claude", "كلاود كود", "كلاود", "كلود كود"] {
            let vs_code = run(&[("Code.exe", "main.py - Visual Studio Code")]);
            assert_eq!(resolve(ask, &vs_code, &apps), Ok(Launch::Shortcut(2)), "{ask}");
            let both = run(&[("Code.exe", "main.py - Visual Studio Code"), ("claude.exe", "Claude")]);
            assert_eq!(resolve(ask, &both, &apps), Ok(Launch::Switch(1)), "{ask}");
        }
        let own = names(&["Claude", "Claude Code"]);
        assert_eq!(resolve("كلاود كود", &[], &own), Ok(Launch::Shortcut(1)));
        assert_eq!(resolve("كلاود", &[], &own), Ok(Launch::Shortcut(0)));
        let running = run(&[("Code.exe", "main.py - Visual Studio Code")]);
        assert_eq!(resolve("vs code", &running, &apps), Ok(Launch::Switch(0)));
        // Not installed: its own website, as for WhatsApp; never another app.
        let web = |l: &str| Ok(Launch::Link(l.into()));
        assert_eq!(
            resolve("كلاود كود", &[], &names(&["Paint"])),
            web("https://claude.ai/code")
        );
        assert_eq!(resolve("claude", &[], &names(&["Paint"])), web("https://claude.ai"));
    }

    #[test]
    fn a_shell_is_not_reached_by_sound_either() {
        let apps = names(&["Windows PowerShell", "Terminal", "Git Bash"]);
        for ask in ["باور شيل", "تيرمنال", "التيرمينال"] {
            assert!(resolve(ask, &[], &apps).is_err(), "{ask}");
        }
    }

    #[test]
    fn installed_apps_leave_out_shells_links_and_uninstallers() {
        assert!(is_app_id("Claude_pzs8sxrjxfjjc!Claude"));
        assert!(is_app_id(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Adobe\Photoshop.exe"));
        for id in [
            r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\cmd.exe",
            r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe",
            "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
            r"{F38BF404-1D43-42F2-9305-67DE0B28FC23}\regedit.exe",
            "https://example.com/help",
            r"C:\x\manual.pdf",
            "a\"b",
            "",
        ] {
            assert!(!is_app_id(id), "{id}");
        }
        assert!(is_app_name("Claude") && !is_app_name("Uninstall Claude") && !is_app_name(" "));
        let command = r#""C:\Program Files\Mozilla Firefox\firefox.exe" -osint -url "%1""#;
        assert_eq!(
            program_of(command).as_deref(),
            Some(r"C:\Program Files\Mozilla Firefox\firefox.exe")
        );
        assert_eq!(program_of("rundll32 x"), None);
    }

    #[test]
    fn files_are_searched_by_file_explorer() {
        assert_eq!(
            file_search("Downloads search السيرة الذاتية"),
            Some((Some(KnownFolder::Downloads), "السيرة الذاتية"))
        );
        assert_eq!(file_search("Files search tax 2025"), Some((None, "tax 2025")));
        for no in [
            "Google search cats",
            "Downloads",
            "Downloads search  ",
            "Windows search settings",
        ] {
            assert_eq!(file_search(no), None, "{no}");
        }
        assert_eq!(
            search_link(r"D:\My files", "cv&crumb=location:x"),
            "search-ms:query=cv%26crumb%3Dlocation%3Ax&crumb=location:D%3A%5CMy%20files"
        );
    }

    #[test]
    fn places_and_more_settings_pages() {
        for (name, link) in [
            ("Recycle Bin", "shell:RecycleBinFolder"),
            ("wallpaper settings", "ms-settings:personalization-background"),
            ("printers", "ms-settings:printers"),
            ("language settings", "ms-settings:regionlanguage"),
        ] {
            assert_eq!(resolve(name, &[], &[]), Ok(Launch::Link(link.into())), "{name}");
        }
        assert!(resolve("shell:RecycleBinFolder", &[], &[]).is_err(), "only by name");
    }

    const STATE: &str = r#"{"profile":{"info_cache":{
        "Default":{"name":"Mustafa","user_name":"secret@example.com"},
        "Profile 1":{"name":"Work"},
        "Profile 2":{"name":"Studio"},
        "..\\evil":{"name":"x"},
        "a\" --load-extension=x":{"name":"y"}}}}"#;

    #[test]
    fn the_browser_profile_is_asked_for_never_guessed() {
        let chrome = browser_named("كروم").unwrap();
        let all = profiles(STATE);
        assert_eq!(all.len(), 3, "folders that are not plain names are left out: {all:?}");
        let ask = "choose_profile: Google Chrome: Mustafa | Work | Studio";
        assert_eq!(pick_profile(chrome, &all, Some("?"), true), Err(ask.into()));
        assert_eq!(pick_profile(chrome, &all, None, false), Err(ask.into()));
        assert_eq!(
            pick_profile(chrome, &all, None, true),
            Ok(None),
            "switch to the open window"
        );
        for (said, dir) in [
            ("مصطفى", "Default"),
            ("mustafa", "Default"),
            ("العمل", "Profile 1"),
            ("Work", "Profile 1"),
            ("ستوديو", "Profile 2"),
            ("Profile 2", "Profile 2"),
        ] {
            assert_eq!(
                pick_profile(chrome, &all, Some(said), true),
                Ok(Some(dir.into())),
                "{said}"
            );
        }
        // A name nobody has: ask, do not open another person's profile.
        assert_eq!(pick_profile(chrome, &all, Some("خالد"), false), Err(ask.into()));
        // One profile: nothing to ask.
        assert_eq!(pick_profile(chrome, &all[..1], Some("?"), false), Ok(None));
        assert!(!format!("{all:?}").contains("secret"));
        assert!(profiles("not json").is_empty());
        let twins = profiles(r#"{"profile":{"info_cache":{"Default":{"name":"A"},"Profile 1":{"name":"A"}}}}"#);
        assert_eq!(twins[1].name, "A (Profile 1)");
    }

    #[test]
    fn a_search_in_a_named_browser() {
        assert_eq!(
            browser_search("Edge search الطقس في الرياض"),
            Some(("Edge", "الطقس في الرياض"))
        );
        assert_eq!(
            browser_search("Chrome profile Work search a search engine"),
            Some(("Chrome profile Work", "a search engine"))
        );
        assert_eq!(browser_search("browser search cats"), Some(("browser", "cats")));
        for other in [
            "Downloads search CV",
            "Microsoft Store search WhatsApp",
            "Edge",
            "Edge search  ",
        ] {
            assert_eq!(browser_search(other), None, "{other}");
        }
        assert_eq!(
            browser_page("Edge link https://example.com/a?b=c"),
            Some(Ok(("Edge", "https://example.com/a?b=c".into())))
        );
        for bad in [
            "Edge link file:///C:/a",
            "Edge link --kiosk",
            "Edge link https://a b",
            "Edge link https://a\" --x",
            "Edge link mailto:someone",
        ] {
            assert!(browser_page(bad).is_some_and(|r| r.is_err()), "{bad}");
        }
        assert_eq!(browser_page("Notepad link https://example.com"), None);
        assert_eq!(
            web_search_link("a b\" --x&y=ط"),
            "https://www.google.com/search?q=a+b%22+%2D%2Dx%26y%3D%D8%B7"
        );
    }

    #[test]
    fn the_latest_file_is_asked_for_by_place_and_kind() {
        let at = |t: &str| latest(t).unwrap();
        assert_eq!(
            at("Files/image"),
            Latest {
                at: None,
                kind: "image"
            }
        );
        assert_eq!(at("Files/screenshot").at, Some(KnownFolder::Screenshots.into()));
        assert_eq!(at("Downloads/PDF").at, Some(KnownFolder::Downloads.into()));
        assert_eq!(at("Desktop/Trip/image").at.unwrap().inside, ["Trip"]);
        assert!(latest("Downloads/thing").is_err());
        assert!(latest("Desktop/../file").is_err());
        assert!(of_kind("image", "Screenshot (12).PNG"));
        assert!(of_kind("file", "setup.exe"));
        assert!(!of_kind("image", "a.mp4"));
        for unfinished in ["a.crdownload", "b.part", "~$report.docx"] {
            assert!(!of_kind("file", unfinished), "{unfinished}");
        }
    }

    #[test]
    fn win_printscreen_is_known_as_the_one_that_saves_a_file() {
        let press = |keys: &[&str]| -> Vec<PlannedEvent> {
            keys.iter()
                .map(|k| PlannedEvent::KeyDown { key: k.to_string() })
                .collect()
        };
        assert!(saves_screen(&press(&["cmd", "printscreen"]), &[]));
        assert!(!saves_screen(&press(&["printscreen"]), &[]));
        assert!(!saves_screen(&press(&["cmd", "e"]), &[]));
        assert!(!saves_screen(&press(&["cmd", "printscreen"]), &["shift".into()]));
    }

    #[test]
    fn a_saved_file_gets_the_ending_of_its_kind() {
        assert_eq!(ending_of("Text Documents (*.txt)").as_deref(), Some("txt"));
        assert_eq!(ending_of("مستند Word ‏(*.docx)").as_deref(), Some("docx"));
        assert_eq!(ending_of("JPEG (*.jpg;*.jpeg;*.jpe)").as_deref(), Some("jpg"));
        for none in ["All files (*.*)", "Word Document", "", "UTF-8"] {
            assert_eq!(ending_of(none), None, "{none}");
        }
        assert_eq!(with_ending("تجربة", Some("txt")), "تجربة.txt");
        assert_eq!(with_ending("v1.2", Some("txt")), "v1.2.txt");
        assert_eq!(with_ending("a.PDF", Some("docx")), "a.PDF");
        assert_eq!(with_ending("تجربة", None), "تجربة");
    }

    #[test]
    fn a_renamed_file_keeps_its_ending() {
        let to = |old: &str, said: &str| new_name(old, said, false);
        assert_eq!(to("Report.docx", "Final report"), Ok("Final report.docx".into()));
        assert_eq!(to("Report.docx", "Final.DOCX"), Ok("Final.DOCX".into()));
        assert_eq!(to("Report.docx", "v1.2"), Ok("v1.2.docx".into()));
        assert_eq!(to("notes", "Notes 2"), Ok("Notes 2".into()));
        assert_eq!(
            new_name("Trip 1.2", "رحلة", true),
            Ok("رحلة".into()),
            "a folder has none"
        );
        for bad in ["", "a/b", "a:b", "CON", "x?"] {
            assert!(to("Report.docx", bad).unwrap_err().starts_with("folder_name"), "{bad}");
        }
    }

    #[test]
    fn a_new_page_is_told_by_its_name_alone() {
        for t in [
            "New Tab - Google Chrome",
            "علامة تبويب جديدة - Google Chrome",
            "New tab - Personal - Microsoft\u{200b} Edge",
            "New tab and 2 more pages - Personal - Microsoft\u{200b} Edge",
        ] {
            assert!(blank_page(t), "{t}");
        }
        for t in [
            "New tab design - Search - Google Chrome",
            "Riyadh weather - Google Chrome",
            "New Tab",
            "New Incognito tab - Google Chrome",
        ] {
            assert!(!blank_page(t), "{t}");
        }
    }

    #[test]
    fn a_page_names_its_browser() {
        let (head, url) = web_page("Chrome search a b").unwrap();
        assert_eq!((head.as_str(), url.ends_with("?q=a+b")), ("Chrome", true));
        assert_eq!(web_page("https://example.com/x").unwrap().0, "browser");
        for not in ["Chrome", "Word", "ms-settings:", "Downloads"] {
            assert!(web_page(not).is_none(), "{not}");
        }
    }

    #[test]
    fn a_long_title_picked_from_the_question_is_that_window() {
        let long = "Weather in Riyadh this week and the days after it - Search | News - Google Chrome";
        // As the list of open windows shows it to the planner (48 characters).
        let cut: String = long.chars().take(48).collect();
        let open = [
            win("chrome.exe", long),
            win("chrome.exe", "Weather in Jeddah - Search - Google Chrome"),
        ];
        let asked = find_window("Chrome", WindowAction::Close, &open).unwrap_err();
        let first = asked
            .strip_prefix("choose_window: ")
            .unwrap()
            .split(" | ")
            .next()
            .unwrap();
        assert!(first.len() > 60, "the whole name is asked about: {first}");
        assert_eq!(find_window(first, WindowAction::Close, &open), Ok(0));
        assert_eq!(find_window(&cut, WindowAction::Close, &open), Ok(0));
        // Two that start the same are still a question, never a guess.
        let twins = [
            win("chrome.exe", &format!("{long} 1")),
            win("chrome.exe", &format!("{long} 2")),
        ];
        assert!(
            find_window(&cut, WindowAction::Close, &twins)
                .unwrap_err()
                .starts_with("choose_window")
        );
        // A few words of a page's title are no title: its browser stays open.
        assert!(find_window("Weather in Riyadh", WindowAction::Close, &open).is_err());
    }

    #[test]
    fn closing_a_program_never_closes_the_browser_showing_its_page() {
        let tab = [
            win("chrome.exe", "Chatty - Google Chrome"),
            win("notepad.exe", "a.txt - Notepad"),
        ];
        assert!(
            find_window("Chatty", WindowAction::Close, &tab)
                .unwrap_err()
                .starts_with("window_not_found")
        );
        assert_eq!(find_window("Chatty", WindowAction::Front, &tab), Ok(0));
        let app = [win("chrome.exe", "Chatty - Google Chrome"), win("Chatty.exe", "Chatty")];
        assert_eq!(find_window("Chatty", WindowAction::Close, &app), Ok(1));
        assert_eq!(find_window("Chrome", WindowAction::Close, &tab), Ok(0));
    }

    #[test]
    fn a_window_by_its_place() {
        let w = |t: &str| OpenWindow {
            exe: "a.exe".into(),
            title: t.into(),
            folder: false,
            minimized: false,
        };
        let open = [w("one"), w("two"), w("three")];
        assert_eq!(find_window("#2", WindowAction::Front, &open), Ok(1));
        assert_eq!(find_window("#3", WindowAction::Front, &open), Ok(2));
        for bad in ["#4", "#0"] {
            let e = find_window(bad, WindowAction::Front, &open).unwrap_err();
            assert!(e.starts_with("window_not_found"), "{e}");
        }
    }

    #[test]
    fn profile_requests_and_default_browsers() {
        assert_eq!(split_profile("Chrome profile Mustafa"), ("Chrome", Some("Mustafa")));
        assert_eq!(split_profile("browser profile ?"), ("browser", Some("?")));
        assert_eq!(split_profile("Chrome"), ("Chrome", None));
        assert!(is_any_browser("Browser") && is_any_browser("المتصفح") && !is_any_browser("Chrome"));
        assert_eq!(browser_by_prog_id("ChromeHTML").unwrap().exe, "chrome.exe");
        assert_eq!(browser_by_prog_id("MSEdgeHTM").unwrap().exe, "msedge.exe");
        assert!(browser_by_prog_id("FirefoxURL-308046B0AF4A39CB").is_none());
    }

    fn win(exe: &str, title: &str) -> OpenWindow {
        OpenWindow {
            exe: exe.into(),
            title: title.into(),
            folder: exe == "explorer.exe",
            minimized: false,
        }
    }

    #[test]
    fn windows_are_found_by_app_folder_or_title() {
        use WindowAction::*;
        let w = vec![
            win("chrome.exe", "Downloads help - Google Chrome"),
            win("explorer.exe", "Downloads - File Explorer"),
            win("explorer.exe", "المستندات"),
            win("claude.exe", "Claude"),
            win("Code.exe", "main.py - Visual Studio Code"),
            win("msedge.exe", "YouTube - Personal - Microsoft Edge"),
        ];
        for (name, i) in [
            ("Downloads", 1),
            ("التنزيلات", 1),
            ("Documents", 2),
            ("chrome", 0),
            ("كروم", 0),
            ("Claude Code", 3),
            ("كلاود", 3),
            ("vs code", 4),
            ("YouTube", 5),
            ("Edge", 5),
            ("browser", 0),
            ("المتصفح", 0),
            ("", 0),
        ] {
            assert_eq!(find_window(name, Minimize, &w), Ok(i), "{name}");
        }
        for name in ["Pictures", "Word", "الوورد", "Spotify"] {
            assert!(
                find_window(name, Close, &w)
                    .unwrap_err()
                    .starts_with("window_not_found"),
                "{name}"
            );
        }
    }

    #[test]
    fn the_folder_in_front_is_never_another_window() {
        use WindowAction::*;
        let chrome = || win("chrome.exe", "Trip - Google Chrome");
        let trip = || win("explorer.exe", "Trip - File Explorer");
        let away = |mut w: OpenWindow| {
            w.minimized = true;
            w
        };
        for action in [Close, Minimize, Maximize] {
            let find = |w: &[OpenWindow]| find_window(FOLDER_IN_FRONT, action, w);
            assert_eq!(find(&[trip(), chrome()]), Ok(0));
            assert_eq!(find(&[away(chrome()), trip(), trip()]), Ok(1));
            // A folder behind another window, a minimized one, or none.
            for w in [
                vec![chrome(), trip()],
                vec![away(trip()), chrome()],
                vec![away(trip())],
                vec![],
            ] {
                assert!(find(&w).unwrap_err().starts_with("window_not_found"));
            }
        }
    }

    #[test]
    fn notepad_is_windows_own_even_with_notepad_plus_plus_open() {
        // 0.9.7 on the user's PC: both requests went to Notepad++.
        let plus = |title: &str| OpenWindow {
            exe: "notepad++.exe".into(),
            title: title.into(),
            folder: false,
            minimized: false,
        };
        let running = [("notepad++.exe".to_string(), r"C:\x\new 1.txt - Notepad++".to_string())];
        let installed = ["Notepad++".to_string(), "Paint 3D".to_string()];
        let open = |t: &str| resolve_with(t, &running, &installed, &|_| false);
        assert_eq!(open("Notepad"), Ok(Launch::System("notepad.exe")));
        assert_eq!(open("Notepad++"), Ok(Launch::Switch(0)));
        assert_eq!(open("Paint"), Ok(Launch::System("mspaint.exe")));
        let w = [plus(r"C:\x\new 1.txt - Notepad++")];
        assert!(find_window("Notepad", WindowAction::Close, &w).is_err());
        assert_eq!(find_window("Notepad++", WindowAction::Close, &w), Ok(0));
        assert_eq!(
            find_window(r"C:\x\new 1.txt - Notepad++", WindowAction::Close, &w),
            Ok(0)
        );
    }

    #[test]
    fn a_folder_the_user_made_is_a_place_too() {
        let at = |root, inside: &[&str]| {
            Ok(Place {
                root,
                inside: inside.iter().map(|s| s.to_string()).collect(),
            })
        };
        let desktop = Some(KnownFolder::Desktop);
        assert_eq!(place("Desktop"), at(desktop, &[]));
        assert_eq!(place("سطح المكتب"), at(desktop, &[]));
        assert_eq!(place("Desktop/أعمال سطح المكتب"), at(desktop, &["أعمال سطح المكتب"]));
        assert_eq!(place("Desktop أعمال سطح المكتب"), at(desktop, &["أعمال سطح المكتب"]));
        assert_eq!(place("Desktop/Trip/Photos"), at(desktop, &["Trip", "Photos"]));
        assert_eq!(place("Files/Trip"), at(None, &["Trip"]));
        assert_eq!(place("Trip"), at(None, &["Trip"]));
        for bad in [
            "",
            "files",
            "Desktop/..",
            "Desktop/../x",
            "C:/Windows",
            "Desktop/a\\b",
            "../x",
            "Desktop//x",
        ] {
            assert!(place(bad).unwrap_err().starts_with("files_place"), "{bad}");
        }
        assert!(inside_folder("Desktop/Trip") && inside_folder("Files/Trip"));
        assert!(!inside_folder("google.com/maps") && !inside_folder("Desktop") && !inside_folder("Desktop/"));
        assert_eq!(
            new_folder("Desktop/Work new folder Trip"),
            Some(Ok((place("Desktop/Work").unwrap(), "Trip")))
        );
        assert_eq!(
            save_name("Desktop/Work/Report"),
            Ok((place("Desktop/Work").unwrap(), "Report"))
        );
        assert!(is_document("a.DOCX") && is_document("x y.pdf"));
        for no in ["a.exe", "a.lnk", "a.bat", "a.docm", "a.js", "a", "a.pdf.scr", "a.url"] {
            assert!(!is_document(no), "{no}");
        }
    }

    #[test]
    fn a_new_folder_has_a_known_place_and_a_name_windows_takes() {
        assert_eq!(
            new_folder("Desktop new folder تجربة"),
            Some(Ok((KnownFolder::Desktop.into(), "تجربة")))
        );
        assert_eq!(
            new_folder("Downloads new folder Trip 2026"),
            Some(Ok((KnownFolder::Downloads.into(), "Trip 2026")))
        );
        assert_eq!(new_folder("Downloads"), None);
        assert_eq!(new_folder("Chrome new folder x"), None, "not a folder of the user's");
        assert_eq!(
            save_name("Desktop/قصيدة الطالب"),
            Ok((KnownFolder::Desktop.into(), "قصيدة الطالب"))
        );
        assert!(save_name("Desktop/a/").unwrap_err().starts_with("folder_name"));
        assert!(save_name("../a").unwrap_err().starts_with("files_place"));
        assert_eq!(save_keys("WINWORD.EXE"), Some(&["f12"][..]));
        assert_eq!(save_keys("chrome.exe"), None);
        assert!(writes("WINWORD.EXE") && writes("notepad.exe"));
        assert!(!writes("chrome.exe") && !writes("notepad++.exe") && !writes("slack.exe"));
        assert_eq!(
            store_search("Microsoft Store search Claude AI").as_deref(),
            Some("ms-windows-store://search/?query=Claude%20AI")
        );
        assert_eq!(store_search("Downloads search x"), None);
        for bad in [r"..\x", "a/b", "c:x", "con", "LPT1.txt", "x.", "a\u{202e}b", ".."] {
            let line = format!("Desktop new folder {bad}");
            let r = new_folder(&line);
            assert!(matches!(r, Some(Err(_))), "{bad}: {r:?}");
        }
    }

    #[test]
    fn undo_and_redo_keys_are_recognized() {
        let down = |k: &str| PlannedEvent::KeyDown { key: k.into() };
        let up = |k: &str| PlannedEvent::KeyUp { key: k.into() };
        assert!(undoes(&[down("control"), down("z"), up("z"), up("control")], &[]));
        assert!(undoes(&[down("control"), down("y")], &[]));
        assert!(
            undoes(&[down("z")], &["control".into()]),
            "control held by an earlier line"
        );
        assert!(!undoes(&[down("control"), down("c")], &[]));
        assert!(!undoes(&[down("control"), up("control"), down("z")], &[]));
        assert!(!undoes(&[PlannedEvent::Unicode { text: "z".into() }], &[]));
        let win_e = [down("cmd"), down("e"), up("e"), up("cmd")];
        assert!(opens_explorer(&win_e, &[]));
        assert!(!opens_explorer(&win_e, &["shift".into()]), "another shortcut");
        assert!(!opens_explorer(&[down("cmd"), down("d"), up("d"), up("cmd")], &[]));
        assert!(!opens_explorer(&[down("e"), up("e")], &[]));
    }

    #[test]
    fn closing_one_of_several_windows_asks_which() {
        use WindowAction::*;
        let w = vec![
            win("chrome.exe", "Gmail - Google Chrome"),
            win("chrome.exe", "YouTube - Google Chrome"),
        ];
        assert_eq!(
            find_window("chrome", Close, &w),
            Err("choose_window: Gmail - Google Chrome | YouTube - Google Chrome".into())
        );
        assert_eq!(find_window("YouTube - Google Chrome", Close, &w), Ok(1));
        // One folder open twice is no choice; two documents with one name are.
        let mut twice = vec![win("notepad.exe", "Trip - Notepad"); 2];
        twice.iter_mut().for_each(|w| w.folder = false);
        assert!(find_window("Trip", Close, &twice).is_err());
        twice.iter_mut().for_each(|w| w.folder = true);
        assert_eq!(find_window("Trip", Close, &twice), Ok(0));
        twice[1].title = "Trip 2 - File Explorer".into();
        assert!(find_window("Trip", Close, &twice).is_err());
        assert_eq!(find_window("chrome", Maximize, &w), Ok(0), "the one on top");
        let mut m = w.clone();
        m[0].minimized = true;
        assert_eq!(find_window("chrome", Minimize, &m), Ok(1));
        assert_eq!(
            find_window("", Minimize, &m),
            Ok(1),
            "the front one is not a minimized one"
        );
        assert!(!may_front(&win("WindowsTerminal.exe", "Claude Code")));
    }
}
