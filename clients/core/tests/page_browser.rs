//! The extension, the bridge and the page server against a real browser.
//!
//! Needs a Chrome for Testing (Chrome and Edge themselves no longer load an
//! extension from a folder by a switch), so it runs only where
//! WINDOLIVE_CHROME_FOR_TESTING names one: CI, or a developer's machine.
//! Everything on the Rust side of the bridge is also tested without a
//! browser in `page_server.rs`.

#![cfg(target_os = "linux")] // Windows has its own, on a real desktop: windows/tests/e2e_windows.rs

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windolive_client_core::backend::AxAction;
use windolive_client_core::page::{PageServer, locate, merge};
use windolive_client_core::privacy::{AxNode, TargetBinding, element_table};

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

/// Ends the browser when the test ends, also when it fails.
struct Browser(std::process::Child);
impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A browser window as UI Automation reads it, the page `view` pixels large.
fn doc(title: &str, view: [f64; 2]) -> AxNode {
    let me = TargetBinding {
        pid: 10,
        start_time: 99,
    };
    let node = |role: &str, title: Option<&str>, rect: [i64; 4], children: Vec<AxNode>| AxNode {
        role: role.into(),
        title: title.map(str::to_string),
        label: None,
        placeholder: None,
        id: None,
        value: None,
        enabled: true,
        secure: false,
        owner: Some(me),
        rect,
        dialog: false,
        children,
    };
    node(
        "window",
        Some("browser"),
        [0, 0, 1000, 800],
        vec![
            node("field", Some("Address and search bar"), [100, 40, 600, 30], vec![]),
            node(
                "document",
                Some(title),
                [0, 100, view[0] as i64, view[1] as i64],
                vec![node("button", Some("old"), [5, 105, 10, 10], vec![])],
            ),
        ],
    )
}

#[test]
fn a_real_page_is_read_filled_and_pressed_through_the_extension() {
    let Some(chrome) = std::env::var_os("WINDOLIVE_CHROME_FOR_TESTING") else {
        eprintln!("skipped: set WINDOLIVE_CHROME_FOR_TESTING to a Chrome for Testing binary");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let bridge = root.join("target/debug/windolive-page-bridge");
    assert!(
        bridge.exists(),
        "build the bridge first: cargo build -p windolive-page-bridge"
    );
    let dir = std::env::temp_dir().join(format!("windolive-page-{}", std::process::id()));
    let file = dir.join("page-bridge.txt");
    let pages = Arc::new(PageServer::start(&file).unwrap());
    // On Linux a browser finds the bridge by a file in its profile folder.
    let profile = dir.join("profile");
    std::fs::create_dir_all(profile.join("NativeMessagingHosts")).unwrap();
    std::fs::write(
        profile.join("NativeMessagingHosts/com.windolive.page.json"),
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
    let extension = keyed_extension(&root.join("chrome-extension"), &dir);
    let browser = Browser(
        Command::new(chrome)
            .arg("--headless=new")
            .arg("--no-sandbox")
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("--load-extension={}", extension.display()))
            .arg(format!("--disable-extensions-except={}", extension.display()))
            .args(["--no-first-run", "--window-size=1000,700"])
            .arg(format!(
                "file://{}",
                root.join("chrome-extension/test/fixture.html")
                    .canonicalize()
                    .unwrap()
                    .display()
            ))
            .env("WINDOLIVE_PAGE_BRIDGE", &file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the browser"),
    );

    let title = "حجز رحلة تجريبي".to_string();
    let until = Instant::now() + Duration::from_secs(60);
    let (conn, page) = loop {
        if let Some(found) = pages.read_front(std::slice::from_ref(&title)) {
            break found;
        }
        assert!(
            Instant::now() < until,
            "the extension never connected ({} connections)",
            pages.connected()
        );
        std::thread::sleep(Duration::from_millis(300));
    };
    let mut tree = vec![doc(&title, page.view)];
    let shown = merge(&mut tree, &page).expect("the page goes under its document");
    let me = TargetBinding {
        pid: 10,
        start_time: 99,
    };
    let (table, _) = element_table(&tree, me, [1000, 800]);
    let named = |role: &str, name: &str| {
        table
            .iter()
            .find(|e| e.role == role && (e.title.as_deref() == Some(name) || e.label.as_deref() == Some(name)))
            .unwrap_or_else(|| {
                panic!(
                    "no {role} named {name} in {:?}",
                    table.iter().map(|e| (&e.role, &e.title, &e.label)).collect::<Vec<_>>()
                )
            })
    };
    // The browser's own controls stay; what UI Automation said of the page is replaced.
    named("field", "Address and search bar");
    assert!(!table.iter().any(|e| e.title.as_deref() == Some("old")));
    // No password box, nor its text, anywhere.
    assert!(!format!("{table:?}").contains("hunter2"));
    assert!(!table.iter().any(|e| e.label.as_deref() == Some("كلمة السر")));
    // A covered button is not offered; a disabled one is, as off.
    assert!(!table.iter().any(|e| e.title.as_deref() == Some("تحت الغطاء")));
    assert_eq!(named("button", "مقفل").enabled, Some(false));
    // The dialog's words come with its button, for the gate.
    assert!(
        named("button", "موافق")
            .dialog
            .as_deref()
            .is_some_and(|d| d.contains("تأكيد الحذف") && d.contains("12"))
    );
    // Rects land inside the document's rectangle.
    let from = named("field", "من");
    assert!(from.y >= 100 && from.x >= 0 && from.x + from.w <= 1000, "{from:?}");
    assert_eq!(from.placeholder.as_deref(), Some("مدينة المغادرة"));

    let act = |name: &str, role: &str, action: AxAction| {
        let n = locate(&shown, named(role, name)).expect("a page control");
        pages.act(conn, &page, n, &action)
    };
    assert_eq!(act("من", "field", AxAction::Insert("الرياض".into())), Ok("page-insert"));
    assert_eq!(act("إلى", "field", AxAction::Insert("جدة".into())), Ok("page-insert"));
    assert_eq!(
        act("اسم المسافر", "field", AxAction::Insert("سامي".into())),
        Ok("page-insert")
    );
    // A box with a list of suggestions takes text as any other; a list alone does not.
    assert_eq!(
        act("المطار", "combobox", AxAction::Insert("تبوك".into())),
        Ok("page-insert")
    );
    assert_eq!(
        act("الدرجة", "combobox", AxAction::Insert("x".into())).unwrap_err(),
        "bad_command: element takes no text"
    );
    assert_eq!(
        act("مقفل", "button", AxAction::Press).unwrap_err(),
        "bad_command: the element is turned off"
    );
    assert_eq!(
        act("ابحث", "button", AxAction::Insert("x".into())).unwrap_err(),
        "bad_command: element takes no text"
    );
    assert_eq!(act("ابحث", "button", AxAction::Press), Ok("page-press"));
    assert_eq!(act("إلى", "field", AxAction::Press), Ok("page-focus"));

    // A second read makes the first one's numbers old: nothing is pressed by them.
    let (_, again) = pages.read_front(std::slice::from_ref(&title)).unwrap();
    assert_eq!(act("ابحث", "button", AxAction::Press).unwrap_err(), "stale_target");
    assert!(again.nodes.iter().any(|n| n.value.as_deref() == Some("الرياض")));

    // The search ran with what was filled in, and the field that keeps its
    // own state kept the text after it lost the focus.
    assert!(
        again
            .nodes
            .iter()
            .any(|n| n.role == "text" && n.title.as_deref() == Some("بحث: الرياض > جدة"))
    );
    assert!(
        again
            .nodes
            .iter()
            .any(|n| n.label.as_deref() == Some("اسم المسافر") && n.value.as_deref() == Some("سامي"))
    );
    drop(browser);
    drop(pages);
    let _ = std::fs::remove_dir_all(dir);
}
