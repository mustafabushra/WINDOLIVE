//! The real Windows backends. Compiled on Windows only; every decision they
//! make lives in the OS-neutral modules next to this one, tested on any OS.

pub mod app;
pub mod ask;
pub mod audio;
pub mod ax;
pub mod bar;
pub mod brightness;
pub mod capture;
pub mod cmdlog;
pub mod count;
pub mod cue;
pub mod files;
pub mod film;
pub mod input;
pub mod jpeg;
pub mod launch;
pub mod lessons;
pub mod marks;
pub mod monitor;
pub mod package;
pub mod paste;
pub mod probe;
pub mod radio;
pub mod record;
pub mod save;
pub mod secrets;
pub mod settings;
pub mod shell;
pub mod shots;
pub mod sound;
pub mod store;
pub mod teach;
pub mod tour;
pub mod ui;
pub mod update;
pub mod window;

use windolive_client_core::aside::{Aside, Near};
use windolive_client_core::backend::Backends;
use windolive_client_core::privacy::TargetBinding;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoIncrementMTAUsage, CoInitializeEx};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};

use crate::winlist;

/// Once per process, on the thread that runs the session: per-monitor DPI
/// awareness (every coordinate is a physical pixel) and a COM apartment.
pub fn init() -> Result<(), String> {
    // SAFETY: process-wide settings, called before any window or COM object.
    unsafe {
        // Fails when already set (by a manifest): fine either way.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr.is_err() {
            return Err(format!("COM: {}", windows::core::Error::from(hr)));
        }
    }
    Ok(())
}

/// Call before a Windows Runtime class is used on a thread that ends after
/// the call (the Bluetooth switch, the Store package's questions). The
/// `windows` crate keeps each class's factory for the life of the process,
/// while Windows unloads the code behind it when the last thread of the
/// shared COM apartment ends: the next use then jumped into unloaded code
/// and the app died (seen in the Store package's install check, on the
/// second question). This keeps the apartment, once, until the process ends.
pub fn keep_windows_runtime() {
    static KEPT: std::sync::Once = std::sync::Once::new();
    KEPT.call_once(|| {
        // SAFETY: no arguments; the cookie is never given back, on purpose.
        let _ = unsafe { CoIncrementMTAUsage() };
    });
}

/// The app instance for `--private NAME`: the process of the topmost visible
/// window whose executable is NAME.exe (a Store app's through its frame).
/// When none matches, the error lists the windows that were considered.
pub fn find_target(name: &str) -> Result<TargetBinding, String> {
    winlist::find_target_in(
        &probe::raw_windows(),
        name,
        &probe::memo_start_time(),
        &probe::image_path,
        &probe::title,
    )
}

/// The pages of the browsers whose Windolive extension connected, for the
/// life of the process. None when the loopback or the data folder refused:
/// pages are then read by UI Automation alone, as before the extension.
fn pages() -> Option<std::sync::Arc<windolive_client_core::page::PageServer>> {
    static PAGES: std::sync::OnceLock<Option<std::sync::Arc<windolive_client_core::page::PageServer>>> =
        std::sync::OnceLock::new();
    PAGES
        .get_or_init(|| {
            let file = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                .join("Windolive")
                .join("page-bridge.txt");
            windolive_client_core::page::PageServer::start(&file)
                .ok()
                .map(std::sync::Arc::new)
        })
        .clone()
}

/// Starts listening for the browser extension, if not yet.
pub fn listen_for_pages() {
    let _ = pages();
}

/// UI Automation, with what the extension reads inside a Chrome or Edge page.
fn paged(
    ax: Box<dyn windolive_client_core::backend::Accessibility>,
) -> Box<dyn windolive_client_core::backend::Accessibility> {
    match pages() {
        Some(pages) => Box::new(windolive_client_core::page::PagedAx::new(
            ax,
            pages,
            Box::new(|target| {
                probe::image_path(target.pid).is_some_and(|p| {
                    std::path::Path::new(&p)
                        .file_name()
                        .is_some_and(|n| crate::launch::page_browser(&n.to_string_lossy()))
                })
            }),
        )),
        None => ax,
    }
}

/// Capture, UI Automation, input and the process probe. `target` is the
/// bound instance in Private mode; None for full screen.
pub fn backends(target: Option<TargetBinding>, background: bool) -> Result<Backends, String> {
    launch::warm();
    Ok(Backends {
        capture: Box::new(capture::WinCapture::new(target)?),
        // On a thread of its own: a program that hangs never holds the
        // session (0.9.18).
        ax: Box::new(Aside::new(
            move || {
                init()?;
                Ok(paged(Box::new(ax::WinAx::new(background)?)))
            },
            Near {
                front: ax::front,
                open_windows: ax::open_windows,
                app: ax::app,
            },
        )?),
        input: Box::new(input::WinInput::default()),
        probe: Box::new(probe::WinProbe),
    })
}
