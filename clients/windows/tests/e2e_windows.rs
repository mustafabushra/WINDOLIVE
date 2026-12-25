//! End to end on a real Windows desktop (the windows-latest runner): the real
//! backends against the Win32 fixture app and the real brain with a scripted
//! fake model. Private mode, background mode: the client reads the fixture's
//! UI Automation tree, the scripted planner types into the Name field and
//! presses the button by element number, and the fixture reports the press.
//! Also: a full-screen frame, and the hooks seeing Esc twice.
//!
//! These inject input and capture the screen, so they only run when
//! WINDOLIVE_WINDOWS_E2E=1 (CI sets it); elsewhere they return at once. With
//! it set, the Private-mode test needs WINDOLIVE_PYTHON pointing at a Python
//! with the brain installed, and fails without it rather than skipping.
#![cfg(windows)]

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use windolive_client_core::backend::{Accessibility, AxAction, Capture, Frame};
use windolive_client_core::privacy::{self, AxNode, CapturePlan, CaptureScope, TargetBinding, WindowInfo};
use windolive_client_core::protocol::{AxElement, BrainEvent, DisplayInfo, Mode};
use windolive_client_core::safety::{Decision, InputArbiter};
use windolive_client_core::transport::WsTransport;
use windolive_client_core::{Client, ClientConfig};
use windolive_windows::{CLIENT_NAME, win};

const SECRET: &str = "fixture-secret-7f3a";

fn enabled() -> bool {
    if std::env::var("WINDOLIVE_WINDOWS_E2E").as_deref() != Ok("1") {
        eprintln!("skipped: set WINDOLIVE_WINDOWS_E2E=1 on a Windows desktop you can give to the test");
        return false;
    }
    true
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn lines(child: &mut Child) -> Receiver<String> {
    let (tx, rx) = channel();
    let out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

/// The real brain with the scripted fake model, reading its replies from `script`.
/// Only called once `enabled()`: with WINDOLIVE_WINDOWS_E2E=1 a missing
/// WINDOLIVE_PYTHON fails the test, so a CI step without it cannot pass by
/// skipping.
fn brain(script: &PathBuf) -> (Proc, String) {
    let python = std::env::var("WINDOLIVE_PYTHON")
        .expect("WINDOLIVE_WINDOWS_E2E=1 needs WINDOLIVE_PYTHON: a Python with the brain installed");
    let root = repo();
    let data = root.join(".scratch").join("fake-brain-windows");
    std::fs::create_dir_all(&data).unwrap();
    let mut child = Command::new(python)
        .arg(root.join("clients").join("scripts").join("fake_brain.py"))
        .args(["--provider", "fake:scripted", "--data-dir"])
        .arg(&data)
        .current_dir(&root)
        .env("WINDOLIVE_FAKE_SCRIPT_FILE", script)
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("GEMINI_API_KEY")
        .env_remove("OPENROUTER_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start the fake brain");
    let rx = lines(&mut child);
    let line = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("fake brain printed no port");
    let port = line
        .trim()
        .strip_prefix("PORT ")
        .unwrap_or_else(|| panic!("fake brain said {line:?}"))
        .to_string();
    (Proc(child), format!("ws://127.0.0.1:{port}/v1/session"))
}

struct Fixture {
    _proc: Proc,
    pid: u32,
    out: Receiver<String>,
}

fn fixture() -> Fixture {
    let mut child = Command::new(env!("CARGO_BIN_EXE_windolive-fixture"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the fixture");
    let out = lines(&mut child);
    let ready = out.recv_timeout(Duration::from_secs(10)).expect("fixture not ready");
    let pid = ready
        .strip_prefix("ready pid=")
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("{ready:?}"));
    Fixture {
        _proc: Proc(child),
        pid,
        out,
    }
}

/// Records every tree the real backend returns.
struct RecordingAx {
    inner: Box<dyn Accessibility>,
    trees: Rc<RefCell<Vec<Vec<AxNode>>>>,
    reads: Rc<RefCell<Vec<TargetBinding>>>,
}

impl Accessibility for RecordingAx {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.reads.borrow_mut().push(target);
        let t = self.inner.tree(target, region, frame)?;
        self.trees.borrow_mut().push(t.clone());
        Ok(t)
    }
    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        self.inner.act(target, element, action)
    }
}

/// Owner, width and height of one captured frame.
type FrameRecord = (Option<TargetBinding>, u32, u32);

/// Records the owner and size of every frame.
struct RecordingCapture {
    inner: Box<dyn Capture>,
    frames: Rc<RefCell<Vec<FrameRecord>>>,
}

impl Capture for RecordingCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        self.inner.displays()
    }
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        self.inner.display_bounds(display)
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.inner.windows()
    }
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        let f = self.inner.grab(display, plan)?;
        assert_eq!(&f.jpeg[..2], &[0xFF, 0xD8], "a JPEG");
        self.frames.borrow_mut().push((f.owner, f.width, f.height));
        Ok(f)
    }
}

fn values(nodes: &[AxNode], out: &mut Vec<String>) {
    for n in nodes {
        out.extend(n.value.clone());
        out.extend(n.title.clone());
        out.extend(n.label.clone());
        values(&n.children, out);
    }
}

#[test]
fn private_background_session_types_and_presses_through_ui_automation() {
    if !enabled() {
        return;
    }
    let script = repo().join(".scratch").join("windows-e2e-script.txt");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, "done \"nothing yet\"\n").unwrap();
    let (_brain, url) = brain(&script);
    win::init().unwrap();
    let fx = fixture();

    let deadline = Instant::now() + Duration::from_secs(10);
    let target = loop {
        match win::find_target("windolive-fixture") {
            Ok(t) => break t,
            Err(e) if Instant::now() > deadline => panic!("{e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    assert_eq!(target.pid, fx.pid);

    // A Background session: focus-stealing UIA actions are refused (#747);
    // typing (SetValue) and pressing (Invoke) still run.
    let mut b = win::backends(Some(target), true).unwrap();
    let trees = Rc::new(RefCell::new(Vec::new()));
    let reads = Rc::new(RefCell::new(Vec::new()));
    let frames = Rc::new(RefCell::new(Vec::new()));
    b.ax = Box::new(RecordingAx {
        inner: b.ax,
        trees: trees.clone(),
        reads: reads.clone(),
    });
    b.capture = Box::new(RecordingCapture {
        inner: b.capture,
        frames: frames.clone(),
    });

    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = Mode::Background;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: target,
        name: "windolive-fixture".into(),
    };
    assert_eq!(cfg.platform.as_deref(), Some("windows"));
    let t = WsTransport::connect(&url, Duration::from_secs(5)).unwrap();
    let mut c = Client::new(cfg, t, b);
    c.start(Duration::from_secs(10)).unwrap();
    assert!(c.capture_once().unwrap(), "first Private-mode frame: {:?}", c.log);

    // Number the elements exactly as the client did, then script the planner.
    let (owner, w, h) = *frames.borrow().last().unwrap();
    assert_eq!(owner, Some(target), "Private-mode frames come from the target only");
    let tree = trees.borrow().last().unwrap().clone();
    let (table, _) = privacy::element_table(&tree, target, [w, h]);
    let field = table
        .iter()
        .find(|e| e.role == "field")
        .unwrap_or_else(|| panic!("no field in {table:?}"));
    let button = table
        .iter()
        .find(|e| e.title.as_deref() == Some("Press me"))
        .unwrap_or_else(|| panic!("no button in {table:?}"));
    assert_eq!(
        table.iter().filter(|e| e.role == "field").count(),
        1,
        "the password field is never listed: {table:?}"
    );
    std::fs::write(
        &script,
        format!(
            "type #{} \"hello from windolive\"\npress #{}\ndone \"typed and pressed\"\n",
            field.n.unwrap(),
            button.n.unwrap()
        ),
    )
    .unwrap();

    c.send_text("fill in the name and press the button").unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut last = Instant::now();
    loop {
        assert!(
            Instant::now() < deadline,
            "task did not finish: {:?} {:?}",
            c.results,
            c.log
        );
        if let Some(BrainEvent::TaskUpdated(t)) = c.pump(Duration::from_millis(100)).unwrap()
            && t.state == "done"
        {
            break;
        }
        if last.elapsed() > Duration::from_millis(500) {
            c.capture_once().unwrap();
            last = Instant::now();
        }
    }
    let via: Vec<String> = c
        .results
        .iter()
        .map(|r| r.observed.as_ref().map(|o| o["via"].to_string()).unwrap_or_default())
        .collect();
    assert!(c.results.iter().all(|r| r.ok), "{:?}", c.results);
    assert!(via.iter().any(|v| v.contains("ax-value")), "{via:?}");
    assert!(via.iter().any(|v| v.contains("ax-press")), "{via:?}");
    let pressed = fx
        .out
        .recv_timeout(Duration::from_secs(5))
        .expect("the fixture saw no press");
    assert_eq!(pressed, "pressed name=hello from windolive");

    // Privacy: the secret never left the client, nothing else was read.
    let mut seen = Vec::new();
    for t in trees.borrow().iter() {
        values(t, &mut seen);
    }
    assert!(
        !seen.iter().any(|v| v.contains(SECRET)),
        "the password field was read: {seen:?}"
    );
    assert!(reads.borrow().iter().all(|r| *r == target));
    assert!(frames.borrow().iter().all(|(o, _, _)| *o == Some(target)));
}

#[test]
fn full_screen_capture_sends_the_primary_display() {
    if !enabled() {
        return;
    }
    // Each step is logged first, so a crash in native code names its call.
    eprintln!("capture e2e: backends");
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let bounds = b.capture.display_bounds(1).unwrap();
    eprintln!("capture e2e: display 1 is {bounds:?}, grabbing");
    let plan = privacy::plan_capture(&CaptureScope::FullScreen { display: 1 }, bounds, &[]).unwrap();
    let f = b.capture.grab(1, &plan).unwrap();
    eprintln!("capture e2e: frame {}x{}", f.width, f.height);
    assert_eq!(&f.jpeg[..2], &[0xFF, 0xD8]);
    assert_eq!(f.owner, None);
    assert!(f.width as f64 <= bounds[2] && f.width <= 1920 && f.height > 0);
}

#[test]
fn the_hooks_see_the_users_escape_twice_and_ignore_the_agents() {
    if !enabled() {
        return;
    }
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_ESCAPE,
    };
    let monitor = win::monitor::Monitor::start().unwrap();
    let esc = |extra: usize| {
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ESCAPE,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: extra,
                },
            },
        };
        let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
        // SAFETY: two initialized keyboard records.
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(50));
    };
    // The agent's own Esc (tagged) twice: ignored.
    esc(windolive_windows::keys::EXTRA_INFO);
    esc(windolive_windows::keys::EXTRA_INFO);
    std::thread::sleep(Duration::from_millis(200));
    let mut a = InputArbiter::new();
    let decisions: Vec<Decision> = monitor.drain().into_iter().map(|e| a.observe(e, true)).collect();
    assert!(!decisions.is_empty(), "the hooks saw nothing");
    assert!(decisions.iter().all(|d| *d == Decision::Ignore), "{decisions:?}");
    // The same keys untagged (as if the user pressed them): Esc twice stops everything.
    esc(0);
    esc(0);
    std::thread::sleep(Duration::from_millis(200));
    let decisions: Vec<Decision> = monitor.drain().into_iter().map(|e| a.observe(e, true)).collect();
    assert!(decisions.contains(&Decision::KillAll), "{decisions:?}");
}

/// Drive mode is not reachable from the binary yet (runner.rs refuses it);
/// this drives the real input backend directly on the runner's desktop.
#[test]
fn drive_holds_are_tracked_released_and_kept_on_the_target() {
    if !enabled() {
        return;
    }
    use windolive_client_core::plan::PlannedEvent;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    win::init().unwrap();
    let fx = fixture();
    let deadline = Instant::now() + Duration::from_secs(10);
    let target = loop {
        match win::find_target("windolive-fixture") {
            Ok(t) => break t,
            Err(e) if Instant::now() > deadline => panic!("{e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    assert_eq!(target.pid, fx.pid);
    let mut b = win::backends(Some(target), false).unwrap();
    // SAFETY: reads key state only.
    let lshift_down = || unsafe { GetAsyncKeyState(0xA0) } < 0;

    // Full screen drive: hold shift, then a second post is not blocked by
    // the agent's own shift (the modifier guard leaves it out).
    let hold = [PlannedEvent::KeyDown { key: "shift".into() }];
    assert_eq!(b.input.post(&hold, Mode::Drive, None).unwrap(), "hid-events");
    assert!(lshift_down());
    assert_eq!(b.input.held(), ["shift"]);
    assert!(
        b.input
            .post(&[PlannedEvent::Sleep { ms: 1 }], Mode::Drive, None)
            .is_ok(),
        "own hold is not the user's"
    );
    // Esc twice, takeover and exit all go through release_all.
    assert_eq!(b.input.release_all().unwrap(), ["shift"]);
    assert!(!lshift_down(), "shift is up again");
    assert!(b.input.held().is_empty());

    // Several keys held: a stop's let go puts every one back up in Windows
    // (checked against the real key state, not only what the agent tracks).
    // SAFETY: reads key state only.
    let lctrl_down = || unsafe { GetAsyncKeyState(0xA2) } < 0;
    let hold_two = [
        PlannedEvent::KeyDown { key: "shift".into() },
        PlannedEvent::KeyDown { key: "control".into() },
    ];
    assert_eq!(b.input.post(&hold_two, Mode::Drive, None).unwrap(), "hid-events");
    assert!(lshift_down() && lctrl_down());
    assert_eq!(b.input.let_go().unwrap(), ["shift", "control"]);
    assert!(!lshift_down() && !lctrl_down(), "both are up in Windows");
    assert!(b.input.held().is_empty());
    assert!(b.input.let_go().unwrap().is_empty(), "nothing is left to let go of");

    // Private mode drive: a point far outside the fixture's window is refused
    // before anything is sent (the fixture sits at 120,120, 440x200).
    let away = [
        PlannedEvent::MouseMove { x: 5.0, y: 5.0 },
        PlannedEvent::MouseDown {
            button: windolive_client_core::lines::Button::Left,
        },
    ];
    assert!(
        b.input
            .post(&away, Mode::Drive, Some(target))
            .unwrap_err()
            .contains("off_target_window")
    );
    assert!(b.input.held().is_empty(), "nothing went down");
}

/// Drive mode for real: the agent's own clicks and keys (SendInput, as the
/// app's "real control" sends them) put text into the fixture and press its
/// button. The brain never lets a scripted model drive, so the planned
/// events go straight to the real input backend here.
#[test]
fn drive_clicks_and_types_into_the_fixture_with_sendinput() {
    if !enabled() {
        return;
    }
    use windolive_client_core::lines::Button;
    use windolive_client_core::plan::PlannedEvent;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, GetWindowRect};
    use windows::core::w;

    win::init().unwrap();
    // As in the app: longer than a second, a line needs the hooks.
    let _monitor = win::monitor::Monitor::start().unwrap();
    let fx = fixture();
    let deadline = Instant::now() + Duration::from_secs(10);
    let target = loop {
        match win::find_target("windolive-fixture") {
            Ok(t) => break t,
            Err(e) if Instant::now() > deadline => panic!("{e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    // Where the name field and the button are on screen.
    // SAFETY: reads windows of the fixture this test started.
    let center = |parent: HWND, class: windows::core::PCWSTR| unsafe {
        let child = FindWindowExW(Some(parent), None, class, None).expect("child window");
        let mut r = RECT::default();
        GetWindowRect(child, &mut r).unwrap();
        (f64::from(r.left + r.right) / 2.0, f64::from(r.top + r.bottom) / 2.0)
    };
    // SAFETY: finds the fixture's own top-level window.
    let main = unsafe { FindWindowW(w!("WindoliveFixture"), None) }.expect("the fixture window");
    let (fx_, fy) = center(main, w!("EDIT")); // the first edit is the name field
    let (bx, by) = center(main, w!("BUTTON"));
    let click = |x: f64, y: f64| {
        vec![
            PlannedEvent::MouseMove { x, y },
            PlannedEvent::MouseDown { button: Button::Left },
            PlannedEvent::MouseUp { button: Button::Left },
            PlannedEvent::Sleep { ms: 150 },
        ]
    };
    let mut b = win::backends(Some(target), false).unwrap();
    // The fixture has to be in front, as the app the person works in is. A
    // window started right after another program closed (a browser, in the
    // test before this one) is not always given the front by Windows.
    let until = Instant::now() + Duration::from_secs(5);
    while win::window::front() != main.0 as isize && Instant::now() < until {
        let _ = win::window::switch_to(main);
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(
        win::window::front(),
        main.0 as isize,
        "the fixture is not in front: {:?}",
        win::window::list()
    );
    let mut events = click(fx_, fy);
    events.push(PlannedEvent::Unicode {
        text: "hello drive".into(),
    });
    events.push(PlannedEvent::Sleep { ms: 150 });
    events.extend(click(bx, by));
    assert_eq!(b.input.post(&events, Mode::Drive, Some(target)).unwrap(), "hid-events");
    let pressed = fx
        .out
        .recv_timeout(Duration::from_secs(5))
        .expect("the fixture saw no press");
    assert_eq!(pressed, "pressed name=hello drive");
    assert!(b.input.held().is_empty(), "nothing stays held");

    // The button has the keyboard now and takes no text. The line says so
    // instead of going on into nothing, and the person's clipboard is back.
    let had = format!("copied before the fixture, {}", std::process::id());
    assert!(win::paste::put(&had), "the clipboard could not be set");
    let text = || PlannedEvent::Unicode {
        text: "nobody reads this".into(),
    };
    let none = b.input.post(&[text()], Mode::Drive, Some(target)).unwrap_err();
    assert!(none.starts_with("type_not_taken"), "{none}");
    let holds = win::paste::keep().and_then(|kept| kept.text());
    assert_eq!(holds.as_deref(), Some(had.as_str()));
    // The field takes it: known from its read, long before the 3 s.
    b.input
        .post(&click(fx_, fy), Mode::Drive, Some(target))
        .expect("the field could not be clicked");
    let began = Instant::now();
    assert_eq!(b.input.post(&[text()], Mode::Drive, Some(target)).unwrap(), "paste");
    assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
    b.input.post(&click(bx, by), Mode::Drive, Some(target)).unwrap();
    let pressed = fx
        .out
        .recv_timeout(Duration::from_secs(5))
        .expect("the fixture saw no press");
    assert!(pressed.contains("nobody reads this"), "{pressed}");
}

/// 0.9.18: a program that hung in front held the whole app for 24 to 84 s a
/// turn. With a window that stops answering for a minute, frames go on, the
/// brain is told that its controls could not be read, a press says that it
/// did not begin, and another command and a stop are handled.
#[test]
fn a_hung_window_in_front_does_not_hold_the_app() {
    if !enabled() {
        return;
    }
    use serde_json::{Value, json};
    use windolive_client_core::transport::{Incoming, Transport, mem_pair};
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    use windows::core::w;

    win::init().unwrap();
    let mut fx = fixture();
    // SAFETY: finds the fixture's own top-level window.
    let main = unsafe { FindWindowW(w!("WindoliveFixture"), None) }.expect("the fixture window");
    let until = Instant::now() + Duration::from_secs(5);
    while win::window::front() != main.0 as isize && Instant::now() < until {
        let _ = win::window::switch_to(main);
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(win::window::front(), main.0 as isize, "the fixture is not in front");

    let (client_end, mut brain) = mem_pair();
    let say = |brain: &mut windolive_client_core::transport::MemTransport, kind: &str, data: Value| {
        let env = json!({"type": kind, "id": "e", "session": "s", "ts": 1.0, "data": data});
        brain.send_text(env.to_string()).unwrap();
    };
    say(&mut brain, "session.created", json!({"session": "s", "brain": "test"}));
    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    let mut c = Client::new(cfg, client_end, win::backends(None, false).unwrap());
    c.start(Duration::from_secs(5)).unwrap();

    // The loop as the app runs it: a message, then a frame twice a second.
    // Returns what the brain heard and the longest single turn.
    let mut last = Instant::now() - Duration::from_secs(1);
    let mut turn = |c: &mut Client<_>, brain: &mut windolive_client_core::transport::MemTransport, kind: &str| {
        let (start, mut longest) = (Instant::now(), Duration::ZERO);
        loop {
            let one = Instant::now();
            if last.elapsed() > Duration::from_millis(500) {
                c.capture_once().unwrap();
                last = Instant::now();
            }
            c.pump(Duration::from_millis(40)).unwrap();
            longest = longest.max(one.elapsed());
            while let Some(m) = brain.recv(Duration::ZERO).unwrap() {
                if let Incoming::Text(t) = m {
                    let v: Value = serde_json::from_str(&t).unwrap();
                    if v["type"] == kind {
                        return (v["data"].clone(), start.elapsed(), longest);
                    }
                }
            }
            assert!(start.elapsed() < Duration::from_secs(15), "no {kind}: {:?}", c.log);
        }
    };

    say(&mut brain, "ax.query", json!({"query_id": "q1", "wait_ms": 1700}));
    // The first query has no frame to be numbered in.
    let _ = turn(&mut c, &mut brain, "media.frame.meta");
    say(&mut brain, "ax.query", json!({"query_id": "q2", "wait_ms": 1700}));
    let table = loop {
        let (r, _, _) = turn(&mut c, &mut brain, "ax.result");
        if r["query_id"] == "q2" {
            break r;
        }
    };
    let button = table["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["title"] == "Press me");
    let n = button.unwrap_or_else(|| panic!("no button in {table}"))["n"].clone();

    {
        use std::io::Write;
        writeln!(fx._proc.0.stdin.as_mut().unwrap(), "hang 60000").unwrap();
    }
    assert_eq!(fx.out.recv_timeout(Duration::from_secs(5)).unwrap(), "hangs");

    let focus = Instant::now();
    let _ = win::ax::focused_text();
    let focus = focus.elapsed();
    say(&mut brain, "ax.query", json!({"query_id": "q3", "wait_ms": 1700}));
    let (r, told, longest) = turn(&mut c, &mut brain, "ax.result");
    println!("hung window: focused text {focus:?}, told after {told:?}, longest turn {longest:?}");
    assert_eq!((&r["query_id"], &r["unread"]), (&json!("q3"), &json!(true)), "{r}");
    assert!(told < Duration::from_millis(3500), "{told:?}");
    assert!(
        longest < Duration::from_millis(2000),
        "one turn of the loop took {longest:?}"
    );
    assert!(focus < Duration::from_millis(2500), "{focus:?}");

    let line = |id: &str, line: &str| {
        json!({"cmds": [{"cmd_id": id, "line": line, "mode": "drive",
        "element": {"table": table["table"], "n": n}}]})
    };
    say(&mut brain, "computer.commands", line("c1", &format!("press #{n}")));
    let (r, took, _) = turn(&mut c, &mut brain, "computer.command.results");
    println!("press at a hung window: {} after {took:?}", r["results"][0]["error"]);
    assert_eq!(r["results"][0]["error"], "app_busy: not started");
    assert!(took < Duration::from_secs(6), "{took:?}");

    // Another command, and a stop, as if nothing were wrong.
    say(
        &mut brain,
        "computer.commands",
        json!({"cmds": [{"cmd_id": "c2", "line": "wait 20000"}]}),
    );
    say(&mut brain, "computer.stop", json!({"stop_id": 5}));
    let (r, took, _) = turn(&mut c, &mut brain, "computer.stopped");
    println!("stop with a hung window in front: {took:?}");
    assert_eq!(r["stop_id"], 5);
    assert!(took < Duration::from_millis(2000), "{took:?}");
    let slow = c.log.iter().find(|l| l.starts_with("slow window: "));
    assert!(slow.is_some_and(|l| l.contains("windolive-fixture")), "{:?}", c.log);
    assert!(fx.out.try_recv().is_err(), "the button was never pressed");
}

/// `window ...` and `open ...` for real, by name: what a person asks for in
/// words happens to the right window, and is checked to have happened.
#[test]
fn windows_are_changed_by_name_and_checked() {
    if !enabled() {
        return;
    }
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, IsWindow, IsZoomed};
    use windows::core::w;

    win::init().unwrap();
    let _fx = fixture();
    let mut b = win::backends(None, false).unwrap();
    // SAFETY: finds and reads the fixture's own top-level window.
    let main = unsafe { FindWindowW(w!("WindoliveFixture"), None) }.expect("the fixture window");
    let iconic = || unsafe { IsIconic(main) }.as_bool();
    let zoomed = || unsafe { IsZoomed(main) }.as_bool();
    let name = "windolive-fixture";
    let mut run = |action: &str, name: &str| {
        let since = Instant::now();
        let r = b.input.window(action, name);
        eprintln!("window {action} {name:?}: {r:?} in {} ms", since.elapsed().as_millis());
        r
    };
    run("minimize", name).unwrap();
    assert!(iconic());
    // Found while minimized too, which 0.9.6 did not.
    run("front", name).unwrap();
    assert!(!iconic());
    run("maximize", name).unwrap();
    assert!(zoomed());
    run("restore", name).unwrap();
    assert!(!zoomed() && !iconic());
    run("left", name).unwrap();
    run("desktop", "").unwrap();
    assert!(iconic(), "the desktop shows");
    run("desktop", "").unwrap();
    assert!(iconic(), "asking twice does not bring the windows back");
    assert!(
        run("minimize", "No Such App")
            .unwrap_err()
            .starts_with("window_not_found")
    );
    run("front", name).unwrap();
    run("close", name).unwrap();
    // It is reported once the window is off the screen; an app takes it apart
    // a moment later.
    let until = Instant::now() + Duration::from_secs(2);
    while unsafe { IsWindow(Some(main)) }.as_bool() {
        assert!(Instant::now() < until, "it closed");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `window volume "50"` is fifty on the slider, read back from Windows; a PC
/// with no sound output (this runner has none unless one is installed) is
/// told so, never "done".
#[test]
fn the_sound_is_set_to_the_level_that_was_said() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let Some((was, muted)) = win::sound::now() else {
        eprintln!("window volume: NOT TESTED on a sound output, there is none here");
        for (action, level) in [("volume", "50"), ("mute", ""), ("unmute", "")] {
            assert!(b.input.window(action, level).unwrap_err().starts_with("volume:"));
        }
        return;
    };
    let mut run = |action: &str, level: &str| {
        let since = Instant::now();
        let r = b.input.window(action, level);
        eprintln!("window {action} {level:?}: {r:?} in {} ms", since.elapsed().as_millis());
        r.unwrap();
        win::sound::now().unwrap()
    };
    let near = |(level, muted): (u8, bool), aim: u8| assert!(level.abs_diff(aim) <= 2 && !muted, "{level} for {aim}");
    near(run("volume", "50"), 50);
    near(run("volume", "+10"), 60);
    near(run("volume", "up 80"), 80);
    near(run("volume", "down 20"), 20);
    near(run("volume", "back"), 80);
    assert!(run("mute", "").1);
    assert!(run("mute", "").1, "asking twice does not turn it on");
    near(run("volume", "30"), 30); // and it is heard again
    run("volume", &was.to_string());
    run(if muted { "mute" } else { "unmute" }, "");
}

/// "Put this file in Documents": the file selected in the folder in front is
/// moved by Windows, arrives, and never replaces the one that is there. A
/// drag did none of that on a user's PC, and was reported as done.
#[test]
fn the_selected_file_is_moved_and_never_replaces_another() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let id = std::process::id();
    let home = PathBuf::from(std::env::var("USERPROFILE").unwrap());
    // Not the temp folder: its path here has a short name (RUNNER~1) in it.
    let from = home.join(format!("windolive-move-{id}"));
    std::fs::create_dir_all(&from).unwrap();
    let documents = home.join("Documents");
    std::fs::create_dir_all(&documents).unwrap();
    let (file, there) = (from.join(format!("w{id}.txt")), documents.join(format!("w{id}.txt")));
    std::fs::write(&file, "new").unwrap();
    std::fs::write(&there, "old").unwrap();
    assert!(win::shell::reveal(&file));
    let start = Instant::now();
    let mut said = String::new();
    // The folder's window opens first, its selection comes a moment later.
    let copied = loop {
        match b.input.window("copy_files", "Documents") {
            Ok(via) => break via,
            Err(e) if e.starts_with("files_") && start.elapsed() < Duration::from_secs(30) => {
                let now = format!("{e}, in front: {}", win::shell::front_class());
                if now != said {
                    eprintln!("after {} ms: {now}", start.elapsed().as_millis());
                    said = now;
                }
                std::thread::sleep(Duration::from_millis(300))
            }
            Err(e) => panic!("{e}: {:?}", win::window::list()),
        }
    };
    assert_eq!(copied, "files-copy");
    assert!(file.exists(), "a copy leaves it where it was");
    let since = Instant::now();
    assert_eq!(b.input.window("move_files", "Documents").unwrap(), "files-move");
    eprintln!("window move_files: {} ms", since.elapsed().as_millis());
    assert!(!file.exists());
    assert_eq!(std::fs::read_to_string(&there).unwrap(), "old", "never replaced");
    let ours: Vec<_> = std::fs::read_dir(&documents)
        .unwrap()
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().starts_with(&format!("w{id}")))
        .map(|f| f.path())
        .collect();
    assert_eq!(ours.len(), 3, "the old one, the copy and the moved one: {ours:?}");
    let e = b.input.window("move_files", "Documents").unwrap_err();
    assert!(e.starts_with("files_none"), "nothing is selected any more: {e}");
    // A folder that is none of the user's is not found, and a path is refused.
    let e = b.input.window("move_files", "Windows").unwrap_err();
    assert!(e.starts_with("files_folder"), "{e}");
    let e = b.input.window("move_files", r"C:\Windows").unwrap_err();
    assert!(e.starts_with("files_place"), "{e}");
    for f in ours {
        std::fs::remove_file(f).unwrap();
    }
    let _ = b.input.window("close", from.file_name().unwrap().to_str().unwrap());
    let _ = std::fs::remove_dir_all(&from);
}

/// A file is moved and the same is asked again at once, many times: each
/// time the answer is "nothing is selected", never "the folder could not be
/// read". Windows CI once got the second, from an Explorer that was still
/// taking the moved file out of its list. The count printed at the end says
/// how often the selection emptied between its count and its fetch here.
#[test]
fn asking_again_right_after_a_move_is_answered_every_time() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let id = std::process::id();
    let home = PathBuf::from(std::env::var("USERPROFILE").unwrap());
    let from = home.join(format!("windolive-again-{id}"));
    std::fs::create_dir_all(&from).unwrap();
    let documents = home.join("Documents");
    std::fs::create_dir_all(&documents).unwrap();
    let before = win::files::emptied();
    let mut wrong = Vec::new();
    for round in 0..25 {
        let name = format!("a{id}-{round}.txt");
        let file = from.join(&name);
        std::fs::write(&file, "x").unwrap();
        assert!(win::shell::reveal(&file));
        let start = Instant::now();
        // The folder's window opens first, its selection comes a moment later.
        loop {
            match b.input.window("move_files", "Documents") {
                Ok(via) => break assert_eq!(via, "files-move"),
                Err(e) if e.starts_with("files_") && start.elapsed() < Duration::from_secs(30) => {
                    std::thread::sleep(Duration::from_millis(200))
                }
                Err(e) => panic!("round {round}: {e}: {:?}", win::window::list()),
            }
        }
        let e = b.input.window("move_files", "Documents").unwrap_err();
        if !e.starts_with("files_none") {
            wrong.push(format!("round {round}: {e}"));
        }
        let _ = std::fs::remove_file(documents.join(&name));
        // A new window each round, as the person's is: a file written into
        // a folder that is already open was not listed there for 30 s here.
        let _ = b.input.window("close", from.file_name().unwrap().to_str().unwrap());
        std::thread::sleep(Duration::from_millis(500));
    }
    eprintln!(
        "the selection emptied between count and fetch {} times in 25 rounds",
        win::files::emptied() - before
    );
    let _ = std::fs::remove_dir_all(&from);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// "Delete the folder X": that one by its name, to the Recycle Bin, and it is
/// gone from the desktop; what is selected or beside it is never touched
/// (0.9.12: a Delete key on whatever was selected, and "deleted" said of a
/// folder that was still there).
#[test]
fn a_folder_is_deleted_by_its_name_to_the_recycle_bin() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let id = std::process::id();
    let home = PathBuf::from(std::env::var("USERPROFILE").unwrap());
    let desktop = home.join("Desktop");
    std::fs::create_dir_all(&desktop).unwrap();
    let name = format!("التجربة {id}");
    let (gone, kept) = (desktop.join(&name), desktop.join(format!("kept {id}")));
    std::fs::create_dir_all(&gone).unwrap();
    std::fs::write(gone.join("a.txt"), "a").unwrap();
    std::fs::create_dir_all(&kept).unwrap();
    let before = win::files::in_bin();
    let start = Instant::now();
    assert_eq!(
        b.input.window("delete_files", &format!("Desktop/{name}")).unwrap(),
        "files-delete"
    );
    eprintln!("delete by name: {} ms", start.elapsed().as_millis());
    assert!(!gone.exists(), "it is gone from the desktop");
    assert!(kept.exists(), "nothing else was touched");
    let after = win::files::in_bin();
    eprintln!("in the Recycle Bin: {before:?} -> {after:?}");
    assert!(after > before, "it went to the Recycle Bin, not away for good");
    // Asked again, and for a thing that is not there: nothing is deleted.
    for line in [format!("Desktop/{name}"), format!("Files/no such thing {id}")] {
        let e = b.input.window("delete_files", &line).unwrap_err();
        assert!(e.starts_with("files_missing"), "{e}");
    }
    assert!(b.input.window("delete_files", "Desktop").is_err());
    assert!(kept.exists() && desktop.exists());
    let _ = std::fs::remove_dir_all(&kept);
}

/// "Move X from the desktop to Downloads": that one, whatever is in front,
/// once; asked again it says where it is and touches nothing.
#[test]
fn a_file_is_moved_by_its_name() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let id = std::process::id();
    let home = PathBuf::from(std::env::var("USERPROFILE").unwrap());
    let (desktop, downloads) = (home.join("Desktop"), home.join("Downloads"));
    std::fs::create_dir_all(&desktop).unwrap();
    std::fs::create_dir_all(&downloads).unwrap();
    let name = format!("صور المعرض {id}");
    let (here, there) = (desktop.join(&name), downloads.join(&name));
    std::fs::create_dir_all(&here).unwrap();
    std::fs::write(here.join("a.txt"), "a").unwrap();
    let other = desktop.join(format!("other {id}"));
    std::fs::create_dir_all(&other).unwrap();
    let line = format!("Desktop/{name} > Downloads");
    let start = Instant::now();
    assert_eq!(b.input.window("move_files", &line).unwrap(), "files-move");
    eprintln!("move by name: {} ms", start.elapsed().as_millis());
    assert!(there.join("a.txt").exists() && !here.exists());
    let e = b.input.window("move_files", &line).unwrap_err();
    assert!(e.starts_with("files_same"), "{e}");
    let e = b
        .input
        .window("move_files", "Desktop/no such thing > Downloads")
        .unwrap_err();
    assert!(e.starts_with("files_missing"), "{e}");
    assert!(other.exists(), "nothing else was touched");
    let start = Instant::now();
    let shown = b.input.window("show_moved", "");
    // A new name, its ending kept, never one that is taken, and back again.
    let inside = |n: &str| there.join(n);
    std::fs::write(inside("b.txt"), "b").unwrap();
    let rename = |b: &mut windolive_client_core::backend::Backends, old: &str, new: &str| {
        let line = format!("Downloads/{name}/{old} > {new}");
        b.input.window("rename_file", &line)
    };
    assert_eq!(rename(&mut b, "a", "التقرير النهائي").unwrap(), "files-rename");
    assert!(inside("التقرير النهائي.txt").exists() && !inside("a.txt").exists());
    let e = rename(&mut b, "b", "التقرير النهائي").unwrap_err();
    assert!(e.starts_with("files_taken"), "{e}");
    assert_eq!(std::fs::read_to_string(inside("التقرير النهائي.txt")).unwrap(), "a");
    let e = rename(&mut b, "b 2", "c").unwrap_err();
    assert!(e.starts_with("files_missing"), "{e}");
    assert_eq!(b.input.window("rename_back", "").unwrap(), "files-rename");
    assert!(inside("a.txt").exists() && inside("b.txt").exists());
    eprintln!("show moved: {shown:?} in {} ms", start.elapsed().as_millis());
    assert_eq!(shown.unwrap(), "files-shown");
    let _ = b.input.window("close", "Downloads");
    std::fs::remove_dir_all(&there).unwrap();
    std::fs::remove_dir_all(&other).unwrap();
}

/// "The latest file": by the file's own time, the hidden and the unfinished
/// left out, one folder down when the folder itself has none; its name is
/// then what every other line takes.
#[test]
fn the_latest_file_is_told_by_its_time_and_selected() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let name = format!("latest {}", std::process::id());
    let dir = PathBuf::from(std::env::var("USERPROFILE").unwrap())
        .join("Desktop")
        .join(&name);
    std::fs::create_dir_all(dir.join("inner")).unwrap();
    for (n, file) in ["z 9.png", "inner/deep.pdf", "a 1.png", "b.txt", "c.crdownload"]
        .iter()
        .enumerate()
    {
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(dir.join(file), n.to_string()).unwrap();
    }
    let ask = |b: &mut windolive_client_core::backend::Backends, kind: &str| {
        let via = b.input.window("latest_file", &format!("Desktop/{name}/{kind}"))?;
        let found = b.input.device().and_then(|d| d.found).expect("the file's name");
        assert_eq!(via, "files-latest");
        assert!(b.input.device().unwrap().found.is_none(), "told once");
        Ok::<_, String>(found)
    };
    let image = ask(&mut b, "image").unwrap();
    assert_eq!(image.name, format!("Desktop/{name}/a 1.png"));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    assert!((now.as_secs_f64() - image.at).abs() < 60.0, "{image:?}");
    assert_eq!(ask(&mut b, "file").unwrap().name, format!("Desktop/{name}/b.txt"));
    assert_eq!(
        ask(&mut b, "pdf").unwrap().name,
        format!("Desktop/{name}/inner/deep.pdf")
    );
    assert!(ask(&mut b, "video").unwrap_err().starts_with("files_no_latest"));
    let start = Instant::now();
    let shown = b.input.window("select_file", &image.name);
    eprintln!("select file: {shown:?} in {} ms", start.elapsed().as_millis());
    let sorted = b.input.window("sort_date", &format!("Desktop/{name}"));
    let _ = b.input.window("close", &name);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(shown.unwrap(), "files-shown");
    sorted.unwrap();
}

/// Win+PrintScreen counts only with its file. Whether this machine saves one
/// is Windows' business; what is said has to be what happened.
#[test]
fn a_screenshot_is_taken_only_when_its_file_is_there() {
    if !enabled() {
        return;
    }
    use windolive_client_core::plan::PlannedEvent;

    win::init().unwrap();
    let _monitor = win::monitor::Monitor::start().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let last = |b: &mut windolive_client_core::backend::Backends| {
        let _ = b.input.window("latest_file", "Files/screenshot");
        b.input.device().and_then(|d| d.found)
    };
    let before = last(&mut b);
    let (cmd, shot) = ("cmd".to_string(), "printscreen".to_string());
    let keys = [
        PlannedEvent::KeyDown { key: cmd.clone() },
        PlannedEvent::KeyDown { key: shot.clone() },
        PlannedEvent::KeyUp { key: shot },
        PlannedEvent::KeyUp { key: cmd },
    ];
    let taken = b.input.post(&keys, Mode::Drive, None);
    let after = last(&mut b);
    eprintln!("screenshot: {taken:?}; before {before:?}, after {after:?}");
    match taken {
        Ok(via) => {
            assert_eq!(via, "picture-saved");
            assert_ne!(before, after);
        }
        Err(e) => {
            assert!(e.starts_with("shot_none"), "{e}");
            assert_eq!(before, after);
        }
    }
}

/// "Put it in the folder X" where X is a folder the user made, by its name
/// alone or inside another one: moved, copied, opened, and never renamed.
#[test]
fn files_go_into_a_folder_the_user_made() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let id = std::process::id();
    let desktop = PathBuf::from(std::env::var("USERPROFILE").unwrap()).join("Desktop");
    std::fs::create_dir_all(&desktop).unwrap();
    let trip = format!("رحلة {id}");
    let dir = desktop.join(&trip);
    b.input.open(&format!("Desktop new folder {trip}")).unwrap();
    assert!(dir.is_dir());
    b.input.open(&format!("Desktop/{trip} new folder inner")).unwrap();
    assert!(dir.join("inner").is_dir());
    let name = format!("w{id}");
    std::fs::write(desktop.join(format!("{name}.txt")), "x").unwrap();
    let start = Instant::now();
    let line = format!("Desktop/{name} > Files/{trip}");
    assert_eq!(b.input.window("move_files", &line).unwrap(), "files-move");
    eprintln!("move into a made folder: {} ms", start.elapsed().as_millis());
    let there = dir.join(format!("{name}.txt"));
    assert!(there.exists() && !desktop.join(format!("{name}.txt")).exists());
    // Asked again: it is there already, and the answer names the folder.
    let e = b.input.window("move_files", &line).unwrap_err();
    assert!(e.starts_with("files_same") && e.contains(&trip), "{e}");
    let line = format!("Files/{name} > Desktop/{trip}/inner");
    assert_eq!(b.input.window("copy_files", &line).unwrap(), "files-copy");
    assert!(there.exists() && dir.join("inner").join(format!("{name}.txt")).exists());
    let e = b
        .input
        .window(
            "move_files",
            &format!("Desktop/{trip}/{name} > Files/no such folder {id}"),
        )
        .unwrap_err();
    assert!(e.starts_with("files_folder"), "{e}");
    assert!(there.exists(), "nothing moved");
    for target in [format!("Desktop/{trip}"), format!("Files/{trip}"), trip.clone()] {
        b.input.open(&target).unwrap_or_else(|e| panic!("{target}: {e}"));
        let until = Instant::now() + Duration::from_secs(10);
        while !win::window::list()
            .iter()
            .any(|(_, w)| w.folder && w.title.contains(&trip))
        {
            assert!(Instant::now() < until, "{target}: {:?}", win::window::list());
            std::thread::sleep(Duration::from_millis(100));
        }
        let showing = win::window::list()
            .iter()
            .filter(|(h, w)| w.folder && win::shell::shows(*h, &dir))
            .count();
        assert_eq!(showing, 1, "{target}: a folder that is open is shown, not opened again");
        b.input.window("close", &trip).unwrap();
        std::thread::sleep(Duration::from_millis(500));
    }
    let _ = b.input.window("close", "Desktop");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The screen itself is recorded, the desktop included: a video is there when
/// it ends, and it is the last recording. With nothing being recorded, "stop"
/// presses nothing and says so.
#[test]
fn the_screen_is_recorded_and_the_video_is_there() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    // What every command result carries (CommandResult.device): the state
    // the brain goes by comes from the recorder, at each moment.
    assert_eq!(b.input.device().and_then(|d| d.recording), Some(false));
    let e = b.input.window("record_stop", "").unwrap_err();
    assert!(e.starts_with("recording_none"), "{e}");
    assert_eq!(
        b.input.device().and_then(|d| d.recording),
        Some(false),
        "a refused stop changes nothing"
    );
    let start = Instant::now();
    let started = b.input.window("record_start", "");
    if started.is_err() {
        // The recorder's own reason is in the app's log, not in the answer
        // (which is about the fallback that was tried after it).
        let log = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap())
            .join("Windolive")
            .join("app.log");
        let said = std::fs::read_to_string(&log).unwrap_or_default();
        for line in said.lines().filter(|l| l.contains("recorder")) {
            eprintln!("app.log: {line}");
        }
        eprintln!("record_start failed after {} ms", start.elapsed().as_millis());
    }
    assert_eq!(started.unwrap(), "record-start");
    eprintln!("record_start: {} ms", start.elapsed().as_millis());
    assert!(win::film::on());
    assert_eq!(b.input.device().and_then(|d| d.recording), Some(true));
    assert_eq!(b.input.window("record_start", "").unwrap(), "record-already");
    assert_eq!(
        b.input.device().and_then(|d| d.recording),
        Some(true),
        "a second start leaves it running"
    );
    std::thread::sleep(Duration::from_secs(2));
    let start = Instant::now();
    assert_eq!(b.input.window("record_stop", "").unwrap(), "record-stop");
    eprintln!("record_stop: {} ms", start.elapsed().as_millis());
    assert!(!win::film::on());
    assert_eq!(b.input.device().and_then(|d| d.recording), Some(false));
    let video = win::record::last().unwrap();
    let data = std::fs::read(&video).unwrap();
    eprintln!("{} bytes in {}", data.len(), video.display());
    assert!(video.file_name().unwrap().to_string_lossy().starts_with("Windolive "));
    assert!(data.len() > 1000 && &data[4..8] == b"ftyp", "an MP4");
    std::fs::remove_file(&video).unwrap();
    let e = b.input.window("record_stop", "").unwrap_err();
    assert!(e.starts_with("recording_none"), "{e}");
}

/// Asked for twice, Bluetooth stays on. The CI machine has none, and says so.
#[test]
fn bluetooth_is_switched_or_said_to_be_missing() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let start = Instant::now();
    let first = b.input.window("bluetooth_on", "");
    eprintln!("bluetooth_on: {first:?}, {} ms", start.elapsed().as_millis());
    match first {
        Ok(_) => assert_eq!(b.input.window("bluetooth_on", "").unwrap(), "bluetooth-was-so"),
        Err(e) => assert!(e.starts_with("radio"), "{e}"),
    }
}

/// A lesson names the app in front as `open` takes it.
#[test]
fn a_lesson_knows_the_app_in_front() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    b.input.open("Notepad").unwrap();
    let start = Instant::now();
    while win::teach::app_in_front() != "Notepad" && start.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(win::teach::app_in_front(), "Notepad");
    b.input.open(&win::teach::app_in_front()).unwrap();
    let _ = b.input.window("close", "Notepad");
}

/// The Recycle Bin is empty afterwards, and an empty one is no error.
#[test]
fn the_recycle_bin_is_emptied() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let file = std::env::temp_dir().join(format!("windolive-bin-{}.txt", std::process::id()));
    std::fs::write(&file, "x").unwrap();
    let to_bin = format!(
        "Add-Type -AssemblyName Microsoft.VisualBasic; \
         [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{}', 'OnlyErrorDialogs', 'SendToRecycleBin')",
        file.display()
    );
    let ran = Command::new("powershell")
        .args(["-NoProfile", "-Command", &to_bin])
        .status()
        .unwrap();
    assert!(ran.success() && !file.exists());
    eprintln!("in the Recycle Bin: {:?}", win::files::in_bin());
    b.input.window("empty_bin", "").unwrap();
    assert_eq!(win::files::in_bin(), Some(0));
    assert_eq!(b.input.window("empty_bin", "").unwrap(), "bin-was-empty");
}

/// A video that is being written counts as a recording; a finished one does
/// not. (Game Bar itself is not on the test machine.)
#[test]
fn a_recording_under_way_is_seen() {
    if !enabled() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("windolive-record-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(!win::record::writing_in(&dir));
    let video = std::fs::File::create(dir.join("a.mp4")).unwrap();
    assert!(win::record::writing_in(&dir));
    drop(video);
    assert!(!win::record::writing_in(&dir));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The pointer goes to where the change happens and clicks nothing; a click
/// by position on the taskbar, whose icons look alike, is refused.
#[test]
fn the_pointer_shows_the_change_and_never_clicks_the_taskbar_by_position() {
    if !enabled() {
        return;
    }
    use windolive_client_core::lines::Button;
    use windolive_client_core::plan::PlannedEvent;
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetCursorPos, GetWindowRect, SetCursorPos};
    use windows::core::w;

    win::init().unwrap();
    let _fx = fixture();
    let mut b = win::backends(None, false).unwrap();
    let pointer = || {
        let mut p = POINT::default();
        // SAFETY: a valid out structure.
        unsafe { GetCursorPos(&mut p) }.unwrap();
        (p.x, p.y)
    };
    // SAFETY: the fixture's own window, and the pointer of the test desktop.
    let main = unsafe { FindWindowW(w!("WindoliveFixture"), None) }.expect("the fixture window");
    b.input.window("front", "windolive-fixture").unwrap();
    let mut r = RECT::default();
    unsafe { GetWindowRect(main, &mut r) }.unwrap();
    let away = (r.left + 5, r.bottom + 40);
    unsafe { SetCursorPos(away.0, away.1) }.unwrap();
    let start = pointer();
    // Not the agent's pointer: it stays where the person left it.
    b.input.may_point(false);
    b.input.window("restore", "windolive-fixture").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(pointer(), start);

    b.input.may_point(true);
    let since = Instant::now();
    b.input.window("minimize", "windolive-fixture").unwrap();
    let took = since.elapsed();
    let at = pointer();
    eprintln!("minimize shown in {took:?}: {start:?} -> {at:?}, window {r:?}");
    assert!(
        (r.left..r.right).contains(&at.0) && (r.top..r.top + 60).contains(&at.1),
        "{at:?}"
    );
    assert!(took < Duration::from_millis(1500), "{took:?}");

    // SAFETY: reads where the taskbar is, when this desktop has one.
    let bar = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok().and_then(|h| {
        let mut r = RECT::default();
        unsafe { GetWindowRect(h, &mut r) }.ok().map(|()| r)
    });
    let Some(bar) = bar else {
        eprintln!("no taskbar here");
        return;
    };
    let (x, y) = (((bar.left + bar.right) / 2) as f64, ((bar.top + bar.bottom) / 2) as f64);
    let click = [
        PlannedEvent::MouseMove { x, y },
        PlannedEvent::MouseDown { button: Button::Left },
        PlannedEvent::MouseUp { button: Button::Left },
    ];
    let e = b.input.post(&click, Mode::Drive, None).unwrap_err();
    assert!(e.starts_with("taskbar_click"), "{e}");
}

/// A folder by name: opened, found again instead of opened twice, sorted,
/// minimized and closed.
#[test]
fn a_folder_is_opened_sorted_minimized_and_closed_by_name() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let folders = || {
        win::window::list()
            .into_iter()
            .filter(|(_, w)| w.folder)
            .collect::<Vec<_>>()
    };
    let before = folders().len();
    let since = Instant::now();
    let via = b.input.open("Downloads").unwrap();
    eprintln!("open Downloads: {via} in {} ms", since.elapsed().as_millis());
    let deadline = Instant::now() + Duration::from_secs(20);
    while folders().len() == before {
        assert!(Instant::now() < deadline, "no folder window: {:?}", win::window::list());
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_secs(1));
    eprintln!("folder windows: {:?}", folders());
    assert_eq!(
        b.input.open("التنزيلات").unwrap(),
        "open-switch",
        "shown, not opened twice"
    );
    assert_eq!(folders().len(), before + 1);
    for order in ["sort_name", "sort_date"] {
        let since = Instant::now();
        assert_eq!(b.input.window(order, "Downloads").unwrap(), "window-sort");
        eprintln!("{order}: {} ms", since.elapsed().as_millis());
    }
    let since = Instant::now();
    assert_eq!(b.input.open("Downloads").unwrap(), "open-switch");
    let took = since.elapsed();
    eprintln!("open Downloads again: {} ms", took.as_millis());
    assert!(took < Duration::from_secs(1), "{took:?}");
    b.input.window("minimize", "Downloads").unwrap();
    assert!(folders().iter().any(|(_, w)| w.minimized));
    b.input.window("close", "Downloads").unwrap();
    assert_eq!(folders().len(), before);
}

/// The question before a risky step, on a real desktop: Yes is off for the
/// first moment, then on and with the keyboard; the question closes itself
/// when its time is over or the task is stopped. In 0.9.7 Yes never came on
/// and the question never closed.
#[test]
fn the_question_can_be_answered_and_closes_itself() {
    if !enabled() {
        return;
    }
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, IsWindowEnabled, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VIRTUAL_KEY, VK_ESCAPE, VK_RETURN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        BM_CLICK, FindWindowExW, FindWindowW, GetForegroundWindow, IsWindowVisible, PostMessageW,
    };
    use windows::core::{HSTRING, w};

    static STOP: AtomicBool = AtomicBool::new(false);
    fn stop() -> bool {
        STOP.load(Ordering::SeqCst)
    }
    let open = |most_ms: u64| {
        std::thread::spawn(move || {
            let since = Instant::now();
            let yes = win::ask::ask(
                "أحذف الملف؟\nهذا يحذف.",
                "Notepad",
                true,
                Duration::from_millis(most_ms),
                stop,
            );
            (yes, since.elapsed())
        })
    };
    // SAFETY: finds and reads our own dialog's windows.
    let dialog = || {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            // The window exists a moment before its buttons do; it shows once they are there.
            if let Ok(h) = unsafe { FindWindowW(w!("#32770"), w!("WINDOLIVE")) }
                && unsafe { IsWindowVisible(h) }.as_bool()
            {
                return h;
            }
            assert!(Instant::now() < until, "the question did not open");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    fn button(h: HWND, text: &str) -> Option<HWND> {
        let text = HSTRING::from(text);
        let mut found = None;
        let mut look = vec![h];
        while let Some(parent) = look.pop() {
            let mut last = None;
            // SAFETY: walks the dialog's own child windows.
            while let Ok(child) = unsafe { FindWindowExW(Some(parent), last, None, None) } {
                let mut name = [0u16; 64];
                let n = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(child, &mut name) } as usize;
                if name[..n] == text[..] {
                    found = Some(child);
                }
                look.push(child);
                last = Some(child);
            }
        }
        found
    }
    let tap = |vk: VIRTUAL_KEY| {
        let rec = |flags: KEYBD_EVENT_FLAGS| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        // SAFETY: two complete key records.
        unsafe {
            SendInput(
                &[rec(Default::default()), rec(KEYEVENTF_KEYUP)],
                size_of::<INPUT>() as i32,
            )
        };
    };
    let parts = windolive_windows::app::question_parts("أحذف الملف؟\nهذا يحذف.", "Notepad", true);
    let settle = Duration::from_millis(win::ask::NOT_YET_MS as u64 + 900);

    // Enter at once is not an answer; Enter once Yes is on is a yes.
    let asked = open(30_000);
    let h = dialog();
    let yes = button(h, parts.yes).expect("a Yes button");
    // SAFETY: plain reads.
    assert!(!unsafe { IsWindowEnabled(yes) }.as_bool(), "Yes is off at first");
    tap(VK_RETURN);
    std::thread::sleep(settle);
    assert!(!asked.is_finished(), "a key already on its way answered it");
    assert!(unsafe { IsWindowEnabled(yes) }.as_bool(), "Yes came on");
    assert_eq!(unsafe { GetForegroundWindow() }, h, "it has the keyboard");
    tap(VK_RETURN);
    assert!(asked.join().unwrap().0, "Enter is Yes");

    // A click on Yes, a click on No, and Esc.
    for (text, want) in [(Some(parts.yes), true), (Some(parts.no), false), (None, false)] {
        let asked = open(30_000);
        let h = dialog();
        std::thread::sleep(settle);
        match text {
            Some(t) => {
                let b = button(h, t).expect("the button");
                // SAFETY: a click message to our own dialog's button.
                unsafe { PostMessageW(Some(b), BM_CLICK, WPARAM(0), LPARAM(0)) }.unwrap();
            }
            None => tap(VK_ESCAPE),
        }
        assert_eq!(asked.join().unwrap().0, want, "{text:?}");
    }

    // Nobody answers: it goes by itself, as a no.
    let (yes, took) = open(2_000).join().unwrap();
    eprintln!("unanswered question: closed after {} ms", took.as_millis());
    assert!(
        !yes && took >= Duration::from_millis(1_900) && took < Duration::from_secs(6),
        "{took:?}"
    );

    // The task is stopped: it goes at once.
    let asked = open(30_000);
    dialog();
    STOP.store(true, Ordering::SeqCst);
    let (yes, took) = asked.join().unwrap();
    assert!(!yes && took < Duration::from_secs(5), "{took:?}");
}

/// A new folder is made where it was asked for and shown; Ctrl+Z there is
/// never pressed by a plain key line, because it takes back the user's last
/// file change, whenever that was.
#[test]
fn a_new_folder_is_made_and_ctrl_z_leaves_files_alone() {
    if !enabled() {
        return;
    }
    use windolive_client_core::plan::PlannedEvent;
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let name = format!("windolive e2e {}", std::process::id());
    let line = format!("Downloads new folder {name}");
    assert_eq!(b.input.open(&line).unwrap(), "new-folder");
    let path = std::path::PathBuf::from(std::env::var("USERPROFILE").unwrap())
        .join("Downloads")
        .join(&name);
    assert!(path.is_dir(), "{path:?}");
    assert!(b.input.open(&line).unwrap_err().starts_with("folder_exists"));

    let until = Instant::now() + Duration::from_secs(20);
    while !win::shell::files_in_front() {
        assert!(Instant::now() < until, "no folder came to the front");
        let _ = b.input.window("front", "Downloads");
        std::thread::sleep(Duration::from_millis(300));
    }
    let key = |k: &str| k.to_string();
    let undo = [
        PlannedEvent::KeyDown { key: key("control") },
        PlannedEvent::KeyDown { key: key("z") },
        PlannedEvent::KeyUp { key: key("z") },
        PlannedEvent::KeyUp { key: key("control") },
    ];
    let refused = b.input.post(&undo, Mode::Drive, None).unwrap_err();
    assert!(refused.starts_with("files_undo"), "{refused}");
    assert!(path.is_dir());
    b.input.window("undo_files", "").expect("the line the user said yes to");
    std::fs::remove_dir(&path).unwrap();
    let _ = b.input.window("close", "Downloads");
}

/// Installed apps are listed the way Windows lists them, Store apps too, and
/// no shell is among them.
#[test]
fn installed_apps_are_listed_without_shells() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let since = Instant::now();
    let (apps, _) = win::launch::apps(true);
    eprintln!("{} apps in {} ms", apps.len(), since.elapsed().as_millis());
    let store: Vec<_> = apps
        .iter()
        .filter(|(_, t)| t.to_string().starts_with("shell:AppsFolder"))
        .map(|(n, _)| n.clone())
        .collect();
    eprintln!("from the apps folder: {store:?}");
    assert!(store.len() > 3, "the apps folder was read");
    assert!(
        !store.iter().any(|n| n.contains("PowerShell") || n == "Command Prompt"),
        "{store:?}"
    );
    eprintln!("taskbar: {:?}", win::shell::taskbar_buttons());
    // Once read, the list costs nothing: 0.9.7 read it again for every app.
    let since = Instant::now();
    let (again, _) = win::launch::apps(false);
    let took = since.elapsed();
    assert_eq!(again.len(), apps.len());
    assert!(took < Duration::from_millis(100), "{took:?}");
    let mut b = win::backends(None, false).unwrap();
    let e = b.input.open("Definitely Not Installed").unwrap_err();
    assert!(e.starts_with("open_not_found"), "{e}");
    for shell in ["cmd", "PowerShell", "Terminal"] {
        assert!(b.input.open(shell).unwrap_err().starts_with("denied"), "{shell}");
    }
}

/// A link that stayed registered after its app was removed is not taken for
/// the app (Windows answers it with error 31), and a Store app starts by its
/// id alone.
#[test]
fn a_leftover_link_is_no_app_and_a_store_app_starts_by_its_id() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let key = r"HKCU\Software\Classes\windolive-gone";
    let reg = |args: &[&str]| {
        let ok = std::process::Command::new("reg").args(args).status().unwrap().success();
        assert!(ok, "reg {args:?}");
    };
    reg(&["add", key, "/v", "URL Protocol", "/d", "", "/f"]);
    let gone = win::launch::answers("windolive-gone");
    reg(&["delete", key, "/f"]);
    assert!(!gone, "nothing answers a leftover link");
    assert!(win::launch::answers("ms-settings"), "Settings, a packaged app, answers");
    assert!(!win::launch::answers("windolive-never-there"));

    let (apps, _) = win::launch::apps(true);
    let prefix = windolive_windows::launch::APPS_FOLDER;
    let id = apps
        .iter()
        .filter_map(|(_, t)| t.to_string().strip_prefix(prefix).map(str::to_string))
        .find(|id| id.starts_with("windows.immersivecontrolpanel") && id.contains('!'))
        .expect("Settings is in the list of apps");
    win::launch::store_open(&id, "").expect("the Store's way opens it");
    let mut b = win::backends(None, false).unwrap();
    let _ = b.input.window("close", "Settings");
    let e = win::launch::store_open("Nobody.Here_1234567890abc!App", "").unwrap_err();
    assert!(e.starts_with("open: Windows could not open it (code 0x"), "{e}");
}

/// Windows can take the low-level hooks off without a word. Input they miss
/// is noticed, reported as the user's, and the hooks come back.
#[test]
fn hooks_that_windows_drops_silently_are_noticed_and_put_back() {
    if !enabled() {
        return;
    }
    use windolive_client_core::safety::UserEventKind;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_F24,
    };
    let key = || {
        let rec = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_F24,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0, // untagged: the user's
                },
            },
        };
        let inputs = [rec(KEYBD_EVENT_FLAGS(0)), rec(KEYEVENTF_KEYUP)];
        // SAFETY: two initialized keyboard records.
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    };
    let monitor = win::monitor::Monitor::start().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let _ = monitor.drain();

    // The hooks see a key while they are on.
    key();
    std::thread::sleep(Duration::from_millis(200));
    let mut seen = monitor.drain();
    // With live hooks nothing is reported as missed, however long we wait
    // (the hooks' tick and GetLastInputInfo's are one clock).
    std::thread::sleep(Duration::from_millis(1300));
    seen.extend(monitor.drain());
    std::thread::sleep(Duration::from_millis(300));
    seen.extend(monitor.drain());
    let kinds: Vec<UserEventKind> = seen.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [UserEventKind::KeyDown { escape: false }, UserEventKind::KeyUp],
        "the key down and up, nothing missed"
    );

    // Windows drops them silently; the next key goes unseen by the hooks.
    monitor.drop_hooks_silently();
    std::thread::sleep(Duration::from_millis(200));
    let count = win::monitor::user_input_count();
    key();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut reported = Vec::new();
    while Instant::now() < deadline && reported.is_empty() {
        std::thread::sleep(Duration::from_millis(200));
        reported = monitor.drain();
    }
    assert_eq!(reported.len(), 1, "one missed-input event: {reported:?}");
    assert_eq!(reported[0].kind, UserEventKind::KeyDown { escape: false });
    assert_eq!(reported[0].tag, 0, "it counts as the user's");
    assert!(win::monitor::user_input_count() > count, "a typed line stops too");
    assert_ne!(win::monitor::user_input_count(), u64::MAX, "the hooks came back");

    // Put back: the next key is seen by the hooks again.
    std::thread::sleep(Duration::from_millis(200));
    key();
    std::thread::sleep(Duration::from_millis(300));
    let again = monitor.drain();
    assert!(
        again
            .iter()
            .any(|e| matches!(e.kind, UserEventKind::KeyDown { escape: false })),
        "{again:?}"
    );
}

/// The app's Quit and Ctrl+C in the terminal stop a task the way Esc twice
/// does (`monitor::close`): the session sees Esc twice and lets go, a drive
/// command stops before it sends anything, the held key is let go, and no
/// new run starts.
#[test]
fn quit_and_ctrl_c_stop_the_task_as_esc_twice_does() {
    if !enabled() {
        return;
    }
    use windolive_client_core::plan::PlannedEvent;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    win::init().unwrap();
    let monitor = win::monitor::Monitor::start().unwrap();
    let mut b = win::backends(None, false).unwrap();
    // SAFETY: reads key state only.
    let lshift_down = || unsafe { GetAsyncKeyState(0xA0) } < 0;
    let hold = [PlannedEvent::KeyDown { key: "shift".into() }];
    assert_eq!(b.input.post(&hold, Mode::Drive, None).unwrap(), "hid-events");
    assert!(lshift_down());
    std::thread::sleep(Duration::from_millis(200));
    let _ = monitor.drain();

    win::monitor::close();

    // The session sees Esc twice: KillAll, its stop (lets go, tells the brain).
    let mut a = InputArbiter::new();
    let decisions: Vec<Decision> = monitor.drain().into_iter().map(|e| a.observe(e, true)).collect();
    assert!(decisions.contains(&Decision::KillAll), "{decisions:?}");
    // A drive command under way stops before its next input and lets go of
    // what the agent holds: shift is up in Windows, nothing is left held.
    let typed = [
        PlannedEvent::KeyDown { key: "a".into() },
        PlannedEvent::KeyUp { key: "a".into() },
    ];
    let err = b.input.post(&typed, Mode::Drive, None).unwrap_err();
    assert!(err.contains("closing"), "{err}");
    assert!(!lshift_down(), "shift is up again");
    assert!(b.input.held().is_empty());
    assert!(b.input.let_go().unwrap().is_empty(), "nothing is left to let go of");
    // No new run starts while the process closes.
    drop(monitor);
    let again = win::monitor::Monitor::start().err().unwrap_or_default();
    assert!(again.contains("closing"), "{again}");
}

/// The fixture's password field is painted over in Private-mode frames
/// before they are encoded, and its Name field is not.
#[test]
fn the_password_field_is_painted_over_in_frames() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let fx = fixture();
    let deadline = Instant::now() + Duration::from_secs(10);
    let target = loop {
        match win::find_target("windolive-fixture") {
            Ok(t) => break t,
            Err(e) if Instant::now() > deadline => panic!("{e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    assert_eq!(target.pid, fx.pid);
    let mut cap = win::capture::WinCapture::new(Some(target)).unwrap();
    let bounds = cap.display_bounds(1).unwrap();
    let scope = CaptureScope::Private {
        display: 1,
        binding: target,
        name: "windolive-fixture".into(),
    };
    let plan = privacy::plan_capture(&scope, bounds, &cap.windows()).unwrap();
    let f = cap.grab(1, &plan).unwrap();
    assert_eq!(f.owner, Some(target));
    let found = cap.last_secrets().clone();
    assert!(!found.incomplete, "the fixture answered UI Automation in time");
    assert_eq!(found.rects.len(), 1, "only the password field: {found:?}");
    let [_, _, w, h] = found.rects[0];
    assert!(w > 0.0 && h > 0.0, "{found:?}");
}

/// The icons on the desktop go and come back, asked twice or once.
#[test]
fn the_desktop_icons_are_hidden_and_shown() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    // What the user sees: the list that draws the icons.
    let drawn = || {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, IsWindowVisible};
        use windows::core::w;
        // SAFETY: plain searches among the desktop's own windows.
        unsafe {
            let mut host = None;
            for top in [w!("Progman"), w!("WorkerW")] {
                let mut h = None;
                while let Ok(next) = FindWindowExW(None, h, top, None) {
                    if let Ok(view) = FindWindowExW(Some(next), None, w!("SHELLDLL_DefView"), None) {
                        host = Some(view);
                    }
                    h = Some(next);
                }
            }
            let list = FindWindowExW(Some(host.expect("the desktop")), None, w!("SysListView32"), None).unwrap();
            IsWindowVisible(list).as_bool()
        }
    };
    let was = drawn();
    for (action, icons) in [
        ("hide_icons", false),
        ("hide_icons", false),
        ("show_icons", true),
        ("show_icons", true),
    ] {
        assert_eq!(b.input.window(action, "").unwrap(), "desktop-icons");
        let until = Instant::now() + Duration::from_secs(2);
        while drawn() != icons {
            assert!(
                Instant::now() < until,
                "{action}: the icons on the screen did not follow"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if !was {
        b.input.window("hide_icons", "").unwrap();
    }
}

/// "Save it on the desktop as X": one line, the file is on the disk, and a
/// second time never replaces it.
#[test]
fn a_document_is_saved_by_name() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    // As in the app, which never sends a key without its input hooks: a
    // second press of the shortcut inside one command is refused without
    // them ("the input hooks are lost"), which is what this test met once.
    let _monitor = win::monitor::Monitor::start().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let name = format!("قصيدة {}", std::process::id());
    let desktop = PathBuf::from(std::env::var("USERPROFILE").unwrap()).join("Desktop");
    let file = desktop.join(format!("{name}.txt"));
    let mut app = Command::new("notepad.exe").spawn().unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while b.input.window("front", "Notepad").is_err() {
        assert!(
            Instant::now() < until,
            "Notepad did not open: {:?}",
            win::window::list()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    // Notepad's window is listed before it takes keys on a machine that
    // starts it for the first time: the person saves a document they have
    // been writing in, not one that is still loading.
    std::thread::sleep(Duration::from_secs(3));
    let line = format!("Desktop/{name}");
    let since = Instant::now();
    let saved = b.input.window("save_as", &line);
    eprintln!(
        "window save_as: {saved:?} in {} ms; front {:?}",
        since.elapsed().as_millis(),
        win::window::list().first()
    );
    let there = file.exists();
    let again = b.input.window("save_as", &line);
    // A folder with that very name beside it: the file goes next to it, with
    // its ending (0.9.18: Windows opened the folder and saved nothing).
    let twin = format!("مجلد {}", std::process::id());
    std::fs::create_dir_all(desktop.join(&twin)).unwrap();
    let beside = b.input.window("save_as", &format!("Desktop/{twin}"));
    let twin_file = desktop.join(format!("{twin}.txt"));
    let twin_there = twin_file.is_file();
    let _ = std::fs::remove_file(&twin_file);
    let _ = std::fs::remove_dir_all(desktop.join(&twin));
    let _ = b.input.window("close", "Notepad");
    let _ = app.kill();
    let _ = app.wait();
    let _ = std::fs::remove_file(&file);
    assert_eq!(saved.unwrap(), "save-as", "{:?}", win::window::list());
    assert!(there);
    assert!(again.unwrap_err().starts_with("save_exists"));
    assert_eq!(beside.unwrap(), "save-as");
    assert!(twin_there);
}

/// 0.9.16 on a real PC, seen in a screen recording: a note with a line of
/// text in it was saved "into a folder under a name". The Save as window
/// showed the whole path in its name field and closed, and the note was on
/// the Desktop under the name Notepad suggests (its first line), not in the
/// folder. The test above saves an empty note, which has no suggested name.
/// (The runners have the older Notepad; see the first save below.)
#[test]
fn a_written_note_is_saved_into_a_folder_under_the_name_asked() {
    if !enabled() {
        return;
    }
    use windolive_client_core::plan::PlannedEvent;

    win::init().unwrap();
    let _monitor = win::monitor::Monitor::start().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let id = std::process::id();
    let first = format!("سطر {id}");
    let folder = format!("رحلة {id}");
    let name = format!("الأسعار {id}");
    let desktop = PathBuf::from(std::env::var("USERPROFILE").unwrap()).join("Desktop");
    let dir = desktop.join(&folder);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = Command::new("notepad.exe").spawn().unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while b.input.window("front", "Notepad").is_err() {
        assert!(
            Instant::now() < until,
            "Notepad did not open: {:?}",
            win::window::list()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_secs(3)); // listed before it takes keys
    let _ = b
        .input
        .post(&[PlannedEvent::Unicode { text: first.clone() }], Mode::Drive, None);
    std::thread::sleep(Duration::from_secs(1));
    // The Notepad of Windows 11 opens its Save as window with a name of its
    // own in the field (the note's first line). The Notepad here does that
    // only for a note that has a file already, so the note is saved once
    // first: the second Save as then opens with that file's name filled in.
    let once = b.input.window("save_as", &format!("Desktop/{first}"));
    std::thread::sleep(Duration::from_secs(1));
    let saved = b.input.window("save_as", &format!("Desktop/{folder}/{name}"));
    std::thread::sleep(Duration::from_secs(1));
    let named = |d: &std::path::Path, stem: &str| -> Vec<String> {
        std::fs::read_dir(d)
            .map(|all| {
                all.flatten()
                    .map(|f| f.file_name().to_string_lossy().into_owned())
                    .filter(|f| f.starts_with(stem))
                    .collect()
            })
            .unwrap_or_default()
    };
    let inside = named(&dir, &name);
    let strays = named(&desktop, &first);
    eprintln!(
        "window save_as: {saved:?}; in the folder {inside:?}; on the Desktop {strays:?}; windows {:?}",
        win::window::list()
    );
    let _ = b.input.window("close", "Notepad");
    let _ = app.kill();
    let _ = app.wait();
    for f in &strays {
        let _ = std::fs::remove_file(desktop.join(f));
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(once.unwrap(), "save-as");
    assert_eq!(strays.len(), 1, "the first save, and nothing else: {strays:?}");
    assert_eq!(saved.unwrap(), "save-as");
    assert_eq!(inside.len(), 1, "{inside:?}");
}

/// 0.9.13 on a real PC: an Arabic sentence came out of Notepad with letters
/// repeated and others missing, and was reported as written. The text is
/// typed as the client types it and read back from the box that has the
/// keyboard, which is how "written" is now known; a copy is known by the
/// clipboard.
#[test]
fn arabic_typed_into_notepad_is_read_back_as_it_was_typed() {
    if !enabled() {
        return;
    }
    use windolive_client_core::backend::typed_state;
    use windolive_client_core::plan::PlannedEvent;

    win::init().unwrap();
    // The hooks run as in the app: a line that takes longer than a second
    // to type is stopped when nothing watches for the user's own keys.
    let _monitor = win::monitor::Monitor::start().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let mut app = Command::new("notepad.exe").spawn().unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while b.input.window("front", "Notepad").is_err() {
        assert!(
            Instant::now() < until,
            "Notepad did not open: {:?}",
            win::window::list()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_secs(3)); // listed before it takes keys
    let text = format!(
        "جملة جميلة في مستند جديد، رقم {} وكلمات مثل: مرحباً بالعالم!",
        std::process::id()
    );
    // 0.9.17: the text goes over in one paste. What the person had copied
    // is on the clipboard again afterwards.
    let had = format!("copied before, {}", std::process::id());
    assert!(win::paste::put(&had), "the clipboard could not be set");
    let before = b.input.focused_text();
    let typed = b
        .input
        .post(&[PlannedEvent::Unicode { text: text.clone() }], Mode::Drive, None);
    let holds = win::paste::keep().and_then(|kept| kept.text());
    let mut after = None;
    let mut state = "unread";
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        after = b.input.focused_text();
        state = typed_state(before.as_deref(), after.as_deref(), &text);
        if state == "seen" {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    // A copy of all of it changes the clipboard's count; the count is what
    // "copied" is said from.
    let key = |k: &str, down: bool| {
        if down {
            PlannedEvent::KeyDown { key: k.into() }
        } else {
            PlannedEvent::KeyUp { key: k.into() }
        }
    };
    let combo = |k: &str| {
        vec![
            key("control", true),
            key(k, true),
            key(k, false),
            key("control", false),
            PlannedEvent::Sleep { ms: 300 },
        ]
    };
    let _ = b.input.post(&combo("a"), Mode::Drive, None);
    let count = b.input.clipboard_count();
    let _ = b.input.post(&combo("c"), Mode::Drive, None);
    let copied = b.input.clipboard_count();
    // Nothing is left behind for the Notepad of another test to restore.
    let _ = b.input.post(
        &[
            key("delete", true),
            key("delete", false),
            PlannedEvent::Sleep { ms: 300 },
        ],
        Mode::Drive,
        None,
    );
    let _ = b.input.window("close", "Notepad");
    let _ = app.kill();
    let _ = app.wait();
    eprintln!(
        "typed: {typed:?}; before {:?}; after {} chars; state {state}; clipboard {count:?} -> {copied:?}",
        before.as_deref().map(str::len),
        after.as_deref().map_or(0, |t| t.chars().count())
    );
    assert_eq!(typed.unwrap(), "paste");
    assert_eq!(state, "seen", "typed {text:?}, read {after:?}");
    assert_eq!(
        after.as_deref().map(str::trim_end),
        Some(text.as_str()),
        "letter for letter"
    );
    assert_eq!(holds.as_deref(), Some(had.as_str()), "the clipboard holds what it held");
    assert!(
        count.is_some() && copied.is_some() && count != copied,
        "{count:?} -> {copied:?}"
    );
}

/// "The second window" is the one behind the one in front, also while Task
/// View is open; and what Task View is, for the log.
#[test]
fn a_window_is_picked_by_its_place() {
    if !enabled() {
        return;
    }
    use windolive_client_core::plan::PlannedEvent;
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    for f in ["Downloads", "Documents"] {
        b.input.open(f).unwrap();
        std::thread::sleep(Duration::from_secs(2));
    }
    let titles = || {
        win::window::list()
            .into_iter()
            .map(|(h, w)| (h, w.title))
            .collect::<Vec<_>>()
    };
    let before = titles();
    eprintln!("windows: {before:?}");
    assert_eq!(b.input.window("front", "#2").unwrap(), "window-front");
    assert_eq!(win::window::front(), before[1].0, "{:?}", titles());
    assert!(
        b.input
            .window("front", "#90")
            .unwrap_err()
            .starts_with("window_not_found")
    );

    let before = titles();
    let key = |down: bool, key: &str| match down {
        true => PlannedEvent::KeyDown { key: key.into() },
        false => PlannedEvent::KeyUp { key: key.into() },
    };
    let task_view = [key(true, "cmd"), key(true, "tab"), key(false, "tab"), key(false, "cmd")];
    b.input.post(&task_view, Mode::Drive, None).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let front = win::window::front();
    let class = win::probe::class_name(win::probe::hwnd(front));
    eprintln!("task view: class {class:?}, list {:?}", titles());
    b.input.window("front", "#2").unwrap();
    assert_eq!(win::window::front(), before[1].0, "{:?}", titles());
    for f in ["Downloads", "Documents"] {
        let _ = b.input.window("close", f);
    }
}

/// Why no Edge window came: every window its processes have, and the screen.
fn edge_evidence() {
    for w in win::probe::raw_windows() {
        let exe = win::probe::image_path(w.pid).unwrap_or_default();
        if exe.to_ascii_lowercase().ends_with("msedge.exe") {
            eprintln!("{w:?} title {:?}", win::probe::title(w.hwnd));
        }
    }
    let screen = "Add-Type -A System.Windows.Forms,System.Drawing; \
        $s=[Windows.Forms.Screen]::PrimaryScreen.Bounds; \
        $b=New-Object Drawing.Bitmap $s.Width,$s.Height; \
        [Drawing.Graphics]::FromImage($b).CopyFromScreen(0,0,0,0,$b.Size); \
        $m=New-Object IO.MemoryStream; $b.Save($m,[Drawing.Imaging.ImageFormat]::Jpeg); \
        '=== JPG edge'; [Convert]::ToBase64String($m.ToArray())";
    let out = Command::new("powershell")
        .args(["-NoProfile", "-Command", screen])
        .output();
    eprintln!(
        "{}",
        out.map_or_else(|e| e.to_string(), |o| String::from_utf8_lossy(&o.stdout).to_string())
    );
}

/// "Search for X in Edge": Edge itself opens on the results, whatever the
/// default browser is.
#[test]
fn a_search_opens_in_the_browser_that_was_named() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let edge = || {
        win::window::list()
            .into_iter()
            .filter(|(_, w)| w.exe.eq_ignore_ascii_case("msedge.exe"))
            .collect::<Vec<_>>()
    };
    let before = edge().len();
    let since = Instant::now();
    let via = b.input.open("Edge search الطقس في الرياض");
    eprintln!("Edge search: {via:?} in {} ms", since.elapsed().as_millis());
    via.unwrap();
    // A cold Edge on the test machine has taken over 30 seconds to show itself.
    let until = Instant::now() + Duration::from_secs(120);
    while edge().len() == before {
        if Instant::now() > until {
            edge_evidence();
            panic!("Edge did not open: {:?}", win::window::list());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    eprintln!("Edge was there after {} ms", since.elapsed().as_millis());
    std::thread::sleep(Duration::from_secs(3));
    eprintln!("edge windows: {:?}", edge());
    assert!(b.input.open("Edge link file:///C:/Windows").is_err());
    let _ = b.input.window("close", "Edge");
}

/// The buttons of the teach bar on a real recording: the last step goes, and
/// nothing done during a pause is in the lesson.
#[test]
fn a_lesson_forgets_the_last_step_and_sees_nothing_while_paused() {
    if !enabled() {
        return;
    }
    use std::sync::{Arc, Mutex};
    use windolive_client_core::lines::Button;
    use windolive_client_core::plan::PlannedEvent;
    use windolive_windows::teach::steps;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, GetWindowRect};
    use windows::core::w;

    win::init().unwrap();
    let _fx = fixture();
    let deadline = Instant::now() + Duration::from_secs(10);
    let target = loop {
        match win::find_target("windolive-fixture") {
            Ok(t) => break t,
            Err(e) if Instant::now() > deadline => panic!("{e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    // Where the name field is on screen.
    let mut r = RECT::default();
    // SAFETY: reads windows of the fixture this test started.
    unsafe {
        let main = FindWindowW(w!("WindoliveFixture"), None).expect("the fixture window");
        let edit = FindWindowExW(Some(main), None, w!("EDIT"), None).expect("the name field");
        GetWindowRect(edit, &mut r).unwrap();
    }
    let press = |vk: u16| {
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
        // SAFETY: two initialized keyboard records.
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(40));
    };

    win::teach::watch_injected(true);
    let told: Arc<Mutex<Vec<win::teach::Watch>>> = Arc::default();
    let tell = told.clone();
    let watcher = std::thread::spawn(move || win::teach::record(|w| tell.lock().unwrap().push(w.clone())));
    let now = || told.lock().unwrap().last().cloned().unwrap_or_default();
    let until = |what: &str, ok: &dyn Fn(&win::teach::Watch) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while !ok(&now()) {
            assert!(Instant::now() < end, "{what}: {:?}", told.lock().unwrap());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // The hooks are in place a moment after `record` begins.
    std::thread::sleep(Duration::from_millis(1500));
    let mut b = win::backends(Some(target), false).unwrap();
    let click = [
        PlannedEvent::MouseMove {
            x: f64::from(r.left + r.right) / 2.0,
            y: f64::from(r.top + r.bottom) / 2.0,
        },
        PlannedEvent::MouseDown { button: Button::Left },
        PlannedEvent::MouseUp { button: Button::Left },
    ];
    b.input.post(&click, Mode::Drive, Some(target)).unwrap();
    let typed = |t: &'static str| move |w: &win::teach::Watch| w.last.as_deref() == Some(t);
    until("the click", &|w| {
        w.last.as_deref().is_some_and(|l| l.starts_with("click "))
    });
    for vk in [0x41, 0x42] {
        press(vk); // a, b
    }
    until("typing", &typed("type \"ab\""));
    let before = now().steps;
    win::teach::undo();
    until("the last step is gone", &|w| w.steps == before - 1);

    win::teach::pause();
    until("the pause", &|w| w.paused);
    for vk in [0x58, 0x59] {
        press(vk); // x, y: not watched
    }
    win::teach::pause();
    until("going on", &|w| !w.paused);
    for vk in [0x43, 0x44] {
        press(vk); // c, d
    }
    until("typing again", &typed("type \"cd\""));
    press(0x1B);
    press(0x1B);
    let events = watcher.join().unwrap().unwrap();
    win::teach::watch_injected(false);
    let all = steps(&events);
    assert!(all.iter().any(|s| s.starts_with("click ")), "{all:?}");
    assert_eq!(all.last().map(String::as_str), Some("type \"cd\""), "{all:?}");
    let typed: Vec<&String> = all.iter().filter(|s| s.starts_with("type ")).collect();
    assert_eq!(
        typed.len(),
        1,
        "what was undone or done in the pause is not in it: {all:?}"
    );
}

/// "دروسي": the page opens with a card for each lesson, and its buttons do
/// what they say. Nothing here writes: the files are the brain's.
#[test]
fn my_lessons_page_changes_steps_with_its_buttons() {
    if !enabled() {
        return;
    }
    use win::lessons as page;
    use win::shots::pump;
    use windolive_windows::lessons::{Lesson, What};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;

    win::init().unwrap();
    // SAFETY: plain query.
    let module = unsafe { GetModuleHandleW(None) }.unwrap();
    page::create(module.into()).unwrap();
    let steps = ["open \"Notepad\"", "type \"hello\"", "press return"];
    // Enough of them that the page scrolls.
    let mut all = vec![Lesson {
        name: "weekly report".into(),
        what: What::Shown(steps.map(String::from).to_vec()),
    }];
    all.extend((0..12).map(|i| Lesson {
        name: format!("phrase {i}"),
        what: What::Said("open Downloads".into()),
    }));
    page::open(all);
    pump(300);
    assert!(page::window().is_some(), "the page did not open");
    assert!(page::press("rename", 11), "the last card has its buttons");
    pump(200);
    assert!(page::press("drop", 0), "a name is written in place");
    pump(200);

    assert!(page::press("edit", 0));
    pump(200);
    assert_eq!(page::draft().unwrap(), steps);
    assert!(!page::press("save", 0), "nothing to save yet");
    assert!(!page::press("up", 0), "the first step cannot go up");
    assert!(!page::press("change", 2), "a key has no words to change");
    assert!(page::press("change", 1));
    pump(200);
    page::write("good morning");
    assert!(page::press("keep", 0));
    pump(200);
    assert!(page::press("down", 0));
    pump(200);
    assert!(page::press("remove", 2));
    pump(200);
    assert_eq!(page::draft().unwrap(), ["type \"good morning\"", "open \"Notepad\""]);
    assert!(page::press("remove", 0));
    pump(200);
    assert!(!page::press("remove", 0), "a lesson keeps one step");
    assert!(page::press("back", 0));
    pump(200);
    assert!(page::draft().is_none());
    page::close();
    pump(100);
    assert!(page::window().is_none());
}

/// Acceptance 1, on a real desktop: a program is opened by its name, by the
/// client alone. No brain and no model are part of this process.
#[test]
fn acceptance_a_program_really_opens_by_its_name() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let chrome = || {
        win::window::list()
            .into_iter()
            .filter(|(_, w)| w.exe.eq_ignore_ascii_case("chrome.exe"))
            .count()
    };
    let before = chrome();
    let since = Instant::now();
    let via = b.input.open("Chrome");
    eprintln!("open Chrome: {via:?} in {} ms", since.elapsed().as_millis());
    via.unwrap();
    let until = Instant::now() + Duration::from_secs(120);
    while chrome() == before {
        assert!(Instant::now() < until, "Chrome did not open: {:?}", win::window::list());
        std::thread::sleep(Duration::from_millis(300));
    }
    eprintln!("Chrome's window was there after {} ms", since.elapsed().as_millis());
    // Leave the desktop as it was found: the tests after this one need their
    // own window in front. A first run of Chrome can open a second window
    // after the first is closed, so on a machine that had no Chrome open the
    // processes this test started are always ended.
    let closed = b.input.window("close", "Chrome");
    let until = Instant::now() + Duration::from_secs(10);
    while chrome() > before && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(300));
    }
    eprintln!(
        "close Chrome: {closed:?}, {} of its windows left",
        chrome() - before.min(chrome())
    );
    if before == 0 {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/IM", "chrome.exe"])
            .output();
        let until = Instant::now() + Duration::from_secs(10);
        while chrome() > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    assert_eq!(chrome(), before, "Chrome was left open: {:?}", win::window::list());
}

/// Acceptance 2, on a real desktop: "make a folder named Projects" leaves a
/// folder of that name on the disk, and a second one is refused, not faked.
#[test]
fn acceptance_a_folder_named_projects_is_really_there() {
    if !enabled() {
        return;
    }
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let path = std::path::PathBuf::from(std::env::var("USERPROFILE").unwrap())
        .join("Downloads")
        .join("Projects");
    assert!(!path.exists(), "the test machine already has {path:?}");
    assert_eq!(b.input.open("Downloads new folder Projects").unwrap(), "new-folder");
    assert!(path.is_dir(), "{path:?}");
    assert!(
        b.input
            .open("Downloads new folder Projects")
            .unwrap_err()
            .starts_with("folder_exists")
    );
    std::fs::remove_dir(&path).unwrap();
}

/// "اخفي شاشة ابدأ": Start is closed when it is open, and nothing at all is
/// pressed when it is not (Esc in another window would cancel something).
#[test]
fn the_start_menu_is_closed_and_nothing_else_is_touched() {
    if !enabled() {
        return;
    }
    use windolive_client_core::plan::PlannedEvent;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsWindow};
    use windows::core::w;

    win::init().unwrap();
    let _fx = fixture();
    let mut b = win::backends(None, false).unwrap();
    // SAFETY: finds the fixture's own top-level window.
    let main = unsafe { FindWindowW(w!("WindoliveFixture"), None) }.expect("the fixture window");
    assert!(!win::window::start_open());
    assert_eq!(b.input.window("close", "Start").unwrap(), "start-closed");
    assert!(
        unsafe { IsWindow(Some(main)) }.as_bool(),
        "the window in front was left alone"
    );

    let win_key = [
        PlannedEvent::KeyDown { key: "cmd".into() },
        PlannedEvent::KeyUp { key: "cmd".into() },
    ];
    b.input.post(&win_key, Mode::Drive, None).unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    while !win::window::start_open() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    if !win::window::start_open() {
        // A runner without a shell that shows Start: the closed case above is what could be checked.
        eprintln!("Start did not open on this machine");
        return;
    }
    assert_eq!(b.input.window("minimize", "Start").unwrap(), "start-close");
    assert!(!win::window::start_open());
    assert!(unsafe { IsWindow(Some(main)) }.as_bool());
}

/// A copy of the extension with the public key of id.pub.pem in its
/// manifest, as the installer ships it: that key gives it the id the bridge
/// lets in, whatever folder it is loaded from.
fn keyed_extension(source: &std::path::Path, into: &std::path::Path) -> PathBuf {
    let dir = into.join("extension");
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["background.js", "page.js"] {
        std::fs::copy(source.join(f), dir.join(f)).unwrap();
    }
    let key: String = std::fs::read_to_string(source.join("id.pub.pem"))
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .map(str::trim)
        .collect();
    let marker = "\"manifest_version\": 3,";
    let manifest = std::fs::read_to_string(source.join("manifest.json")).unwrap();
    assert!(manifest.contains(marker));
    std::fs::write(
        dir.join("manifest.json"),
        manifest.replacen(marker, &format!("{marker}\n  \"key\": \"{key}\","), 1),
    )
    .unwrap();
    dir
}

/// Takes the test's native messaging entries out of the registry again.
struct BridgeKeys(Vec<String>);
impl Drop for BridgeKeys {
    fn drop(&mut self) {
        for k in &self.0 {
            let _ = Command::new("reg").args(["delete", k, "/f"]).output();
        }
    }
}

/// The whole path of the browser extension on a real Windows desktop: a
/// Chrome for Testing with the extension loaded, the bridge it starts, the
/// app's page server, UI Automation's tree with the page put in, and a field
/// filled and a button pressed inside the page. (Chrome and Edge themselves
/// no longer load an extension from a folder by a switch, so the test uses
/// the build Google publishes for tests: the same browser otherwise.)
#[test]
fn a_page_is_read_and_filled_from_inside_the_browser() {
    if !enabled() {
        return;
    }
    let Some(chrome) = std::env::var_os("WINDOLIVE_CHROME_FOR_TESTING") else {
        eprintln!("skipped: set WINDOLIVE_CHROME_FOR_TESTING to a Chrome for Testing chrome.exe");
        return;
    };
    win::init().unwrap();
    let root = repo();
    let bridge = root.join("clients/target/debug/windolive-page-bridge.exe");
    assert!(
        bridge.exists(),
        "build the bridge first: cargo build -p windolive-page-bridge"
    );
    let dir = std::env::temp_dir().join(format!("windolive-ext-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let host = dir.join("com.windolive.page.json");
    std::fs::write(
        &host,
        serde_json::json!({
            "name": "com.windolive.page",
            "description": "Windolive (test)",
            "path": bridge,
            "type": "stdio",
            "allowed_origins": ["chrome-extension://haafabecnnkbecdkjgloddhlodjhjadi/"],
        })
        .to_string(),
    )
    .unwrap();
    // Where a Chromium, a Chrome for Testing and a Chrome look for it.
    let keys = BridgeKeys(
        ["Chromium", r"Google\Chrome for Testing", r"Google\Chrome"]
            .iter()
            .map(|b| format!(r"HKCU\Software\{b}\NativeMessagingHosts\com.windolive.page"))
            .collect(),
    );
    for k in &keys.0 {
        let out = Command::new("reg")
            .args(["add", k, "/ve", "/t", "REG_SZ", "/d"])
            .arg(&host)
            .arg("/f")
            .output()
            .unwrap();
        assert!(out.status.success(), "{k}: {}", String::from_utf8_lossy(&out.stderr));
    }
    // The app's side listens before the browser starts.
    win::listen_for_pages();
    let extension = keyed_extension(&root.join("clients/chrome-extension"), &dir);
    let page = root.join("clients/chrome-extension/test/fixture.html");
    let _browser = Proc(
        Command::new(&chrome)
            .arg(format!("--user-data-dir={}", dir.join("profile").display()))
            .arg(format!("--load-extension={}", extension.display()))
            .arg(format!("--disable-extensions-except={}", extension.display()))
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--window-size=1100,800",
                "--window-position=40,40",
            ])
            .arg(format!("file:///{}", page.display().to_string().replace('\\', "/")))
            .stdin(Stdio::null())
            .spawn()
            .expect("Chrome for Testing"),
    );
    let until = Instant::now() + Duration::from_secs(90);
    let target = loop {
        match win::find_target("chrome") {
            Ok(t) => break t,
            Err(e) if Instant::now() > until => panic!("the browser did not show a window: {e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    };
    let mut b = win::backends(Some(target), false).unwrap();
    let (region, frame) = ([0.0, 0.0, 4000.0, 3000.0], [4000u32, 3000u32]);
    // Only the page says what a field's placeholder is: UI Automation's
    // nodes carry none. So a placeholder in the table is the page's word.
    let until = Instant::now() + Duration::from_secs(120);
    let table = loop {
        let tree = b.ax.tree(target, region, frame).unwrap();
        let (table, _) = privacy::element_table(&tree, target, frame);
        if table.iter().any(|e| e.placeholder.as_deref() == Some("مدينة المغادرة")) {
            break table;
        }
        if Instant::now() > until {
            panic!(
                "the page never came through the extension; UI Automation read: {:?}",
                table
                    .iter()
                    .map(|e| (&e.role, &e.title, &e.label, e.x, e.y, e.w, e.h))
                    .collect::<Vec<_>>()
            );
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let named = |t: &[AxElement], role: &str, name: &str| -> AxElement {
        t.iter()
            .find(|e| e.role == role && (e.title.as_deref() == Some(name) || e.label.as_deref() == Some(name)))
            .unwrap_or_else(|| {
                panic!(
                    "no {role} {name} in {:?}",
                    t.iter().map(|e| (&e.role, &e.title, &e.label)).collect::<Vec<_>>()
                )
            })
            .clone()
    };
    eprintln!(
        "page controls: {:?}",
        table
            .iter()
            .map(|e| (&e.role, &e.title, &e.label, e.x, e.y))
            .collect::<Vec<_>>()
    );
    // The browser's own controls are still UI Automation's: more than the page is there.
    assert!(
        table.iter().any(|e| e.page.is_none() && e.role != "window"),
        "no browser controls left: {table:?}"
    );
    // The password box and what is in it are nowhere.
    assert!(!format!("{table:?}").contains("hunter2"));
    assert!(!table.iter().any(|e| e.label.as_deref() == Some("كلمة السر")));
    assert!(!table.iter().any(|e| e.title.as_deref() == Some("تحت الغطاء")));

    assert_eq!(
        b.ax.act(
            target,
            &named(&table, "field", "من"),
            &AxAction::Insert("الرياض".into())
        ),
        Ok("page-insert")
    );
    assert_eq!(
        b.ax.act(target, &named(&table, "field", "إلى"), &AxAction::Insert("جدة".into())),
        Ok("page-insert")
    );
    assert_eq!(
        b.ax.act(
            target,
            &named(&table, "field", "اسم المسافر"),
            &AxAction::Insert("سامي".into())
        ),
        Ok("page-insert")
    );
    assert_eq!(
        b.ax.act(target, &named(&table, "button", "ابحث"), &AxAction::Press),
        Ok("page-press")
    );
    // The browser's own bar is still acted on by UI Automation, not by the page.
    let tree = b.ax.tree(target, region, frame).unwrap();
    let (after, _) = privacy::element_table(&tree, target, frame);
    assert!(
        after
            .iter()
            .any(|e| e.role == "text" && e.title.as_deref() == Some("بحث: الرياض > جدة")),
        "the search did not run with what was filled in: {:?}",
        after
            .iter()
            .filter(|e| e.role == "text")
            .map(|e| &e.title)
            .collect::<Vec<_>>()
    );
    assert_eq!(named(&after, "field", "من").value.as_deref(), Some("الرياض"));
    // The field that keeps its own state kept the text after losing the focus.
    assert_eq!(named(&after, "field", "اسم المسافر").value.as_deref(), Some("سامي"));
    // A control found by a pointer click sits where the page said: the
    // field's rectangle is inside the browser window's.
    let from = named(&after, "field", "من");
    let window = win::window::list()
        .into_iter()
        .find(|(_, w)| w.exe.eq_ignore_ascii_case("chrome.exe"));
    eprintln!("field at {:?}, window {:?}", (from.x, from.y, from.w, from.h), window);
    assert!(
        from.w > 20 && from.h > 10 && from.x >= 40 && from.y >= 40 && from.x < 1140 && from.y < 840,
        "{from:?}"
    );
    drop(keys);
    let _ = std::fs::remove_dir_all(&dir);
}
