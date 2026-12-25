//! Windolive as a Microsoft Store package (MSIX).
//!
//! The Store copy is the same program as the MSI copy, run by Windows with a
//! package identity. Three things work differently for a packaged app, and
//! each is asked here so the rest of the app keeps one path:
//!
//! - Updates come from the Store, so the app's own updater stays off.
//! - "Start with Windows" is the package's startup task: Windows keeps a
//!   packaged app's HKCU writes in a private copy, so a Run value written
//!   there would start nothing.
//! - The microphone switch is Windows' own, per app: the app can read it and
//!   open its page, but cannot flip it (the same private copy).
//!
//! An MSI install, a cargo build and the tests have no package identity, and
//! none of this applies to them.

use std::sync::OnceLock;
use std::sync::mpsc::channel;
use std::time::Duration;

use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::Security::Authorization::AppCapabilityAccess::{AppCapability, AppCapabilityAccessStatus};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFamilyName;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{HSTRING, PWSTR};

/// The startup task's id in the package manifest
/// (packaging/store/AppxManifest.xml; check-msix.ps1 holds both to it).
pub const STARTUP_TASK: &str = "WindoliveStartup";
/// Windows answers these within a moment; Settings must not hang on it.
const WAIT: Duration = Duration::from_secs(8);

/// The package family name when Windows runs this process as a package
/// (the Store copy); None for every other copy.
pub fn family_name() -> Option<&'static str> {
    static NAME: OnceLock<Option<String>> = OnceLock::new();
    NAME.get_or_init(|| {
        let mut len = 0u32;
        // SAFETY: a length query; nothing is written without a buffer.
        // Without a package this answers APPMODEL_ERROR_NO_PACKAGE.
        if unsafe { GetCurrentPackageFamilyName(&mut len, None) } != ERROR_INSUFFICIENT_BUFFER || len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: `buf` holds `len` UTF-16 units, the size Windows asked for.
        if unsafe { GetCurrentPackageFamilyName(&mut len, Some(PWSTR(buf.as_mut_ptr()))) } != ERROR_SUCCESS {
            return None;
        }
        let name = String::from_utf16_lossy(&buf);
        let name = name.trim_end_matches('\0');
        (!name.is_empty()).then(|| name.to_string())
    })
    .as_deref()
}

/// Whether this copy came from the Microsoft Store.
pub fn packaged() -> bool {
    family_name().is_some()
}

/// Runs `f` on a thread of its own (Windows Runtime calls that wait must
/// not run on the window's thread) and waits a bounded time for it.
fn off_thread<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    super::keep_windows_runtime();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        // SAFETY: joins the shared apartment for the life of this thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let _ = tx.send(f());
    });
    rx.recv_timeout(WAIT)
        .unwrap_or_else(|_| Err("Windows did not answer in time".into()))
}

fn startup_task() -> Result<StartupTask, String> {
    StartupTask::GetAsync(&HSTRING::from(STARTUP_TASK))
        .and_then(|op| op.join())
        .map_err(|e| format!("startup task: {e}"))
}

fn on(state: StartupTaskState) -> bool {
    state == StartupTaskState::Enabled || state == StartupTaskState::EnabledByPolicy
}

/// Whether the package's startup task is on.
pub fn starts_with_windows() -> bool {
    off_thread(|| startup_task()?.State().map_err(|e| format!("startup task: {e}"))).is_ok_and(on)
}

/// Turns the package's startup task on or off. A task the person turned off
/// in Windows (Task Manager, Settings > Apps > Startup) can only be turned
/// on again there: `Err` says so.
pub fn set_starts_with_windows(want: bool) -> Result<(), String> {
    off_thread(move || {
        let task = startup_task()?;
        if !want {
            return task.Disable().map_err(|e| format!("startup task: {e}"));
        }
        let state = task
            .RequestEnableAsync()
            .and_then(|op| op.join())
            .map_err(|e| format!("startup task: {e}"))?;
        if on(state) {
            Ok(())
        } else if state == StartupTaskState::DisabledByUser {
            Err("start with Windows was turned off in Windows (Settings > Apps > Startup); turn it on there".into())
        } else {
            Err("this PC's policy does not let Windolive start with Windows".into())
        }
    })
}

/// What Windows says about the microphone for this package. None when
/// Windows gives no answer (the caller then goes by the PC-wide switches).
fn mic_access() -> Option<AppCapabilityAccessStatus> {
    off_thread(|| {
        AppCapability::Create(&HSTRING::from("microphone"))
            .and_then(|c| c.CheckAccess())
            .map_err(|e| format!("microphone access: {e}"))
    })
    .ok()
}

/// Whether Windows refuses this package the microphone: Some(true) when the
/// person or the PC said no, Some(false) when it is allowed or Windows will
/// ask at first use, None when Windows gave no answer.
pub fn mic_denied() -> Option<bool> {
    mic_access().map(|s| {
        s == AppCapabilityAccessStatus::DeniedByUser
            || s == AppCapabilityAccessStatus::DeniedBySystem
            || s == AppCapabilityAccessStatus::NotDeclaredByApp
    })
}

/// One line for the log about this copy, at start.
pub fn describe() -> String {
    match family_name() {
        Some(name) => format!(
            "package: {name} (Microsoft Store copy: the Store updates it; microphone access {:?})",
            mic_access().map(|s| s.0)
        ),
        None => "package: none (installed copy)".into(),
    }
}
