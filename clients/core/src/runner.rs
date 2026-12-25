//! The command line both client binaries share.
//!
//! ```text
//! windolive-windows --fake [--brain ws://127.0.0.1:8765/v1/session] [--text "..."]
//!                  [--mode dry-run|background|drive] [--private NAME] [--seconds N]
//! ```
//!
//! Dry-run is the default. `--fake` uses the fake backends (fixture frame,
//! scripted accessibility tree, input recorder): nothing on this machine is
//! captured or touched. Without `--fake` the OS backends are used once they
//! exist. A headless client denies every confirmation.

use std::time::{Duration, Instant};

use crate::backend::Backends;
use crate::consent;
use crate::disclosure;
use crate::fakes;
use crate::lane::{Hush, Voice};
use crate::owner;
use crate::privacy::{CaptureScope, TargetBinding, private_display};
use crate::protocol::{BrainEvent, DEFAULT_BRAIN_URL, Mode};
use crate::session::{ANOTHER_WINDOLIVE, Client, ClientConfig, Confirmer, UserMonitor};
use crate::transport::{Gone, Transport, Wanted, WsTransport};

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub brain: String,
    pub text: Option<String>,
    pub mode: Mode,
    pub private: Option<String>,
    pub fake: bool,
    pub seconds: u64,
    /// Accept the recipients the run names without being asked (real runs
    /// ask in the terminal before the first frame).
    pub yes: bool,
    /// A push-to-talk recording (PCM16 24 kHz mono) to send instead of
    /// `text`: the brain transcribes it. Only the Windows app sets it.
    pub speech: Option<Vec<u8>>,
    /// The person allowed drive mode (the app's one-time consent). The
    /// command line never sets it: `--mode drive` is refused there.
    pub drive_consent: bool,
}

pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args {
        brain: DEFAULT_BRAIN_URL.into(),
        text: None,
        mode: Mode::DryRun,
        private: None,
        fake: false,
        seconds: 30,
        yes: false,
        speech: None,
        drive_consent: false,
    };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--brain" => a.brain = value()?,
            "--text" => a.text = Some(value()?),
            "--mode" => a.mode = Mode::parse(&value()?).ok_or("mode is dry-run, background, guide or drive")?,
            "--private" => a.private = Some(value()?),
            "--seconds" => a.seconds = value()?.parse().map_err(|_| "seconds must be a number")?,
            "--fake" => a.fake = true,
            "--yes" => a.yes = true,
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    // TODO(drive): drive stays refused until (1) a consent flow exists and
    // (2) the drive fixes from the #55 review have run on a real Windows
    // desktop: held keys left out of the modifier guard and released on Esc
    // twice, takeover, a cut-short SendInput and exit (plan::Held,
    // Input::release_all, Client's Drop); takeover firing while a batch runs
    // (Client::poll_user before every command); drive points and keys
    // refused outside the target in Private mode (keys::require_on_target).
    // All are built and tested with fakes; none has run on Windows yet.
    if a.mode == Mode::Drive {
        return Err("drive mode needs the app's consent flow, which this headless client does not have".into());
    }
    // Background acts only on a bound app, and only --private binds one: a full
    // screen session would answer every acting line with no_target_app (#1155).
    if a.mode == Mode::Background && a.private.is_none() {
        return Err("background mode acts on one app: add --private APP, for example --private notepad".into());
    }
    if a.text.as_ref().is_some_and(|text| text.trim().is_empty()) {
        return Err("--text needs a non-empty request".into());
    }
    Ok(a)
}

pub const USAGE: &str = "usage: --fake [--brain URL] [--text TEXT] [--mode dry-run|background|guide] [--private NAME] [--seconds N] [--yes]";

/// The fake app instance `--private` binds to in fake runs.
pub const FAKE_TARGET: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};
const TASK_TIMEOUT: &str = "timed out before the task ended";
/// Brain errors that refuse the request itself: the model has no key, or a
/// scripted demo model was asked to act outside dry-run.
/// Push to talk that started no task (nothing heard, no speech service, a
/// transcription failure) is one too.
const REFUSED_REQUEST: [&str; 5] = ["missing_key", "dry_run_only", "audio", "audio_empty", "audio_busy"];
/// What a run without `--text` prints: it captured nothing.
pub const NO_SCREEN_SENT: &str = "connected, no screen sent (no --text: connection check only)";
/// Printed for a brain this launch did not start: it holds no token we
/// gave it, so it cannot prove what it is.
pub const NOT_VERIFIED: &str = "brain not verified: this launch did not start the brain";

/// The binaries' exit code for a run: 0 when the task finished (or there was
/// no task, only a connection check), 3 when another Windolive's brain refused
/// the run, 1 with the reason on stderr otherwise.
/// Lines already went to stdout, so a failed task still shows its results.
pub fn exit_code(result: Result<(), String>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            if e.starts_with(ANOTHER_WINDOLIVE) {
                ANOTHER_WINDOLIVE_EXIT
            } else {
                1
            }
        }
    }
}

/// The exit code when another Windolive's brain refused this run: the Start
/// menu entry tells the user to close that Windolive instead of starting a
/// second brain that cannot get the port.
pub const ANOTHER_WINDOLIVE_EXIT: i32 = 3;

pub fn main(client_name: &str, real: fn() -> Result<Backends, String>) -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a = match parse_args(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let backends = if a.fake {
        fakes::backends(a.private.as_ref().map(|_| FAKE_TARGET)).0
    } else {
        match real() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        }
    };
    let mut hooks = RunHooks::fake();
    if !a.fake {
        hooks.consent = Some(consent::Gate::terminal(a.yes));
    }
    exit_code(run_with_output(client_name, &a, backends, hooks, |line| {
        println!("{line}")
    }))
}

/// What an OS binary adds to [`run`]: the real Private-mode target and the
/// user-input monitor (low-level hooks on Windows).
pub struct RunHooks {
    /// The app instance `--private NAME` binds to.
    pub target: TargetBinding,
    /// User input from the OS monitor. The session owns it and polls it
    /// between brain messages and before every command (Esc twice stops
    /// everything, other input takes over).
    pub user_events: UserMonitor,
    /// The consent step before the first frame. None only for `--fake`
    /// runs, which send the fixture frame, never this computer's screen.
    pub consent: Option<consent::Gate>,
    /// The owner token of the brain this run started itself (Windows starts
    /// the bundled brain). None: the token a launcher put in the environment
    /// for this brain URL, if any (`owner::from_env`).
    pub owner_token: Option<String>,
    /// Asks the person about each `confirm.request` (the app's dialog).
    /// None: confirmations are denied, as in any headless run.
    pub confirmer: Option<Confirmer>,
    /// Gets each thing worth showing while the task runs: what was heard,
    /// the brain's status, each step as it finishes (the app's overlay).
    pub progress: Option<Box<dyn FnMut(String)>>,
    /// The person said the request before this one was done wrong.
    pub wrong: bool,
    /// The connection, when the caller made it already ([`reach`]): the app
    /// starts its brain again when it does not answer, before anything else.
    pub link: Option<WsTransport>,
    /// False: the person stopped this run while the brain was waited for.
    pub wanted: Wanted,
}

impl RunHooks {
    /// The hooks of a `--fake` run: the fake target, no user input, no
    /// consent step.
    pub fn fake() -> Self {
        RunHooks {
            target: FAKE_TARGET,
            user_events: Box::new(Vec::new),
            wrong: false,
            consent: None,
            owner_token: None,
            confirmer: None,
            progress: None,
            link: None,
            wanted: std::sync::Arc::new(|| true),
        }
    }
}

/// How long the brain on this computer may take to answer a connection. It
/// can be slow after hours unused (0.9.18: 5 s was too short twice, and the
/// same brain answered 21 s later).
pub const BRAIN_WAIT: Duration = Duration::from_secs(30);
/// The brain took the connection and did not answer it, or took none.
pub const BRAIN_SILENT: &str = "the Windolive brain did not answer";
/// The person stopped the run.
pub const TASK_STOPPED: &str = "task stopped";

/// Connect to the brain at `url`, for up to [`BRAIN_WAIT`] and only while
/// `wanted` says so.
pub fn reach(url: &str, wanted: Wanted) -> Result<WsTransport, String> {
    reach_within(url, BRAIN_WAIT, wanted)
}

fn reach_within(url: &str, wait: Duration, wanted: Wanted) -> Result<WsTransport, String> {
    WsTransport::connect_while(url, wait, wanted.clone()).map_err(|e| {
        if !wanted() {
            TASK_STOPPED.into()
        } else if e.starts_with("handshake failed: IO error: timed out") {
            format!("{BRAIN_SILENT} within {} s", wait.as_secs())
        } else {
            e
        }
    })
}

/// Connect, send one request, answer the brain until the task ends or time is up.
/// A timeout or a task the brain stopped is an error; its lines are dropped
/// (the binaries use [`run_with_output`], which prints them first).
pub fn run(client_name: &str, a: &Args, backends: Backends) -> Result<Vec<String>, String> {
    run_with(client_name, a, backends, RunHooks::fake())
}

/// [`run`] with a real target and a user-input monitor.
pub fn run_with(client_name: &str, a: &Args, backends: Backends, hooks: RunHooks) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    run_with_output(client_name, a, backends, hooks, |line| lines.push(line))?;
    Ok(lines)
}

/// [`run_with`] that hands each line to `output` as it comes, so command
/// results and replies stay visible even when the task fails.
pub fn run_with_output(
    client_name: &str,
    a: &Args,
    backends: Backends,
    mut hooks: RunHooks,
    mut output: impl FnMut(String),
) -> Result<(), String> {
    // Don't submit a task the client would abandon at once.
    if (a.text.is_some() || a.speech.is_some()) && a.seconds == 0 {
        return Err(TASK_TIMEOUT.into());
    }
    let (cfg, verified) = session_config(client_name, a, &backends, &hooks)?;
    let Some(mut c) = open_session(
        client_name,
        a,
        cfg,
        verified,
        backends,
        &mut hooks,
        &mut output,
        true,
        &mut || Ok(()),
    )?
    else {
        return Ok(());
    };
    if hooks.wrong {
        c.send_wrong()?;
    }
    match (&a.speech, &a.text) {
        (Some(pcm), _) => c.send_speech(pcm)?,
        (None, Some(text)) => c.send_text(text)?,
        (None, None) => unreachable!("checked above"),
    }
    let start = Instant::now();
    let mut progress = hooks.progress.take();
    let mut shown = 0;
    let outcome = wait_for_task(
        &mut c,
        Duration::from_secs(a.seconds),
        || start.elapsed(),
        |c, event| {
            let Some(show) = progress.as_mut() else { return };
            for line in progress_lines(c, event, a.mode, &mut shown) {
                show(line);
            }
        },
    );
    // Exit: let go of anything the agent still holds (the Drop does it too,
    // for error paths; this one reports what was released).
    let released = c.release_input();
    for (i, r) in c.results.iter().enumerate() {
        let line = c
            .lines
            .iter()
            .find(|(id, _)| id == &r.cmd_id)
            .map(|(_, l)| l.as_str())
            .unwrap_or_default();
        output(step_line(i + 1, line, a.mode, r.ok, r.error.as_deref()));
    }
    for s in &c.said {
        output(format!("say: {s}"));
    }
    if c.stopped() {
        output("stopped: Esc pressed twice".into());
    }
    if !released.is_empty() {
        output(format!("released: {}", released.join(", ")));
    }
    // Windows Background input refusals, one hint per command (public #900).
    for hint in c.refusal_hints() {
        output(hint);
    }
    // The rest of the session log: capture refusals, brain errors,
    // confirmations and release failures (public #907, #806).
    for line in log_lines("log", c.log.drain(..)) {
        output(line);
    }
    outcome
}

/// What a Live conversation needs from the app: the microphone, the
/// speaker, and when to end.
pub struct LiveHooks {
    /// The live model (`None`: the brain's default).
    pub provider: Option<String>,
    /// The agent answers out loud.
    pub speak: bool,
    /// The microphone and the speaker, opened when the person started the
    /// conversation (lane.rs).
    pub voice: Voice,
    /// False: the person ended the conversation.
    pub keep_going: Box<dyn FnMut() -> bool>,
    /// What the person typed or pressed meanwhile (one at a time).
    pub typed: Box<dyn FnMut() -> Option<Typed>>,
}

/// Something sent into a running conversation without the voice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Typed {
    Text(String),
    /// "It got me wrong": the last request.
    Wrong,
}

/// How long Live may take to connect before the run gives up.
pub const LIVE_START_WAIT: Duration = Duration::from_secs(30);

/// Frames in Live when nothing ran (a step that ran sends one at once).
pub const LIVE_FRAME_GAP: Duration = Duration::from_millis(500);

/// Said when the live model never answered `live.start`.
pub const LIVE_NO_START: &str = "Live mode did not start: the live model did not answer";

/// A Live conversation: the microphone streams to the brain's live model,
/// which answers out loud, sees the screen about once a second and acts
/// through the same safety gate as a typed request. It runs until the
/// person ends it, the brain ends it, or Esc twice.
pub fn run_live(
    client_name: &str,
    a: &Args,
    backends: Backends,
    mut hooks: RunHooks,
    mut live: LiveHooks,
    mut output: impl FnMut(String),
) -> Result<(), String> {
    if !(live.keep_going)() {
        return Ok(()); // ended while the brain was starting
    }
    let (cfg, verified) = session_config(client_name, a, &backends, &hooks)?;
    let voice = &mut live.voice;
    let mut devices = Duration::ZERO;
    let opened = open_session(
        client_name,
        a,
        cfg,
        verified,
        backends,
        &mut hooks,
        &mut output,
        false,
        &mut || {
            let asked = Instant::now();
            let ready = voice.ready();
            devices = asked.elapsed();
            ready
        },
    );
    let mut c = match opened {
        Err(_) if !(live.keep_going)() => return Ok(()), // ended while it connected
        opened => opened?.expect("a live run always shares the screen"),
    };
    output(format!(
        "start: microphone and speaker after {:.1} s more",
        devices.as_secs_f64()
    ));
    c.live_start(live.provider.as_deref(), live.speak)?;
    // From here on the voice has a thread of its own: no command, screen grab
    // or question on screen makes it stop.
    let hush = to_lane(&mut c, live.voice)?;
    let mut progress = hooks.progress.take();
    let mut show = |line: String| {
        if let Some(p) = progress.as_mut() {
            p(line.clone());
        }
        output(line);
    };
    let started = Instant::now();
    let mut last_frame = Instant::now();
    let mut shown = 0;
    let mut was_on = false;
    let mut acted_seen = 0;
    let outcome = loop {
        c.poll_user()?;
        if c.stopped() {
            break Ok(());
        }
        if !(live.keep_going)() {
            break Ok(());
        }
        let event = c.pump(Duration::from_millis(40))?;
        for line in live_lines(event.as_ref()) {
            show(line);
        }
        for line in progress_lines(&c, event.as_ref(), a.mode, &mut shown) {
            show(line);
        }
        if let Some(BrainEvent::LiveState(l)) = &event {
            match (l.on, &l.error) {
                (false, Some(e)) => break Err(format!("Live mode stopped: {e}")),
                (false, None) if was_on => break Ok(()),
                (true, _) if !was_on => {
                    was_on = true;
                    show(format!(
                        "start: voice model after {:.1} s",
                        started.elapsed().as_secs_f64()
                    ));
                }
                _ => {}
            }
        }
        // Typed while talking: the same session does it, so "it" and the
        // answer to a question mean the same as when they are said.
        if was_on && let Some(typed) = (live.typed)() {
            match typed {
                Typed::Text(text) => c.send_text(&text)?,
                Typed::Wrong => c.send_wrong()?,
            }
        }
        if !was_on && started.elapsed() > LIVE_START_WAIT {
            break Err(LIVE_NO_START.into());
        }
        // A frame right after each step lands, so the brain checks the
        // result without waiting for the next tick; otherwise twice a second.
        let acted = c.results.len() != acted_seen;
        if acted || last_frame.elapsed() >= LIVE_FRAME_GAP {
            acted_seen = c.results.len();
            c.capture_once()?;
            last_frame = Instant::now();
        }
    };
    hush.now();
    if c.live {
        // Best effort: the brain also ends Live when the session closes.
        let _ = c.live_stop();
        let _ = c.pump(Duration::from_millis(200));
    }
    let released = c.release_input();
    if c.stopped() {
        output("stopped: Esc pressed twice".into());
    }
    if !released.is_empty() {
        output(format!("released: {}", released.join(", ")));
    }
    for line in log_lines("log", c.log.drain(..)) {
        output(line);
    }
    outcome
}

/// The connection of a run: the socket, or in Live the voice lane over it.
type Link = Box<dyn Transport + Send>;

/// Put the voice lane between the session and its socket.
fn to_lane(c: &mut Client<Link>, voice: Voice) -> Result<Hush, String> {
    let started = c.started();
    let socket = std::mem::replace(c.transport(), Box::new(Gone));
    let lane = voice.join(socket, started)?;
    let hush = lane.hush();
    *c.transport() = Box::new(lane);
    Ok(hush)
}

/// What a Live event shows: the conversation as it goes.
pub fn live_lines(event: Option<&BrainEvent>) -> Vec<String> {
    match event {
        Some(BrainEvent::LiveState(l)) if l.on => vec!["live: on".into()],
        Some(BrainEvent::LiveTranscript(t)) if t.done && !t.text.trim().is_empty() => match t.role.as_str() {
            "user" => vec![format!("you: {}", t.text.trim())],
            _ => vec![format!("agent: {}", t.text.trim())],
        },
        _ => Vec::new(),
    }
}

/// The session's settings for this run: mode, scope, owner proof.
fn session_config(
    client_name: &str,
    a: &Args,
    backends: &Backends,
    hooks: &RunHooks,
) -> Result<(ClientConfig, bool), String> {
    let mut cfg = ClientConfig::new(client_name);
    // A brain this launch started proves its token before anything is sent
    // (Session::start fails otherwise); any other brain is named unverified.
    cfg.owner_token = hooks.owner_token.clone().or_else(|| owner::from_env(&a.brain));
    let verified = cfg.owner_token.is_some();
    cfg.mode = a.mode;
    cfg.drive_consent = a.drive_consent;
    if let Some(name) = &a.private {
        // Select once. Capture still checks the bound instance on every frame.
        let display = if cfg.platform.as_deref() == Some("windows") {
            match backends.capture.displays().as_slice() {
                [] => return Err("no display".into()),
                [only] => only.id,
                displays => private_display(hooks.target, displays, &backends.capture.windows())
                    .ok_or_else(|| format!("no visible window of {name:?} on any display"))?,
            }
        } else {
            1
        };
        cfg.scope = CaptureScope::Private {
            display,
            binding: hooks.target,
            name: name.clone(),
        };
    }
    Ok((cfg, verified))
}

/// Connect, prove the brain, say what is shared, and (after the consent
/// step) send the first frame. `None`: a bare launch with nothing to do
/// (`needs_screen` false and no request), so nothing was captured.
#[allow(clippy::too_many_arguments)]
fn open_session(
    _client_name: &str,
    a: &Args,
    cfg: ClientConfig,
    verified: bool,
    backends: Backends,
    hooks: &mut RunHooks,
    output: &mut impl FnMut(String),
    bare_ok: bool,
    before_sharing: &mut dyn FnMut() -> Result<(), String>,
) -> Result<Option<Client<Link>>, String> {
    let asked = Instant::now();
    let t: Link = match hooks.link.take() {
        Some(link) => Box::new(link),
        None => Box::new(reach(&a.brain, hooks.wanted.clone())?),
    };
    let mut c = Client::new(cfg, t, backends);
    c.set_user_monitor(std::mem::replace(&mut hooks.user_events, Box::new(Vec::new)));
    if let Some(confirmer) = hooks.confirmer.take() {
        c.set_confirmer(confirmer);
    }
    let created = c
        .start_while(BRAIN_WAIT, &*hooks.wanted)
        .map_err(|e| if (hooks.wanted)() { e } else { TASK_STOPPED.into() })?;
    // For the app's log only: a command line's own output stays as it was.
    if let Some(show) = hooks.progress.as_mut() {
        show(format!("start: session after {:.1} s", asked.elapsed().as_secs_f64()));
    }
    output(format!("session {} with {}", created.session, created.brain));
    if verified {
        output("brain verified: it is the brain this launch started".into());
    } else {
        output(format!("{NOT_VERIFIED} at {}", a.brain));
    }
    output(disclosure::line(&created, &disclosure::env_base_url));
    // No request, no frame: a bare launch (the Linux menu entry, the Windows
    // Start menu check) only checks the connection and sends no frame. The
    // binaries give such a run the fake backends, so no screen backend (on
    // Wayland, the screen-share dialog) is even opened.
    if bare_ok && a.text.is_none() && a.speech.is_none() {
        output(NO_SCREEN_SENT.into());
        return Ok(None);
    }
    // A talk that cannot start (no microphone) says so before the person is
    // asked to share the screen for it.
    before_sharing()?;
    // Real runs: the user accepts the recipients before the first frame.
    if let Some(gate) = &mut hooks.consent {
        // A brain on another machine receives the screen itself.
        let mut recipients = disclosure::recipients(&created, &disclosure::env_base_url);
        recipients.extend(disclosure::brain_recipient(&a.brain));
        gate.check(&recipients, &mut *output)?;
        // The clicks and keys that answered the consent dialog are not a
        // takeover of the task that follows.
        c.forget_user_input()?;
    }
    let sent = c.capture_once()?;
    for line in log_lines("capture", c.log.drain(..)) {
        output(line);
    }
    if !sent {
        // A refused first capture (Private-mode plan or guard) used to leave
        // no trace: the run exited 0 with nothing on screen (#793).
        output("first capture sent no frame".into());
    }
    Ok(Some(c))
}

/// What the app's overlay shows for one pump: the task the brain started
/// (for speech, what it heard), its status labels, a refusal, and each step
/// that finished since the last call (`shown` counts those).
pub fn progress_lines<T: Transport>(
    c: &Client<T>,
    event: Option<&BrainEvent>,
    mode: Mode,
    shown: &mut usize,
) -> Vec<String> {
    let mut out = Vec::new();
    match event {
        Some(BrainEvent::TaskUpdated(t)) if t.state == "active" || t.state == "queued" => {
            out.push(format!("task: {}", t.title))
        }
        Some(BrainEvent::Label(l)) if !l.label.trim().is_empty() => out.push(format!("status: {}", l.label)),
        Some(BrainEvent::Error(e)) => out.push(format!("error: {}", e.message)),
        Some(BrainEvent::Say(s)) => out.push(format!("say: {}", s.text)),
        // "queue: 2 open Word": how many wait, then the words of the next one.
        Some(BrainEvent::QueueUpdated(q)) => out.push(format!("queue: {} {}", q.count, q.next).trim_end().to_string()),
        _ => {}
    }
    for (i, r) in c.results.iter().enumerate().skip(*shown) {
        let line = c
            .lines
            .iter()
            .find(|(id, _)| id == &r.cmd_id)
            .map(|(_, l)| l.as_str())
            .unwrap_or_default();
        out.push(step_line(i + 1, line, mode, r.ok, r.error.as_deref()));
    }
    *shown = c.results.len();
    out
}

/// One result as a person reads it: "step 2: would click at 640, 360".
/// A failure keeps `ok=false` and the reason, so scripts can still find it.
pub fn step_line(n: usize, line: &str, mode: Mode, ok: bool, error: Option<&str>) -> String {
    let what = describe_line(line);
    match (ok, mode) {
        (true, Mode::DryRun) => format!("step {n}: would {what}"),
        (true, _) => format!("step {n}: {what} (done)"),
        (false, _) => format!(
            "step {n}: {what} (not done, ok=false: {})",
            error.unwrap_or("no reason given")
        ),
    }
}

/// `open` of a link that starts a new message with its text filled in.
fn is_compose(rest: &str) -> bool {
    let link = rest.trim_matches('"').to_lowercase();
    link.starts_with("mailto:") || link.starts_with("https://mail.google.com/mail/?view=cm")
}

/// A command line in plain words. Unknown lines are shown as they are.
pub fn describe_line(line: &str) -> String {
    let line = line.trim();
    if line.is_empty() {
        return "run a command".into();
    }
    let (verb, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    let nums: Vec<&str> = rest.split_whitespace().collect();
    let at = |i: usize| match (nums.get(i), nums.get(i + 1)) {
        (Some(x), Some(y)) => format!("at {x}, {y}"),
        _ => String::new(),
    };
    match verb {
        "click" => {
            let button = nums.get(2).filter(|b| ["right", "middle"].contains(b));
            match button {
                Some(b) => format!("{b}-click {}", at(0)),
                None => format!("click {}", at(0)),
            }
        }
        "double" => format!("double-click {}", at(0)),
        "move" => format!("move the pointer to {}", at(0).trim_start_matches("at ")),
        "drag" => match nums.as_slice() {
            [x1, y1, x2, y2, ..] => format!("drag from {x1}, {y1} to {x2}, {y2}"),
            _ => format!("drag {rest}"),
        },
        "scroll" => match nums.as_slice() {
            [_, _, _, dy, ..] if dy.starts_with('-') => "scroll up".into(),
            [_, _, _, _, ..] => "scroll down".into(),
            _ => "scroll".into(),
        },
        "type" => format!("type {rest}"),
        "press" => format!("press {rest}"),
        "hold" => format!("hold {rest}"),
        "release" => format!("let go of {rest}"),
        "wait" => format!("wait {rest} ms"),
        // Its text is the person's own, as typed text is: never shown or kept.
        "open" if is_compose(rest) => "open a new message".into(),
        "open" => format!("open {rest}"),
        "window" if matches!(nums.first(), Some(&"volume" | &"brightness")) => format!("set {rest}"),
        "window" if matches!(nums.first(), Some(&"mute" | &"unmute")) => format!("{rest} the sound"),
        "window" if nums.first() == Some(&"bluetooth_on") => "turn Bluetooth on".into(),
        "window" if nums.first() == Some(&"bluetooth_off") => "turn Bluetooth off".into(),
        "window" if nums.first() == Some(&"teach") => "start teach mode".into(),
        "window" if nums.first() == Some(&"lessons") => "open My lessons".into(),
        "window" if nums.first() == Some(&"settings") => "open Windolive's settings".into(),
        "window" if nums.first() == Some(&"memory") => "open My memory".into(),
        "window" if nums.first() == Some(&"problems") => "open Latest problems".into(),
        "window" if nums.first() == Some(&"show_moved") => "show where the files went".into(),
        "window" if matches!(nums.first(), Some(&"move_files" | &"copy_files")) && rest.contains(" > ") => {
            let (action, what) = rest.split_once(' ').unwrap_or((rest, ""));
            let what = what.trim().trim_matches('"');
            let (what, to) = what.rsplit_once(" > ").unwrap_or((what, ""));
            let what = what.split_once('/').map_or(what, |(_, n)| n);
            let verb = if action == "copy_files" { "copy" } else { "move" };
            format!("{verb} file {what:?} to {to:?}")
        }
        "window" if nums.first() == Some(&"move_files") => rest.replacen("move_files", "move the files to", 1),
        "window" if nums.first() == Some(&"copy_files") => rest.replacen("copy_files", "copy the files to", 1),
        "window" if nums.first() == Some(&"rename_back") => "give the file its old name back".into(),
        "window" if nums.first() == Some(&"rename_file") => {
            let what = rest.split_once(' ').map_or("", |(_, w)| w).trim().trim_matches('"');
            let (what, new) = what.rsplit_once(" > ").unwrap_or(("the selected file", what));
            let what = what.rsplit_once('/').map_or(what, |(_, n)| n);
            format!("rename {what:?} to {new:?}")
        }
        "window" if nums.first() == Some(&"delete_files") => {
            let what = rest.split_once(' ').map_or("", |(_, w)| w).trim().trim_matches('"');
            let what = what.rsplit_once('/').map_or(what, |(_, n)| n);
            format!("delete {what:?} to the Recycle Bin")
        }
        "window" if matches!(nums.first(), Some(&"latest_file" | &"select_file")) => {
            let (action, what) = rest.split_once(' ').unwrap_or((rest, ""));
            let verb = if action == "latest_file" {
                "look for the latest"
            } else {
                "select"
            };
            format!("{verb} {}", what.trim())
        }
        "window" if nums.first() == Some(&"empty_bin") => "empty the Recycle Bin".into(),
        "window" if nums.first() == Some(&"save_as") => rest.replacen("save_as", "save the file as", 1),
        "window" if nums.first() == Some(&"hide_icons") => "hide the desktop icons".into(),
        "window" if nums.first() == Some(&"show_icons") => "show the desktop icons".into(),
        "window" if nums.first() == Some(&"record_start") => "start recording the screen".into(),
        "window" if nums.first() == Some(&"record_stop") => "stop recording the screen".into(),
        "window" => format!(
            "{} window {}",
            nums.first().unwrap_or(&"change"),
            rest.split_once(' ').map_or("", |(_, n)| n)
        )
        .trim_end()
        .to_string(),
        "focus" => format!("focus element {rest}"),
        "say" => format!("say {rest}"),
        "done" => format!("finish: {rest}"),
        "point" | "circle" | "arrow" | "highlight" => format!("show {verb} {rest}"),
        _ => line.to_string(),
    }
}

/// Session log lines for the terminal, each with `prefix`. A run whose
/// target stays hidden logs the same refusal on every capture, so repeats
/// in a row print once with a count.
pub fn log_lines(prefix: &str, log: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut runs: Vec<(String, usize)> = Vec::new();
    for line in log {
        match runs.last_mut() {
            Some((last, n)) if *last == line => *n += 1,
            _ => runs.push((line, 1)),
        }
    }
    runs.into_iter()
        .map(|(line, n)| match n {
            1 => format!("{prefix}: {line}"),
            n => format!("{prefix}: {line} (x{n})"),
        })
        .collect()
}

/// Answer the brain until the task ends. `Ok` when it is done or the user
/// pressed Esc twice (their own stop, reported as a line); an error when the
/// brain stopped it or `budget` ran out. Polls take the remaining budget, so a
/// huge `--seconds` never overflows an `Instant`.
fn wait_for_task<T: Transport>(
    c: &mut Client<T>,
    budget: Duration,
    mut elapsed: impl FnMut() -> Duration,
    mut on_event: impl FnMut(&Client<T>, Option<&BrainEvent>),
) -> Result<(), String> {
    let mut last_frame = Duration::ZERO;
    loop {
        let remaining = budget.saturating_sub(elapsed());
        if remaining.is_zero() {
            break;
        }
        c.poll_user()?;
        if c.stopped() {
            return Ok(());
        }
        let event = c.pump(remaining.min(Duration::from_millis(100)))?;
        on_event(c, event.as_ref());
        if c.stopped() {
            return Ok(()); // Esc twice while a batch ran
        }
        match event {
            Some(BrainEvent::TaskUpdated(t)) => match t.state.as_str() {
                "done" => return Ok(()),
                "stopped" => return Err(TASK_STOPPED.into()),
                _ => {}
            },
            // The brain refused the request before any task existed: no task
            // will ever end, so stop now with its words instead of waiting
            // out --seconds and saying "timed out".
            Some(BrainEvent::Error(e)) if REFUSED_REQUEST.contains(&e.code.as_str()) => return Err(e.message),
            _ => {}
        }
        // A read can cross both the refresh interval and the task timeout.
        let now = elapsed();
        if now >= budget {
            break;
        }
        if now.saturating_sub(last_frame) >= Duration::from_secs(1) {
            c.capture_once()?;
            last_frame = elapsed();
        }
    }
    Err(TASK_TIMEOUT.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lines_prefix_each_line_and_count_repeats() {
        // public #907: a hidden Private-mode target logs one refusal per
        // capture; the exit print says it once with a count.
        let log = [
            "no frame: NoTargetWindow",
            "no frame: NoTargetWindow",
            "brain error x: y",
            "no frame: NoTargetWindow",
        ];
        assert_eq!(
            log_lines("log", log.map(String::from)),
            [
                "log: no frame: NoTargetWindow (x2)",
                "log: brain error x: y",
                "log: no frame: NoTargetWindow",
            ]
        );
        assert!(log_lines("capture", Vec::new()).is_empty());
    }

    #[test]
    fn a_session_with_an_owner_token_needs_the_brains_matching_proof() {
        use crate::protocol::{encode, ev};
        use crate::transport::{Incoming, mem_pair};
        use serde_json::{Value, json};

        let token = "k".repeat(64);
        // `answer`: what the brain puts in owner_proof for the nonce it got.
        let start = |answer: fn(&str, &str) -> Option<String>| {
            let (transport, mut brain) = mem_pair();
            let brain_token = token.clone();
            let brain_side = std::thread::spawn(move || {
                let Ok(Some(Incoming::Text(create))) = brain.recv(Duration::from_secs(5)) else {
                    panic!("no session.create");
                };
                let create: Value = serde_json::from_str(&create).unwrap();
                let data = &create["data"];
                let nonce = data["owner_nonce"].as_str().unwrap().to_string();
                assert_eq!(nonce.len(), 64);
                assert_eq!(
                    data["owner_proof"].as_str().unwrap(),
                    owner::proof(&brain_token, owner::Role::App, &nonce),
                    "the client proves the token, never sends it"
                );
                assert!(!create.to_string().contains(&brain_token));
                let mut created = json!({"session": "s_1", "brain": "test"});
                if let Some(p) = answer(&brain_token, &nonce) {
                    created["owner_proof"] = p.into();
                }
                brain
                    .send_text(encode(ev::SESSION_CREATED, Some("s_1"), 0.0, 1, &created))
                    .unwrap();
            });
            let mut cfg = ClientConfig::new("test");
            cfg.owner_token = Some(token.clone());
            let mut c = Client::new(cfg, transport, fakes::backends(None).0);
            let result = c.start(Duration::from_secs(5)).map(|_| ());
            brain_side.join().unwrap();
            result
        };
        assert_eq!(start(|t, n| Some(owner::proof(t, owner::Role::Brain, n))), Ok(()));
        let not_ours = Err(crate::session::NOT_OURS.to_string());
        assert_eq!(start(|_, _| None), not_ours, "a brain without the token");
        // The app's proof sent back (a replay) is not the brain's.
        assert_eq!(start(|t, n| Some(owner::proof(t, owner::Role::App, n))), not_ours);
    }

    #[test]
    fn nothing_the_brain_sends_before_its_proof_is_acted_on() {
        use crate::protocol::{encode, ev};
        use crate::transport::{Incoming, mem_pair};
        use serde_json::{Value, json};

        let token = "k".repeat(64);
        let (transport, mut brain) = mem_pair();
        let brain_token = token.clone();
        let brain_side = std::thread::spawn(move || {
            let Ok(Some(Incoming::Text(create))) = brain.recv(Duration::from_secs(5)) else {
                panic!("no session.create");
            };
            let create: Value = serde_json::from_str(&create).unwrap();
            let nonce = create["data"]["owner_nonce"].as_str().unwrap().to_string();
            // Before session.created: a click, an element query and a
            // confirmation. A brain that is not ours must not get any of them run.
            let click = json!({"cmds": [{"cmd_id": "c_1", "line": "click 10 10", "mode": "background"}]});
            brain
                .send_text(encode(ev::COMMANDS, Some("s_1"), 0.0, 1, &click))
                .unwrap();
            let query = json!({"query_id": "q_1"});
            brain
                .send_text(encode(ev::AX_QUERY, Some("s_1"), 0.0, 2, &query))
                .unwrap();
            let confirm = json!({"confirm_id": "k_1", "summary": "send it", "countdown_s": 5.0});
            brain
                .send_text(encode(ev::CONFIRM_REQUEST, Some("s_1"), 0.0, 3, &confirm))
                .unwrap();
            let proof = owner::proof(&brain_token, owner::Role::Brain, &nonce);
            let created = json!({"session": "s_1", "brain": "test", "owner_proof": proof});
            brain
                .send_text(encode(ev::SESSION_CREATED, Some("s_1"), 0.0, 4, &created))
                .unwrap();
            // Everything the client sent after its session.create.
            let mut sent = Vec::new();
            while let Ok(Some(Incoming::Text(t))) = brain.recv(Duration::from_millis(300)) {
                sent.push(t);
            }
            sent
        });
        let (backends, h) = fakes::backends(Some(FAKE_TARGET));
        let mut cfg = ClientConfig::new("test");
        cfg.owner_token = Some(token);
        cfg.mode = Mode::Background;
        cfg.confirm = crate::safety::ConfirmPolicy::Approve;
        let mut c = Client::new(cfg, transport, backends);
        let created = c.start(Duration::from_secs(5)).unwrap();
        assert_eq!(created.session, "s_1");
        drop(c);
        let sent = brain_side.join().unwrap();
        assert!(sent.is_empty(), "nothing went back to the brain: {sent:?}");
        assert!(h.posted.borrow().is_empty(), "no input was posted");
        assert!(h.ax_reads.borrow().is_empty(), "no element table was read");
    }

    /// "The voice cuts out when it runs a command, or when the question pops
    /// up" (0.9.6): a whole Live run whose question blocks the session.
    #[test]
    fn the_agent_keeps_talking_while_a_question_is_on_screen() {
        use crate::lane::LiveAudio;
        use crate::media::{MediaKind, encode as media};
        use crate::protocol::{encode, ev};
        use serde_json::json;
        use std::sync::{Arc, Mutex};
        use tungstenite::Message;

        struct Speaker(Arc<Mutex<Vec<u8>>>);
        impl LiveAudio for Speaker {
            fn mic(&mut self) -> Vec<u8> {
                Vec::new()
            }
            fn play(&mut self, pcm: &[u8]) {
                self.0.lock().unwrap().push(pcm[0]);
            }
            fn flush(&mut self) {}
        }

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/v1/session", listener.local_addr().unwrap());
        let brain = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            let mut answer = None;
            let mut typed = Vec::new();
            while let Ok(msg) = ws.read() {
                let Message::Text(text) = msg else { continue };
                let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                let mut say = |kind: &str, data| ws.send(Message::text(encode(kind, Some("s_1"), 0.0, 1, &data)));
                match v["type"].as_str().unwrap_or_default() {
                    ev::SESSION_CREATE => say(ev::SESSION_CREATED, json!({"session": "s_1", "brain": "t"})).unwrap(),
                    ev::LIVE_START => {
                        say(ev::LIVE_STATE, json!({"on": true, "provider": "fake"})).unwrap();
                        let ask = json!({"confirm_id": "k", "summary": "click 1 1", "countdown_s": 60});
                        say(ev::CONFIRM_REQUEST, ask).unwrap();
                        for n in 1..=5u8 {
                            let voice = media(MediaKind::VoiceOut, 1.0, u32::from(n), &[n, n]);
                            ws.send(Message::binary(voice)).unwrap();
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                    ev::CONFIRM_REPLY => {
                        answer = v["data"]["approved"].as_bool();
                    }
                    ev::INPUT_TEXT_APPEND => {
                        typed.push(v["data"].clone());
                        if typed.len() == 2 {
                            say(ev::LIVE_STATE, json!({"on": false, "provider": "fake"})).unwrap();
                        }
                    }
                    _ => {}
                }
            }
            (answer, typed)
        });
        let played: Arc<Mutex<Vec<u8>>> = Arc::default();
        let (speaker, heard) = (played.clone(), played.clone());
        let mut hooks = RunHooks::fake();
        hooks.confirmer = Some(Box::new(move |_| {
            // The question is open: the session's thread waits right here.
            let end = Instant::now() + Duration::from_secs(5);
            while heard.lock().unwrap().len() < 5 && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            heard.lock().unwrap().len() == 5
        }));
        let mut boxed = vec![Typed::Wrong, Typed::Text("open word".into())];
        let live = LiveHooks {
            provider: None,
            speak: true,
            voice: Voice::open(Box::new(move || Ok(Box::new(Speaker(speaker)) as _)), Box::new(|| true)).unwrap(),
            keep_going: Box::new(|| true),
            typed: Box::new(move || boxed.pop()),
        };
        let a = parse_args(&s(&["--fake", "--brain", &url])).unwrap();
        let (backends, _h) = fakes::backends(Some(FAKE_TARGET));
        run_live("test", &a, backends, hooks, live, |_| {}).unwrap();
        assert_eq!(*played.lock().unwrap(), [1, 2, 3, 4, 5]);
        let (answer, typed) = brain.join().unwrap();
        assert_eq!(answer, Some(true), "all of it was heard before the answer");
        // What is typed meanwhile goes into the same conversation (0.9.6
        // dropped it: "Still working on the last task").
        assert_eq!(
            typed,
            [json!({"text": "open word"}), json!({"text": "", "wrong": true})]
        );
    }

    #[test]
    fn a_brain_that_serves_another_windolive_is_named_plainly() {
        use crate::session::ANOTHER_WINDOLIVE;
        assert_eq!(exit_code(Err(ANOTHER_WINDOLIVE.into())), ANOTHER_WINDOLIVE_EXIT);
        assert_eq!(exit_code(Err("cannot reach the brain: refused".into())), 1);
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// What a stub brain received: frames, and the kinds of text messages.
    struct Received {
        frames: usize,
        kinds: Vec<String>,
    }

    /// A WebSocket brain on a free loopback port that answers
    /// `session.created` with `created` and ends any task at once.
    fn stub_brain(created: serde_json::Value) -> (String, std::thread::JoinHandle<Received>) {
        use crate::protocol::{encode, ev};
        use tungstenite::Message;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/v1/session", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            let mut got = Received {
                frames: 0,
                kinds: Vec::new(),
            };
            while let Ok(msg) = ws.read() {
                match msg {
                    Message::Binary(_) => got.frames += 1,
                    Message::Text(text) => {
                        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                        let kind = v["type"].as_str().unwrap_or_default().to_string();
                        let reply = match kind.as_str() {
                            ev::SESSION_CREATE => Some(encode(ev::SESSION_CREATED, Some("s_1"), 0.0, 1, &created)),
                            ev::INPUT_TEXT_APPEND => {
                                let task = serde_json::json!({"task_id": 1, "state": "done", "title": "t"});
                                Some(encode(ev::TASK_UPDATED, Some("s_1"), 1.0, 2, &task))
                            }
                            _ => None,
                        };
                        got.kinds.push(kind);
                        if let Some(reply) = reply {
                            ws.send(Message::text(reply)).unwrap();
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            got
        });
        (url, handle)
    }

    fn anthropic_brain() -> serde_json::Value {
        serde_json::json!({
            "session": "s_1", "brain": "windolive/0.2",
            "provider": "anthropic:claude-sonnet-5", "decider": "local", "stt": "off", "voice_local": false
        })
    }

    /// The hooks of a real run, with a consent gate that answers `answers`
    /// in order and records each question.
    fn real_hooks(
        path: &std::path::Path,
        answers: &[Option<&str>],
    ) -> (RunHooks, std::rc::Rc<std::cell::RefCell<Vec<String>>>) {
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = asked.clone();
        let mut answers: Vec<Option<String>> = answers.iter().rev().map(|a| a.map(String::from)).collect();
        let gate = consent::Gate::new(
            Some(path.to_path_buf()),
            false,
            Box::new(move |q: &str| {
                log.borrow_mut().push(q.to_string());
                answers.pop().flatten()
            }),
        );
        let hooks = RunHooks {
            consent: Some(gate),
            ..RunHooks::fake()
        };
        (hooks, asked)
    }

    fn consent_file(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("windolive-runner-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join(consent::FILE)
    }

    #[test]
    fn a_bare_launch_connects_and_sends_no_frame() {
        // The Linux menu entry runs `windolive` with no arguments: it used to
        // send one full-screen frame before looking at --text.
        let (url, brain) = stub_brain(anthropic_brain());
        let a = parse_args(&s(&["--brain", &url])).unwrap();
        let path = consent_file("bare");
        let (hooks, asked) = real_hooks(&path, &[]);
        let mut out = Vec::new();
        run_with_output("test", &a, fakes::backends(None).0, hooks, |l| out.push(l)).unwrap();
        let got = brain.join().unwrap();
        assert_eq!(got.frames, 0, "{out:?}");
        assert_eq!(got.kinds, [crate::protocol::ev::SESSION_CREATE]);
        assert!(
            out.iter().any(|l| l.starts_with("connected, no screen sent")),
            "{out:?}"
        );
        assert!(asked.borrow().is_empty(), "nothing to consent to");
    }

    #[test]
    fn a_real_run_names_the_recipients_and_waits_for_a_yes_before_the_first_frame() {
        let path = consent_file("ask");
        let args = |url: &str| parse_args(&s(&["--brain", url, "--text", "hi", "--seconds", "5"])).unwrap();

        // No one answers (no terminal): no frame, no request.
        let (url, brain) = stub_brain(anthropic_brain());
        let (hooks, asked) = real_hooks(&path, &[None]);
        let err = run_with_output("test", &args(&url), fakes::backends(None).0, hooks, |_| {}).unwrap_err();
        let got = brain.join().unwrap();
        assert!(err.starts_with("no screen sent"), "{err}");
        assert_eq!(got.frames, 0);
        assert_eq!(got.kinds, [crate::protocol::ev::SESSION_CREATE]);
        assert!(asked.borrow()[0].contains("to Anthropic"), "{:?}", asked.borrow());
        assert!(!path.exists());

        // Enter: the frame and the request go out, and the yes is kept.
        let (url, brain) = stub_brain(anthropic_brain());
        let (hooks, _) = real_hooks(&path, &[Some("\n")]);
        let mut out = Vec::new();
        run_with_output("test", &args(&url), fakes::backends(None).0, hooks, |l| out.push(l)).unwrap();
        let got = brain.join().unwrap();
        assert!(got.frames >= 1, "{out:?}");
        assert!(out.contains(&"consent: accepted for Anthropic".to_string()), "{out:?}");

        // The same recipients on the next run: no question.
        let (url, brain) = stub_brain(anthropic_brain());
        let (hooks, asked) = real_hooks(&path, &[]);
        run_with_output("test", &args(&url), fakes::backends(None).0, hooks, |_| {}).unwrap();
        assert!(brain.join().unwrap().frames >= 1);
        assert!(asked.borrow().is_empty());

        // A hosted safety check adds OpenAI: ask again before any frame.
        let mut more = anthropic_brain();
        more["decider"] = "openai:gpt-6-luna".into();
        let (url, brain) = stub_brain(more);
        let (hooks, asked) = real_hooks(&path, &[Some("n\n")]);
        let err = run_with_output("test", &args(&url), fakes::backends(None).0, hooks, |_| {}).unwrap_err();
        assert_eq!(err, "no screen sent: you did not accept");
        assert_eq!(brain.join().unwrap().frames, 0);
        assert!(asked.borrow()[0].contains("OpenAI is new"), "{:?}", asked.borrow());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn yes_is_a_flag() {
        assert!(parse_args(&s(&["--yes"])).unwrap().yes);
        assert!(!parse_args(&s(&[])).unwrap().yes);
    }

    #[test]
    fn a_refused_request_ends_at_once_with_the_brains_words() {
        use crate::protocol::{encode, ev};
        use crate::transport::mem_pair;
        use serde_json::json;

        let cases = [
            (
                "windolive-windows/0.2",
                "missing_key",
                "No key for OpenRouter. Run setx OPENROUTER_API_KEY <your key> in a terminal, then start Windolive again.",
            ),
            (
                "windolive-linux/0.2",
                "missing_key",
                "No key for OpenRouter. Run export OPENROUTER_API_KEY=<your key>, then start Windolive from that terminal.",
            ),
            (
                "windolive-linux/0.2",
                "dry_run_only",
                "The demo model only runs in dry run.",
            ),
        ];
        for (client, code, message) in cases {
            let (transport, mut brain) = mem_pair();
            let mut c = Client::new(ClientConfig::new(client), transport, fakes::backends(None).0);
            let created = json!({"session": "s_1", "brain": "test"});
            brain
                .send_text(encode(ev::SESSION_CREATED, Some("s_1"), 0.0, 1, &created))
                .unwrap();
            c.start(Duration::from_secs(1)).unwrap();
            let error = json!({"code": code, "message": message});
            brain.send_text(encode(ev::ERROR, Some("s_1"), 1.0, 2, &error)).unwrap();
            // The clock stands still for a few reads: without the fix the
            // loop waits out the whole budget and says "timed out".
            let budget = Duration::from_secs(30);
            let mut clock = [0, 0, 0, 0].into_iter().map(Duration::from_secs);
            let outcome = wait_for_task(&mut c, budget, || clock.next().unwrap_or(budget), |_, _| {});
            assert_eq!(outcome, Err(message.to_string()), "{client} {code}");
        }
    }

    #[test]
    fn refresh_only_while_the_task_is_pending() {
        use crate::protocol::{encode, ev};
        use crate::transport::mem_pair;
        use serde_json::json;

        let check = |states: &[&str], seconds, expected, frames| {
            let (transport, mut brain) = mem_pair();
            let (backends, h) = fakes::backends(Some(FAKE_TARGET));
            let mut cfg = ClientConfig::new("test");
            cfg.scope = CaptureScope::Private {
                display: 1,
                binding: FAKE_TARGET,
                name: "Fixture".into(),
            };
            let mut c = Client::new(cfg, transport, backends);
            let created = json!({"session": "s_1", "brain": "test"});
            brain
                .send_text(encode(ev::SESSION_CREATED, Some("s_1"), 0.0, 1, &created))
                .unwrap();
            c.start(Duration::from_secs(1)).unwrap();
            c.capture_once().unwrap();
            for (i, state) in states.iter().enumerate() {
                let task = json!({"task_id": 1, "state": state, "title": "test"});
                brain
                    .send_text(encode(ev::TASK_UPDATED, Some("s_1"), 1.0, i as u64 + 2, &task))
                    .unwrap();
            }
            // The first read reaches the one-second refresh boundary.
            let budget = Duration::from_secs(seconds);
            let mut clock = [0, 1, 1, 1].into_iter().map(Duration::from_secs);
            let outcome = wait_for_task(&mut c, budget, || clock.next().unwrap_or(budget), |_, _| {});
            assert_eq!(outcome, expected);
            assert_eq!(*h.grabs.borrow(), frames);
            assert_eq!(h.ax_reads.borrow().len(), frames as usize);
        };
        check(&["done"], u64::MAX, Ok(()), 1);
        check(&["stopped"], 2, Err("task stopped".into()), 1);
        check(&["active"], 1, Err(TASK_TIMEOUT.into()), 1);
        check(&["active", "done"], 2, Ok(()), 2);
    }

    #[test]
    fn dry_run_is_the_default_and_drive_is_refused() {
        let a = parse_args(&s(&["--fake", "--text", "hi"])).unwrap();
        assert_eq!(
            (a.mode, a.fake, a.brain.as_str()),
            (Mode::DryRun, true, DEFAULT_BRAIN_URL)
        );
        assert!(parse_args(&s(&["--text", "  "])).is_err());
        assert!(parse_args(&s(&["--mode", "drive"])).is_err());
        assert!(
            parse_args(&s(&["--mode", "background"]))
                .unwrap_err()
                .contains("--private"),
            "full screen binds no app, so background could never act"
        );
        for mode in ["dry-run", "guide"] {
            assert!(parse_args(&s(&["--mode", mode])).is_ok(), "{mode} needs no --private");
        }
        assert!(parse_args(&s(&["--mode"])).is_err());
        assert!(parse_args(&s(&["--bogus"])).is_err());
        assert_eq!(
            parse_args(&s(&["--mode", "background", "--private", "FixtureApp"]))
                .unwrap()
                .private
                .as_deref(),
            Some("FixtureApp")
        );
    }
}

#[cfg(test)]
mod step_tests {
    use super::*;

    #[test]
    fn steps_read_as_words() {
        assert_eq!(
            step_line(1, "click 640 360", Mode::DryRun, true, None),
            "step 1: would click at 640, 360"
        );
        assert_eq!(
            step_line(2, "type \"hello\"", Mode::DryRun, true, None),
            "step 2: would type \"hello\""
        );
        assert_eq!(
            step_line(3, "press control+s", Mode::Background, true, None),
            "step 3: press control+s (done)"
        );
        assert_eq!(
            step_line(
                4,
                "open \"Notepad\"",
                Mode::DryRun,
                false,
                Some("bad_command: interrupted by the user")
            ),
            "step 4: open \"Notepad\" (not done, ok=false: bad_command: interrupted by the user)"
        );
        assert_eq!(describe_line("scroll 10 20 0 -300"), "scroll up");
        assert_eq!(describe_line("click 5 6 right"), "right-click at 5, 6");
        assert_eq!(describe_line("move 1 2"), "move the pointer to 1, 2");
        assert_eq!(describe_line("frobnicate 1"), "frobnicate 1");
        for link in [
            "mailto:sami@example.com?body=secret%20words",
            "https://mail.google.com/mail/?view=cm&fs=1&to=sami%40example.com&body=secret",
        ] {
            assert_eq!(describe_line(&format!("open \"{link}\"")), "open a new message");
        }
        assert_eq!(
            describe_line("open \"https://mail.google.com\""),
            "open \"https://mail.google.com\""
        );
    }

    /// 0.9.18 on a real laptop: the brain took the connection and answered it
    /// 21 s later; the app had given up after 5 s and blamed the internet.
    #[test]
    fn a_slow_brain_is_waited_for_a_silent_one_is_named_and_a_stop_ends_the_wait() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let place = || {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("ws://{}/v1/session", l.local_addr().unwrap());
            (l, url)
        };
        let yes: Wanted = Arc::new(|| true);
        let (slow, url) = place();
        let brain = std::thread::spawn(move || {
            let (s, _) = slow.accept().unwrap();
            std::thread::sleep(Duration::from_millis(700));
            tungstenite::accept(s).unwrap()
        });
        assert!(reach_within(&url, Duration::from_secs(10), yes.clone()).is_ok());
        drop(brain.join().unwrap());

        let (_silent, url) = place(); // takes connections (its backlog) and never answers
        let e = reach_within(&url, Duration::from_secs(1), yes).err().unwrap();
        assert_eq!(e, format!("{BRAIN_SILENT} within 1 s"));

        let wanted = Arc::new(AtomicBool::new(true));
        let (seen, end) = (wanted.clone(), wanted);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            end.store(false, Ordering::SeqCst);
        });
        let begun = Instant::now();
        let e = reach_within(
            &url,
            Duration::from_secs(30),
            Arc::new(move || seen.load(Ordering::SeqCst)),
        );
        assert_eq!(e.err().unwrap(), TASK_STOPPED);
        assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
    }
}
