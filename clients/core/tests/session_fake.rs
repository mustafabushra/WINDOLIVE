//! A whole client session against a scripted brain in memory, with the fake
//! OS backends. Nothing on this machine is captured or touched.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windolive_client_core::backend::{AxAction, Input};
use windolive_client_core::fakes::{self, FakeHandles};
use windolive_client_core::marks::Mark;
use windolive_client_core::media;
use windolive_client_core::plan::PlannedEvent;
use windolive_client_core::privacy::{AxNode, CaptureScope, TargetBinding};
use windolive_client_core::protocol::*;
use windolive_client_core::safety::{ConfirmPolicy, Decision, UserEvent, UserEventKind};
use windolive_client_core::transport::{Incoming, MemTransport, Transport, mem_pair};
use windolive_client_core::{Client, ClientConfig};

const APP: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};
const T: Duration = Duration::from_millis(200);

struct Brain(MemTransport);

impl Brain {
    fn say(&mut self, kind: &str, data: Value) {
        let env = json!({"type": kind, "id": "evt_b", "session": "s_1", "ts": 1.0, "data": data});
        self.0.send_text(env.to_string()).unwrap();
    }
    /// The next text event from the client (binary frames are returned as `media`).
    fn next(&mut self) -> (String, Value) {
        match self.0.recv(T).unwrap().expect("client sent nothing") {
            Incoming::Text(t) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                (v["type"].as_str().unwrap().to_string(), v["data"].clone())
            }
            Incoming::Binary(b) => {
                let (kind, ts, seq, _) = media::decode(&b).unwrap();
                ("media".into(), json!({"kind": kind as u8, "ts": ts, "seq": seq}))
            }
            Incoming::Closed => panic!("closed"),
        }
    }
    fn expect(&mut self, kind: &str) -> Value {
        let (k, d) = self.next();
        assert_eq!(k, kind, "{d}");
        d
    }
    fn idle(&mut self) -> bool {
        self.0.recv(Duration::from_millis(20)).unwrap().is_none()
    }
}

fn session(mode: Mode, private: bool) -> (Client<MemTransport>, Brain, FakeHandles) {
    let (client_end, brain_end) = mem_pair();
    let (backends, handles) = fakes::backends(private.then_some(APP));
    let mut cfg = ClientConfig::new("windolive-test/0.1");
    cfg.mode = mode;
    if private {
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding: APP,
            name: "FixtureApp".into(),
        };
    }
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "windolive/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    let create = brain.expect("session.create");
    assert_eq!(create["mode"], json!(mode.as_str()));
    (c, brain, handles)
}

fn command(brain: &mut Brain, c: &mut Client<MemTransport>, cmds: Value) -> Vec<Value> {
    brain.say("computer.commands", json!({ "cmds": cmds }));
    c.pump(T).unwrap();
    brain.expect("computer.command.results")["results"]
        .as_array()
        .unwrap()
        .clone()
}

fn button(title: &str, rect: [i64; 4], enabled: bool) -> AxNode {
    AxNode {
        role: "button".into(),
        title: Some(title.into()),
        enabled,
        owner: Some(APP),
        rect,
        ..Default::default()
    }
}

#[test]
fn frames_say_they_were_captured_after_the_inputs_before_them() {
    // The brain's settle counts a frame captured after a command's `at` as
    // showing that command, even when the frame beats the acknowledgement.
    let (mut c, mut brain, _h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let first = brain.expect("media.frame.meta")["captured"].as_f64().unwrap();
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "c1", "line": "click 640 360", "frame_seq": 1, "mode": "dry-run"}]),
    );
    let at = r[0]["at"].as_f64().unwrap();
    assert!(first <= at);
    std::thread::sleep(Duration::from_millis(2));
    assert!(c.capture_once().unwrap());
    let ts = brain.expect("media")["ts"].as_f64().unwrap();
    let captured = brain.expect("media.frame.meta")["captured"].as_f64().unwrap();
    assert!(at < captured && captured <= ts, "{at} < {captured} <= {ts}");
}

#[test]
fn commands_inherit_the_batch_frame_unless_they_name_their_own() {
    let (mut c, mut brain, h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    assert_eq!(brain.expect("media")["seq"], 1);
    brain.expect(ev::FRAME_META);
    let mut send = |batch| {
        brain.say(ev::COMMANDS, batch);
        c.pump(T).unwrap();
        brain.expect(ev::COMMAND_RESULTS)["results"].take()
    };

    let results = send(json!({"frame_seq": 1, "cmds": [
        {"cmd_id": "batch", "line": "click 10 20"},
        {"cmd_id": "legacy", "line": "click 10 20", "seq": 99},
        {"cmd_id": "own", "line": "click 10 20", "frame_seq": 0, "seq": 1}
    ]}));
    assert_eq!(results[0]["ok"], true, "{results}");
    assert_eq!(results[0]["observed"]["planned"][0], "mouse_move 10.5 20.5");
    assert_eq!(results[1]["ok"], true);
    assert_eq!(results[2]["error"], "no_frame_mapping");

    let results = send(json!({"frame_seq": 99, "cmds": [
        {"cmd_id": "override", "line": "click 10 20", "frame_seq": 1},
        {"cmd_id": "unavailable", "line": "click 10 20", "seq": 1}
    ]}));
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[1]["error"], "no_frame_mapping");

    let results = send(json!({"cmds": [
        {"cmd_id": "legacy2", "line": "click 10 20", "seq": 1},
        {"cmd_id": "missing", "line": "click 10 20"}
    ]}));
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[1]["error"], "no_frame_mapping");
    assert!(h.posted.borrow().is_empty());
}

#[test]
fn full_screen_dry_run_plans_and_posts_nothing() {
    let (mut c, mut brain, h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    assert_eq!(brain.expect("media")["seq"], json!(1));
    let meta = brain.expect("media.frame.meta");
    assert_eq!((meta["width"].clone(), meta.get("region")), (json!(1280), None));
    assert!(brain.idle(), "no element table without a bound target");
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "click 640 360", "frame_seq": 1, "mode": "dry-run"},
            {"cmd_id": "c2", "line": "type \"hello\"", "frame_seq": 1, "mode": "dry-run"},
            {"cmd_id": "c3", "line": "say \"hi\"", "frame_seq": 1, "mode": "dry-run"},
            {"cmd_id": "c4", "line": "click 640 360", "frame_seq": 99, "mode": "dry-run"},
            {"cmd_id": "c5", "line": "click 640 360", "frame_seq": 1, "mode": "drive"},
            {"cmd_id": "c6", "line": "press #1", "frame_seq": 1, "mode": "dry-run", "element": {"table": "t1", "n": 1}},
        ]),
    );
    assert_eq!(r[0]["observed"]["via"], json!("dry-run"));
    assert_eq!(
        r[0]["observed"]["planned"],
        json!(["mouse_move 640.5 360.5", "mouse_down left", "mouse_up left"])
    );
    assert_eq!(r[1]["observed"]["planned"], json!(["unicode 5 chars"]));
    assert_eq!(r[2]["observed"]["via"], json!("noop"));
    assert_eq!(r[3]["error"], json!("no_frame_mapping"));
    assert!(r[4]["error"].as_str().unwrap().starts_with("bad_command: mode drive"));
    // No table was asked for, so its name means nothing (and nothing is read).
    assert_eq!(r[5]["error"], json!("stale_target"));
    assert!(h.posted.borrow().is_empty(), "dry-run never posts");
    assert!(h.ax_reads.borrow().is_empty(), "no app is read without a target");
}

#[test]
fn confirmations_are_denied_and_queries_never_read_other_apps() {
    let (mut c, mut brain, h) = session(Mode::DryRun, false);
    assert_eq!(c.cfg.confirm, ConfirmPolicy::Deny);
    brain.say(
        "confirm.request",
        json!({"confirm_id": "k1", "cmd_id": "c1", "summary": "press return (send)", "countdown_s": 60}),
    );
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("confirm.reply"),
        json!({"confirm_id": "k1", "approved": false})
    );
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("ax.result"),
        json!({"query_id": "q1", "app": null, "elements": []})
    );
    assert!(h.ax_reads.borrow().is_empty());
}

#[test]
fn private_background_session_acts_on_the_target_without_the_pointer() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    h.tree.borrow_mut().extend([
        button("Search", [600, 300, 80, 30], true),
        button("Later", [100, 100, 80, 30], false),
    ]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let meta = brain.expect("media.frame.meta");
    assert_eq!(meta["region"], json!([92.0, 92.0, 816.0, 516.0]));
    assert_eq!(meta["windows"], json!(1));
    let table = brain.expect("ax.elements");
    assert_eq!(table["table"], json!("t1"));
    assert_eq!(table["elements"][0]["title"], json!("Search"));
    assert_eq!(table["elements"][1]["enabled"], json!(false));
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    brain.expect("media.frame.meta");
    assert_eq!(brain.expect("ax.elements")["unchanged"], json!(true));

    let el = |n| json!({"table": "t1", "n": n});
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "press #1", "frame_seq": 2, "mode": "background", "element": el(1)},
            {"cmd_id": "c2", "line": "type #1 \"Jev\"", "frame_seq": 2, "mode": "background", "element": el(1)},
            {"cmd_id": "c3", "line": "press #2", "frame_seq": 2, "mode": "background", "element": el(2)},
            {"cmd_id": "c4", "line": "press #1", "frame_seq": 2, "mode": "background", "element": {"table": "t9", "n": 1}},
            {"cmd_id": "c5", "line": "click 10 10", "frame_seq": 2, "mode": "background"},
        ]),
    );
    assert_eq!(r[0]["observed"]["via"], json!("ax-press"));
    assert_eq!(r[1]["observed"]["via"], json!("ax-insert"));
    assert_eq!(r[2]["error"], json!("element_disabled"));
    assert_eq!(r[3]["error"], json!("stale_target"));
    assert_eq!(r[4]["observed"]["via"], json!("pid-events"));
    assert_eq!(h.acted.borrow().len(), 2);
    assert!(h.posted.borrow().iter().all(|(m, _)| *m == Mode::Background));

    // The element moved (0.9.12: a page that scrolled made every number
    // stale): it is still the only "Search" button, so it is the one.
    h.tree.borrow_mut()[0].rect = [10, 10, 80, 30];
    let press =
        |id: &str| json!([{"cmd_id": id, "line": "press #1", "frame_seq": 2, "mode": "background", "element": el(1)}]);
    let r = command(&mut brain, &mut c, press("c6"));
    assert_eq!(r[0]["observed"]["via"], json!("ax-press"));
    // A second one like it: which of them was meant is not assumed.
    h.tree.borrow_mut().push(button("Search", [300, 10, 80, 30], true));
    let r = command(&mut brain, &mut c, press("c7"));
    assert_eq!(r[0]["error"], json!("stale_target"));
    h.tree.borrow_mut().pop();
    // It became another control: the old table no longer holds.
    h.tree.borrow_mut()[0].title = Some("Sign out".into());
    let r = command(&mut brain, &mut c, press("c8"));
    assert_eq!(r[0]["error"], json!("stale_target"));
    h.tree.borrow_mut()[0].title = Some("Search".into());
    // A click that names the control under its point: it runs while that
    // control is still there, moved a little or not, and never otherwise.
    let click = |id: &str, line: &str| json!([{"cmd_id": id, "line": line, "frame_seq": 2, "mode": "background", "element": el(1)}]);
    h.tree.borrow_mut()[0].rect = [600, 300, 80, 30];
    let r = command(&mut brain, &mut c, click("p1", "click 640 315"));
    assert_eq!(r[0]["observed"]["via"], json!("pid-events"));
    h.tree.borrow_mut()[0].rect = [610, 304, 90, 30];
    let r = command(&mut brain, &mut c, click("p2", "double 640 315"));
    assert_eq!(r[0]["observed"]["via"], json!("pid-events"));
    let posted = h.posted.borrow().len();
    // Moved from under the point.
    h.tree.borrow_mut()[0].rect = [10, 10, 80, 30];
    let r = command(&mut brain, &mut c, click("p3", "click 640 315"));
    assert_eq!(r[0]["error"], json!("stale_target"));
    // Another control stands there now.
    h.tree.borrow_mut()[0].rect = [600, 300, 80, 30];
    h.tree.borrow_mut()[0].title = Some("Delete".into());
    let r = command(&mut brain, &mut c, click("p4", "click 640 315"));
    assert_eq!(r[0]["error"], json!("stale_target"));
    // A smaller one came up over it.
    h.tree.borrow_mut()[0].title = Some("Search".into());
    h.tree.borrow_mut().push(button("Close", [630, 305, 20, 20], true));
    let r = command(&mut brain, &mut c, click("p5", "click 640 315"));
    assert_eq!(r[0]["error"], json!("stale_target"));
    h.tree.borrow_mut().pop();
    assert_eq!(h.posted.borrow().len(), posted);
    // Queries answer with the target's elements only.
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    let res = brain.expect("ax.result");
    assert_eq!(res["app"], json!("FixtureApp"));
    assert_eq!(res["elements"].as_array().unwrap().len(), 2);
    assert!(h.ax_reads.borrow().iter().all(|b| *b == APP));
}

#[test]
fn background_refuses_focus_stealing_element_lines_and_says_why() {
    // #747: in Background mode a focus line, or a press on a text field (which
    // focuses it), would pull the target to the front. The client refuses it
    // before the backend is called, and the refusal goes back to the brain as
    // a failed result with a reason, never dropped.
    let (mut c, mut brain, h) = session(Mode::Background, true);
    let field = AxNode {
        role: "field".into(),
        title: Some("Name".into()),
        enabled: true,
        owner: Some(APP),
        rect: [300, 400, 200, 30],
        ..Default::default()
    };
    h.tree
        .borrow_mut()
        .extend([button("Search", [600, 300, 80, 30], true), field]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    brain.expect("media.frame.meta");
    let table = brain.expect("ax.elements");
    assert_eq!(table["elements"][0]["title"], json!("Search"));
    assert_eq!(table["elements"][1]["role"], json!("field"));

    let el = |n| json!({"table": "t1", "n": n});
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "focus #1", "frame_seq": 1, "mode": "background", "element": el(1)},
            {"cmd_id": "c2", "line": "press #2", "frame_seq": 1, "mode": "background", "element": el(2)},
            {"cmd_id": "c3", "line": "focus #2", "frame_seq": 1, "mode": "background", "element": el(2)},
            {"cmd_id": "c4", "line": "press #1", "frame_seq": 1, "mode": "background", "element": el(1)},
            {"cmd_id": "c5", "line": "type #2 \"Ada\"", "frame_seq": 1, "mode": "background", "element": el(2)},
        ]),
    );
    assert_eq!(r.len(), 5, "every line gets a result: {r:?}");
    for (i, id) in ["c1", "c2", "c3"].iter().enumerate() {
        assert_eq!(r[i]["cmd_id"], json!(id));
        assert_eq!(r[i]["ok"], json!(false), "{id} is refused: {}", r[i]);
        let why = r[i]["error"].as_str().expect("a refusal carries its reason");
        assert!(why.starts_with("background_focus: "), "{why}");
        assert!(why.contains("Drive mode"), "the reason says what to do instead: {why}");
    }
    // Pressing a button and typing into a field still run in Background.
    assert_eq!(r[3]["observed"]["via"], json!("ax-press"));
    assert_eq!(r[4]["observed"]["via"], json!("ax-insert"));
    // The field is read again, so the brain knows that the text is there.
    assert_eq!(r[4]["observed"]["typed"], json!("seen"));
    assert!(r[3]["observed"].get("typed").is_none());
    let acted = h.acted.borrow();
    assert_eq!(acted.len(), 2, "the refused lines never reached the backend: {acted:?}");
    assert!(acted.iter().all(|(_, a)| *a != AxAction::Focus));
}

/// Word's page takes text from the keyboard only: the text is typed there
/// when the agent has the screen, and nowhere else.
#[test]
fn text_for_a_word_processors_page_is_typed() {
    for (mode, typed) in [(Mode::Drive, true), (Mode::Background, false)] {
        let (mut c, mut brain, h) = session(mode, true);
        c.cfg.drive_consent = typed;
        let mut page = button("Page 1 content", [100, 100, 600, 400], true);
        page.role = "document".into();
        h.tree.borrow_mut().push(page);
        assert!(c.capture_once().unwrap());
        brain.expect("media");
        brain.expect("media.frame.meta");
        brain.expect("ax.elements");
        let name = if typed { "drive" } else { "background" };
        let r = command(
            &mut brain,
            &mut c,
            json!([{"cmd_id": "c1", "line": r#"type #1 "a\nb""#, "frame_seq": 1, "mode": name,
                    "element": {"table": "t1", "n": 1}}]),
        );
        assert_eq!(r[0]["ok"], json!(typed), "{r:?}");
        assert_eq!(!h.posted.borrow().is_empty(), typed);
        if typed {
            // The fake cannot read the page: nobody knows how the text came out.
            assert_eq!(r[0]["observed"]["typed"], json!("unread"));
        }
    }
}

#[test]
fn private_capture_stops_for_good_when_the_pid_is_reused() {
    let (mut c, mut brain, h) = session(Mode::DryRun, true);
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    h.alive.borrow_mut().insert(APP.pid, 999); // same pid, another process
    assert!(!c.capture_once().unwrap());
    h.alive.borrow_mut().insert(APP.pid, APP.start_time);
    assert!(!c.capture_once().unwrap(), "latched");
    assert!(brain.idle(), "nothing sent after the guard tripped");
    assert_eq!(*h.grabs.borrow(), 2);
    assert!(c.log.iter().any(|l| l.contains("pid was reused")));
}

#[test]
fn escape_twice_nacks_and_stops_every_later_command() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    c.capture_once().unwrap();
    while !brain.idle() {}
    let esc = |t| UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t,
    };
    assert_eq!(c.on_user_event(esc(1.0)).unwrap(), Decision::Ignore);
    assert_eq!(c.on_user_event(esc(1.4)).unwrap(), Decision::KillAll);
    assert_eq!(
        brain.expect("computer.input.nack"),
        json!({"scope": "escape", "cmd_ids": [], "released": []})
    );
    assert!(c.stopped());
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "c1", "line": "click 10 10", "frame_seq": 1, "mode": "background"}]),
    );
    assert_eq!(r[0]["ok"], json!(false));
    assert!(h.posted.borrow().is_empty());
    assert!(!c.capture_once().unwrap());
}

#[test]
fn guide_mode_refuses_every_acting_command_and_posts_nothing() {
    let (mut c, mut brain, h) = session(Mode::Guide, true);
    h.tree.borrow_mut().push(button("Search", [600, 300, 80, 30], true));
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    let el = json!({"table": "t1", "n": 1});
    // A brain (buggy or compromised) sending acting lines in guide: every one refused here.
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "click 10 10", "frame_seq": 1, "mode": "guide"},
            {"cmd_id": "c2", "line": "press return", "frame_seq": 1},
            {"cmd_id": "c3", "line": "type \"hi\"", "frame_seq": 1, "mode": "guide"},
            {"cmd_id": "c4", "line": "press #1", "frame_seq": 1, "mode": "guide", "element": el},
            {"cmd_id": "c5", "line": "focus #1", "frame_seq": 1, "mode": "guide", "element": el},
            {"cmd_id": "c6", "line": "scroll 10 10 0 3", "frame_seq": 1, "mode": "guide"},
            {"cmd_id": "c7", "line": "say \"It is the blue button\"", "frame_seq": 1, "mode": "guide"},
        ]),
    );
    for res in &r[..6] {
        assert_eq!(res["ok"], json!(false), "{res}");
        assert_eq!(res["error"], json!("bad_command: guide mode never acts"), "{res}");
    }
    assert_eq!(r[6]["observed"]["via"], json!("noop"), "say is not input");
    assert!(h.posted.borrow().is_empty(), "nothing posted in guide");
    assert!(h.acted.borrow().is_empty(), "no accessibility action in guide");
}

#[test]
fn windows_private_session_announces_the_selected_display_before_the_first_frame() {
    use windolive_client_core::backend::{Capture, Frame};
    use windolive_client_core::privacy::{CapturePlan, WindowInfo};

    struct Screens(fakes::FakeCapture);

    impl Capture for Screens {
        fn displays(&self) -> Vec<DisplayInfo> {
            let screen = |id, origin| DisplayInfo {
                id,
                origin,
                ..self.0.display.clone()
            };
            vec![
                screen(1, [0.0, 0.0]),
                screen(3, [1280.0, 0.0]),
                screen(7, [-1280.0, -200.0]),
            ]
        }
        fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
            let d = self.displays().into_iter().find(|d| d.id == display)?;
            Some([d.origin[0], d.origin[1], d.width_pt, d.height_pt])
        }
        fn windows(&self) -> Vec<WindowInfo> {
            vec![WindowInfo {
                owner: APP,
                rect: [-1280.0, -200.0, 1280.0, 800.0],
                on_screen: true,
            }]
        }
        fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
            self.0.grab(display, plan)
        }
    }

    let (client_end, brain_end) = mem_pair();
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "test"}));
    let (mut backends, h) = fakes::backends(Some(APP));
    backends.capture = Box::new(Screens(fakes::FakeCapture {
        owner: Some(APP),
        ..Default::default()
    }));
    let mut cfg = ClientConfig::new("windolive-windows/0.1");
    cfg.scope = CaptureScope::Private {
        display: 7,
        binding: APP,
        name: "FixtureApp".into(),
    };
    let mut c = Client::new(cfg, client_end, backends);
    c.start(T).unwrap();
    let create: SessionCreate = serde_json::from_value(brain.expect("session.create")).unwrap();
    assert_eq!(create.displays.iter().map(|d| d.id).collect::<Vec<_>>(), [7, 1, 3]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let meta = brain.expect("media.frame.meta");
    assert_eq!(meta["display"], 7);
    assert_eq!(meta["region"], json!([-1280.0, -200.0, 1280.0, 800.0]));
    brain.expect("ax.elements");
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "p", "line": "click 10 10", "frame_seq": 1, "mode": "dry-run"}]),
    );
    assert_eq!(r[0]["observed"]["planned"][0], "mouse_move -1269.5 -189.5");
    assert!(h.posted.borrow().is_empty());
}

#[test]
fn each_capture_cycle_reads_the_live_display_layout() {
    // Public #748: a monitor moved after startup. The session refreshes the
    // layout before it reads bounds, so the frame's region follows the
    // monitor instead of the startup coordinates (Private mode found no
    // target window there before).
    use std::cell::Cell;
    use std::rc::Rc;
    use windolive_client_core::backend::{Capture, Frame};
    use windolive_client_core::privacy::{CapturePlan, WindowInfo};

    struct Moving {
        inner: fakes::FakeCapture,
        /// Where the OS has the monitor now; `live` catches up on refresh.
        os: Rc<Cell<[f64; 2]>>,
        live: [f64; 2],
    }

    impl Capture for Moving {
        fn refresh(&mut self) {
            self.live = self.os.get();
        }
        fn displays(&self) -> Vec<DisplayInfo> {
            vec![DisplayInfo {
                origin: self.live,
                ..self.inner.display.clone()
            }]
        }
        fn display_bounds(&self, _display: u32) -> Option<[f64; 4]> {
            let d = &self.inner.display;
            Some([self.live[0], self.live[1], d.width_pt, d.height_pt])
        }
        fn windows(&self) -> Vec<WindowInfo> {
            // Windows are always read live, as on Windows.
            let o = self.os.get();
            vec![WindowInfo {
                owner: APP,
                rect: [o[0] + 10.0, o[1] + 10.0, 400.0, 300.0],
                on_screen: true,
            }]
        }
        fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
            self.inner.grab(display, plan)
        }
    }

    let os = Rc::new(Cell::new([0.0, 0.0]));
    let (client_end, brain_end) = mem_pair();
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "test"}));
    let (mut backends, _h) = fakes::backends(Some(APP));
    backends.capture = Box::new(Moving {
        inner: fakes::FakeCapture {
            owner: Some(APP),
            ..Default::default()
        },
        os: os.clone(),
        live: [0.0, 0.0],
    });
    let mut cfg = ClientConfig::new("windolive-windows/0.1");
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: APP,
        name: "FixtureApp".into(),
    };
    let mut c = Client::new(cfg, client_end, backends);
    c.start(T).unwrap();
    brain.expect("session.create");
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    assert_eq!(
        brain.expect("media.frame.meta")["region"],
        json!([2.0, 2.0, 416.0, 316.0])
    );
    brain.expect("ax.elements");

    // The user moves the monitor 1280 points right and 200 down. The
    // window keeps its place on it; the region (8 points of padding)
    // follows.
    os.set([1280.0, 200.0]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    assert_eq!(
        brain.expect("media.frame.meta")["region"],
        json!([1282.0, 202.0, 416.0, 316.0])
    );
}

#[test]
fn session_create_carries_the_platform() {
    let (client_end, brain_end) = mem_pair();
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "windolive/0.2"}));
    let mut c = Client::new(
        ClientConfig::new("windolive-windows/0.1"),
        client_end,
        fakes::backends(None).0,
    );
    c.start(Duration::from_secs(1)).unwrap();
    assert_eq!(brain.expect("session.create")["platform"], json!("windows"));
    let (_, mut brain2) = {
        let (client_end, brain_end) = mem_pair();
        let mut b = Brain(brain_end);
        b.say("session.created", json!({"session": "s_2", "brain": "windolive/0.2"}));
        let mut c = Client::new(
            ClientConfig::new("windolive-test/0.1"),
            client_end,
            fakes::backends(None).0,
        );
        c.start(Duration::from_secs(1)).unwrap();
        (c, b)
    };
    assert_eq!(
        brain2.expect("session.create").get("platform"),
        None,
        "absent means macos"
    );
}

fn drive_session() -> (Client<MemTransport>, Brain, FakeHandles) {
    let (client_end, brain_end) = mem_pair();
    let (backends, handles) = fakes::backends(None);
    let mut cfg = ClientConfig::new("windolive-test/0.1");
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "windolive/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    brain.expect("session.create");
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    (c, brain, handles)
}

fn cmd(id: &str, line: &str) -> Value {
    json!({"cmd_id": id, "line": line, "frame_seq": 1, "mode": "drive"})
}

/// A monitor that hands out one batch of user events per poll, in order.
fn monitor(polls: Vec<Vec<UserEvent>>) -> Box<dyn FnMut() -> Vec<UserEvent>> {
    let mut polls = polls.into_iter();
    Box::new(move || polls.next().unwrap_or_default())
}

const CLICK: UserEvent = UserEvent {
    kind: UserEventKind::MouseDown,
    tag: 0,
    t: 1.0,
};

fn esc(t: f64) -> UserEvent {
    UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t,
    }
}

#[test]
fn escape_twice_releases_what_the_agent_holds() {
    let (mut c, mut brain, h) = drive_session();
    let r = command(
        &mut brain,
        &mut c,
        json!([cmd("c1", "hold control"), cmd("c2", "hold mouse")]),
    );
    assert!(r.iter().all(|r| r["ok"] == json!(true)), "{r:?}");
    assert_eq!(h.held.borrow().names(), ["control", "mouse_left"]);
    c.on_user_event(esc(1.0)).unwrap();
    // The first Esc while the agent holds keys is already a takeover: it lets go.
    let first = brain.expect("computer.input.nack");
    assert_eq!(first["scope"], json!("user-input"));
    assert_eq!(first["released"], json!(["control", "mouse_left"]));
    assert_eq!(c.on_user_event(esc(1.3)).unwrap(), Decision::KillAll);
    assert_eq!(brain.expect("computer.input.nack")["scope"], json!("escape"));
    assert!(h.held.borrow().is_empty());
    let posted = h.posted.borrow();
    let tail: Vec<String> = posted.iter().rev().take(2).map(|(_, e)| e.to_string()).collect();
    assert_eq!(
        tail,
        ["key_up control", "mouse_up left"],
        "button up, then the key, actually posted"
    );
}

#[test]
fn a_stop_mid_drag_lets_go_where_the_button_went_down() {
    // Esc twice, a takeover or exit while the agent drags: letting go over
    // whatever the pointer was dragged onto would fire it.
    let lines = ["move 10 72", "hold mouse", "move 640 360"];
    for stop in ["esc", "exit"] {
        let (mut c, mut brain, h) = drive_session();
        let batch: Vec<Value> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| cmd(&format!("c{i}"), l))
            .collect();
        let r = command(&mut brain, &mut c, json!(batch));
        assert!(r.iter().all(|r| r["ok"] == json!(true)), "{r:?}");
        let down = h.posted.borrow()[0].1.to_string(); // the move before the button went down
        if stop == "esc" {
            c.on_user_event(esc(1.0)).unwrap();
        } else {
            drop(c);
        }
        let posted = h.posted.borrow();
        let tail: Vec<String> = posted.iter().rev().take(2).rev().map(|(_, e)| e.to_string()).collect();
        assert_eq!(tail, [down.as_str(), "mouse_up left"], "{stop}");
        assert!(h.held.borrow().is_empty());
    }
    // The brain's own `release all` ends the drag where the pointer is.
    let (mut c, mut brain, h) = drive_session();
    let mut batch: Vec<Value> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| cmd(&format!("c{i}"), l))
        .collect();
    batch.push(cmd("c9", "release all"));
    command(&mut brain, &mut c, json!(batch));
    let posted: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    assert_eq!(posted.len(), 4, "{posted:?}"); // no move back
    assert_eq!(posted[3], "mouse_up left");
}

#[test]
fn takeover_fires_while_a_batch_runs_and_the_rest_never_runs() {
    let (mut c, mut brain, h) = drive_session();
    // Nothing before c1; the user clicks before c2.
    c.set_user_monitor(monitor(vec![vec![], vec![CLICK]]));
    brain.say(
        "computer.commands",
        json!({"cmds": [cmd("c1", "hold shift"), cmd("c2", "press a"), cmd("c3", "press b")]}),
    );
    c.pump(T).unwrap();
    let nack = brain.expect("computer.input.nack");
    assert_eq!(
        nack,
        json!({"scope": "user-input", "cmd_ids": ["c2", "c3"], "released": ["shift"]})
    );
    let results = brain.expect("computer.command.results")["results"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(results[0]["ok"], json!(true));
    for r in &results[1..] {
        assert_eq!(
            r["error"],
            json!("bad_command: interrupted by the user (a mouse button)")
        );
    }
    let keys: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    assert_eq!(
        keys,
        ["key_down shift", "key_up shift"],
        "c2 and c3 never posted, shift let go"
    );
}

#[test]
fn using_the_mouse_during_a_wait_is_no_takeover() {
    let (mut c, mut brain, _h) = drive_session();
    c.set_user_monitor(monitor(vec![vec![CLICK], vec![], vec![CLICK], vec![], vec![CLICK]]));
    brain.say("computer.commands", json!({"cmds": [cmd("c1", "wait 40")]}));
    for _ in 0..200 {
        c.pump(T).unwrap();
        if !c.results.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let r = brain.expect("computer.command.results")["results"].clone();
    assert_eq!(r[0]["ok"], json!(true), "{r:?}");
    // A step behind the wait is the agent's: the person comes first.
    c.set_user_monitor(monitor(vec![vec![CLICK]]));
    brain.say(
        "computer.commands",
        json!({"cmds": [cmd("c2", "wait 40"), cmd("c3", "press a")]}),
    );
    c.pump(T).unwrap();
    assert_eq!(brain.expect("computer.input.nack")["cmd_ids"], json!(["c2", "c3"]));
}

#[test]
fn escape_twice_mid_batch_stops_before_the_next_command_in_any_mode() {
    // Background: takeover is off, Esc twice still stops the batch at once.
    let (mut c, mut brain, h) = session(Mode::Background, true);
    c.capture_once().unwrap();
    while !brain.idle() {}
    c.set_user_monitor(monitor(vec![vec![], vec![esc(1.0), esc(1.2)]]));
    let bg = |id: &str, n: u32| json!({"cmd_id": id, "line": format!("click {n} {n}"), "frame_seq": 1, "mode": "background"});
    brain.say(
        "computer.commands",
        json!({"cmds": [bg("c1", 10), bg("c2", 20), bg("c3", 30)]}),
    );
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("computer.input.nack"),
        json!({"scope": "escape", "cmd_ids": ["c2", "c3"], "released": []})
    );
    let results = brain.expect("computer.command.results")["results"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(
        results.iter().map(|r| r["ok"].as_bool().unwrap()).collect::<Vec<_>>(),
        [true, false, false]
    );
    assert!(c.stopped());
    assert_eq!(h.posted.borrow().len(), 3, "only c1's move, down and up");
    // Every later batch is refused.
    let r = command(&mut brain, &mut c, json!([bg("c4", 40)]));
    assert_eq!(r[0]["error"], json!("bad_command: stopped by the user"));
    assert_eq!(h.posted.borrow().len(), 3);
}

#[test]
fn a_level_set_beside_a_job_leaves_the_key_the_job_holds() {
    // The brain sets the volume beside a running job, under an id of its
    // own ("q_…"). The job's held key stays down and nothing is typed.
    let (mut c, mut brain, h) = drive_session();
    command(&mut brain, &mut c, json!([cmd("c1", "hold control")]));
    let before = h.posted.borrow().len();
    let r = command(
        &mut brain,
        &mut c,
        json!([cmd("q_000000000001", "window volume \"30\"")]),
    );
    assert_eq!(r[0]["cmd_id"], json!("q_000000000001"));
    assert!(!h.held.borrow().is_empty(), "the job still holds its key");
    assert_eq!(h.posted.borrow().len(), before, "a level is not typed or clicked");
}

#[test]
fn the_runner_loop_sees_takeover_while_the_agent_holds_a_key() {
    // Between brain messages nothing is in flight; a held key still makes the agent busy.
    let (mut c, mut brain, h) = drive_session();
    command(&mut brain, &mut c, json!([cmd("c1", "hold control")]));
    c.set_user_monitor(monitor(vec![vec![CLICK]]));
    assert_eq!(c.poll_user().unwrap(), Decision::Interrupt);
    assert_eq!(brain.expect("computer.input.nack")["released"], json!(["control"]));
    assert!(h.held.borrow().is_empty());
    // Nothing held, nothing in flight: a click is the user's own business.
    c.set_user_monitor(monitor(vec![vec![CLICK]]));
    assert_eq!(c.poll_user().unwrap(), Decision::Ignore);
}

#[test]
fn background_mode_never_takes_over_but_esc_twice_still_stops() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    c.capture_once().unwrap();
    while !brain.idle() {}
    c.set_user_monitor(monitor(vec![vec![], vec![CLICK], vec![CLICK]]));
    let bg = |id: &str, line: &str| json!({"cmd_id": id, "line": line, "frame_seq": 1, "mode": "background"});
    let r = command(
        &mut brain,
        &mut c,
        json!([bg("c1", "click 10 10"), bg("c2", "click 20 20")]),
    );
    assert!(
        r.iter().all(|r| r["ok"] == json!(true)),
        "the user keeps working elsewhere: {r:?}"
    );
    assert_eq!(h.posted.borrow().len(), 6);
    c.set_user_monitor(monitor(vec![vec![esc(2.0), esc(2.2)]]));
    assert_eq!(c.poll_user().unwrap(), Decision::KillAll);
    assert!(c.stopped());
}

#[test]
fn a_failed_post_releases_and_so_do_release_all_and_exit() {
    let (mut c, mut brain, h) = drive_session();
    // Windows cuts the post short after the first event of `press control+c`.
    *h.fail_after.borrow_mut() = Some(1);
    let r = command(&mut brain, &mut c, json!([cmd("c1", "press control+c")]));
    assert_eq!(r[0]["ok"], json!(false));
    assert!(h.held.borrow().is_empty(), "control was let go");
    assert!(
        h.released.borrow().contains(&vec!["control".to_string()]),
        "{:?}",
        h.released.borrow()
    );
    assert_eq!(h.posted.borrow().last().unwrap().1.to_string(), "key_up control");
    // `release all` lets go of everything.
    command(&mut brain, &mut c, json!([cmd("c2", "hold shift")]));
    let r = command(&mut brain, &mut c, json!([cmd("c3", "release all")]));
    assert_eq!(r[0]["observed"]["released"], json!(["shift"]));
    // Exit (or an error unwinding the client) lets go too.
    command(&mut brain, &mut c, json!([cmd("c4", "hold option")]));
    drop(c);
    assert_eq!(h.released.borrow().last().unwrap(), &vec!["option".to_string()]);
    assert!(h.held.borrow().is_empty());
}

#[test]
fn window_lines_change_windows_only_with_real_control() {
    let window = |line: &str, id: &str, mode: &str| json!([{"cmd_id": id, "line": line, "frame_seq": 1, "mode": mode}]);
    let (mut c, mut brain, _) = session(Mode::DryRun, false);
    let r = command(
        &mut brain,
        &mut c,
        window("window minimize \"Downloads\"", "c1", "dry-run"),
    );
    assert_eq!(
        r[0]["observed"],
        json!({"via": "dry-run", "planned": ["window minimize"]})
    );
    let (mut c, mut brain, h) = session(Mode::Background, true);
    let r = command(
        &mut brain,
        &mut c,
        window("window close \"Notepad\"", "c1", "background"),
    );
    assert_eq!(r[0]["error"], json!("off_target_app"));
    let r = command(
        &mut brain,
        &mut c,
        window("window close \"fixtureapp\"", "c2", "background"),
    );
    assert!(r[0]["error"].as_str().unwrap().contains("real control"), "{}", r[0]);
    assert!(h.opened.borrow().is_empty() && h.posted.borrow().is_empty());
}

/// Every result carries what the device is doing after the line, worked or
/// not: the brain knows a recording runs without anyone telling it.
#[test]
fn every_result_says_whether_the_screen_is_being_recorded() {
    let (mut c, mut brain, h) = session(Mode::Drive, false);
    c.cfg.drive_consent = true;
    let line = |id: &str, line: &str| json!([{"cmd_id": id, "line": line, "frame_seq": 1, "mode": "drive"}]);
    // A backend that cannot tell says nothing: the state is unknown.
    let r = command(&mut brain, &mut c, line("c0", "window front \"Notepad\""));
    assert!(r[0].get("device").is_none(), "{}", r[0]);
    *h.recording.borrow_mut() = Some(false);
    let r = command(&mut brain, &mut c, line("c1", "window front \"Notepad\""));
    assert_eq!(r[0]["device"], json!({"recording": false}));
    let r = command(&mut brain, &mut c, line("c2", "window record_start"));
    assert_eq!(
        (&r[0]["ok"], &r[0]["device"]),
        (&json!(true), &json!({"recording": true}))
    );
    // A line about something else, and one that fails, still say it.
    let r = command(&mut brain, &mut c, line("c3", "window front \"Notepad\""));
    assert_eq!(r[0]["device"], json!({"recording": true}));
    let r = command(&mut brain, &mut c, line("c4", "click 1"));
    assert_eq!(
        (&r[0]["ok"], &r[0]["device"]),
        (&json!(false), &json!({"recording": true})),
        "{}",
        r[0]
    );
    let r = command(&mut brain, &mut c, line("c5", "window record_stop"));
    assert_eq!(r[0]["device"], json!({"recording": false}));
    let r = command(&mut brain, &mut c, line("c6", "window record_stop"));
    assert_eq!(
        (&r[0]["ok"], &r[0]["device"]),
        (&json!(false), &json!({"recording": false})),
        "{}",
        r[0]
    );
}

/// The pointer shows the person where things happen only while it is the
/// agent's: with a target app, or in Background mode, it stays theirs.
#[test]
fn only_full_screen_with_real_control_may_move_the_pointer_to_show_a_step() {
    let open = json!([{"cmd_id": "c1", "line": "open \"fixtureapp\"", "frame_seq": 1, "mode": "background"}]);
    let (mut c, mut brain, h) = session(Mode::Background, true);
    *h.may_point.borrow_mut() = true;
    command(&mut brain, &mut c, open);
    assert_eq!(h.opened.borrow().len(), 1);
    assert!(!*h.may_point.borrow());
    let (mut c, mut brain, h) = session(Mode::Drive, false);
    c.cfg.drive_consent = true;
    let line = json!([{"cmd_id": "c1", "line": "window front \"Notepad\"", "frame_seq": 1, "mode": "drive"}]);
    let r = command(&mut brain, &mut c, line);
    assert_eq!(r[0]["observed"]["via"], json!("window"), "{}", r[0]);
    assert!(*h.may_point.borrow());
}

/// What a backend keeps for the lines that come with an `open` (a window
/// still to come, on Windows) ends with those lines: it is told once, after
/// the last of them, and not between them.
#[test]
fn the_backend_is_told_when_the_commands_sent_together_are_over() {
    let (mut c, mut brain, h) = session(Mode::Drive, false);
    c.cfg.drive_consent = true;
    let batch = json!([
        {"cmd_id": "c1", "line": "open \"fixtureapp\"", "frame_seq": 1, "mode": "drive"},
        {"cmd_id": "c2", "line": "press control+n", "frame_seq": 1, "mode": "drive"},
    ]);
    let r = command(&mut brain, &mut c, batch);
    assert_eq!(r.len(), 2, "{r:?}");
    assert_eq!(*h.batches.borrow(), [1]);
}

#[test]
fn open_is_planned_in_dry_run_and_never_leaves_the_target() {
    let open = |name: &str, mode: &str| {
        // Each command its own id, as the brain numbers them.
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let id = format!("c{}", N.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
        json!([{"cmd_id": id, "line": format!("open \"{name}\""), "frame_seq": 1, "mode": mode}])
    };
    let (mut c, mut brain, _) = session(Mode::DryRun, false);
    let r = command(&mut brain, &mut c, open("Notepad", "dry-run"));
    assert_eq!(r[0]["observed"], json!({"via": "dry-run", "planned": ["open"]}));
    let (mut c, mut brain, h) = session(Mode::Background, true);
    let r = command(&mut brain, &mut c, open("Notepad", "background"));
    assert_eq!(r[0]["error"], json!("off_target_app"));
    let r = command(&mut brain, &mut c, open("fixtureapp.exe", "background"));
    assert_eq!(r[0]["observed"]["via"], json!("open"), "{}", r[0]);
    assert_eq!(*h.opened.borrow(), vec!["fixtureapp.exe".to_string()]);
    assert!(h.posted.borrow().is_empty(), "no input events");
}

#[test]
fn client_state_never_names_another_app() {
    let (mut c, mut brain, _) = session(Mode::DryRun, true);
    let other = TargetBinding { pid: 7, start_time: 7 };
    c.send_state(vec![], Point { x: 1.0, y: 2.0 }, Some(other)).unwrap();
    assert_eq!(brain.expect("client.state")["frontmost_app"], Value::Null);
    c.send_state(vec![], Point { x: 1.0, y: 2.0 }, Some(APP)).unwrap();
    assert_eq!(brain.expect("client.state")["frontmost_app"], json!("FixtureApp"));
}

#[test]
fn a_wait_holds_back_later_commands_and_the_session_stays_responsive() {
    let (mut c, mut brain, _) = session(Mode::DryRun, false);
    let ids = |v: Value| -> Vec<Value> {
        let results = v["results"].as_array().unwrap();
        results.iter().map(|r| r["cmd_id"].clone()).collect()
    };
    let start = Instant::now();
    let line = |id: &str, line: &str| json!({"cmd_id": id, "line": line});
    brain.say(
        "computer.commands",
        json!({"cmds": [line("c1", "say \"a\""), line("c2", "wait 150"), line("c3", "say \"b\"")]}),
    );
    c.pump(T).unwrap();
    assert_eq!(ids(brain.expect("computer.command.results")), ["c1"]);
    // Frames, queries and more commands are handled while it waits.
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    brain.expect("media.frame.meta");
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    brain.expect("ax.result");
    brain.say("computer.commands", json!({"cmds": [line("c4", "say \"c\"")]}));
    c.pump(T).unwrap();
    assert!(brain.idle(), "c4 keeps its place in the queue");
    while c.results.len() < 4 {
        c.pump(Duration::from_secs(5)).unwrap(); // returns when the wait is over, not after 5 s
    }
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(150) && took < Duration::from_secs(3),
        "{took:?}"
    );
    assert_eq!(ids(brain.expect("computer.command.results")), ["c2", "c3", "c4"]);
}

#[test]
fn stop_cuts_a_wait_short_and_drops_what_follows() {
    let batch = json!({"cmds": [cmd("c1", "hold shift"), cmd("c2", "wait 60"), cmd("c3", "press a")]});
    let (mut c, mut brain, h) = drive_session();
    brain.say("computer.commands", batch.clone());
    c.pump(T).unwrap();
    brain.expect("computer.command.results");
    assert_eq!(c.on_user_event(CLICK).unwrap(), Decision::Interrupt);
    assert_eq!(
        brain.expect("computer.input.nack"),
        json!({"scope": "user-input", "cmd_ids": ["c2", "c3"], "released": ["shift"]})
    );
    let refused = brain.expect("computer.command.results")["results"].clone();
    assert_eq!(
        refused[1]["error"],
        json!("bad_command: interrupted by the user (a mouse button)")
    );

    // The brain ends the task: nothing is sent back, and Shift comes up.
    // (Its next commands carry new ids, as every command does.)
    let batch = json!({"cmds": [cmd("c4", "hold shift"), cmd("c5", "wait 60"), cmd("c6", "press a")]});
    brain.say("computer.commands", batch);
    c.pump(T).unwrap();
    brain.expect("computer.command.results");
    brain.say("computer.label.updated", json!({"label": "Paused"}));
    std::thread::sleep(Duration::from_millis(80)); // the wait is over too, but the task ended first
    c.pump(T).unwrap();
    c.pump(Duration::ZERO).unwrap();
    assert!(brain.idle());
    let posted: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    let once = ["key_down shift", "key_up shift"];
    assert_eq!(posted, [once, once].concat(), "never `press a`");
}

/// Accept a move between refusals. Leave input classification to the session.
struct OffTargetInput {
    inner: Box<dyn Input>,
    error: &'static str,
}

impl Input for OffTargetInput {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        if matches!(events, [PlannedEvent::MouseMove { .. }]) {
            self.inner.post(events, mode, target)
        } else {
            Err(self.error.into())
        }
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.inner.release_all()
    }
}

fn off_target_session(client: &str, mode: Mode, error: &'static str) -> (Client<MemTransport>, Brain, FakeHandles) {
    let (client_end, brain_end) = mem_pair();
    let (mut backends, h) = fakes::backends(Some(APP));
    backends.input = Box::new(OffTargetInput {
        inner: backends.input,
        error,
    });
    let mut cfg = ClientConfig::new(client);
    cfg.mode = mode;
    cfg.drive_consent = mode == Mode::Drive;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: APP,
        name: "FixtureApp".into(),
    };
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "windolive/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(T).unwrap();
    brain.expect("session.create");
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    (c, brain, h)
}

#[test]
fn background_off_target_window_refusals_get_distinct_local_hints() {
    let (mut c, mut brain, h) = off_target_session("windolive-windows/0.1", Mode::Background, "off_target_window");
    let bg = |id: &str, line: &str| json!({"cmd_id": id, "line": line, "frame_seq": 1, "mode": "background"});
    let r = command(
        &mut brain,
        &mut c,
        json!([
            bg("p1", "click 10 20"),
            bg("ok", "move 30 40"),
            bg("k1", r#"type "search words""#),
            bg("k2", "press return"),
            bg("p2", "scroll 20 30 0 1"),
        ]),
    );
    assert_eq!(r.len(), 5);
    for (res, id) in r.iter().zip(["p1", "ok", "k1", "k2", "p2"]) {
        assert_eq!(res["cmd_id"], id);
        assert_eq!(res["ok"], id == "ok");
        if id == "ok" {
            assert_eq!(res["observed"]["via"], "pid-events");
        } else {
            assert_eq!(res["error"], "off_target_window");
            assert!(res.get("observed").is_none());
        }
    }
    let pointer = "Background pointer input refused. Check that the requested point is inside the target window and unobstructed.";
    let keyboard = "Background keyboard/text input refused. Check that the target window is still open and the intended field is selected.";
    assert_eq!(
        c.refusal_hints().collect::<Vec<_>>(),
        [
            format!("p1: {pointer}"),
            format!("k1: {keyboard}"),
            format!("k2: {keyboard}"),
            format!("p2: {pointer}")
        ]
    );
    assert!(c.log.is_empty() && c.said.is_empty());
    assert_eq!(h.posted.borrow().len(), 1);
    assert_eq!(h.released.borrow().len(), 4);
}

#[test]
fn off_target_window_hints_stay_gated_to_exact_windows_background_post_failures() {
    let windows = "windolive-windows/0.1";
    for (client, mode, error) in [
        ("windolive-linux/0.1", Mode::Background, "off_target_window"),
        (windows, Mode::Drive, "off_target_window"),
        (
            windows,
            Mode::Background,
            "off_target_window: the target app is not in front",
        ),
        (windows, Mode::Background, "input: blocked part way (fake)"),
    ] {
        let (mut c, mut brain, _) = off_target_session(client, mode, error);
        let r = command(
            &mut brain,
            &mut c,
            json!([{"cmd_id": "c1", "line": "click 10 10", "frame_seq": 1}]),
        );
        assert_eq!(r[0]["error"], error);
        assert!(c.refusal_hints().next().is_none());
    }

    let (mut c, mut brain, _) = off_target_session(windows, Mode::Background, "off_target_window");
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "click 10 10", "frame_seq": 99},
            {"cmd_id": "c2", "line": "press #1", "frame_seq": 1, "element": {"table": "t9", "n": 1}},
        ]),
    );
    assert_eq!(r[0]["error"], "no_frame_mapping");
    assert_eq!(r[1]["error"], "stale_target");
    assert!(c.refusal_hints().next().is_none());

    c.cfg.scope = CaptureScope::FullScreen { display: 1 };
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "c3", "line": "press return", "frame_seq": 1}]),
    );
    assert_eq!(r[0]["error"], "no_target_app");
    assert!(c.refusal_hints().next().is_none());
}

#[test]
fn dry_run_ignores_the_users_mouse_and_keys_but_not_esc_twice() {
    // Dry-run injects nothing, so moving the mouse or typing while it plans
    // must not stop the task (a first Windows run stopped at "interrupted by
    // the user" this way). Esc twice still stops everything.
    let (mut c, mut brain, _h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    brain.say(
        "computer.commands",
        json!({"cmds": [cmd("c1", "click 10 10"), cmd("c2", "wait 60"), cmd("c3", "type \"hi\"")]}),
    );
    c.pump(T).unwrap();
    assert_eq!(c.on_user_event(CLICK).unwrap(), Decision::Ignore);
    assert!(!c.stopped());
}

#[test]
fn speech_goes_in_100_ms_audio_frames_then_ends() {
    let (mut c, mut brain, _h) = session(Mode::DryRun, false);
    // 250 ms: two whole frames and a half one.
    c.send_speech(&vec![1u8; 2 * 6000]).unwrap();
    let mut seqs = Vec::new();
    for _ in 0..3 {
        let d = brain.expect("media");
        assert_eq!(d["kind"], json!(2), "audio_in");
        seqs.push(d["seq"].as_u64().unwrap());
    }
    assert_eq!(seqs, [1, 2, 3]);
    brain.expect("input.audio.end");
    assert!(c.send_speech(&[0u8; 3]).is_err(), "half a sample is refused");
}

#[test]
fn the_apps_dialog_answers_confirmations_and_its_clicks_are_no_takeover() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let (mut c, mut brain, _h) = drive_session();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let log = asked.clone();
    c.set_confirmer(Box::new(move |r| {
        log.borrow_mut().push(r.summary.clone());
        true
    }));
    // The click that answered the dialog, then nothing.
    c.set_user_monitor(monitor(vec![vec![CLICK]]));
    brain.say(
        "confirm.request",
        json!({"confirm_id": "k1", "cmd_id": "c1", "summary": "press return (send)", "countdown_s": 60}),
    );
    c.pump(T).unwrap();
    assert_eq!(*asked.borrow(), ["press return (send)"]);
    assert_eq!(
        brain.expect("confirm.reply"),
        json!({"confirm_id": "k1", "approved": true})
    );
    assert_eq!(c.poll_user().unwrap(), Decision::Ignore);
    assert!(!c.stopped(), "answering the dialog did not take over the task");
}

#[test]
fn an_esc_in_the_dialog_still_counts_toward_esc_twice() {
    let (mut c, mut brain, _h) = drive_session();
    c.set_confirmer(Box::new(|_| false));
    c.set_user_monitor(monitor(vec![vec![esc(1.0)], vec![esc(1.3)]]));
    brain.say(
        "confirm.request",
        json!({"confirm_id": "k1", "summary": "delete the file", "countdown_s": 60}),
    );
    c.pump(T).unwrap();
    assert_eq!(c.poll_user().unwrap(), Decision::KillAll);
    assert!(c.stopped());
}

#[test]
fn live_mode_starts_shows_the_conversation_and_ends() {
    let (mut c, mut brain, _h) = session(Mode::Drive, false);
    c.live_start(None, true).unwrap();
    let start = brain.expect("live.start");
    assert_eq!(start["speak"], json!(true));
    assert!(!c.live);
    brain.say(
        "live.state",
        json!({"on": true, "provider": "fake", "audio_rate": 24000}),
    );
    c.pump(T).unwrap();
    assert!(c.live);
    let transcript = json!({"role": "user", "text": "افتح المفكرة", "final": true});
    brain.say("live.transcript", transcript);
    let e = c.pump(T).unwrap();
    assert!(matches!(e, Some(BrainEvent::LiveTranscript(t)) if t.done && t.text == "افتح المفكرة"));
    c.live_stop().unwrap();
    brain.expect("live.stop");
    brain.say("live.state", json!({"on": false, "provider": "fake"}));
    c.pump(T).unwrap();
    assert!(!c.live);
}

#[test]
fn an_approved_click_runs_while_the_hand_leaves_the_dialog() {
    // 0.9.6 on a real PC: Yes, the mouse moves on, "interrupted", and the
    // same question again.
    let (mut c, mut brain, h) = drive_session();
    c.set_confirmer(Box::new(|r| r.question.as_deref() == Some("أضغط زر «إرسال»؟")));
    let mv = |t| UserEvent {
        kind: UserEventKind::MouseMove,
        tag: 0,
        t,
    };
    c.set_user_monitor(monitor(vec![
        vec![CLICK],
        (0..30).map(|i| mv(f64::from(i) * 0.01)).collect(),
    ]));
    brain.say(
        "confirm.request",
        json!({"confirm_id": "k1", "summary": "click 10 10", "countdown_s": 60, "question": "أضغط زر «إرسال»؟"}),
    );
    c.pump(T).unwrap();
    assert_eq!(brain.expect("confirm.reply")["approved"], json!(true));
    let r = command(&mut brain, &mut c, json!([cmd("c1", "click 10 10")]));
    assert_eq!(r[0]["ok"], json!(true), "{r:?}");
    assert!(!h.posted.borrow().is_empty());
}

#[test]
fn full_screen_reads_the_buttons_of_the_app_in_front() {
    let (mut c, mut brain, h) = session(Mode::Drive, false);
    *h.front.borrow_mut() = Some(APP);
    h.alive.borrow_mut().insert(APP.pid, APP.start_time);
    h.tree.borrow_mut().push(button("Search", [600, 300, 80, 30], true));
    let mut secret = button("Password", [600, 400, 80, 30], true);
    secret.secure = true;
    h.tree.borrow_mut().push(secret);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    brain.expect("media.frame.meta");
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    let r = brain.expect("ax.result");
    let titles: Vec<_> = r["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["title"].clone())
        .collect();
    assert_eq!(titles, vec![json!("Search")], "a password field is never read");
    assert_eq!(*h.ax_reads.borrow(), vec![APP]);
    // Nothing in front (Windolive itself, or the desktop): nothing is read.
    *h.front.borrow_mut() = None;
    brain.say("ax.query", json!({"query_id": "q2"}));
    c.pump(T).unwrap();
    assert_eq!(brain.expect("ax.result")["elements"], json!([]));
    assert_eq!(h.ax_reads.borrow().len(), 1);
}

#[test]
fn full_screen_presses_an_element_of_the_app_in_front_by_its_number() {
    let (mut c, mut brain, h) = session(Mode::Drive, false);
    c.cfg.drive_consent = true;
    *h.front.borrow_mut() = Some(APP);
    h.alive.borrow_mut().insert(APP.pid, APP.start_time);
    let window = |title: &str, rect: [i64; 4], children: Vec<_>| {
        let mut w = button(title, rect, true);
        w.role = "window".into();
        w.children = children;
        w
    };
    // Two windows of the same app: the second is behind, its button covered.
    *h.tree.borrow_mut() = vec![
        window(
            "Front",
            [100, 100, 400, 300],
            vec![button("Sort", [200, 200, 80, 30], true)],
        ),
        window(
            "Behind",
            [100, 100, 900, 500],
            vec![
                button("Covered", [210, 260, 80, 30], true),
                button("Beside", [700, 200, 80, 30], true),
            ],
        ),
    ];
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let seq = brain.expect("media.frame.meta")["seq"].clone();
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    let r = brain.expect("ax.result");
    let titles: Vec<_> = r["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["title"].clone())
        .collect();
    assert_eq!(titles, [json!("Sort"), json!("Beside")]);
    let press = |id: &str| json!([{"cmd_id": id, "line": "press #1", "frame_seq": seq, "element": {"table": r["table"], "n": 1}}]);
    let done = command(&mut brain, &mut c, press("c1"));
    assert_eq!(done[0]["ok"], json!(true), "{done:?}");
    assert_eq!(h.acted.borrow().len(), 1);
    assert_eq!(h.acted.borrow()[0].0, "Sort");
    // Another app came to the front: the number means nothing any more.
    *h.front.borrow_mut() = Some(TargetBinding {
        pid: APP.pid + 1,
        ..APP
    });
    let done = command(&mut brain, &mut c, press("c2"));
    assert_eq!(done[0]["error"], "stale_target");
    // Same app, the button is gone.
    *h.front.borrow_mut() = Some(APP);
    h.tree.borrow_mut()[0].children.clear();
    let done = command(&mut brain, &mut c, press("c3"));
    assert_eq!(done[0]["error"], "stale_target");
    assert_eq!(h.acted.borrow().len(), 1);
}

#[test]
fn a_command_id_runs_at_most_once() {
    let (mut c, mut brain, h) = drive_session();
    let r = command(&mut brain, &mut c, json!([cmd("c1", "click 10 10")]));
    assert_eq!(r[0]["ok"], json!(true));
    let posted = h.posted.borrow().len();
    // The same id again (a resend or a replayed message): refused, nothing posted.
    let r = command(&mut brain, &mut c, json!([cmd("c1", "click 10 10")]));
    assert_eq!(r[0]["cmd_id"], json!("c1"));
    assert_eq!(r[0]["ok"], json!(false));
    assert!(r[0]["error"].as_str().unwrap().starts_with("bad_command"), "{r:?}");
    assert_eq!(h.posted.borrow().len(), posted, "the click did not run twice");
    // Twice in one batch: the first runs, the second does not.
    let r = command(
        &mut brain,
        &mut c,
        json!([
            cmd("c2", "type \"a\""),
            cmd("c2", "type \"a\""),
            cmd("c3", "press return")
        ]),
    );
    let by_ok: Vec<(Value, Value)> = r.iter().map(|x| (x["cmd_id"].clone(), x["ok"].clone())).collect();
    assert!(by_ok.contains(&(json!("c2"), json!(true))), "{r:?}");
    assert!(by_ok.contains(&(json!("c2"), json!(false))), "{r:?}");
    assert!(by_ok.contains(&(json!("c3"), json!(true))), "{r:?}");
    let typed = h
        .posted
        .borrow()
        .iter()
        .filter(|(_, e)| e.to_string().starts_with("unicode"))
        .count();
    assert_eq!(typed, 1, "\"a\" was typed once");
}

#[test]
fn marks_are_drawn_for_the_person_and_go_when_something_is_done() {
    let (mut c, mut brain, h) = session(Mode::Drive, false);
    c.cfg.drive_consent = true;
    *h.front.borrow_mut() = Some(APP);
    h.alive.borrow_mut().insert(APP.pid, APP.start_time);
    let mut words = button("Total", [700, 300, 80, 30], true);
    words.role = "text".into();
    *h.tree.borrow_mut() = vec![
        button("Search", [600, 300, 80, 30], true),
        button("Greyed", [600, 400, 80, 30], false),
        words,
    ];
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let seq = brain.expect("media.frame.meta")["seq"].clone();
    // The numbers: only what can be pressed now, each the element's own.
    brain.say("ax.query", json!({"query_id": "q1", "show": true}));
    c.pump(T).unwrap();
    let table = brain.expect("ax.result")["table"].clone();
    assert_eq!(
        *h.shown.borrow(),
        vec![Mark::Number {
            n: 1,
            rect: [600.0, 300.0, 80.0, 30.0]
        }]
    );
    let mut id = 0;
    let mut run = |brain: &mut _, c: &mut _, line: &str| {
        id += 1;
        command(
            brain,
            c,
            json!([{"cmd_id": format!("c{id}"), "line": line, "frame_seq": seq, "mode": "drive",
                    "element": {"table": table, "n": 1}}]),
        )[0]
        .clone()
    };
    // A drawing is added and posts nothing.
    let r = run(&mut brain, &mut c, r#"point #1 "Here""#);
    assert_eq!(r["observed"]["via"], json!("overlay"));
    run(&mut brain, &mut c, "circle 640 360 20");
    assert_eq!(h.shown.borrow().len(), 3);
    assert_eq!(
        h.shown.borrow()[1],
        Mark::Outline {
            rect: [600.0, 300.0, 80.0, 30.0],
            label: "Here".into()
        }
    );
    assert!(h.posted.borrow().is_empty());
    let r = run(&mut brain, &mut c, "circle 5000 360 20");
    assert!(r["error"].as_str().unwrap().contains("outside the frame"), "{r}");
    // Doing something takes them away, and so does `clear`.
    run(&mut brain, &mut c, "press #1");
    assert!(h.shown.borrow().is_empty());
    run(&mut brain, &mut c, "highlight 10 20 30 40");
    assert_eq!(h.shown.borrow().len(), 1);
    run(&mut brain, &mut c, "clear");
    assert!(h.shown.borrow().is_empty());
}

// ------------------------------------------------------- the brain's stop

#[test]
fn the_brains_stop_drops_what_is_held_and_is_answered() {
    let (mut c, mut brain, h) = drive_session();
    let batch = json!({"cmds": [cmd("c1", "hold shift"), cmd("c2", "wait 5000"), cmd("c3", "press a")]});
    brain.say("computer.commands", batch);
    c.pump(T).unwrap();
    brain.expect("computer.command.results"); // c1 ran; c2 waits
    brain.say("computer.stop", json!({"stop_id": 4}));
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("computer.stopped"),
        json!({"stop_id": 4, "cmd_ids": ["c2", "c3"], "released": ["shift"]})
    );
    let dropped = brain.expect("computer.command.results")["results"].clone();
    assert_eq!(dropped[0]["error"], json!("bad_command: stopped"));
    assert_eq!(dropped[1]["error"], json!("bad_command: stopped"));
    c.pump(Duration::ZERO).unwrap();
    assert!(brain.idle());
    let posted: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    assert_eq!(posted, ["key_down shift", "key_up shift"], "never `press a`");
    // With nothing held it still answers: the brain waits for this.
    brain.say("computer.stop", json!({"stop_id": 5}));
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("computer.stopped"),
        json!({"stop_id": 5, "cmd_ids": [], "released": []})
    );
}

#[test]
fn a_stop_that_arrives_behind_a_batch_comes_before_the_batchs_next_command() {
    // Both are on the wire before the client reads: the commands first.
    let (mut c, mut brain, h) = drive_session();
    brain.say(
        "computer.commands",
        json!({"cmds": [cmd("c1", "press a"), cmd("c2", "press b")]}),
    );
    brain.say("computer.stop", json!({"stop_id": 1}));
    for _ in 0..4 {
        c.pump(Duration::from_millis(20)).unwrap();
    }
    let stopped = brain.expect("computer.stopped");
    assert_eq!(stopped["cmd_ids"], json!(["c1", "c2"]), "{stopped}");
    assert!(h.posted.borrow().is_empty(), "nothing was pressed after the stop");
}

type Hook = std::rc::Rc<std::cell::RefCell<Option<Box<dyn FnMut()>>>>;

/// Sends the brain's stop when the first piece of a text has been typed.
struct StopsMidway {
    inner: Box<dyn Input>,
    after_first: Hook,
}

impl Input for StopsMidway {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        let out = self.inner.post(events, mode, target);
        if let Some(mut hook) = self.after_first.borrow_mut().take() {
            hook();
        }
        out
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.inner.release_all()
    }
}

#[test]
fn a_stop_cuts_a_long_text_while_it_is_typed() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use windolive_client_core::session::TYPE_PIECE;

    let (client_end, brain_end) = mem_pair();
    let (mut backends, h) = fakes::backends(None);
    let hook: Hook = Rc::new(RefCell::new(None));
    backends.input = Box::new(StopsMidway {
        inner: backends.input,
        after_first: hook.clone(),
    });
    let mut cfg = ClientConfig::new("windolive-test/0.1");
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    let brain = Rc::new(RefCell::new(Brain(brain_end)));
    brain
        .borrow_mut()
        .say("session.created", json!({"session": "s_1", "brain": "windolive/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    brain.borrow_mut().expect("session.create");
    assert!(c.capture_once().unwrap());
    while !brain.borrow_mut().idle() {}

    let text = "a".repeat(TYPE_PIECE * 3);
    let b = brain.clone();
    *hook.borrow_mut() = Some(Box::new(move || {
        b.borrow_mut().say("computer.stop", json!({"stop_id": 9}));
    }));
    brain.borrow_mut().say(
        "computer.commands",
        json!({"cmds": [cmd("c1", &format!("type \"{text}\"")), cmd("c2", "press return")]}),
    );
    for _ in 0..4 {
        c.pump(Duration::from_millis(20)).unwrap();
    }
    let mut brain = brain.borrow_mut();
    let cut = brain.expect("computer.command.results")["results"].clone();
    assert_eq!(cut[0]["cmd_id"], json!("c1"));
    assert_eq!(cut[0]["error"], json!("bad_command: stopped"), "{cut}");
    let stopped = brain.expect("computer.stopped");
    assert_eq!(stopped["cmd_ids"], json!(["c1", "c2"]), "{stopped}");
    let typed: usize = h
        .posted
        .borrow()
        .iter()
        .filter(|(_, e)| e.to_string().starts_with("unicode"))
        .count();
    let all: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    assert!(
        !all.iter().any(|e| e.contains("return")),
        "Enter never pressed: {all:?}"
    );
    assert_eq!(typed, 1, "only the first piece went out: {all:?}");
}

/// A program that takes one piece of a text and is slow about it.
struct Slow {
    inner: Box<dyn Input>,
}

impl Input for Slow {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        std::thread::sleep(Duration::from_millis(30));
        self.inner.post(events, mode, target)
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.inner.release_all()
    }
}

/// 0.9.19: Word took 31 s for one line; the brain had called it failed at 30.
#[test]
fn a_line_a_slow_program_holds_up_ends_by_itself_and_says_so() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use windolive_client_core::session::{TYPE_MOST, TYPE_PIECE};

    assert!(TYPE_MOST < Duration::from_secs(30), "the brain's wait for a line");
    let (client_end, brain_end) = mem_pair();
    let (mut backends, h) = fakes::backends(None);
    backends.input = Box::new(Slow { inner: backends.input });
    let mut cfg = ClientConfig::new("windolive-test/0.1");
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    cfg.type_most = Duration::from_millis(50);
    let brain = Rc::new(RefCell::new(Brain(brain_end)));
    brain
        .borrow_mut()
        .say("session.created", json!({"session": "s_1", "brain": "windolive/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    brain.borrow_mut().expect("session.create");
    assert!(c.capture_once().unwrap());
    while !brain.borrow_mut().idle() {}
    let text = "a".repeat(TYPE_PIECE * 6);
    brain.borrow_mut().say(
        "computer.commands",
        json!({"cmds": [cmd("c1", &format!("type \"{text}\""))]}),
    );
    for _ in 0..4 {
        c.pump(Duration::from_millis(20)).unwrap();
    }
    let ran = brain.borrow_mut().expect("computer.command.results")["results"].clone();
    let error = ran[0]["error"].as_str().unwrap_or_default();
    assert!(error.starts_with("type_app_busy"), "{ran}");
    let pieces = h
        .posted
        .borrow()
        .iter()
        .filter(|(_, e)| e.to_string().starts_with("unicode"))
        .count();
    assert!((1..6).contains(&pieces), "{pieces} pieces");
}

// ---------------------------------------------- the open windows, for the planner

#[test]
fn the_open_windows_are_told_in_full_screen_and_never_with_a_target_app() {
    let windows = vec![
        ("Notepad".to_string(), "notes.txt".to_string(), false),
        ("Chrome".to_string(), "Bank - Incognito".to_string(), false),
        ("Word".to_string(), "Report".to_string(), true),
    ];
    let (mut c, mut brain, h) = session(Mode::Drive, false);
    *h.open.borrow_mut() = windows.clone();
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    let r = brain.expect("ax.result");
    assert_eq!(
        r["open"],
        json!([{"app": "Notepad", "title": "notes.txt"}, {"app": "Word", "title": "Report", "minimized": true}]),
        "the private window is not named"
    );

    // Bound to one app: no other app is ever named.
    let (mut c, mut brain, h) = session(Mode::Background, true);
    *h.open.borrow_mut() = windows;
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    brain.say("ax.query", json!({"query_id": "q2"}));
    c.pump(T).unwrap();
    let r = brain.expect("ax.result");
    assert!(r.get("open").is_none(), "{r}");
}
