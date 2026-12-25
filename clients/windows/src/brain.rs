//! The bundled brain (public #1213).
//!
//! The MSI puts the client in `bin\` (on PATH) and the brain's Python one
//! folder up, in `brain\python\`. A client started by hand connected to a
//! brain nobody had started and stopped at "connection refused". Now, when
//! nothing listens at `--brain` and the bundled brain is there, the client
//! starts it, waits until it listens, and stops it when the run ends, as the
//! Linux AppImage's AppRun does. If the brain exits first, or never listens,
//! the error carries the brain's own output.
//!
//! OS-neutral: the tests stand a shell script in for the brain's Python.

use std::io::{BufRead, BufReader, Read};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windolive_client_core::owner::{self, Place};
use windolive_client_core::runner::TASK_STOPPED;

/// How long a brain may take to listen. Its first start can be slow while
/// Windows scans the files; the Start menu entry waits as long.
pub const START_WAIT: Duration = Duration::from_secs(60);
/// The most brain output lines kept for an error (the last ones).
const KEEP_LINES: usize = 200;

/// The bundled brain's Python for the client at `exe`:
/// `<install>\bin\windolive-windows.exe` -> `<install>\brain\python\python.exe`.
/// None outside an install (a cargo build, a copied binary).
pub fn bundled_python(exe: &Path) -> Option<PathBuf> {
    let python = exe.parent()?.parent()?.join("brain").join("python").join("python.exe");
    python.is_file().then_some(python)
}

/// The brain command `windolive-brain.cmd` runs, on `addr`.
/// `token`: the owner token the brain proves to this client.
pub fn command(python: &Path, addr: SocketAddr, token: &str) -> Command {
    let mut cmd = Command::new(python);
    // -I: isolated, so user site-packages, PYTHONPATH and PYTHONUSERBASE
    // cannot load code into the brain (as windolive-brain.cmd).
    cmd.args(["-I", "-B", "-m", "windolive.cli", "serve", "--host"])
        .arg(addr.ip().to_string())
        .arg("--port")
        .arg(addr.port().to_string())
        // The brain keeps the shell's keys (the planner's key lives there),
        // but uses a hosted safety checker or speech-to-text only when the
        // user named one (config file, WINDOLIVE_DECIDER / _STT): a key
        // in the environment alone never sends anything to its company.
        .arg("--only-named-hosted")
        // The brain exits when its stdin closes: when this client exits,
        // even if it crashes, so no brain outlives the run.
        .env("WINDOLIVE_EXIT_WITH_APP", "1")
        // A brain given an owner token serves only the app holding it.
        // The brain reads it once and removes it from its environment.
        .env(owner::TOKEN_ENV, token);
    // The app has no console: without this, Windows opens a console window
    // for the brain's Python. Its output still comes through the pipes.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// [`command`] with `env` added (Settings' keys and safety settings).
/// The owner token and exit-with-app stay as `command` sets them.
pub fn command_with(python: &Path, addr: SocketAddr, token: &str, env: &[(String, String)]) -> Command {
    let mut cmd = command(python, addr, token);
    cmd.envs(
        env.iter()
            .filter(|(k, _)| k != "WINDOLIVE_EXIT_WITH_APP" && k != owner::TOKEN_ENV)
            .map(|(k, v)| (k, v)),
    );
    cmd
}

/// Whether something accepts connections at `addr`.
pub fn listening(addr: SocketAddr) -> bool {
    TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

/// A brain this client started. Dropping it stops the brain.
pub struct StartedBrain {
    child: Child,
    output: Arc<Mutex<Vec<String>>>,
    readers: Vec<JoinHandle<()>>,
}

impl StartedBrain {
    /// Start `cmd` and wait up to `wait` for it to listen at `addr`. The
    /// error says why it did not, with what the brain printed.
    pub fn start(mut cmd: Command, addr: SocketAddr, wait: Duration) -> Result<Self, String> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                format!(
                    "cannot start the bundled brain ({}): {e}",
                    cmd.get_program().to_string_lossy()
                )
            })?;
        let output = Arc::new(Mutex::new(Vec::new()));
        let mut readers = Vec::new();
        if let Some(out) = child.stdout.take() {
            readers.push(read_lines(out, output.clone()));
        }
        if let Some(err) = child.stderr.take() {
            readers.push(read_lines(err, output.clone()));
        }
        let mut brain = StartedBrain { child, output, readers };
        let start = Instant::now();
        loop {
            if let Ok(Some(status)) = brain.child.try_wait() {
                brain.stop();
                return Err(format!(
                    "the brain exited ({}) before it listened on {addr}.{}",
                    describe(status),
                    brain.printed()
                ));
            }
            if listening(addr) {
                return Ok(brain);
            }
            if start.elapsed() >= wait {
                brain.stop();
                return Err(format!(
                    "the brain did not listen on {addr} within {} s, so it was stopped.{}",
                    wait.as_secs(),
                    brain.printed()
                ));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The brain's notes so far (missing keys, the checker it fell back to).
    pub fn notes(&self) -> Vec<String> {
        let lines = self.output.lock().unwrap_or_else(|e| e.into_inner());
        lines.iter().filter(|l| l.starts_with("note:")).cloned().collect()
    }

    /// The brain's timing lines since the last call ("live step: ...",
    /// "live check: ...", "timing: first action ..."), taken out of its output for the app's log.
    pub fn take_timings(&self) -> Vec<String> {
        let mut lines = self.output.lock().unwrap_or_else(|e| e.into_inner());
        let is_timing = |l: &String| {
            ["live step:", "live check:", "timing:"]
                .iter()
                .any(|p| l.starts_with(p))
        };
        let out = lines.iter().filter(|l| is_timing(l)).cloned().collect();
        lines.retain(|l| !is_timing(l));
        out
    }

    /// When the brain has exited during the run: why, with its output.
    pub fn exited(&mut self) -> Option<String> {
        let status = self.child.try_wait().ok().flatten()?;
        self.stop();
        Some(format!(
            "the brain exited ({}) during the run.{}",
            describe(status),
            self.printed()
        ))
    }

    /// The brain's process id (the app stops it this way when it quits
    /// while a task still holds the brain).
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Stop the brain and collect the rest of its output. Safe to repeat.
    fn stop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }

    /// What the brain printed, one `brain:` line each, for an error.
    fn printed(&self) -> String {
        let lines = self.output.lock().unwrap_or_else(|e| e.into_inner());
        if lines.is_empty() {
            return " It printed nothing.".into();
        }
        let mut text = String::from(" Its output:");
        for line in lines.iter() {
            text.push_str("\nbrain: ");
            text.push_str(line);
        }
        text
    }
}

impl Drop for StartedBrain {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Where the brain's progress lines go as they come (the app's log), set once
/// by the app. Without it they stay in the output buffer.
static FORWARD: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

/// Send the brain's planner, model-switch and timing lines to `log` as soon
/// as they are printed.
pub fn forward_progress(log: fn(&str)) {
    let _ = FORWARD.set(log);
}

/// A line worth the app's log while the brain runs. How each request ended
/// is one ("request 3 (voice): done in 1.2 s"): it holds no words of anyone.
pub fn is_progress(line: &str) -> bool {
    [
        "planner:",
        "live step:",
        "live check:",
        "timing:",
        "model call failed",
        "request ",
        "typed text (",
        "not sent:",
        "voice check:",
        "consent:",
        "calculator:",
    ]
    .iter()
    .any(|p| line.starts_with(p))
}

fn read_lines(stream: impl Read + Send + 'static, output: Arc<Mutex<Vec<String>>>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        while matches!(reader.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
            let line = String::from_utf8_lossy(&buf).trim_end().to_string();
            buf.clear();
            if is_progress(&line)
                && let Some(forward) = FORWARD.get()
            {
                forward(&format!("brain: {line}"));
                continue;
            }
            let mut lines = output.lock().unwrap_or_else(|e| e.into_inner());
            lines.push(line);
            if lines.len() > KEEP_LINES {
                lines.remove(0);
            }
        }
    })
}

fn describe(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit code {code}"),
        None => "stopped by a signal".into(),
    }
}

/// The brain a real run talks to.
pub struct Ensured {
    /// The brain this run started; dropping it stops the brain.
    pub started: Option<StartedBrain>,
    /// Where to connect: the asked URL, or the next free port when another
    /// program holds the asked one.
    pub url: String,
    /// The token the brain must prove (None: a brain this run did not start).
    pub owner_token: Option<String>,
}

/// How long one probe of the brain port may take.
const PROBE_WAIT: Duration = Duration::from_secs(1);

/// Before a run. A launcher (the Start menu entry) that started a brain for
/// `url` gave its token in the environment: while something listens there,
/// that brain must prove it. Otherwise,
/// in an install, start the bundled brain with a fresh owner token when
/// nothing listens at `url`, or on the next free port when another program
/// (not a Windolive brain) holds it. A Windolive brain someone else runs is
/// used as it is, unverified. Outside an install nothing is started.
/// `env` is added to a brain it starts: the command line passes what the
/// app passes (`win::app::brain_env`), so both run on the same keys and
/// safety settings.
pub fn ensure(url: &str, exe: &Path, wait: Duration, env: &[(String, String)]) -> Result<Ensured, String> {
    ensure_inner(url, exe, wait, owner::from_env(url), env)
}

/// [`ensure`] with the launcher's token for `url` (None: no launcher).
pub fn ensure_with(url: &str, exe: &Path, wait: Duration, launcher: Option<String>) -> Result<Ensured, String> {
    ensure_inner(url, exe, wait, launcher, &[])
}

/// [`ensure`] for the Windows app: no launcher, and `env` added to a brain
/// it starts (the speech-to-text the app named for push to talk).
pub fn ensure_for_app(url: &str, exe: &Path, wait: Duration, env: &[(String, String)]) -> Result<Ensured, String> {
    ensure_inner(url, exe, wait, None, env)
}

fn ensure_inner(
    url: &str,
    exe: &Path,
    wait: Duration,
    launcher: Option<String>,
    env: &[(String, String)],
) -> Result<Ensured, String> {
    let unverified = || Ensured {
        started: None,
        url: url.to_string(),
        owner_token: None,
    };
    let addr = windolive_client_core::transport::loopback_addr(url)?;
    // The launcher's brain, while it still listens. If it has gone (its
    // window was closed), start our own below with a fresh token, as when no
    // launcher was involved.
    if let Some(token) = launcher
        && listening(addr)
    {
        return Ok(Ensured {
            owner_token: Some(token),
            ..unverified()
        });
    }
    let Some(python) = bundled_python(exe) else {
        return Ok(unverified());
    };
    match owner::place(addr, &|a| owner::listener(a, PROBE_WAIT))? {
        Place::Use(_) => Ok(unverified()),
        Place::Start { addr, moved } => {
            if let Some(note) = moved {
                eprintln!("{note}");
            }
            eprintln!("Starting the bundled brain on {addr}. It stops when this run ends.");
            let token = owner::random_hex()?;
            let cmd = command_with(&python, addr, &token, env);
            let started = StartedBrain::start(cmd, addr, wait)?;
            Ok(Ensured {
                started: Some(started),
                url: owner::url(addr),
                owner_token: Some(token),
            })
        }
    }
}

/// The brain, answering: found or started by `ensure`, then reached by
/// `reach`. A brain this app started that does not answer is stopped and
/// started again, once; the person's own stop ends the wait at once. `log`
/// gets how long it took, so a slow start can be explained later.
pub fn answering<'a, T>(
    brain: &'a mut Option<Ensured>,
    ensure: &mut dyn FnMut() -> Result<Ensured, String>,
    reach: &mut dyn FnMut(&str) -> Result<T, String>,
    log: &dyn Fn(&str),
) -> Result<(&'a Ensured, T), String> {
    let mut again = true;
    loop {
        let at = Instant::now();
        let fresh = brain.is_none();
        if fresh {
            *brain = Some(ensure()?);
            log(&format!(
                "start: brain started after {:.1} s",
                at.elapsed().as_secs_f64()
            ));
        }
        let at = Instant::now();
        let ours = brain.as_ref().expect("set above");
        match reach(&ours.url) {
            Ok(link) => {
                log(&format!(
                    "start: brain answered after {:.1} s",
                    at.elapsed().as_secs_f64()
                ));
                return Ok((brain.as_ref().expect("set above"), link));
            }
            Err(e) if e == TASK_STOPPED || ours.started.is_none() || !again => return Err(e),
            Err(e) => {
                again = false;
                log(&format!("brain: {e}; starting it again"));
                if let Some(why) = brain.as_mut().and_then(|b| b.started.as_mut()).and_then(|b| b.exited()) {
                    log(&why);
                }
                *brain = None; // dropping our brain stops it
            }
        }
    }
}

/// The hint added to "cannot reach the brain" when this client did not
/// start one (no bundled brain next to it, or a brain that stopped).
pub const START_HINT: &str = "Start the brain first: run windolive-brain.cmd in another terminal and leave it open, \
     or start Windolive from the Start menu. If you pass --brain with another port, give the brain the same port \
     (windolive-brain.cmd --port N).";

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn free_addr() -> SocketAddr {
        TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()
    }

    /// Port 1: nothing listens there, and no other test can take it. A free
    /// port that was let go of can be another test's a moment later.
    fn nobodys_addr() -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], 1))
    }

    #[test]
    fn how_a_request_ended_reaches_the_log() {
        assert!(is_progress("request 3 (voice): unchecked in 4.1 s"));
        assert!(is_progress("typed text (12 characters) read back: seen"));
        assert!(!is_progress("Requests are off") && !is_progress("model says request 3"));
    }

    #[test]
    fn the_bundled_python_is_one_folder_above_bin() {
        let root = std::env::temp_dir().join(format!("windolive-brain-layout-{}", std::process::id()));
        let python = root.join("brain").join("python");
        std::fs::create_dir_all(&python).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let exe = root.join("bin").join("windolive-windows.exe");
        assert_eq!(bundled_python(&exe), None, "no python.exe yet");
        std::fs::write(python.join("python.exe"), b"").unwrap();
        assert_eq!(bundled_python(&exe), Some(python.join("python.exe")));
        assert_eq!(bundled_python(Path::new("windolive-windows.exe")), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_command_is_windolive_brain_cmd_on_the_clients_port() {
        let addr: SocketAddr = "127.0.0.1:8799".parse().unwrap();
        let cmd = command(Path::new("python.exe"), addr, &"a".repeat(64));
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(
            args,
            [
                "-I",
                "-B",
                "-m",
                "windolive.cli",
                "serve",
                "--host",
                "127.0.0.1",
                "--port",
                "8799",
                "--only-named-hosted"
            ]
        );
        let envs: Vec<_> = cmd.get_envs().collect();
        assert!(envs.contains(&("WINDOLIVE_EXIT_WITH_APP".as_ref(), Some("1".as_ref()))));
        let token = "a".repeat(64);
        assert!(envs.contains(&("WINDOLIVE_OWNER_TOKEN".as_ref(), Some(token.as_ref()))));
    }

    #[test]
    fn settings_go_to_the_brain_but_never_replace_its_token() {
        let addr: SocketAddr = "127.0.0.1:8799".parse().unwrap();
        let token = "a".repeat(64);
        let env = [
            ("WINDOLIVE_ASK_UNKNOWN_FOCUS".to_string(), "true".to_string()),
            ("GEMINI_API_KEY".to_string(), "k".to_string()),
            (owner::TOKEN_ENV.to_string(), "b".repeat(64)),
            ("WINDOLIVE_EXIT_WITH_APP".to_string(), "0".to_string()),
        ];
        let cmd = command_with(Path::new("python.exe"), addr, &token, &env);
        let envs: Vec<_> = cmd.get_envs().collect();
        let has = |k: &str, v: &str| envs.contains(&(k.as_ref(), Some(v.as_ref())));
        assert!(has("WINDOLIVE_ASK_UNKNOWN_FOCUS", "true"));
        assert!(has("GEMINI_API_KEY", "k"));
        assert!(has(owner::TOKEN_ENV, &token), "{envs:?}");
        assert!(has("WINDOLIVE_EXIT_WITH_APP", "1"), "{envs:?}");
    }

    #[test]
    fn nothing_starts_outside_an_install_or_when_a_brain_listens() {
        let exe = Path::new("windolive-windows.exe");
        let addr = nobodys_addr();
        assert!(
            ensure(&format!("ws://{addr}/v1/session"), exe, START_WAIT, &[])
                .unwrap()
                .started
                .is_none()
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/v1/session", listener.local_addr().unwrap());
        let ensured = ensure(&url, exe, START_WAIT, &[]).unwrap();
        assert!(ensured.started.is_none() && ensured.owner_token.is_none());
        assert_eq!(ensured.url, url);
        assert!(ensure("ws://example.com:8765/v1/session", exe, START_WAIT, &[]).is_err());
    }

    #[test]
    fn a_launcher_token_is_used_only_while_its_brain_listens() {
        let exe = Path::new("windolive-windows.exe");
        let token = Some("a".repeat(64));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/v1/session", listener.local_addr().unwrap());
        let ensured = ensure_with(&url, exe, START_WAIT, token.clone()).unwrap();
        assert_eq!(ensured.owner_token, token, "the launcher's brain proves its token");
        // The launcher's brain has gone: the token is not offered to whatever
        // comes next; the run goes on as if no launcher were involved (here
        // outside an install, so nothing starts and nothing is verified).
        let gone = format!("ws://{}/v1/session", nobodys_addr());
        let ensured = ensure_with(&gone, exe, START_WAIT, token).unwrap();
        assert!(ensured.started.is_none() && ensured.owner_token.is_none());
    }

    #[test]
    fn a_missing_brain_program_says_so() {
        let err = StartedBrain::start(Command::new("windolive-no-such-python"), free_addr(), START_WAIT)
            .err()
            .unwrap();
        assert!(
            err.starts_with("cannot start the bundled brain (windolive-no-such-python):"),
            "{err}"
        );
    }

    #[cfg(unix)]
    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        cmd
    }

    #[cfg(unix)]
    #[test]
    fn a_brain_that_exits_at_once_reports_its_own_output() {
        let cmd = sh("echo 'brain python: test'; echo 'ModuleNotFoundError: No module named windolive' >&2; exit 3");
        let addr = nobodys_addr();
        let err = StartedBrain::start(cmd, addr, START_WAIT).err().unwrap();
        assert!(
            err.starts_with(&format!("the brain exited (exit code 3) before it listened on {addr}.")),
            "{err}"
        );
        assert!(
            err.contains("\nbrain: ModuleNotFoundError: No module named windolive"),
            "{err}"
        );
        assert!(err.contains("\nbrain: brain python: test"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_silent_brain_that_never_listens_is_stopped() {
        let start = Instant::now();
        let err = StartedBrain::start(sh("exec sleep 30"), nobodys_addr(), Duration::from_millis(500))
            .err()
            .unwrap();
        assert!(err.contains("did not listen"), "{err}");
        assert!(err.ends_with("It printed nothing."), "{err}");
        assert!(start.elapsed() < Duration::from_secs(10), "stopped, not waited out");
    }

    #[cfg(unix)]
    #[test]
    fn a_listening_brain_is_used_and_stopped_on_drop() {
        // A stand-in brain that prints a note and then listens until killed.
        let addr = free_addr();
        let script = format!(
            "echo 'note: model x needs KEY, which is not set'; \
             exec python3 -c 'import socket, time; s = socket.socket(); \
             s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind((\"127.0.0.1\", {})); s.listen(); time.sleep(60)'",
            addr.port()
        );
        let mut brain = StartedBrain::start(sh(&script), addr, Duration::from_secs(20)).unwrap();
        assert_eq!(brain.notes(), ["note: model x needs KEY, which is not set"]);
        assert!(brain.exited().is_none(), "still running");
        drop(brain);
        assert!(!listening(addr), "the brain stopped with the run");
    }

    #[cfg(unix)]
    #[test]
    fn a_brain_that_dies_during_the_run_says_why() {
        let addr = free_addr();
        let script = format!(
            "exec python3 -c 'import socket, sys, time; s = socket.socket(); \
             s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind((\"127.0.0.1\", {})); s.listen(); \
             time.sleep(1); print(\"error: boom\", file=sys.stderr); sys.exit(4)'",
            addr.port()
        );
        let mut brain = StartedBrain::start(sh(&script), addr, Duration::from_secs(20)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let why = loop {
            if let Some(why) = brain.exited() {
                break why;
            }
            assert!(Instant::now() < deadline, "the stand-in brain should exit");
            std::thread::sleep(Duration::from_millis(100));
        };
        assert_eq!(
            why,
            "the brain exited (exit code 4) during the run. Its output:\nbrain: error: boom"
        );
    }

    /// A brain "this app started": here a shell that sleeps.
    #[cfg(unix)]
    fn ours(url: &str) -> Ensured {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        Ensured {
            started: Some(StartedBrain::start(sh("exec sleep 30"), addr, START_WAIT).unwrap()),
            url: url.into(),
            owner_token: Some("t".repeat(64)),
        }
    }

    /// Plays `answers` (one per try) and tells what happened: the result,
    /// how many brains were started, and the log.
    #[cfg(unix)]
    fn play(first: Option<Ensured>, answers: &[Result<u8, &str>]) -> (Result<(String, u8), String>, usize, String) {
        let mut brain = first;
        let mut started = 0;
        let mut answers = answers.iter();
        let lines = Mutex::new(Vec::new());
        let result = answering(
            &mut brain,
            &mut || {
                started += 1;
                Ok(ours(&format!("ws://new-{started}")))
            },
            &mut |_| answers.next().expect("no more tries").map_err(String::from),
            &|line| lines.lock().unwrap().push(line.to_string()),
        )
        .map(|(b, link)| (b.url.clone(), link));
        (result, started, lines.into_inner().unwrap().join("\n"))
    }

    #[cfg(unix)]
    #[test]
    fn a_brain_of_ours_that_does_not_answer_is_started_again_once() {
        const SILENT: &str = "the Windolive brain did not answer within 30 s";
        let silent = Err(SILENT);
        let (result, started, log) = play(Some(ours("ws://old")), &[Ok(1)]);
        assert_eq!(
            (result, started),
            (Ok(("ws://old".into(), 1)), 0),
            "one that answers is kept"
        );
        assert!(log.contains("start: brain answered after"), "{log}");

        let (result, started, log) = play(Some(ours("ws://old")), &[silent, Ok(2)]);
        assert_eq!((result, started), (Ok(("ws://new-1".into(), 2)), 1));
        assert!(log.contains("did not answer within 30 s; starting it again"), "{log}");
        assert!(log.contains("start: brain started after"), "{log}");

        let (result, started, _) = play(Some(ours("ws://old")), &[silent, silent]);
        assert_eq!(result.unwrap_err(), SILENT, "the second silence is the answer");
        assert_eq!(started, 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_stop_or_a_brain_of_someone_else_starts_nothing() {
        let (result, started, _) = play(Some(ours("ws://old")), &[Err(TASK_STOPPED)]);
        assert_eq!((result.unwrap_err().as_str(), started), (TASK_STOPPED, 0));
        let theirs = Ensured {
            started: None,
            url: "ws://theirs".into(),
            owner_token: None,
        };
        let (result, started, _) = play(Some(theirs), &[Err("handshake failed: x")]);
        assert_eq!((result.unwrap_err().as_str(), started), ("handshake failed: x", 0));
    }
}
