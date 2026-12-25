//! The client against the real Python brain with the scripted fake model
//! (`fake:demo`), over a loopback WebSocket. Fake OS backends: nothing on
//! this machine is captured or touched.
//!
//! Runs when WINDOLIVE_PYTHON points at a Python with the brain installed
//! (`make test-clients` sets it); skipped otherwise.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windolive_client_core::fakes;
use windolive_client_core::privacy::{AxNode, CaptureScope, TargetBinding};
use windolive_client_core::protocol::{BrainEvent, Mode};
use windolive_client_core::safety::ConfirmPolicy;
use windolive_client_core::transport::WsTransport;
use windolive_client_core::{Client, ClientConfig};

const APP: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};

struct FakeBrain {
    child: Child,
    url: String,
}

impl Drop for FakeBrain {
    fn drop(&mut self) {
        drop(self.child.stdin.take()); // the script exits when stdin closes
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn repo() -> PathBuf {
    // No canonicalize: on Windows it yields a \\?\ path some tools reject.
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn brain() -> Option<FakeBrain> {
    brain_with_token(None)
}

/// The fake brain, started with `token` as its owner token (as a launcher does).
fn brain_with_token(token: Option<&str>) -> Option<FakeBrain> {
    let Ok(python) = std::env::var("WINDOLIVE_PYTHON") else {
        eprintln!("skipped: set WINDOLIVE_PYTHON to a Python with the brain installed");
        return None;
    };
    let root = repo();
    let data = root.join(".scratch/fake-brain");
    std::fs::create_dir_all(&data).unwrap();
    let mut child = Command::new(python)
        .arg(root.join("clients/scripts/fake_brain.py"))
        .arg("--data-dir")
        .arg(&data)
        .current_dir(&root)
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("GEMINI_API_KEY")
        .env_remove("OPENROUTER_API_KEY")
        // Only the token given here: never one from the test's environment.
        .env_remove("WINDOLIVE_OWNER_TOKEN")
        .envs(token.map(|t| ("WINDOLIVE_OWNER_TOKEN", t)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start the fake brain");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line
        .trim()
        .strip_prefix("PORT ")
        .unwrap_or_else(|| panic!("fake brain said {line:?}"));
    Some(FakeBrain {
        child,
        url: format!("ws://127.0.0.1:{port}/v1/session"),
    })
}

fn run_demo(c: &mut Client<WsTransport>) {
    c.capture_once().unwrap();
    c.send_text("show me a dry run").unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut last = Instant::now();
    while Instant::now() < deadline {
        if let Some(BrainEvent::TaskUpdated(t)) = c.pump(Duration::from_millis(100)).unwrap()
            && t.state == "done"
        {
            return;
        }
        if last.elapsed() > Duration::from_millis(500) {
            c.capture_once().unwrap();
            last = Instant::now();
        }
    }
    panic!("task did not finish: results {:?} log {:?}", c.results, c.log);
}

#[test]
fn dry_run_demo_with_the_real_brain_posts_nothing() {
    let Some(b) = brain() else { return };
    let (backends, h) = fakes::backends(None);
    let t = WsTransport::connect(&b.url, Duration::from_secs(5)).unwrap();
    let mut c = Client::new(ClientConfig::new("windolive-test/0.1"), t, backends);
    let created = c.start(Duration::from_secs(5)).unwrap();
    assert_eq!(created.brain, "windolive/0.2");
    run_demo(&mut c);
    let lines: Vec<&str> = c.results.iter().map(|r| r.cmd_id.as_str()).collect();
    assert!(c.results.len() >= 4, "{lines:?}");
    assert!(c.results.iter().all(|r| r.ok), "{:?}", c.results);
    let click = c.results.iter().find(|r| {
        r.observed
            .as_ref()
            .is_some_and(|o| o["planned"].to_string().contains("mouse_down"))
    });
    assert!(click.is_some(), "the demo click was planned: {:?}", c.results);
    assert!(c.said.iter().any(|s| s.contains("dry run")), "{:?}", c.said);
    assert!(h.posted.borrow().is_empty(), "dry-run posts nothing");
}

#[test]
fn runner_distinguishes_a_connection_check_from_an_unfinished_request() {
    use windolive_client_core::runner::{Args, parse_args, run};

    let Some(b) = brain() else { return };
    let mut args = parse_args(&["--fake".into(), "--brain".into(), b.url.clone()]).unwrap();
    let request = |args: &Args| run("windolive-test/0.1", args, fakes::backends(None).0);
    args.seconds = 0;
    assert!(request(&args).is_ok());
    args.text = Some("show me a dry run".into());
    assert_eq!(request(&args).unwrap_err(), "timed out before the task ended");

    // A typed click has no pointer. The brain stops this instant task before it can act.
    args.text = Some("click".into());
    args.seconds = 5;
    assert_eq!(request(&args).unwrap_err(), "task stopped");
}

#[test]
fn a_bare_run_says_it_was_a_connection_check() {
    // No --text used to print only the session line and exit 0 (#793).
    let Some(b) = brain() else { return };
    let args: Vec<String> = ["--fake", "--brain", &b.url].iter().map(|s| s.to_string()).collect();
    let a = windolive_client_core::runner::parse_args(&args).unwrap();
    let out = windolive_client_core::runner::run("windolive-test/0.1", &a, fakes::backends(None).0).unwrap();
    assert!(
        out.iter().any(|l| l == windolive_client_core::runner::NO_SCREEN_SENT),
        "{out:?}"
    );
    // No request, no frame: nothing was captured.
    assert!(
        !out.iter().any(|l| l.starts_with("capture") || l.contains("frame")),
        "{out:?}"
    );
}

#[test]
fn a_refused_first_capture_leaves_a_line() {
    // Private mode with no window of the bound app: the run used to exit 0
    // and say nothing (#793).
    let Some(b) = brain() else { return };
    let args: Vec<String> = [
        "--fake",
        "--brain",
        &b.url,
        "--private",
        "FakeApp",
        "--text",
        "hi",
        "--seconds",
        "2",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let a = windolive_client_core::runner::parse_args(&args).unwrap();
    // backends(None): the bound app has no window, so the plan refuses.
    // The task itself may time out; its lines are printed either way.
    let mut out = Vec::new();
    let _ = windolive_client_core::runner::run_with_output(
        "windolive-test/0.1",
        &a,
        fakes::backends(None).0,
        windolive_client_core::runner::RunHooks::fake(),
        |l| out.push(l),
    );
    assert!(out.iter().any(|l| l == "first capture sent no frame"), "{out:?}");
    assert!(out.iter().any(|l| l == "capture: no frame: NoTargetWindow"), "{out:?}");
}

#[test]
fn runner_takes_the_largest_seconds_without_overflowing() {
    // --seconds is a budget, not a deadline added to Instant::now().
    let Some(b) = brain() else { return };
    let args: Vec<String> = ["--fake", "--brain", &b.url, "--text", "show me a dry run"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut a = windolive_client_core::runner::parse_args(&args).unwrap();
    a.seconds = u64::MAX;
    let out = windolive_client_core::runner::run("windolive-test/0.1", &a, fakes::backends(None).0).unwrap();
    assert!(out.iter().any(|l| l.starts_with("say: ")), "{out:?}");
}

#[test]
fn the_binaries_runner_finishes_the_demo() {
    let Some(b) = brain() else { return };
    let args: Vec<String> = [
        "--fake",
        "--brain",
        &b.url,
        "--text",
        "show me a dry run",
        "--seconds",
        "20",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let a = windolive_client_core::runner::parse_args(&args).unwrap();
    let out = windolive_client_core::runner::run("windolive-test/0.1", &a, fakes::backends(None).0).unwrap();
    assert!(out[0].starts_with("session s_"), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("say: ")), "{out:?}");
    assert!(
        !out.iter().any(|l| l.contains("ok=false") || l.contains("timed out")),
        "{out:?}"
    );
}

#[test]
fn the_runner_stops_on_escape_twice_from_the_monitor() {
    let Some(b) = brain() else { return };
    let args: Vec<String> = [
        "--fake",
        "--brain",
        &b.url,
        "--text",
        "show me a dry run",
        "--seconds",
        "20",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let a = windolive_client_core::runner::parse_args(&args).unwrap();
    // The user presses Esc twice on the monitor's second poll.
    let mut polls = 0;
    let esc = |t| windolive_client_core::safety::UserEvent {
        kind: windolive_client_core::safety::UserEventKind::KeyDown { escape: true },
        tag: 0,
        t,
    };
    let hooks = windolive_client_core::runner::RunHooks {
        user_events: Box::new(move || {
            polls += 1;
            if polls == 2 { vec![esc(1.0), esc(1.3)] } else { vec![] }
        }),
        ..windolive_client_core::runner::RunHooks::fake()
    };
    let out =
        windolive_client_core::runner::run_with("windolive-test/0.1", &a, fakes::backends(None).0, hooks).unwrap();
    assert!(out.iter().any(|l| l == "stopped: Esc pressed twice"), "{out:?}");
    assert!(!out.iter().any(|l| l.contains("timed out")), "{out:?}");
}

#[test]
fn private_background_demo_with_the_real_brain_stays_on_the_target() {
    let Some(b) = brain() else { return };
    let (backends, h) = fakes::backends(Some(APP));
    h.tree.borrow_mut().push(AxNode {
        role: "button".into(),
        title: Some("Search".into()),
        enabled: true,
        owner: Some(APP),
        rect: [600, 300, 80, 30],
        ..Default::default()
    });
    // The text field the demo clicks before it types.
    h.tree.borrow_mut().push(AxNode {
        role: "field".into(),
        title: Some("Message".into()),
        enabled: true,
        owner: Some(APP),
        rect: [540, 340, 200, 40],
        ..Default::default()
    });
    let mut cfg = ClientConfig::new("windolive-test/0.1");
    cfg.mode = Mode::Background;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: APP,
        name: "FixtureApp".into(),
    };
    // This client reports no keyboard focus and cannot approve (Deny). The
    // demo clicks the text field under (640, 360) and types a phrase with
    // spaces: the click names the focus (a "field"), so nothing asks.
    assert_eq!(cfg.confirm, ConfirmPolicy::Deny);
    let t = WsTransport::connect(&b.url, Duration::from_secs(5)).unwrap();
    let mut c = Client::new(cfg, t, backends);
    c.start(Duration::from_secs(5)).unwrap();
    run_demo(&mut c);
    assert!(!c.log.iter().any(|l| l.starts_with("confirm ")), "{:?}", c.log);
    assert!(c.results.iter().all(|r| r.ok), "{:?}", c.results);
    let posted = h.posted.borrow();
    assert!(!posted.is_empty(), "background input went to the fake target");
    assert!(posted.iter().all(|(m, _)| *m == Mode::Background));
    assert!(h.ax_reads.borrow().iter().all(|r| *r == APP));
    assert!(!c.log.iter().any(|l| l.starts_with("brain error")), "{:?}", c.log);
}

#[test]
fn the_brain_this_launch_started_proves_its_owner_token_before_any_frame() {
    use windolive_client_core::owner::{self, Listener};
    use windolive_client_core::runner::{RunHooks, parse_args, run_with_output};

    let token = owner::random_hex().unwrap();
    let Some(b) = brain_with_token(Some(&token)) else {
        return;
    };
    let addr = windolive_client_core::transport::loopback_addr(&b.url).unwrap();
    assert_eq!(owner::listener(addr, Duration::from_secs(1)), Listener::Windolive);

    let a = parse_args(&[
        "--fake".into(),
        "--brain".into(),
        b.url.clone(),
        "--text".into(),
        "show me a dry run".into(),
    ])
    .unwrap();
    let hooks = |token: Option<String>| RunHooks {
        owner_token: token,
        ..RunHooks::fake()
    };
    let mut out = Vec::new();
    run_with_output(
        "windolive-test/0.1",
        &a,
        fakes::backends(None).0,
        hooks(Some(token)),
        |l| out.push(l),
    )
    .unwrap();
    assert!(out.iter().any(|l| l.starts_with("brain verified")), "{out:?}");

    // The wrong token: the brain cannot prove it, so the run stops before any frame.
    let (backends, h) = fakes::backends(None);
    let err = run_with_output(
        "windolive-test/0.1",
        &a,
        backends,
        hooks(Some(owner::random_hex().unwrap())),
        |_| {},
    )
    .unwrap_err();
    // The brain closes a session that does not prove its token, with a reason
    // the client turns into plain words: another Windolive owns that brain.
    assert_eq!(err, windolive_client_core::session::ANOTHER_WINDOLIVE);
    assert_eq!(*h.grabs.borrow(), 0, "nothing captured");

    // A second launch without a token (a second Start menu entry or AppImage
    // while the first brain runs): the same plain words and exit code 3, not a
    // minute of waiting for a brain that cannot get the port.
    let (backends, h) = fakes::backends(None);
    let err = run_with_output("windolive-test/0.1", &a, backends, hooks(None), |_| {}).unwrap_err();
    assert_eq!(err, windolive_client_core::session::ANOTHER_WINDOLIVE);
    assert_eq!(windolive_client_core::runner::exit_code(Err(err)), 3);
    assert_eq!(*h.grabs.borrow(), 0, "nothing captured");
}

#[test]
fn a_brain_this_launch_did_not_start_is_named_unverified() {
    let Some(b) = brain() else { return };
    let a = windolive_client_core::runner::parse_args(&["--fake".into(), "--brain".into(), b.url.clone()]).unwrap();
    let out = windolive_client_core::runner::run("windolive-test/0.1", &a, fakes::backends(None).0).unwrap();
    assert!(
        out.iter()
            .any(|l| l == &format!("{} at {}", windolive_client_core::runner::NOT_VERIFIED, b.url)),
        "{out:?}"
    );
}

#[test]
fn push_to_talk_is_transcribed_and_runs_as_a_task_with_live_progress() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use windolive_client_core::runner::{RunHooks, parse_args, run_with_output};

    let Some(b) = brain() else {
        return;
    };
    let mut a = parse_args(&["--fake".into(), "--brain".into(), b.url.clone()]).unwrap();
    // One second of a loud tone: speech to the brain's silence check. The
    // fake brain's speech-to-text hears "search" in anything.
    let pcm: Vec<u8> = (0..24_000)
        .flat_map(|i| {
            let s = (i as f64 * 440.0 * std::f64::consts::TAU / 24_000.0).sin() * 12_000.0;
            (s as i16).to_le_bytes()
        })
        .collect();
    a.speech = Some(pcm);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    let hooks = RunHooks {
        progress: Some(Box::new(move |line| sink.borrow_mut().push(line))),
        ..RunHooks::fake()
    };
    let mut out = Vec::new();
    run_with_output("windolive-test/0.1", &a, fakes::backends(None).0, hooks, |l| {
        out.push(l)
    })
    .unwrap();
    let seen = seen.borrow();
    assert!(seen.iter().any(|l| l == "task: search"), "the spoken task: {seen:?}");
    assert!(
        seen.iter().any(|l| l.starts_with("step 1: would ")),
        "steps show as they finish: {seen:?} {out:?}"
    );
}

#[test]
fn silence_is_not_a_request() {
    use windolive_client_core::runner::{RunHooks, parse_args, run_with_output};

    let Some(b) = brain() else {
        return;
    };
    let mut a = parse_args(&["--fake".into(), "--brain".into(), b.url.clone()]).unwrap();
    a.speech = Some(vec![0; 24_000]);
    let err = run_with_output(
        "windolive-test/0.1",
        &a,
        fakes::backends(None).0,
        RunHooks::fake(),
        |_| {},
    )
    .unwrap_err();
    assert_eq!(
        err, "No speech heard",
        "ends at once with the brain's words, not a timeout"
    );
}

#[test]
fn the_app_drives_only_with_the_brain_it_started() {
    use windolive_client_core::owner;
    use windolive_client_core::runner::{RunHooks, parse_args, run_with_output};

    let token = owner::random_hex().unwrap();
    let Some(b) = brain_with_token(Some(&token)) else {
        return;
    };
    // As the app builds it: drive, with the person's one-time yes.
    let mut a = parse_args(&[
        "--fake".into(),
        "--brain".into(),
        b.url.clone(),
        "--text".into(),
        "fill in the form for me".into(),
    ])
    .unwrap();
    a.mode = Mode::Drive;
    a.drive_consent = true;
    // The brain that this launch started takes the drive session; only its
    // scripted demo model is refused (it never acts outside dry-run), so
    // nothing is posted.
    let (backends, h) = fakes::backends(None);
    let hooks = RunHooks {
        owner_token: Some(token),
        ..RunHooks::fake()
    };
    let err = run_with_output("windolive-test/0.1", &a, backends, hooks, |_| {}).unwrap_err();
    assert!(err.contains("dry-run only"), "{err}");
    assert!(h.posted.borrow().is_empty());

    // Without the owner proof the brain refuses the drive session itself.
    let (backends, h) = fakes::backends(None);
    let err = run_with_output("windolive-test/0.1", &a, backends, RunHooks::fake(), |_| {}).unwrap_err();
    assert!(!err.contains("dry-run only"), "refused before any task: {err}");
    assert_eq!(*h.grabs.borrow(), 0, "nothing captured");
}
