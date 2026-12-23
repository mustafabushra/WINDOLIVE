//! The page server and `PagedAx` against a scripted bridge: no browser.
//! (`page_browser.rs` runs the same path through a real Chromium.)

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windolive_client_core::backend::{Accessibility, AxAction};
use windolive_client_core::page::{PageRead, PageServer, PagedAx, locate, merge, page_nodes, page_titles};
use windolive_client_core::privacy::{AxNode, TargetBinding, element_table};
use windolive_client_core::protocol::AxElement;

const ME: TargetBinding = TargetBinding {
    pid: 10,
    start_time: 99,
};

fn node(role: &str, title: &str, rect: [i64; 4], children: Vec<AxNode>) -> AxNode {
    AxNode {
        role: role.into(),
        title: (!title.is_empty()).then(|| title.to_string()),
        label: None,
        placeholder: None,
        id: None,
        value: None,
        enabled: true,
        secure: false,
        owner: Some(ME),
        rect,
        dialog: false,
        children,
    }
}

/// A browser window: an address bar, and a page with what UI Automation
/// read of it (a button, and a frame from another site with a card field).
fn window(title: &str) -> AxNode {
    node(
        "window",
        "browser",
        [0, 0, 1000, 800],
        vec![
            node("field", "Address and search bar", [100, 40, 600, 30], vec![]),
            node(
                "document",
                title,
                [0, 100, 1000, 700],
                vec![
                    node("button", "seen from outside", [5, 105, 50, 20], vec![]),
                    node(
                        "group",
                        "",
                        [0, 400, 400, 100],
                        vec![node(
                            "document",
                            "pay",
                            [0, 400, 400, 100],
                            vec![node("field", "Card holder", [10, 410, 200, 30], vec![])],
                        )],
                    ),
                ],
            ),
        ],
    )
}

fn page(title: &str, focused: bool) -> Value {
    json!({
        "ok": true, "generation": 3, "title": title, "view": [500.0, 350.0], "tab": 7, "focused": focused,
        "dialogs": [{"title": "Remove trip"}],
        "nodes": [
            {"n": 0, "role": "field", "label": "From", "placeholder": "City", "rect": [10.0, 10.0, 100.0, 20.0], "enabled": true},
            {"n": 1, "role": "secure", "rect": [10.0, 40.0, 100.0, 20.0]},
            {"n": 2, "role": "button", "title": "Search", "rect": [10.0, 70.0, 60.0, 20.0], "enabled": true},
            {"role": "text", "title": "Remove trip 12? It cannot be undone.", "rect": [10.0, 200.0, 200.0, 20.0], "dialog": 0},
            {"n": 3, "role": "button", "title": "OK", "rect": [10.0, 230.0, 40.0, 20.0], "enabled": true, "dialog": 0}
        ]
    })
}

fn read(title: &str) -> PageRead {
    serde_json::from_value(page(title, true)).unwrap()
}

fn table(tree: &[AxNode]) -> Vec<AxElement> {
    element_table(tree, ME, [1000, 800]).0
}

fn named<'a>(t: &'a [AxElement], name: &str) -> &'a AxElement {
    t.iter()
        .find(|e| e.title.as_deref() == Some(name) || e.label.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("no {name}"))
}

static FILES: AtomicUsize = AtomicUsize::new(0);

fn server() -> (Arc<PageServer>, PathBuf) {
    let file = std::env::temp_dir().join(format!(
        "windolive-page-test-{}-{}/page-bridge.txt",
        std::process::id(),
        FILES.fetch_add(1, Ordering::SeqCst)
    ));
    (Arc::new(PageServer::start(&file).unwrap()), file)
}

/// A bridge with a browser profile behind it: connects with the token from
/// the file (or the one given) and answers each question with `answer`.
fn profile(file: &PathBuf, token: Option<&str>, answer: impl Fn(&Value) -> Option<Value> + Send + 'static) {
    let text = std::fs::read_to_string(file).unwrap();
    let mut lines = text.lines();
    let addr = lines.next().unwrap().to_string();
    let real = lines.next().unwrap().to_string();
    let mut s = TcpStream::connect(addr).unwrap();
    s.write_all(format!("{}\n", token.unwrap_or(&real)).as_bytes()).unwrap();
    std::thread::spawn(move || {
        let send = |s: &mut TcpStream, v: &Value| {
            let b = serde_json::to_vec(v).unwrap();
            s.write_all(&(b.len() as u32).to_le_bytes()).unwrap();
            s.write_all(&b).unwrap();
        };
        send(&mut s, &json!({"hello": 1, "version": "0.0.0"}));
        loop {
            let mut len = [0u8; 4];
            if s.read_exact(&mut len).is_err() {
                return;
            }
            // The app's questions are small; anything else is not one.
            let len = u32::from_le_bytes(len) as usize;
            if len > 64 * 1024 {
                return;
            }
            let mut body = vec![0u8; len];
            if s.read_exact(&mut body).is_err() {
                return;
            }
            let q: Value = serde_json::from_slice(&body).unwrap();
            match answer(&q) {
                Some(mut a) => {
                    a["id"] = q["id"].clone();
                    send(&mut s, &a);
                }
                None => return, // the browser was closed
            }
        }
    });
}

fn wait_for(pages: &PageServer, n: usize) {
    let until = Instant::now() + Duration::from_secs(5);
    while pages.connected() != n {
        assert!(Instant::now() < until, "{} connections, wanted {n}", pages.connected());
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_page_takes_the_place_of_what_was_read_from_outside_and_frames_stay() {
    let mut tree = vec![window("Trips")];
    let shown = merge(&mut tree, &read("Trips")).unwrap();
    let t = table(&tree);
    // The browser's own bar stays, the frame of another site stays.
    named(&t, "Address and search bar");
    named(&t, "Card holder");
    assert!(!t.iter().any(|e| e.title.as_deref() == Some("seen from outside")));
    // Page pixels become frame pixels: the view is 500 wide in a 1000 wide document.
    let from = named(&t, "From");
    assert_eq!((from.x, from.y, from.w, from.h), (20, 120, 200, 40));
    assert_eq!(from.placeholder.as_deref(), Some("City"));
    // The password box is not in the table and cannot be found to act on.
    assert_eq!(t.iter().filter(|e| e.role == "field").count(), 3);
    assert_eq!(shown.iter().map(|s| s.n).collect::<Vec<_>>(), [0, 2, 3]);
    // The dialog's words travel with its button.
    assert_eq!(
        named(&t, "OK").dialog.as_deref(),
        Some("Remove trip Remove trip 12? It cannot be undone.")
    );
    assert_eq!(locate(&shown, named(&t, "Search")), Some(2));
    assert_eq!(locate(&shown, named(&t, "Address and search bar")), None);
    assert_eq!(locate(&shown, named(&t, "Card holder")), None);
}

#[test]
fn nothing_is_taken_when_the_page_cannot_be_placed_for_sure() {
    // Two tabs' worth of documents with one title, or none with it.
    let mut two = vec![window("Trips"), window("Trips")];
    let before = two.clone();
    assert!(merge(&mut two, &read("Trips")).is_none());
    assert_eq!(two, before);
    let mut other = vec![window("Mail")];
    assert!(merge(&mut other, &read("Trips")).is_none());
    assert_eq!(other, vec![window("Mail")]);
    // A view that is not the shape of the document: not the same rectangle.
    let mut odd = read("Trips");
    odd.view = [500.0, 900.0];
    assert!(page_nodes(&odd, [0, 100, 1000, 700], Some(ME)).is_none());
    let mut tree = vec![window("Trips")];
    assert!(merge(&mut tree, &odd).is_none());
    assert_eq!(tree, vec![window("Trips")]);
    // A page without a title is never matched.
    let mut blank = vec![window("")];
    assert!(page_titles(&blank).is_empty());
    assert!(merge(&mut blank, &read("")).is_none());
    // The frame's title is not a page title.
    assert_eq!(page_titles(&[window("Trips")]), ["Trips"]);
}

#[test]
fn two_controls_that_look_the_same_are_not_chosen_between() {
    let mut p = read("Trips");
    p.nodes[2].n = Some(9);
    let twin = p.nodes[2].clone();
    p.nodes.push(twin);
    let mut tree = vec![window("Trips")];
    let shown = merge(&mut tree, &p).unwrap();
    assert_eq!(locate(&shown, named(&table(&tree), "Search")), None);
}

#[test]
fn only_a_bridge_with_the_token_is_let_in() {
    let (pages, file) = server();
    profile(&file, Some("not-the-token"), |_| Some(page("Trips", true)));
    profile(&file, Some(""), |_| Some(page("Trips", true)));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(pages.connected(), 0);
    assert!(pages.read_front(&["Trips".to_string()]).is_none());
    profile(&file, None, |_| Some(page("Trips", true)));
    wait_for(&pages, 1);
    assert_eq!(pages.read_front(&["Trips".to_string()]).unwrap().1.title, "Trips");
    // The file is gone with the server: a bridge started later finds nothing.
    drop(pages);
    assert!(!file.exists());
}

#[test]
fn the_page_in_front_is_the_one_focused_profile_with_that_title() {
    let titles = ["Trips".to_string()];
    let (pages, file) = server();
    profile(&file, None, |_| Some(page("Trips", false)));
    wait_for(&pages, 1);
    assert!(pages.read_front(&titles).is_none(), "not focused");
    profile(&file, None, |_| Some(page("Mail", true)));
    wait_for(&pages, 2);
    assert!(pages.read_front(&titles).is_none(), "another title");
    profile(&file, None, |_| {
        Some(json!({"ok": false, "error": "page_closed_to_extensions"}))
    });
    profile(&file, None, |_| Some(page("Trips", true)));
    wait_for(&pages, 4);
    assert_eq!(pages.read_front(&titles).unwrap().1.tab, 7);
    profile(&file, None, |_| Some(page("Trips", true)));
    wait_for(&pages, 5);
    assert!(pages.read_front(&titles).is_none(), "two profiles say it is theirs");
}

#[test]
fn a_late_or_closed_browser_is_not_waited_for_and_not_asked_twice() {
    let titles = ["Trips".to_string()];
    let (pages, file) = server();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    profile(&file, None, move |_| {
        // The first answer comes after the wait is over; the second in time.
        if count.fetch_add(1, Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(1200));
        }
        Some(page("Trips", true))
    });
    wait_for(&pages, 1);
    let started = Instant::now();
    assert!(pages.read_front(&titles).is_none());
    assert!(started.elapsed() < Duration::from_millis(1100));
    std::thread::sleep(Duration::from_millis(700));
    // The late answer is thrown away by its number, not taken for this one.
    assert!(pages.read_front(&titles).is_some());
    assert_eq!(asked.load(Ordering::SeqCst), 2);

    let (pages, file) = server();
    profile(&file, None, |_| None);
    wait_for(&pages, 1);
    assert!(pages.read_front(&titles).is_none());
    assert_eq!(pages.connected(), 0);
}

/// UI Automation's side, as a list of what it was asked to act on.
struct Outside(Vec<AxNode>, Arc<std::sync::Mutex<Vec<String>>>);
impl Accessibility for Outside {
    fn tree(&mut self, _: TargetBinding, _: [f64; 4], _: [u32; 2]) -> Result<Vec<AxNode>, String> {
        Ok(self.0.clone())
    }
    fn act(&mut self, _: TargetBinding, e: &AxElement, _: &AxAction) -> Result<&'static str, String> {
        self.1.lock().unwrap().push(e.title.clone().unwrap_or_default());
        Ok("ax-press")
    }
}

#[test]
fn page_controls_are_acted_on_in_the_page_and_the_rest_by_ui_automation() {
    let (pages, file) = server();
    let acts = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen = acts.clone();
    profile(&file, None, move |q| {
        if q["op"] == "read" {
            return Some(page("Trips", true));
        }
        seen.lock().unwrap().push(q.clone());
        Some(match q["n"].as_u64() {
            Some(0) => json!({"ok": true, "via": "page-insert"}),
            Some(2) => json!({"ok": false, "error": "stale_target"}),
            _ => json!({"ok": true, "via": "page-focus"}),
        })
    });
    wait_for(&pages, 1);
    let outside = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut ax = PagedAx::new(
        Box::new(Outside(vec![window("Trips")], outside.clone())),
        pages.clone(),
        Box::new(|t| t == ME),
    );
    let tree = ax.tree(ME, [0.0, 0.0, 1000.0, 800.0], [1000, 800]).unwrap();
    let t = table(&tree);
    assert_eq!(
        ax.act(ME, named(&t, "From"), &AxAction::Insert("Riyadh".into())),
        Ok("page-insert")
    );
    assert_eq!(
        ax.act(ME, named(&t, "Search"), &AxAction::Press).unwrap_err(),
        "stale_target"
    );
    assert_eq!(ax.act(ME, named(&t, "OK"), &AxAction::Press), Ok("page-focus"));
    assert_eq!(
        ax.act(ME, named(&t, "Address and search bar"), &AxAction::Press),
        Ok("ax-press")
    );
    assert_eq!(*outside.lock().unwrap(), ["Address and search bar"]);
    let sent = acts.lock().unwrap().clone();
    assert_eq!(sent.len(), 3);
    assert_eq!(
        (
            &sent[0]["do"],
            &sent[0]["text"],
            &sent[0]["tab"],
            &sent[0]["generation"]
        ),
        (&json!("insert"), &json!("Riyadh"), &json!(7), &json!(3))
    );

    // Another program with a document of the same title is never mixed up
    // with the browser: its tree is what UI Automation read, untouched.
    let other = TargetBinding { pid: 11, start_time: 5 };
    let mut ax = PagedAx::new(
        Box::new(Outside(vec![window("Trips")], outside.clone())),
        pages,
        Box::new(|t| t == ME),
    );
    assert_eq!(
        ax.tree(other, [0.0, 0.0, 1000.0, 800.0], [1000, 800]).unwrap(),
        vec![window("Trips")]
    );
}

#[test]
fn without_a_connected_browser_the_tree_is_what_ui_automation_read() {
    let (pages, _file) = server();
    let outside = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut ax = PagedAx::new(
        Box::new(Outside(vec![window("Trips")], outside.clone())),
        pages,
        Box::new(|_| true),
    );
    let started = Instant::now();
    let tree = ax.tree(ME, [0.0, 0.0, 1000.0, 800.0], [1000, 800]).unwrap();
    assert!(started.elapsed() < Duration::from_millis(50));
    assert_eq!(tree, vec![window("Trips")]);
    assert_eq!(
        ax.act(ME, named(&table(&tree), "seen from outside"), &AxAction::Press),
        Ok("ax-press")
    );
}
