//! One client session with the brain: send frames and element tables, run the
//! brain's commands through the mode gate, answer confirmations and queries.
//!
//! Defaults are the safe ones: dry-run mode (plan, post nothing), full-screen
//! capture unless the user picks Private mode, confirmations denied by a
//! client without UI, Esc twice stops everything.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::aside::AX_WAIT;
use crate::backend::{
    APP_BUSY, APP_SLOW, Asked, AxAction, AxAsk, AxSaid, Backends, TYPE_KEYS, takes_to_clipboard, typed_state,
};
use crate::lines::{self, Line};
use crate::marks::{self, Shape};
use crate::media::{self, MediaKind};
use crate::owner;
use crate::plan::{self, Mapping};
use crate::privacy::{self, AxNode, CaptureScope, FrameGuard, TargetBinding};
use crate::protocol::*;
use crate::safety::{self, ConfirmPolicy, Decision, InputArbiter, UserEvent};
use crate::transport::{Incoming, Transport};

/// The most characters of a long `type` that go out before the client looks
/// for a stop again (about a second of typing).
pub const TYPE_PIECE: usize = 60;
/// The longest one line may type. The brain waits 30 s for a line and then
/// calls it failed, so a line that a slow program holds up ends here first
/// and says so, instead of still being typed after it was called failed
/// (0.9.19, in Word: the text was finished 1.4 s after that).
pub const TYPE_MOST: Duration = Duration::from_secs(20);
/// How long a typed text is given to show before it is read again.
const TYPED_READ_MS: u64 = 120;
/// A program fills the clipboard a moment after Ctrl+C: looked at for 0.7 s.
const CLIP_READ_MS: u64 = 100;
/// A command the brain's stop dropped or cut.
pub const STOPPED_ERROR: &str = "bad_command: stopped";
/// How long the brain waits for a control list when its query does not say.
const QUERY_WAIT: Duration = Duration::from_millis(1800);
/// A window that did not answer is not asked for its controls again for this
/// long: each try costs the program, and the turn, the same wait.
const SLOW_REST: Duration = Duration::from_secs(5);
/// Between two looks for an answer from another program.
const LOOK_AGAIN: Duration = Duration::from_millis(5);
/// The loop was away longer than this: what arrived meanwhile had waited.
const HELD_UP: Duration = Duration::from_secs(3);
/// The messages that waited are read within this time of coming back.
const CATCH_UP: Duration = Duration::from_millis(500);
/// The most messages kept while a command runs.
const EARLY_MOST: usize = 256;

#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// `client` in session.create, e.g. "windolive-windows/0.2".
    pub client_name: String,
    pub mode: Mode,
    pub scope: CaptureScope,
    pub drive_consent: bool,
    pub confirm: ConfirmPolicy,
    /// `platform` in session.create (macos, windows, linux): the brain plans
    /// ctrl shortcuts on Windows and Linux. From the client name by default.
    pub platform: Option<String>,
    /// The token the launcher started the brain with. Set: `start` sends
    /// the owner proof and fails unless the brain proves the same token, so
    /// nothing is captured for a program that only holds the port.
    pub owner_token: Option<String>,
    /// [`TYPE_MOST`], shorter in tests.
    pub type_most: Duration,
}

impl ClientConfig {
    pub fn new(client_name: &str) -> Self {
        ClientConfig {
            client_name: client_name.to_string(),
            mode: Mode::DryRun,
            scope: CaptureScope::FullScreen { display: 1 },
            drive_consent: false,
            confirm: ConfirmPolicy::Deny,
            platform: platform_of(client_name).map(str::to_string),
            owner_token: None,
            type_most: TYPE_MOST,
        }
    }
}

/// The brain took the connection and never answered it.
pub const NO_SESSION: &str = "no session.created from the brain";

/// `start` with an owner token, when the brain did not prove it holds it.
pub const NOT_OURS: &str = "brain not verified: the program at the brain's address did not prove it is the brain \
     this launch started, so nothing was sent. Another program may hold the port; close Windolive and start it again";

/// The brain's close reason when it serves only the app that started it
/// (in the brain's server/__init__.py).
const OWNER_ONLY_REASON: &str = "serves only the app that started it";

/// Said instead of a bare close when another Windolive's brain holds the port.
pub const ANOTHER_WINDOLIVE: &str = "another Windolive is running, and its brain serves only the Windolive that started it, \
     so this run sent nothing. Close that Windolive first (on Windows, the \"Windolive brain\" window on the taskbar), \
     then start Windolive again";

fn closed(reason: Option<String>) -> String {
    match reason {
        Some(r) => format!("brain closed the session: {r}"),
        None => "brain closed the session".into(),
    }
}

/// A session refused because another Windolive started the brain gets the
/// plain words; any other error stays as it is.
fn another_windolive(error: String) -> String {
    if error.contains(OWNER_ONLY_REASON) {
        ANOTHER_WINDOLIVE.into()
    } else {
        error
    }
}

/// Drains the user's input since the last call (the OS monitor).
pub type UserMonitor = Box<dyn FnMut() -> Vec<UserEvent>>;

/// Frames whose pixel mapping a command may still name. A planner turn can
/// take a minute while Live captures two frames a second, so keep ten
/// minutes' worth (a mapping is a few numbers).
const KEEP_FRAMES: usize = 1200;
const KEEP_TABLES: usize = 8;

const POINTER_REFUSAL_HINT: &str =
    "Background pointer input refused. Check that the requested point is inside the target window and unobstructed.";
const KEYBOARD_REFUSAL_HINT: &str = "Background keyboard/text input refused. Check that the target window is still open and the intended field is selected.";

/// A control list the brain asked for, or the one that follows a frame of a
/// target app, still being read.
struct Reading {
    id: u64,
    until: Instant,
    since: Instant,
    target: TargetBinding,
    m: Mapping,
    what: Wanted,
}

#[derive(Clone)]
enum Wanted {
    /// `ax.query`; `full`: the app in front of the whole screen.
    Query { q: AxQuery, full: bool },
    /// The table of the target app, for this frame.
    Table { seq: u32 },
}

struct InputRefusal {
    cmd_id: String,
    hint: &'static str,
}

/// Only attribute refusals when the plan identifies exactly one input family.
fn refusal_hint(events: &[plan::PlannedEvent]) -> Option<&'static str> {
    let (mut pointer, mut keys) = (false, false);
    for e in events {
        match e {
            plan::PlannedEvent::MouseMove { .. }
            | plan::PlannedEvent::MouseDown { .. }
            | plan::PlannedEvent::MouseUp { .. }
            | plan::PlannedEvent::Scroll { .. } => pointer = true,
            plan::PlannedEvent::KeyDown { .. }
            | plan::PlannedEvent::KeyUp { .. }
            | plan::PlannedEvent::Unicode { .. } => keys = true,
            plan::PlannedEvent::Sleep { .. } => {}
        }
    }
    match (pointer, keys) {
        (true, false) => Some(POINTER_REFUSAL_HINT),
        (false, true) => Some(KEYBOARD_REFUSAL_HINT),
        _ => None,
    }
}

pub struct Client<T: Transport> {
    pub cfg: ClientConfig,
    t: T,
    b: Backends,
    started: Instant,
    ids: u64,
    pub session: Option<String>,
    seq: u32,
    frames: VecDeque<(u32, Mapping)>,
    guard: FrameGuard,
    /// Tables sent, newest last: id, elements and the app they were read from.
    tables: VecDeque<(String, Vec<AxElement>, TargetBinding)>,
    last_table: Option<(Vec<AxElement>, [u32; 2])>,
    table_serial: u32,
    /// Control lists still being read.
    readings: Vec<Reading>,
    /// Answers that came while another one was waited for.
    heard: Vec<(u64, AxSaid)>,
    /// The program that did not answer last, and when.
    slow: Option<(TargetBinding, Instant)>,
    /// When `pump` was last left, and when it came back late.
    away: Option<Instant>,
    back_late: Option<Instant>,
    /// Commands that had waited for a loop that was held up.
    waited: std::collections::HashSet<String>,
    arbiter: InputArbiter,
    /// Commands not finished yet, the running one first.
    queue: VecDeque<WireCommand>,
    /// When the `wait` at the front of the queue is over.
    wake: Option<Instant>,
    /// Results not sent yet.
    finished: Vec<CommandResult>,
    stopped: bool,
    /// Commands a stop cut while they ran, for the answer to it.
    cut: Vec<String>,
    /// Messages read while a command ran, to look for a stop: handled next,
    /// in the order they came.
    early: VecDeque<String>,
    /// The OS user-input monitor (low-level hooks on Windows), polled between
    /// brain messages and before every command, so takeover and Esc twice
    /// fire while a batch runs.
    monitor: Option<UserMonitor>,
    /// Local-only notes (never sent to the brain or a model).
    pub log: Vec<String>,
    pub said: Vec<String>,
    pub labels: Vec<String>,
    pub results: Vec<CommandResult>,
    /// Each command's line as the brain sent it, by cmd_id, so a run can
    /// print what was planned in words (local only).
    pub lines: Vec<(String, String)>,
    /// Every cmd_id received in this session. A command id runs at most
    /// once: the same id again (a resend, a replay) is refused, never run
    /// twice. The brain numbers its commands and never reuses one.
    seen_cmds: std::collections::HashSet<String>,
    /// Local Windows diagnostics, kept separate from the session log and wire results.
    refusals: Vec<InputRefusal>,
    /// Asks the person about a `confirm.request` (the Windows app's dialog).
    /// None: `cfg.confirm` answers (headless runs deny).
    confirmer: Option<Confirmer>,
    /// Sequence number of the push-to-talk audio chunks sent.
    audio_seq: u32,
    /// When the person last answered a dialog of ours (see `settling`).
    answered: Option<Instant>,
    /// Live mode is on (the brain said so).
    pub live: bool,
}

/// Shows a confirmation to the person; true when they approve. It must not
/// outlast the request's countdown: then the brain has already said no.
pub type Confirmer = Box<dyn FnMut(&ConfirmRequest) -> bool>;

/// After an answer the hand is still on the mouse, moving away from the
/// button: that is the end of the answer, not a takeover. It lasts until the
/// pointer rests this long, and never longer than `SETTLE_MOST`.
pub const SETTLE_REST_S: f64 = 0.4;
pub const SETTLE_MOST: Duration = Duration::from_secs(3);

/// PCM16 24 kHz mono bytes per audio chunk sent to the brain (100 ms).
pub const AUDIO_CHUNK_BYTES: usize = 4800;

impl<T: Transport> Client<T> {
    pub fn new(cfg: ClientConfig, t: T, b: Backends) -> Self {
        let guard = FrameGuard::new(&cfg.scope);
        Client {
            cfg,
            t,
            b,
            started: Instant::now(),
            ids: 0,
            session: None,
            seq: 0,
            frames: VecDeque::new(),
            guard,
            tables: VecDeque::new(),
            last_table: None,
            table_serial: 0,
            arbiter: InputArbiter::new(),
            queue: VecDeque::new(),
            wake: None,
            finished: Vec::new(),
            stopped: false,
            early: VecDeque::new(),
            cut: Vec::new(),
            readings: Vec::new(),
            heard: Vec::new(),
            slow: None,
            away: None,
            back_late: None,
            waited: Default::default(),
            monitor: None,
            log: Vec::new(),
            said: Vec::new(),
            labels: Vec::new(),
            results: Vec::new(),
            lines: Vec::new(),
            seen_cmds: std::collections::HashSet::new(),
            refusals: Vec::new(),
            confirmer: None,
            answered: None,
            audio_seq: 0,
            live: false,
        }
    }

    pub fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// When this session's clock started (`now` counts from it).
    pub(crate) fn started(&self) -> Instant {
        self.started
    }

    pub(crate) fn transport(&mut self) -> &mut T {
        &mut self.t
    }

    pub fn stopped(&self) -> bool {
        self.stopped
    }

    fn send(&mut self, kind: &str, data: &impl Serialize) -> Result<(), String> {
        self.ids += 1;
        let text = encode(kind, self.session.as_deref(), self.now(), self.ids, data);
        self.t.send_text(text)
    }

    fn binding(&self) -> Option<TargetBinding> {
        self.cfg.scope.binding()
    }

    /// Send `session.create` and wait for `session.created`.
    pub fn start(&mut self, timeout: Duration) -> Result<SessionCreated, String> {
        self.start_while(timeout, &|| true)
    }

    /// [`start`](Self::start) that also ends when `wanted` says no.
    pub fn start_while(&mut self, timeout: Duration, wanted: &dyn Fn() -> bool) -> Result<SessionCreated, String> {
        const SLICE: Duration = Duration::from_millis(100);
        let mut modes = vec![Mode::DryRun];
        if self.cfg.mode != Mode::DryRun {
            modes.push(self.cfg.mode);
        }
        let target_app = match &self.cfg.scope {
            CaptureScope::Private { name, .. } => Some(name.clone()),
            CaptureScope::FullScreen { .. } => None,
        };
        let mut capabilities = vec![CAPABILITIES[0].to_string()];
        if target_app.is_some() {
            capabilities.push(CAPABILITIES[1].to_string()); // element tables need a bound target
        }
        capabilities.push(CAPABILITIES[2].to_string()); // a request made while a job runs waits
        capabilities.push(CAPABILITIES[3].to_string()); // a stop is obeyed mid-command, and answered
        capabilities.push(CAPABILITIES[4].to_string()); // a click may name the control under its point
        // The brain uses the first display until the frame metadata arrives.
        let mut displays = self.b.capture.displays();
        if self.cfg.platform.as_deref() == Some("windows")
            && let CaptureScope::Private { display, .. } = self.cfg.scope
            && let Some(index) = displays.iter().position(|d| d.id == display)
        {
            displays[..=index].rotate_right(1);
        }
        let mut create = SessionCreate {
            client: self.cfg.client_name.clone(),
            displays,
            modes,
            mode: self.cfg.mode,
            input_backend: if self.cfg.mode.posts_nothing() {
                "dry-run".into()
            } else {
                self.b.input.name().into()
            },
            target_app,
            capabilities,
            drive_consent: (self.cfg.mode == Mode::Drive).then_some(self.cfg.drive_consent),
            platform: self.cfg.platform.clone(),
            owner_nonce: None,
            owner_proof: None,
        };
        let mut expected = None;
        if let Some(token) = &self.cfg.owner_token {
            let nonce = owner::random_hex()?;
            create.owner_proof = Some(owner::proof(token, owner::Role::App, &nonce));
            expected = Some(owner::proof(token, owner::Role::Brain, &nonce));
            create.owner_nonce = Some(nonce);
        }
        self.send(ev::SESSION_CREATE, &create)?;
        let deadline = Instant::now() + timeout;
        let Some(expected) = expected else {
            while Instant::now() < deadline {
                let slice = SLICE.min(deadline - Instant::now());
                let event = self.pump(slice).map_err(another_windolive)?;
                if let Some(BrainEvent::SessionCreated(c)) = event {
                    return Ok(c);
                }
                if !wanted() {
                    return Err(NO_SESSION.into());
                }
            }
            return Err(NO_SESSION.into());
        };
        // Until the brain proves the token, nothing it sends is acted on:
        // only session.created is read and every other event is dropped (no
        // command runs, no element table or confirmation reply goes out), as
        // in the Mac app. A brain started with a token closes a session that
        // does not prove it; one that does not answer is no more ours.
        while Instant::now() < deadline {
            let text = match self.t.recv(SLICE.min(deadline - Instant::now())) {
                Ok(None) if !wanted() => break,
                Ok(None) | Ok(Some(Incoming::Binary(_))) => continue,
                Ok(Some(Incoming::Text(t))) => t,
                Ok(Some(Incoming::Closed)) => {
                    let why = closed(self.t.close_reason());
                    return Err(another_windolive(format!("{NOT_OURS} ({why})")));
                }
                Err(e) => return Err(format!("{NOT_OURS} ({e})")),
            };
            let Ok(BrainEvent::SessionCreated(c)) = BrainEvent::parse(&text) else {
                continue;
            };
            if !c.owner_proof.as_deref().is_some_and(|p| owner::matches(p, &expected)) {
                return Err(NOT_OURS.into());
            }
            self.handle(&BrainEvent::SessionCreated(c.clone()))?;
            return Ok(c);
        }
        Err(format!("{NOT_OURS} ({NO_SESSION})"))
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send(ev::INPUT_TEXT_APPEND, &json!({ "text": text }))
    }

    /// The person pressed "it got me wrong": the request before this one.
    pub fn send_wrong(&mut self) -> Result<(), String> {
        self.send(ev::INPUT_TEXT_APPEND, &json!({ "text": "", "wrong": true }))
    }

    /// One push to talk: the recording (PCM16 24 kHz mono, little endian) in
    /// 100 ms binary frames, then `input.audio.end`. The brain transcribes it
    /// and starts the task, as if it was typed.
    pub fn send_speech(&mut self, pcm: &[u8]) -> Result<(), String> {
        if pcm.len() % 2 != 0 {
            return Err("speech must be whole PCM16 samples".into());
        }
        for chunk in pcm.chunks(AUDIO_CHUNK_BYTES) {
            self.audio_seq = self.audio_seq.wrapping_add(1);
            let frame = media::encode(MediaKind::AudioIn, self.now(), self.audio_seq, chunk);
            self.t.send_binary(frame)?;
        }
        self.send(ev::INPUT_AUDIO_END, &json!({}))
    }

    /// Start Live mode: a two-way voice conversation with a live model
    /// (`None`: the brain's default). `speak`: the agent answers out loud.
    pub fn live_start(&mut self, provider: Option<&str>, speak: bool) -> Result<(), String> {
        self.send(ev::LIVE_START, &json!({ "provider": provider, "speak": speak }))
    }

    pub fn live_stop(&mut self) -> Result<(), String> {
        self.send(ev::LIVE_STOP, &json!({}))
    }

    /// Who answers `confirm.request` from now on (the app's dialog).
    pub fn set_confirmer(&mut self, confirmer: Confirmer) {
        self.confirmer = Some(confirmer);
    }

    /// Capture and send one frame if the scope allows it, then the target's
    /// element table (Private mode). Returns whether a frame was sent.
    pub fn capture_once(&mut self) -> Result<bool, String> {
        if self.stopped || self.guard.tripped().is_some() {
            return Ok(false);
        }
        // Live layout first (#748): bounds, windows and input must agree
        // with the OS right now, not with startup coordinates.
        self.b.capture.refresh();
        let display = self.cfg.scope.display();
        let bounds = self.b.capture.display_bounds(display).ok_or("unknown display")?;
        let windows = self.b.capture.windows();
        let plan = match privacy::plan_capture(&self.cfg.scope, bounds, &windows) {
            Ok(p) => p,
            Err(why) => {
                self.log.push(format!("no frame: {why:?}"));
                return Ok(false);
            }
        };
        // Commands run in this same loop, so every input acknowledged so far
        // was posted before this instant and none during the grab.
        let captured = self.now();
        let frame = self.b.capture.grab(display, &plan)?;
        if !self.guard.allow(frame.owner, self.b.probe.as_ref()) {
            self.log
                .push(format!("capture stopped: {}", self.guard.tripped().unwrap_or("guard")));
            return Ok(false);
        }
        self.seq += 1;
        let seq = self.seq;
        let size = [frame.width, frame.height];
        self.t
            .send_binary(media::encode(MediaKind::ScreenFrame, self.now(), seq, &frame.jpeg))?;
        let private = plan.keep.is_some();
        let meta = FrameMeta {
            seq,
            width: frame.width,
            height: frame.height,
            display,
            scale: frame.width as f64 / plan.region[2],
            changed_rect: None,
            region: private.then_some(plan.region),
            windows: plan.windows,
            captured: Some(captured),
        };
        self.send(ev::FRAME_META, &meta)?;
        self.frames.push_back((
            seq,
            Mapping {
                region: plan.region,
                frame: size,
            },
        ));
        while self.frames.len() > KEEP_FRAMES {
            self.frames.pop_front();
        }
        if let Some(target) = self.binding() {
            let m = Mapping {
                region: plan.region,
                frame: size,
            };
            // One at a time: the next frame asks again.
            if !self.readings.iter().any(|r| matches!(r.what, Wanted::Table { .. })) {
                self.read(target, m, Wanted::Table { seq }, QUERY_WAIT)?;
            }
        }
        Ok(true)
    }

    /// Remember a table that is about to be sent, so a line may name its
    /// elements. Returns the table's id.
    fn keep_table(&mut self, elements: &[AxElement], owner: TargetBinding) -> String {
        self.table_serial += 1;
        let table = format!("t{}", self.table_serial);
        self.tables.push_back((table.clone(), elements.to_vec(), owner));
        while self.tables.len() > KEEP_TABLES {
            self.tables.pop_front();
        }
        table
    }

    /// Read a program's controls and send them when they are there. The loop
    /// goes on meanwhile; past `wait` the brain is told that they could not
    /// be read.
    fn read(&mut self, target: TargetBinding, m: Mapping, what: Wanted, wait: Duration) -> Result<(), String> {
        if self.slow.is_some_and(|(t, at)| t == target && at.elapsed() < SLOW_REST) {
            // The brain has the word already for a target app's frames.
            return match what {
                Wanted::Query { .. } => self.answer(target, m, &what, None),
                Wanted::Table { .. } => Ok(()),
            };
        }
        let ask = AxAsk::Tree {
            target,
            region: m.region,
            frame: m.frame,
        };
        match self.b.ax.ask(ask) {
            Asked::Now(AxSaid::Tree(tree)) => self.answer(target, m, &what, Some(tree)),
            Asked::Now(AxSaid::Act(_)) => Err("bad answer from the control reader".into()),
            Asked::Later(id) => {
                let since = Instant::now();
                self.readings.push(Reading {
                    id,
                    until: since + wait,
                    since,
                    target,
                    m,
                    what,
                });
                Ok(())
            }
        }
    }

    /// Send what came since, and give up what is overdue.
    fn hear_readings(&mut self) -> Result<(), String> {
        if self.readings.is_empty() {
            return Ok(());
        }
        while let Some(said) = self.b.ax.said() {
            self.heard.push(said);
        }
        for r in std::mem::take(&mut self.readings) {
            if let Some(i) = self.heard.iter().position(|(id, _)| *id == r.id) {
                let AxSaid::Tree(tree) = self.heard.swap_remove(i).1 else {
                    continue;
                };
                if matches!(&tree, Err(e) if e == APP_SLOW) {
                    self.note_slow(r.target, r.since.elapsed());
                }
                self.answer(r.target, r.m, &r.what, Some(tree))?;
            } else if Instant::now() >= r.until {
                self.b.ax.give_up(r.id);
                self.note_slow(r.target, r.since.elapsed());
                self.answer(r.target, r.m, &r.what, None)?;
            } else {
                self.readings.push(r);
            }
        }
        Ok(())
    }

    fn note_slow(&mut self, target: TargetBinding, took: Duration) {
        self.slow = Some((target, Instant::now()));
        let app = self.b.ax.app(target).unwrap_or_else(|| "a program".into());
        self.log.push(format!(
            "slow window: {app} did not answer in {:.1} s",
            took.as_secs_f64()
        ));
    }

    /// Ask a program for something a command needs now, and wait for it: a
    /// stop ends the wait at once, and a program that does not answer ends it
    /// after `aside::AX_WAIT`.
    fn ask_now(&mut self, target: TargetBinding, what: AxAsk) -> Result<AxSaid, String> {
        let id = match self.b.ax.ask(what) {
            Asked::Now(said) => return Ok(said),
            Asked::Later(id) => id,
        };
        let since = Instant::now();
        loop {
            while let Some(said) = self.b.ax.said() {
                self.heard.push(said);
            }
            if let Some(i) = self.heard.iter().position(|(of, _)| *of == id) {
                let said = self.heard.swap_remove(i).1;
                if matches!(&said, AxSaid::Tree(Err(e)) | AxSaid::Act(Err(e)) if e == APP_SLOW) {
                    self.note_slow(target, since.elapsed());
                }
                return Ok(said);
            }
            let stop = match self.stop_arrived() {
                Ok(stop) => stop,
                Err(e) => {
                    self.b.ax.give_up(id);
                    return Err(e);
                }
            };
            if stop || since.elapsed() >= AX_WAIT {
                let begun = self.b.ax.give_up(id);
                if stop {
                    return Err(STOPPED_ERROR.into());
                }
                self.note_slow(target, since.elapsed());
                return Err(if begun { APP_SLOW } else { APP_BUSY }.into());
            }
            std::thread::sleep(LOOK_AGAIN);
        }
    }

    /// The controls of `target` now, for a command about to use one. No
    /// answer: nothing of the command ran.
    fn tree_now(&mut self, target: TargetBinding, m: &Mapping) -> Result<Vec<AxNode>, String> {
        let ask = AxAsk::Tree {
            target,
            region: m.region,
            frame: m.frame,
        };
        match self.ask_now(target, ask) {
            Ok(AxSaid::Tree(Ok(tree))) => Ok(tree),
            Ok(AxSaid::Tree(Err(e))) | Err(e) if e == APP_SLOW => Err(APP_BUSY.into()),
            Ok(AxSaid::Tree(Err(e))) | Err(e) => Err(e),
            Ok(AxSaid::Act(_)) => Err("bad answer from the control reader".into()),
        }
    }

    fn act_now(
        &mut self,
        target: TargetBinding,
        element: &AxElement,
        action: &AxAction,
    ) -> Result<&'static str, String> {
        let ask = AxAsk::Act {
            target,
            element: Box::new(element.clone()),
            action: action.clone(),
        };
        match self.ask_now(target, ask)? {
            AxSaid::Act(done) => done,
            AxSaid::Tree(_) => Err("bad answer from the control reader".into()),
        }
    }

    /// What was read (None: the program did not answer), to the brain.
    fn answer(
        &mut self,
        target: TargetBinding,
        m: Mapping,
        what: &Wanted,
        tree: Option<Result<Vec<AxNode>, String>>,
    ) -> Result<(), String> {
        let tree = match tree {
            Some(Err(e)) if e == APP_SLOW || e == APP_BUSY => None,
            other => other,
        };
        match what {
            Wanted::Query { q, full } => self.answer_query(q, *full, target, m, tree),
            Wanted::Table { seq } => match tree {
                Some(tree) => self.send_table(&tree?, target, *seq, m.frame),
                None => {
                    self.last_table = None;
                    self.send(
                        ev::AX_ELEMENTS,
                        &AxElements {
                            table: "unread".into(),
                            frame_seq: *seq,
                            frame: m.frame,
                            elements: None,
                            truncated: None,
                            unchanged: None,
                            unread: Some(true),
                        },
                    )
                }
            },
        }
    }

    fn answer_query(
        &mut self,
        q: &AxQuery,
        full: bool,
        target: TargetBinding,
        m: Mapping,
        tree: Option<Result<Vec<AxNode>, String>>,
    ) -> Result<(), String> {
        let tree = match tree {
            Some(Ok(tree)) => tree,
            None => return self.send_result(q, Vec::new(), Some(m.frame), None, true),
            // The app in front closed or will not answer: no table.
            Some(Err(e)) if full => {
                self.log.push(format!("front app elements: {e}"));
                return self.send_result(q, Vec::new(), Some(m.frame), None, false);
            }
            Some(Err(e)) => return Err(e),
        };
        if !full {
            let elements = privacy::element_table(&tree, target, m.frame).0;
            return self.send_result(q, elements, Some(m.frame), None, false);
        }
        let tree = privacy::uncovered(tree);
        let elements = privacy::element_table(&tree, target, m.frame).0;
        // Named, so `press #N` can act on one of them.
        let table = self.keep_table(&elements, target);
        if q.show == Some(true) {
            self.hide_marks();
            let marks = marks::numbers(&elements, &m);
            if !marks.is_empty() {
                self.b.input.show(&marks);
            }
        } else if q.show == Some(false) {
            self.hide_marks();
        }
        self.send_result(q, elements, Some(m.frame), Some(table), false)
    }

    fn send_result(
        &mut self,
        q: &AxQuery,
        elements: Vec<AxElement>,
        frame: Option<[u32; 2]>,
        table: Option<String>,
        unread: bool,
    ) -> Result<(), String> {
        let (app, open) = match &self.cfg.scope {
            CaptureScope::Private { name, .. } => (Some(name.clone()), Vec::new()),
            // The whole screen is shared already; with a target app
            // no other app is ever named.
            CaptureScope::FullScreen { .. } => (None, privacy::open_for_wire(self.b.ax.open_windows())),
        };
        self.send(
            ev::AX_RESULT,
            &AxResult {
                query_id: q.query_id.clone(),
                app,
                elements,
                frame,
                table,
                open,
                unread: unread.then_some(true),
            },
        )
    }

    fn send_table(&mut self, tree: &[AxNode], target: TargetBinding, seq: u32, size: [u32; 2]) -> Result<(), String> {
        let (elements, truncated) = privacy::element_table(tree, target, size);
        if self.last_table.as_ref() == Some(&(elements.clone(), size))
            && let Some((table, _, _)) = self.tables.back()
        {
            let table = table.clone();
            return self.send(
                ev::AX_ELEMENTS,
                &AxElements {
                    table,
                    frame_seq: seq,
                    frame: size,
                    elements: None,
                    truncated: None,
                    unchanged: Some(true),
                    unread: None,
                },
            );
        }
        let table = self.keep_table(&elements, target);
        self.last_table = Some((elements.clone(), size));
        self.send(
            ev::AX_ELEMENTS,
            &AxElements {
                table,
                frame_seq: seq,
                frame: size,
                elements: Some(elements),
                truncated: truncated.then_some(true),
                unchanged: None,
                unread: None,
            },
        )
    }

    /// Receive and handle at most one message, and carry on after a `wait`
    /// that is over. Returns early when a `wait` ends before `timeout`.
    pub fn pump(&mut self, timeout: Duration) -> Result<Option<BrainEvent>, String> {
        if let Some(away) = self.away.take().map(|t| t.elapsed())
            && away > HELD_UP
        {
            self.back_late = Some(Instant::now());
            self.log
                .push(format!("the app was held up for {:.1} s", away.as_secs_f64()));
        }
        let event = self.pump_one(timeout);
        self.away = Some(Instant::now());
        event
    }

    fn pump_one(&mut self, timeout: Duration) -> Result<Option<BrainEvent>, String> {
        self.hear_readings()?;
        let left = |t: Instant| t.saturating_duration_since(Instant::now());
        let timeout = self.wake.map_or(timeout, |t| timeout.min(left(t)));
        // A list that is being read goes out as soon as it is there.
        let timeout = if self.readings.is_empty() {
            timeout
        } else {
            timeout.min(LOOK_AGAIN)
        };
        if let Some(text) = self.early.pop_front() {
            let event = BrainEvent::parse(&text)?;
            self.handle(&event)?;
            return Ok(Some(event));
        }
        let text = match self.t.recv(timeout)? {
            // Only when nothing has arrived: a stop already sent comes first.
            None => return self.run_queue().map(|_| None),
            // Only a Live conversation gets sound, on its own lane (lane.rs).
            Some(Incoming::Binary(_)) => return Ok(None),
            Some(Incoming::Closed) => return Err(closed(self.t.close_reason())),
            Some(Incoming::Text(t)) => t,
        };
        let event = BrainEvent::parse(&text)?;
        self.handle(&event)?;
        Ok(Some(event))
    }

    fn handle(&mut self, event: &BrainEvent) -> Result<(), String> {
        match event {
            BrainEvent::SessionCreated(c) => self.session = Some(c.session.clone()),
            BrainEvent::Label(l) => {
                if matches!(l.label.as_str(), "Paused" | "Listening") {
                    // The task ended. As on macOS, what is left never runs and
                    // nothing stays held; the brain forgets its holds here too.
                    self.queue.clear();
                    self.b.input.batch_done();
                    self.wake = None;
                    self.release_input();
                }
                self.labels.push(l.label.clone());
            }
            BrainEvent::Say(s) => self.said.push(s.text.clone()),
            BrainEvent::Error(e) => self.log.push(format!("brain error {}: {}", e.code, e.message)),
            BrainEvent::Commands(c) => {
                for w in &c.cmds {
                    if self.seen_cmds.insert(w.cmd_id.clone()) {
                        self.lines.push((w.cmd_id.clone(), w.line.clone()));
                        if self.back_late.is_some_and(|t| t.elapsed() < CATCH_UP) {
                            self.waited.insert(w.cmd_id.clone());
                        }
                        self.queue.push_back(w.clone());
                    } else {
                        // Already received: it ran, or runs, once. A second
                        // click or a second line of text would be a real one.
                        self.log.push(format!("duplicate command {} refused", w.cmd_id));
                        let (at, device) = (self.now(), self.b.input.device());
                        self.finished.push(CommandResult {
                            cmd_id: w.cmd_id.clone(),
                            ok: false,
                            at,
                            error: Some("bad_command: this cmd_id was already received; it never runs twice".into()),
                            observed: None,
                            device,
                        });
                    }
                }
                self.run_queue()?;
            }
            BrainEvent::ConfirmRequest(r) => {
                let approved = match self.confirmer.as_mut() {
                    Some(ask) if !self.stopped => {
                        let yes = ask(r);
                        // The clicks and keys that answered the dialog are the
                        // answer, not a takeover; Esc twice still stops.
                        self.forget_user_input()?;
                        yes
                    }
                    _ => self.cfg.confirm == ConfirmPolicy::Approve && !self.stopped,
                };
                self.log.push(format!("confirm {:?}: {}", approved, r.summary));
                self.send(
                    ev::CONFIRM_REPLY,
                    &ConfirmReply {
                        confirm_id: r.confirm_id.clone(),
                        approved,
                    },
                )?;
            }
            BrainEvent::AxQuery(q) => {
                // Private mode: only the bound app's elements. Full screen
                // (the whole screen is shared already): the app in front, so
                // the brain finds its controls by name instead of from the
                // picture. Password fields are never read in either.
                let (target, full) = match &self.cfg.scope {
                    CaptureScope::Private { .. } => (self.binding(), false),
                    CaptureScope::FullScreen { .. } => (self.b.ax.front(), true),
                };
                match (target, self.frames.back().map(|(_, m)| *m)) {
                    (Some(target), Some(m)) => {
                        let wait = q.wait_ms.map_or(QUERY_WAIT, |ms| Duration::from_millis(ms.into()));
                        let what = Wanted::Query { q: q.clone(), full };
                        self.read(target, m, what, wait.min(AX_WAIT))?;
                    }
                    _ => self.send_result(q, Vec::new(), None, None, false)?,
                }
            }
            BrainEvent::LiveState(l) => {
                self.live = l.on;
                if let Some(e) = &l.error {
                    self.log.push(format!("live: {e}"));
                }
            }
            // The voice lane (lane.rs) stops the agent's voice.
            BrainEvent::LiveActivity(_)
            | BrainEvent::LiveTranscript(_)
            | BrainEvent::TaskUpdated(_)
            | BrainEvent::QueueUpdated(_)
            | BrainEvent::Other(_) => {}
            BrainEvent::Stop(s) => {
                // Nothing of the stopped job runs after this answer.
                let cmd_ids: Vec<String> = self.queue.drain(..).map(|c| c.cmd_id).collect();
                self.b.input.batch_done();
                self.wake = None;
                let released = self.release_input();
                let (at, device) = (self.now(), self.b.input.device());
                let waited = std::mem::take(&mut self.waited);
                self.finished.extend(cmd_ids.iter().map(|id| CommandResult {
                    cmd_id: id.clone(),
                    ok: false,
                    at,
                    error: Some(if waited.contains(id) { APP_BUSY } else { STOPPED_ERROR }.into()),
                    observed: None,
                    device: device.clone(),
                }));
                let mut cut = std::mem::take(&mut self.cut);
                cut.extend(cmd_ids);
                self.send(
                    ev::STOPPED,
                    &Stopped {
                        stop_id: s.stop_id,
                        cmd_ids: cut,
                        released,
                    },
                )?;
                self.send_results()?;
            }
        }
        Ok(())
    }

    /// Run queued commands up to a `wait` that is not over, and send their
    /// results. It never sleeps: frames, queries and stop go on meanwhile.
    fn run_queue(&mut self) -> Result<(), String> {
        while let Some(c) = self.queue.front().cloned() {
            // The user moves first: a takeover or Esc twice since the last
            // command NACKs the rest, which then never run.
            if self.poll_user()? != Decision::Ignore {
                break;
            }
            // The brain's stop comes first too: it may have arrived while the
            // command before this one ran.
            if self.stop_arrived()? {
                break;
            }
            if let Ok(Line::Wait { ms }) = lines::parse(&c.line)
                && !self.stopped
            {
                let now = Instant::now();
                if now < *self.wake.get_or_insert(now + Duration::from_millis(ms)) {
                    break;
                }
                self.wake = None;
            }
            self.waited.remove(&c.cmd_id);
            let result = self.execute(&c);
            if result.error.as_deref() == Some(STOPPED_ERROR) {
                self.cut.push(c.cmd_id.clone());
            }
            self.finished.push(result);
            self.queue.pop_front();
            if self.queue.is_empty() {
                self.b.input.batch_done();
            }
        }
        self.send_results()
    }

    fn send_results(&mut self) -> Result<(), String> {
        if self.finished.is_empty() {
            return Ok(());
        }
        let results = std::mem::take(&mut self.finished);
        self.results.extend(results.iter().cloned());
        self.send(ev::COMMAND_RESULTS, &CommandResults { results })
    }

    fn execute(&mut self, c: &WireCommand) -> CommandResult {
        let outcome = self.run(c);
        // Read after the line ran: a recording it started or ended shows.
        let (at, device) = (self.now(), self.b.input.device());
        match outcome {
            Ok(observed) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: true,
                at,
                error: None,
                observed: Some(observed),
                device,
            },
            Err(error) => CommandResult {
                cmd_id: c.cmd_id.clone(),
                ok: false,
                at,
                error: Some(error),
                observed: None,
                device,
            },
        }
    }

    fn run(&mut self, c: &WireCommand) -> Result<Value, String> {
        if self.stopped {
            return Err("bad_command: stopped by the user".into());
        }
        let line = lines::parse(&c.line).map_err(|e| format!("bad_command: {e}"))?;
        if let Line::Show(shape) = &line {
            return self.show(c, shape);
        }
        if !line.posts_input() {
            return Ok(json!({ "via": "noop" }));
        }
        // What was pointed at is about to change.
        self.hide_marks();
        let target = self.binding();
        safety::check_mode(self.cfg.mode, c.mode, self.cfg.drive_consent, target.is_some())?;
        if line.is_element() {
            return self.run_element(c, &line);
        }
        if matches!(&line, Line::Release { key } if key == "all") {
            if self.cfg.mode == Mode::DryRun {
                return Ok(json!({ "via": "dry-run", "planned": ["release all"] }));
            }
            // The brain's own `release all` ends a drag where the pointer is.
            let released = self.release(false);
            return Ok(json!({ "via": "hid-events", "released": released }));
        }
        if let Line::Open { target } = &line {
            return self.open(target);
        }
        if let Line::Window { action, name } = &line {
            return self.window(action, name);
        }
        let seq = c.frame_seq.or(c.seq).ok_or("no_frame_mapping")?;
        let mapping = self
            .frames
            .iter()
            .find(|(s, _)| *s == seq)
            .map(|(_, m)| *m)
            .ok_or("no_frame_mapping")?;
        if let (Some(r), Line::Click { x, y, .. } | Line::Double { x, y }) = (&c.element, &line) {
            self.still_under(r, *x, *y, &mapping)?;
        }
        let events = plan::plan(&line, &mapping)?;
        if self.cfg.mode == Mode::DryRun {
            let planned: Vec<String> = events.iter().map(ToString::to_string).collect();
            return Ok(json!({ "via": "dry-run", "planned": planned }));
        }
        // Drive mode only: there the keyboard goes to the box that has the
        // focus, so that box is the one to read.
        let typing = match &line {
            Line::Type { text } if self.cfg.mode == Mode::Drive => Some(text.as_str()),
            _ => None,
        };
        let before = typing.and_then(|_| self.b.input.focused_text());
        let clip = match &line {
            Line::Press { keys } if self.cfg.mode == Mode::Drive && takes_to_clipboard(keys) => {
                self.b.input.clipboard_count()
            }
            _ => None,
        };
        let posted = match &line {
            // Long text goes out in pieces, so a stop said meanwhile cuts it
            // within a second instead of after the last character.
            Line::Type { text } if text.chars().count() > TYPE_PIECE => self.type_in_pieces(text, &mapping, target),
            _ => self.b.input.post(&events, self.cfg.mode, target),
        };
        match posted {
            Ok(via) => {
                let mut observed = json!({ "via": via });
                if let Some(text) = typing {
                    observed["typed"] = json!(self.typed(before.as_deref(), text));
                }
                if let Some(copied) = clip.and_then(|was| self.copied(was)) {
                    observed["copied"] = json!(copied);
                }
                Ok(observed)
            }
            Err(e) => {
                // Part of the events may have gone out: let go of anything
                // the agent still holds before reporting the failure.
                let released = self.release_input();
                if !released.is_empty() {
                    self.log.push(format!("released after a failed post: {released:?}"));
                }
                if self.cfg.platform.as_deref() == Some("windows")
                    && self.cfg.mode == Mode::Background
                    && e == "off_target_window"
                    && let Some(hint) = refusal_hint(&events)
                {
                    self.refusals.push(InputRefusal {
                        cmd_id: c.cmd_id.clone(),
                        hint,
                    });
                }
                Err(e)
            }
        }
    }

    /// Has the brain's stop arrived? Reads what is waiting on the connection
    /// without blocking and keeps it for `pump`, in order.
    fn stop_arrived(&mut self) -> Result<bool, String> {
        let is_stop = |text: &str| match BrainEvent::parse(text) {
            Ok(BrainEvent::Stop(_)) => true,
            Ok(BrainEvent::Label(l)) => matches!(l.label.as_str(), "Paused" | "Listening"),
            _ => false,
        };
        if self.early.iter().any(|t| is_stop(t)) {
            return Ok(true);
        }
        while self.early.len() < EARLY_MOST {
            match self.t.recv(Duration::ZERO)? {
                None => break,
                Some(Incoming::Binary(_)) => {}
                Some(Incoming::Closed) => return Err(closed(self.t.close_reason())),
                Some(Incoming::Text(t)) => {
                    let stop = is_stop(&t);
                    self.early.push_back(t);
                    if stop {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    /// `observed.copied`: whether the clipboard took new content after a
    /// copy or a cut.
    /// None: a count that was 0 and stayed 0 may be a clipboard this process
    /// cannot read, so nothing is said either way.
    fn copied(&mut self, was: u32) -> Option<bool> {
        for wait in [0, CLIP_READ_MS, CLIP_READ_MS * 2, CLIP_READ_MS * 4] {
            if wait > 0 {
                std::thread::sleep(Duration::from_millis(wait));
            }
            if self.b.input.clipboard_count().is_some_and(|now| now != was) {
                return Some(true);
            }
        }
        (was != 0).then_some(false)
    }

    /// `observed.typed`: the box the keyboard goes to is read again, a few
    /// times, since a program shows typed text a moment after it takes it.
    fn typed(&mut self, before: Option<&str>, text: &str) -> &'static str {
        let mut state = "unread";
        for wait in [0, TYPED_READ_MS, TYPED_READ_MS * 2] {
            if wait > 0 {
                std::thread::sleep(Duration::from_millis(wait));
            }
            let Some(after) = self.b.input.focused_text() else {
                return "unread";
            };
            state = typed_state(before, Some(&after), text);
            if state == "seen" {
                break;
            }
        }
        state
    }

    /// A text for the keyboard, a piece at a time, looking for a stop and at
    /// the time between pieces. What was typed stays; the rest never goes out.
    fn type_in_pieces(
        &mut self,
        text: &str,
        mapping: &Mapping,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        let chars: Vec<char> = text.chars().collect();
        let mut via = "";
        let began = Instant::now();
        for (i, piece) in chars.chunks(TYPE_PIECE).enumerate() {
            if i > 0 && self.stop_arrived()? {
                return Err(STOPPED_ERROR.into());
            }
            if i > 0 && began.elapsed() >= self.cfg.type_most {
                return Err(
                    "type_app_busy: the app in front takes the text too slowly, so the rest was not typed".into(),
                );
            }
            let events = plan::plan(
                &Line::Type {
                    text: piece.iter().collect(),
                },
                mapping,
            )?;
            via = self.b.input.post(&events, self.cfg.mode, target)?;
        }
        Ok(via)
    }

    /// Let go of every key and button the agent holds (drive mode), as a stop
    /// does: a held mouse button goes back to where it went down first.
    /// Returns the names released; a failure is logged, never fatal.
    pub fn release_input(&mut self) -> Vec<String> {
        self.release(true)
    }

    fn release(&mut self, back: bool) -> Vec<String> {
        if self.cfg.mode.posts_nothing() {
            return Vec::new();
        }
        let res = if back {
            self.b.input.let_go()
        } else {
            self.b.input.release_all()
        };
        match res {
            Ok(names) => names,
            Err(e) => {
                self.log.push(format!("release failed: {e}"));
                Vec::new()
            }
        }
    }

    /// The OS user-input monitor, polled between brain messages and before
    /// every command.
    pub fn set_user_monitor(&mut self, monitor: UserMonitor) {
        self.monitor = Some(monitor);
    }

    /// Forget what the user did while a dialog of ours was open (their
    /// answer to it, not a takeover), except Esc presses, which still count
    /// toward Esc twice.
    pub fn forget_user_input(&mut self) -> Result<(), String> {
        let events = match self.monitor.as_mut() {
            Some(m) => m(),
            None => return Ok(()),
        };
        for e in events {
            if matches!(e.kind, crate::safety::UserEventKind::KeyDown { escape: true }) {
                self.on_user_event(e)?;
            }
        }
        self.arbiter.settle();
        self.answered = Some(Instant::now());
        Ok(())
    }

    /// Feed everything the user did since the last poll to the session.
    /// Returns the strongest decision (KillAll over Interrupt over Ignore).
    pub fn poll_user(&mut self) -> Result<Decision, String> {
        let events = match self.monitor.as_mut() {
            Some(m) => m(),
            None => return Ok(Decision::Ignore),
        };
        let mut strongest = Decision::Ignore;
        for e in events {
            match self.on_user_event(e)? {
                Decision::KillAll => strongest = Decision::KillAll,
                Decision::Interrupt if strongest == Decision::Ignore => strongest = Decision::Interrupt,
                _ => {}
            }
        }
        Ok(strongest)
    }

    /// `open "name"`: no input events. A session with a target app opens only
    /// that app (`Notepad` is `notepad.exe`). Dry-run plans it; otherwise the
    /// input backend starts or switches to it (Windows: `launch`).
    fn open(&mut self, name: &str) -> Result<Value, String> {
        let app = |s: &str| s.trim().to_lowercase().trim_end_matches(".exe").to_string();
        if let CaptureScope::Private { name: target, .. } = &self.cfg.scope
            && app(name) != app(target)
        {
            return Err("off_target_app".into());
        }
        if self.cfg.mode == Mode::DryRun {
            return Ok(json!({ "via": "dry-run", "planned": ["open"] }));
        }
        self.let_it_point();
        let via = self.b.input.open(name)?;
        Ok(json!({ "via": via }))
    }

    /// The pointer shows where windows open and change only when it is the
    /// agent's to move: never in Background mode or with a target app.
    fn let_it_point(&mut self) {
        let may = self.cfg.mode == Mode::Drive && matches!(self.cfg.scope, CaptureScope::FullScreen { .. });
        self.b.input.may_point(may);
    }

    /// `window ACTION "name"`: no input events. A session with a target app
    /// reaches that app's window only, and never from the background, where
    /// the person is using the windows themselves.
    fn window(&mut self, action: &str, name: &str) -> Result<Value, String> {
        if let CaptureScope::Private { name: target, .. } = &self.cfg.scope {
            let app = |s: &str| s.trim().to_lowercase().trim_end_matches(".exe").to_string();
            if app(name) != app(target) {
                return Err("off_target_app".into());
            }
        }
        if self.cfg.mode == Mode::DryRun {
            return Ok(json!({ "via": "dry-run", "planned": [format!("window {action}")] }));
        }
        if self.cfg.mode != Mode::Drive {
            return Err("bad_command: windows are changed only with real control on".into());
        }
        self.let_it_point();
        let via = self.b.input.window(action, name)?;
        Ok(json!({ "via": via }))
    }

    /// A drawing line: put over the screen for the person, whatever the mode
    /// (it changes nothing in any app).
    fn show(&mut self, c: &WireCommand, shape: &Shape) -> Result<Value, String> {
        let seq = c.frame_seq.or(c.seq);
        let map = self
            .frames
            .iter()
            .find(|(s, _)| Some(*s) == seq)
            .map(|(_, m)| *m)
            .ok_or("no_frame_mapping");
        if *shape == Shape::Clear {
            self.hide_marks();
            return Ok(json!({ "via": "overlay" }));
        }
        let table = c
            .element
            .as_ref()
            .and_then(|r| self.tables.iter().find(|(t, _, _)| *t == r.table))
            .map(|(_, t, _)| t.as_slice());
        if let Some(mark) = shape.on_screen(&map?, table)? {
            self.b.input.show(&[mark]);
        }
        Ok(json!({ "via": "overlay" }))
    }

    fn hide_marks(&mut self) {
        self.b.input.show(&[]); // an earlier session may have drawn them
    }

    /// The control `r` names, as its table had it, and the controls that are
    /// there now, read again in the picture `m` maps.
    fn look_again(
        &mut self,
        r: &ElementRef,
        m: &Mapping,
    ) -> Result<(TargetBinding, AxElement, Vec<AxElement>), String> {
        let full = matches!(self.cfg.scope, CaptureScope::FullScreen { .. });
        let (_, table, owner) = self
            .tables
            .iter()
            .find(|(t, _, _)| *t == r.table)
            .ok_or("stale_target")?;
        let el = table.iter().find(|e| e.n == Some(r.n)).cloned().ok_or("stale_target")?;
        // Full screen has no bound app: the table's own app is the target, and
        // only while it is still the one in front.
        let target = if full {
            *owner
        } else {
            self.binding().ok_or("no_target_app")?
        };
        if full && self.b.ax.front() != Some(target) {
            return Err("stale_target".into());
        }
        let mut tree = self.tree_now(target, m)?;
        if full {
            tree = privacy::uncovered(tree);
        }
        Ok((target, el, privacy::element_table(&tree, target, m.frame).0))
    }

    /// A click whose picture is old names the control under its point: is
    /// that control still under it? The one there now has the same role and
    /// names; it may have grown or moved a little, as long as the point is on
    /// it. A smaller control that came between takes the click, so it counts.
    fn still_under(&mut self, r: &ElementRef, x: i64, y: i64, m: &Mapping) -> Result<(), String> {
        let (_, el, now) = self.look_again(r, m)?;
        let on = now
            .iter()
            .filter(|e| privacy::CONTROLS.contains(&e.role.as_str()))
            .filter(|e| x >= e.x && y >= e.y && x < e.x + e.w && y < e.y + e.h)
            .min_by_key(|e| e.w * e.h);
        match on {
            Some(e) if e.role == el.role && names(e) == names(&el) => Ok(()),
            _ => Err("stale_target".into()),
        }
    }

    fn run_element(&mut self, c: &WireCommand, line: &Line) -> Result<Value, String> {
        let full = matches!(self.cfg.scope, CaptureScope::FullScreen { .. });
        if !full && self.binding().is_none() {
            return Err("no_target_app".into());
        }
        let r = c.element.as_ref().ok_or("bad_command: element line without a table")?;
        let n = match line {
            Line::PressElement { n } | Line::TypeElement { n, .. } | Line::FocusElement { n } => *n,
            _ => unreachable!(),
        };
        if n != r.n {
            return Err("bad_command: element id differs from the table reference".into());
        }
        let m = self.frames.back().map(|(_, m)| *m).ok_or("no_frame_mapping")?;
        let (target, el, now) = self.look_again(r, &m)?;
        let same = |e: &AxElement| same_control(e, &el);
        let current = match now.iter().find(|e| same(e)) {
            Some(e) => e.clone(),
            // 0.9.12: a page that had scrolled or grown a row made every
            // number stale. The control is the one with the same role and
            // names, in the same page and dialog, when exactly one is: it
            // moved. With no name, or with two alike, nothing is assumed.
            None => privacy::moved(&now, &el).ok_or("stale_target")?,
        };
        let action = match line {
            Line::PressElement { .. } => AxAction::Press,
            Line::FocusElement { .. } => AxAction::Focus,
            Line::TypeElement { text, .. } => AxAction::Insert(text.clone()),
            _ => unreachable!(),
        };
        if current.enabled == Some(false) && action != AxAction::Focus {
            return Err("element_disabled".into());
        }
        // Background mode must not steal foreground focus (#747): a Focus
        // action (or Press on a text field, which focuses) is refused
        // recoverably so the planner can use coordinates or ask for Drive.
        // Dry-run above already planned it without posting anything.
        if self.cfg.mode == Mode::Background
            && (matches!(action, AxAction::Focus)
                || (matches!(action, AxAction::Press)
                    && matches!(current.role.as_str(), "field" | "combobox" | "document")))
        {
            return Err(
                "background_focus: focusing would steal the foreground in Background mode; use coordinates or Drive mode"
                    .into(),
            );
        }
        let read_back = json!({ "role": current.role, "title": current.title, "label": current.label });
        if self.cfg.mode == Mode::DryRun {
            let verb = match action {
                AxAction::Press => "press",
                AxAction::Focus => "focus",
                AxAction::Insert(_) => "insert",
            };
            return Ok(json!({ "via": "dry-run", "planned": [format!("ax {verb} #{n}")], "element": read_back }));
        }
        let mut typed = None;
        let via = match (self.act_now(target, &current, &action), action) {
            (Err(e), AxAction::Insert(text)) if e == TYPE_KEYS && self.cfg.mode == Mode::Drive => {
                let before = self.b.input.focused_text();
                match self.type_in_pieces(&text, &m, self.binding()) {
                    Ok(via) => {
                        typed = Some(self.typed(before.as_deref(), &text));
                        via
                    }
                    Err(e) => {
                        self.release_input();
                        return Err(e);
                    }
                }
            }
            (done, AxAction::Insert(text)) => {
                let via = done?;
                // The text went into the control itself, wherever the keyboard
                // is: the control is read again.
                let kept = self.tree_now(target, &m).ok().and_then(|tree| {
                    let (now, _) = privacy::element_table(&tree, target, m.frame);
                    let own = now.iter().find(|e| same(e)).cloned();
                    own.or_else(|| privacy::moved(&now, &el)).and_then(|e| e.value)
                });
                // A field may show its text shortened or in its own format, so
                // other text there is not called wrong.
                typed = Some(match typed_state(None, kept.as_deref(), &text) {
                    "seen" => "seen",
                    _ => "unread",
                });
                via
            }
            (done, _) => done?,
        };
        let mut observed = json!({ "via": via, "element": read_back });
        if let Some(typed) = typed {
            observed["typed"] = json!(typed);
        }
        Ok(observed)
    }

    /// Feed one user input event from the OS monitor. Esc twice stops the
    /// session for good; other user input NACKs what is in flight.
    ///
    /// Takeover follows the macOS client: it applies while commands are in
    /// flight or the agent holds a key or button, and not in dry-run,
    /// background or guide mode (dry-run injects nothing, and the user keeps
    /// working elsewhere in the other two). Esc twice applies in every mode. Both let go of whatever the agent holds.
    pub fn on_user_event(&mut self, e: UserEvent) -> Result<Decision, String> {
        if self.answered.is_some_and(|t| t.elapsed() > SETTLE_MOST) {
            self.answered = None;
            self.arbiter.settled();
        }
        let interrupts = !matches!(self.cfg.mode, Mode::DryRun | Mode::Background | Mode::Guide);
        // Waiting touches nothing: the person may use the mouse meanwhile, and
        // the brain looks again before its next step.
        let idle = |c: &WireCommand| matches!(lines::parse(&c.line), Ok(Line::Wait { .. }));
        let busy = interrupts && (!self.queue.iter().all(idle) || !self.b.input.held().is_empty());
        let d = self.arbiter.observe(e, busy);
        let scope = match d {
            Decision::Ignore => return Ok(d),
            Decision::Interrupt => NackScope::UserInput,
            Decision::KillAll => {
                self.stopped = true;
                self.hide_marks();
                NackScope::Escape
            }
        };
        let released = self.release_input();
        self.wake = None;
        let cmd_ids: Vec<String> = self.queue.drain(..).map(|c| c.cmd_id).collect();
        self.b.input.batch_done();
        let (at, device) = (self.now(), self.b.input.device());
        self.finished.extend(cmd_ids.iter().map(|id| CommandResult {
            cmd_id: id.clone(),
            ok: false,
            at,
            error: Some(format!("bad_command: interrupted by the user ({})", e.kind.shown())),
            observed: None,
            device: device.clone(),
        }));
        let nack = InputNack {
            scope,
            cmd_ids,
            released,
        };
        self.send(ev::INPUT_NACK, &nack)?;
        self.send_results()?;
        Ok(d)
    }

    /// `client.state` with the pointer and held keys. `frontmost` is the
    /// frontmost app instance; only the target's name is ever sent.
    pub fn send_state(
        &mut self,
        held: Vec<String>,
        pointer: Point,
        frontmost: Option<TargetBinding>,
    ) -> Result<(), String> {
        let state = ClientState {
            held,
            frontmost_app: privacy::frontmost_for_wire(frontmost, &self.cfg.scope),
            pointer,
            drive_consent: (self.cfg.mode == Mode::Drive).then_some(self.cfg.drive_consent),
        };
        self.send(ev::CLIENT_STATE, &state)
    }

    /// The CLI prints these once at exit, after releasing input.
    pub fn refusal_hints(&self) -> impl Iterator<Item = String> + '_ {
        self.refusals.iter().map(|r| format!("{}: {}", r.cmd_id, r.hint))
    }
}

/// Exit, an error or a panic: never leave a key or button down.
impl<T: Transport> Drop for Client<T> {
    fn drop(&mut self) {
        let _ = self.release_input();
    }
}

type Names<'a> = (
    Option<&'a String>,
    Option<&'a String>,
    Option<&'a String>,
    Option<&'a String>,
);

fn names(e: &AxElement) -> Names<'_> {
    (
        e.title.as_ref(),
        e.label.as_ref(),
        e.placeholder.as_ref(),
        e.id.as_ref(),
    )
}

/// The same role, names and place.
fn same_control(a: &AxElement, b: &AxElement) -> bool {
    a.role == b.role
        && names(a) == names(b)
        && (a.x - b.x).abs() <= 1
        && (a.y - b.y).abs() <= 1
        && (a.w - b.w).abs() <= 1
        && (a.h - b.h).abs() <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_hint_needs_one_unambiguous_input_family() {
        use crate::lines::parse;
        use crate::plan::plan;
        let m = Mapping {
            region: [0.0, 0.0, 10.0, 10.0],
            frame: [10, 10],
        };
        let planned = |l: &str| plan(&parse(l).unwrap(), &m).unwrap();
        assert_eq!(refusal_hint(&planned("click 1 1")), Some(POINTER_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned(r#"type "x""#)), Some(KEYBOARD_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned("press a")), Some(KEYBOARD_REFUSAL_HINT));
        assert_eq!(refusal_hint(&planned("wait 10")), None, "sleeps only");
        assert_eq!(refusal_hint(&[]), None, "nothing to post");
        let mixed = [planned("click 1 1"), planned("press a")].concat();
        assert_eq!(refusal_hint(&mixed), None, "both families: no guess");
    }
}
