//! Windolive client for Windows.
//!
//! The session, protocol, safety and privacy rules come from
//! `windolive-client-core`. This crate adds the Windows backends:
//!
//! - capture: Windows.Graphics.Capture. Full screen (the default): one
//!   monitor item. Private mode (opt-in): one item per top-level window of
//!   the bound process (pid plus creation time), composited on black; no
//!   window, no frame ([`frame`], [`winlist`], `win::capture`).
//! - accessibility: UI Automation, one cache request on the target's own
//!   windows; password fields are never read ([`uia`], `win::ax`).
//! - input: UIA patterns (Invoke, Toggle, Select, Value, SetFocus) for
//!   element lines and posted window messages for raw lines in background
//!   mode, never moving the pointer ([`background`]); SendInput tagged with
//!   EVENT_TAG only in drive mode, refused while a modifier is held ([`keys`]).
//! - user monitor: low-level keyboard and mouse hooks; Esc twice stops
//!   everything, user input takes over ([`hooks`], `win::monitor`).
//!
//! Everything that decides something is OS-neutral and tested on any OS.
//! The `win` module only calls the Windows APIs and is compiled on Windows
//! (checked from a Mac with `make check-windows`).

pub mod app;
pub mod background;
pub mod bar;
pub mod brain;
pub mod cmdlog;
pub mod cue;
pub mod echo;
pub mod frame;
pub mod history;
pub mod hooks;
pub mod i18n;
pub mod keys;
pub mod launch;
pub mod lessons;
pub mod marks;
pub mod mine;
pub mod missed;
pub mod names;
pub mod paint;
pub mod runlog;
pub mod stop;
pub mod teach;
pub mod uia;
pub mod winlist;

#[cfg(windows)]
pub mod win;

use windolive_client_core::consent::Gate;
use windolive_client_core::fakes;
use windolive_client_core::runner::{self, Args, FAKE_TARGET, RunHooks};

pub const CLIENT_NAME: &str = concat!(
    "windolive-windows/",
    env!("CARGO_PKG_VERSION_MAJOR"),
    ".",
    env!("CARGO_PKG_VERSION_MINOR")
);

/// Shown before the first frame: what is shared, with whom, and how to stop.
pub fn disclosure(a: &Args) -> String {
    let what = match &a.private {
        Some(name) => format!("only the windows of {name} (Private mode)"),
        None => "your full screen (display 1)".into(),
    };
    format!(
        "Windolive is sharing {what} with the brain at {} until this run ends. \
         Windows draws a yellow border around what is shared. Press Esc twice to stop everything. \
         Esc twice may not reach Windolive while a window running as administrator has focus; \
         click another window first, or close this terminal to stop.",
        a.brain
    )
}

/// The binary: `--fake` runs the fake backends on any OS; otherwise the real
/// Windows backends (Windows only).
pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a = match runner::parse_args(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let print = |line: String| println!("{line}");
    let result = if a.fake {
        // --fake never starts a brain: it is the Start menu entry's check
        // for one that already answers.
        let backends = fakes::backends(a.private.as_ref().map(|_| FAKE_TARGET)).0;
        runner::run_with_output(CLIENT_NAME, &a, backends, RunHooks::fake(), print).map_err(explain)
    } else {
        run_real(&a, print)
    };
    runner::exit_code(result)
}

/// A real run, with the bundled brain started first when none listens
/// (public #1213), before anything is shared.
fn run_real(a: &Args, print: impl FnMut(String)) -> Result<(), String> {
    let exe = std::env::current_exe().unwrap_or_default();
    // The keys and safety settings saved in Settings, as the app uses them,
    // for the bundled brain this run may start.
    #[cfg(windows)]
    let env = match brain::bundled_python(&exe) {
        Some(_) => win::app::brain_env(&|line| eprintln!("brain: {line}")),
        None => Vec::new(),
    };
    #[cfg(not(windows))]
    let env = Vec::new();
    let ensured = brain::ensure(&a.brain, &exe, brain::START_WAIT, &env)?;
    let mut started = ensured.started;
    if let Some(b) = &started {
        for note in b.notes() {
            eprintln!("brain: {note}");
        }
    }
    // The brain may listen on the next free port (another program held the asked one).
    let a = &Args {
        brain: ensured.url,
        ..a.clone()
    };
    let owner_token = ensured.owner_token;
    // A run without --text only checks the connection: no capture backend,
    // no input hooks; the fake ones stand in and no frame is sent. It still
    // proves the token of the brain this run started.
    let result = if a.text.is_none() {
        let backends = fakes::backends(None).0;
        let hooks = RunHooks {
            owner_token,
            ..RunHooks::fake()
        };
        runner::run_with_output(CLIENT_NAME, a, backends, hooks, print)
    } else {
        real(a, owner_token, print)
    };
    match &mut started {
        // The brain this run started: if it died, its own output says why.
        Some(b) => result.map_err(|e| match b.exited() {
            Some(why) => format!("{e}\n{why}"),
            None => e,
        }),
        None => result.map_err(explain),
    }
}

/// "cannot reach the brain" alone does not say what to do: add how to start
/// one. Only for a brain this run did not start.
pub fn explain(error: String) -> String {
    if error.starts_with("cannot reach the brain:") {
        format!("{error}\n{}", brain::START_HINT)
    } else {
        error
    }
}

/// A run on the desktop is under way (`run_on_desktop`, `live_on_desktop`):
/// a closing console waits for it to let go before the process ends.
#[cfg(windows)]
static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(windows)]
struct Running;

#[cfg(windows)]
impl Running {
    fn start() -> Running {
        RUNNING.store(true, std::sync::atomic::Ordering::SeqCst);
        Running
    }
}

#[cfg(windows)]
impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Ctrl+C, Ctrl+Break and a closing console window stop the task as Esc
/// twice does (`stop::on_console`), so held keys are let go and the run
/// prints "stopped"; a second Ctrl+C ends the process at once.
#[cfg(windows)]
unsafe extern "system" fn on_console(event: u32) -> windows::core::BOOL {
    use std::sync::atomic::Ordering;
    let answer = stop::on_console(event, win::monitor::closing());
    win::monitor::close();
    match answer {
        stop::Console::StopTask => true.into(),
        stop::Console::EndNow => false.into(),
        stop::Console::StopAndWait => {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(stop::CLOSE_WAIT_MS);
            while RUNNING.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            true.into()
        }
    }
}

#[cfg(windows)]
fn real(a: &Args, owner_token: Option<String>, output: impl FnMut(String)) -> Result<(), String> {
    win::init()?;
    // SAFETY: a handler with the signature Windows expects; it touches only atomics.
    unsafe {
        let _ = windows::Win32::System::Console::SetConsoleCtrlHandler(Some(on_console), true);
    }
    let gate = Gate::terminal(a.yes).sharing(disclosure(a));
    let brain = Reached {
        owner_token,
        link: None,
        wanted: std::sync::Arc::new(|| !win::monitor::stop_waits()),
    };
    run_on_desktop(a, brain, gate, None, None, false, output)
}

/// The brain a run on the desktop talks to.
#[cfg(windows)]
pub struct Reached {
    /// The token it must prove (`RunHooks::owner_token`).
    pub owner_token: Option<String>,
    /// The connection, when it was made already.
    pub link: Option<windolive_client_core::transport::WsTransport>,
    /// False: the person stopped the run (`RunHooks::wanted`).
    pub wanted: windolive_client_core::transport::Wanted,
}

/// A run with the real backends, as the command line and the app start it:
/// `gate` asks for the consent before the first frame (the terminal or the
/// app's dialog), `confirmer` answers the brain's confirmations (None:
/// denied), `progress` gets what happens as it happens (the app's bar),
/// `wrong`: the person said the request before this one was done wrong.
/// The caller ran `win::init` on this thread.
#[cfg(windows)]
pub fn run_on_desktop(
    a: &Args,
    brain: Reached,
    gate: Gate,
    confirmer: Option<windolive_client_core::session::Confirmer>,
    progress: Option<Box<dyn FnMut(String)>>,
    wrong: bool,
    output: impl FnMut(String),
) -> Result<(), String> {
    let _running = Running::start();
    let target = a.private.as_deref().map(win::find_target).transpose()?;
    let backends = win::backends(target, a.mode == windolive_client_core::protocol::Mode::Background)?;
    let monitor = win::monitor::Monitor::start()?;
    let hooks = RunHooks {
        // Unused without --private (full screen binds nothing).
        target: target.unwrap_or(FAKE_TARGET),
        // The session owns the monitor; the hooks come off when it ends.
        user_events: Box::new(move || monitor.drain()),
        consent: Some(gate),
        owner_token: brain.owner_token,
        confirmer,
        progress,
        wrong,
        link: brain.link,
        wanted: brain.wanted,
    };
    runner::run_with_output(CLIENT_NAME, a, backends, hooks, output)
}

/// A Live conversation with the real backends (the app's Live mode): as
/// [`run_on_desktop`], with the microphone and speaker in `live`.
#[cfg(windows)]
pub fn live_on_desktop(
    a: &Args,
    brain: Reached,
    gate: Gate,
    confirmer: Option<windolive_client_core::session::Confirmer>,
    progress: Option<Box<dyn FnMut(String)>>,
    live: runner::LiveHooks,
    output: impl FnMut(String),
) -> Result<(), String> {
    let _running = Running::start();
    let backends = win::backends(None, false)?;
    let monitor = win::monitor::Monitor::start()?;
    let hooks = RunHooks {
        target: FAKE_TARGET,
        user_events: Box::new(move || monitor.drain()),
        consent: Some(gate),
        owner_token: brain.owner_token,
        confirmer,
        progress,
        wrong: false,
        link: brain.link,
        wanted: brain.wanted,
    };
    runner::run_live(CLIENT_NAME, a, backends, hooks, live, output)
}

#[cfg(not(windows))]
fn real(a: &Args, owner_token: Option<String>, _: impl FnMut(String)) -> Result<(), String> {
    let _ = RunHooks {
        consent: Some(Gate::terminal(a.yes)),
        owner_token,
        ..RunHooks::fake()
    };
    Err("the real Windows backends run on Windows only; use --fake here".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_name_reports_the_package_release() {
        let release = CLIENT_NAME.strip_prefix("windolive-windows/").unwrap();
        assert!(release.split('.').eq(env!("CARGO_PKG_VERSION").split('.').take(2)));
    }

    #[test]
    fn the_disclosure_names_what_is_shared() {
        let full = runner::parse_args(&["--fake".to_string()]).unwrap();
        assert!(disclosure(&full).contains("full screen"));
        assert!(disclosure(&full).contains("Esc twice"));
        assert!(
            disclosure(&full).contains("running as administrator has focus"),
            "the hooks' known gap is said"
        );
        let private = runner::parse_args(&["--private".to_string(), "notepad".to_string()]).unwrap();
        assert!(disclosure(&private).contains("only the windows of notepad"));
    }

    #[test]
    fn a_refused_brain_says_how_to_start_one() {
        let refused = "cannot reach the brain: connection refused (os error 10061)".to_string();
        let explained = explain(refused.clone());
        assert!(explained.starts_with(&refused));
        assert!(explained.contains("windolive-brain.cmd"), "{explained}");
        assert!(explained.contains("--port"), "{explained}");
        let other = "handshake failed: bad response".to_string();
        assert_eq!(explain(other.clone()), other);
    }

    #[test]
    fn real_backends_say_where_they_run() {
        #[cfg(not(windows))]
        assert!(
            real(&runner::parse_args(&[]).unwrap(), None, |_| {})
                .unwrap_err()
                .contains("Windows only")
        );
    }
}
