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
