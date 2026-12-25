//! A program that is slow or hung in front (0.9.18: the app stood still for
//! 24 to 84 s a turn while it read such a window's controls). The session
//! must go on: frames, commands and a stop are not held up by it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windolive_client_core::aside::{Aside, Near};
use windolive_client_core::backend::{Accessibility, AxAction};
use windolive_client_core::fakes;
use windolive_client_core::privacy::{AxNode, CaptureScope, TargetBinding};
use windolive_client_core::protocol::{AxElement, Mode};
use windolive_client_core::transport::{Incoming, MemTransport, Transport, mem_pair};
use windolive_client_core::{Client, ClientConfig};

const APP: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};
/// What a person takes for "at once".
const SOON: Duration = Duration::from_millis(700);

/// The program's side: it does not answer while `hung`.
#[derive(Clone, Default)]
struct Program {
    hung_read: Arc<AtomicBool>,
    hung_press: Arc<AtomicBool>,
    pressed: Arc<Mutex<Vec<String>>>,
}

impl Program {
    fn answer(&self, hung: &AtomicBool) {
        while hung.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Accessibility for Program {
    fn tree(&mut self, _: TargetBinding, _: [f64; 4], _: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.answer(&self.hung_read);
        Ok(vec![AxNode {
            role: "button".into(),
            title: Some("Save".into()),
            enabled: true,
            owner: Some(APP),
            rect: [100, 100, 80, 30],
            ..Default::default()
        }])
    }
    fn act(&mut self, _: TargetBinding, element: &AxElement, _: &AxAction) -> Result<&'static str, String> {
        self.answer(&self.hung_press);
        self.pressed
            .lock()
            .unwrap()
            .push(element.title.clone().unwrap_or_default());
        Ok("ax-press")
    }
}

struct Brain(MemTransport);

impl Brain {
    fn say(&mut self, kind: &str, data: Value) {
        let env = json!({"type": kind, "id": "evt_b", "session": "s_1", "ts": 1.0, "data": data});
        self.0.send_text(env.to_string()).unwrap();
    }
    /// What the client sent so far, pictures left out.
    fn heard(&mut self) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        while let Some(m) = self.0.recv(Duration::ZERO).unwrap() {
            if let Incoming::Text(t) = m {
                let v: Value = serde_json::from_str(&t).unwrap();
                out.push((v["type"].as_str().unwrap().to_string(), v["data"].clone()));
            }
        }
        out
    }
}

fn session(private: bool) -> (Client<MemTransport>, Brain, Program) {
    let program = Program::default();
    let theirs = program.clone();
    let (mut backends, _handles) = fakes::backends(private.then_some(APP));
    backends.ax = Box::new(
        Aside::new(
            move || Ok(Box::new(theirs)),
            Near {
                front: || Some(APP),
                open_windows: Vec::new,
                app: |_| Some("slow.exe".into()),
            },
        )
        .unwrap(),
    );
    let mut cfg = ClientConfig::new("windolive-windows/test");
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    if private {
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding: APP,
            name: "FixtureApp".into(),
        };
    }
    let (client_end, brain_end) = mem_pair();
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "windolive/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    assert!(c.capture_once().unwrap());
    brain.heard();
    (c, brain, program)
}

/// Run the loop until the brain has heard `kind`.
fn until(c: &mut Client<MemTransport>, brain: &mut Brain, kind: &str, most: Duration) -> (Value, Duration) {
    let start = Instant::now();
    loop {
        let found = brain.heard().into_iter().find(|(k, _)| k == kind);
        if let Some((_, data)) = found {
            return (data, start.elapsed());
        }
        assert!(start.elapsed() < most, "no {kind} within {most:?}: {:?}", c.log);
        c.pump(Duration::from_millis(20)).unwrap();
    }
}

fn table(c: &mut Client<MemTransport>, brain: &mut Brain) -> String {
    brain.say("ax.query", json!({"query_id": "q", "wait_ms": 1000}));
    let (r, _) = until(c, brain, "ax.result", SOON);
    assert_eq!(r["elements"][0]["title"], "Save", "{r}");
    assert_eq!(r.get("unread"), None);
    r["table"].as_str().unwrap().to_string()
}

fn press(brain: &mut Brain, table: &str) {
    brain.say(
        "computer.commands",
        json!({"cmds": [{"cmd_id": "p", "line": "press #1", "frame_seq": 1, "mode": "drive",
                         "element": {"table": table, "n": 1}}]}),
    );
}

#[test]
fn a_hung_window_holds_up_neither_frames_nor_commands() {
    let (mut c, mut brain, program) = session(false);
    program.hung_read.store(true, Ordering::SeqCst);
    brain.say("ax.query", json!({"query_id": "q1", "wait_ms": 300}));
    c.pump(Duration::from_millis(20)).unwrap();
    let start = Instant::now();
    assert!(c.capture_once().unwrap());
    brain.say(
        "computer.commands",
        json!({"cmds": [{"cmd_id": "c1", "line": "open \"Notepad\"", "mode": "drive"}]}),
    );
    c.pump(Duration::from_millis(20)).unwrap();
    assert!(start.elapsed() < Duration::from_millis(250), "{:?}", start.elapsed());
    let heard = brain.heard();
    let done = heard.iter().find(|(k, _)| k == "computer.command.results").unwrap();
    assert_eq!(done.1["results"][0]["ok"], true, "{heard:?}");
    // The brain is told that nothing could be read, not that nothing is there.
    let (r, _) = until(&mut c, &mut brain, "ax.result", SOON);
    assert_eq!(
        (&r["query_id"], &r["unread"], &r["elements"]),
        (&json!("q1"), &json!(true), &json!([]))
    );
    assert!(
        c.log
            .iter()
            .any(|l| l.starts_with("slow window: slow.exe did not answer in 0.")),
        "{:?}",
        c.log
    );
    // Not asked again at every frame: the next answer comes at once.
    brain.say("ax.query", json!({"query_id": "q2", "wait_ms": 1000}));
    let (r, took) = until(&mut c, &mut brain, "ax.result", SOON);
    assert_eq!(r["unread"], true);
    assert!(took < Duration::from_millis(100), "{took:?}");
    program.hung_read.store(false, Ordering::SeqCst);
}

#[test]
fn a_target_apps_table_follows_its_frame_or_says_it_could_not_be_read() {
    let (mut c, mut brain, program) = session(true);
    let (t, _) = until(&mut c, &mut brain, "ax.elements", SOON);
    assert_eq!(
        (&t["frame_seq"], &t["elements"][0]["title"]),
        (&json!(1), &json!("Save"))
    );
    program.hung_read.store(true, Ordering::SeqCst);
    let start = Instant::now();
    for _ in 0..3 {
        assert!(c.capture_once().unwrap());
    }
    assert!(start.elapsed() < SOON);
    let (t, _) = until(&mut c, &mut brain, "ax.elements", Duration::from_secs(4));
    assert_eq!((&t["unread"], &t["frame_seq"]), (&json!(true), &json!(2)), "{t}");
    program.hung_read.store(false, Ordering::SeqCst);
}

#[test]
fn a_press_that_cannot_look_again_says_that_it_did_not_start() {
    let (mut c, mut brain, program) = session(false);
    let t = table(&mut c, &mut brain);
    program.hung_read.store(true, Ordering::SeqCst);
    press(&mut brain, &t);
    let (r, took) = until(&mut c, &mut brain, "computer.command.results", Duration::from_secs(8));
    assert_eq!(r["results"][0]["error"], "app_busy: not started");
    assert!(took < Duration::from_secs(5), "{took:?}");
    program.hung_read.store(false, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(100));
    assert!(program.pressed.lock().unwrap().is_empty(), "and it never happens later");
}

#[test]
fn a_press_with_no_answer_is_never_called_undone() {
    let (mut c, mut brain, program) = session(false);
    let t = table(&mut c, &mut brain);
    program.hung_press.store(true, Ordering::SeqCst);
    press(&mut brain, &t);
    let (r, _) = until(&mut c, &mut brain, "computer.command.results", Duration::from_secs(8));
    assert_eq!(r["results"][0]["error"], "app_slow: sent, no answer yet");
    // Held by that press, the next one is refused at once and never runs.
    let start = Instant::now();
    press_again(&mut brain, &t);
    let (r, _) = until(&mut c, &mut brain, "computer.command.results", SOON);
    assert_eq!(r["results"][0]["error"], "app_busy: not started");
    assert!(start.elapsed() < SOON);
    program.hung_press.store(false, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(*program.pressed.lock().unwrap(), ["Save"]);
    // The program answers again: so does everything else.
    c.pump(Duration::from_millis(20)).unwrap();
}

fn press_again(brain: &mut Brain, table: &str) {
    brain.say(
        "computer.commands",
        json!({"cmds": [{"cmd_id": "p2", "line": "press #1", "frame_seq": 1, "mode": "drive",
                         "element": {"table": table, "n": 1}}]}),
    );
}

#[test]
fn a_stop_ends_the_wait_for_a_hung_window_at_once() {
    let (mut c, mut brain, program) = session(false);
    let t = table(&mut c, &mut brain);
    program.hung_read.store(true, Ordering::SeqCst);
    press(&mut brain, &t);
    let mut stopper = brain;
    let ended = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(150));
            stopper.say("computer.stop", json!({"stop_id": 7}));
        });
        let start = Instant::now();
        c.pump(Duration::from_millis(50)).unwrap(); // the press waits in here
        start.elapsed()
    });
    assert!(ended < SOON, "{ended:?}");
    let (r, _) = until(&mut c, &mut stopper, "computer.stopped", SOON);
    assert_eq!((&r["stop_id"], &r["cmd_ids"]), (&json!(7), &json!(["p"])));
    program.hung_read.store(false, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(100));
    assert!(program.pressed.lock().unwrap().is_empty());
}

#[test]
fn a_command_that_waited_for_a_held_up_app_says_so_when_it_is_stopped() {
    let (mut c, mut brain, _program) = session(false);
    c.pump(Duration::ZERO).unwrap();
    std::thread::sleep(Duration::from_millis(3200)); // something else held the loop
    let line = json!({"cmds": [{"cmd_id": "late", "line": "open \"Notepad\"", "mode": "drive"}]});
    brain.say("computer.commands", line);
    brain.say("computer.stop", json!({"stop_id": 1}));
    let (r, _) = until(&mut c, &mut brain, "computer.command.results", SOON);
    assert_eq!(r["results"][0]["error"], "app_busy: not started");
    // One that did not wait keeps the plain word.
    let line =
        json!({"cmds": [{"cmd_id": "now", "line": "wait 5000"}, {"cmd_id": "next", "line": "open \"Notepad\""}]});
    std::thread::sleep(Duration::from_millis(600));
    brain.say("computer.commands", line);
    c.pump(Duration::from_millis(20)).unwrap();
    brain.say("computer.stop", json!({"stop_id": 2}));
    let (r, _) = until(&mut c, &mut brain, "computer.command.results", SOON);
    assert_eq!(r["results"][1]["error"], "bad_command: stopped");
}
