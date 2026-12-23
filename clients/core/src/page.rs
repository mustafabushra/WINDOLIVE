//! A web page read from inside the browser, by the Windolive extension.
//!
//! UI Automation reads a page from outside: on a heavy page it is slow, a
//! field takes a value and stays empty, and a control moves between the look
//! and the press. The extension reads the same controls from inside the page
//! and fills them the way typing does.
//!
//! The pieces: the extension talks to a small bridge program the browser
//! starts (native messaging), the bridge connects here over the loopback
//! with a token only this user's files hold, and [`PagedAx`] puts what the
//! page says in place of what UI Automation read under the page's document
//! node. Everything outside the page (tabs, address bar, menus) and every
//! page the extension cannot read stays with UI Automation, unchanged: no
//! extension, no connection, no match, no difference.
//!
//! Never a guess: the page is used only when exactly one connected browser
//! profile says its window has the focus and its tab's title is the title of
//! the one document node in the tree. A password box is never read, here or
//! in the page.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::backend::{Accessibility, AxAction};
use crate::privacy::{AxNode, TargetBinding};
use crate::protocol::AxElement;

/// Longest wait for a page to be read. A page that takes longer is read by
/// UI Automation this time.
pub const READ_WAIT: Duration = Duration::from_millis(700);
/// Longest wait for a press or a fill to be answered.
pub const ACT_WAIT: Duration = Duration::from_millis(1500);
/// The bridge says who it is within this long, or the connection is closed.
const TOKEN_WAIT: Duration = Duration::from_secs(2);
/// Largest message taken from a page.
const MAX_FRAME: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct PageNode {
    /// The number to act on it by; text has none.
    #[serde(default)]
    pub n: Option<u32>,
    pub role: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Left, top, width, height in the page's own pixels, from the corner of
    /// what the window shows of it.
    pub rect: [f64; 4],
    /// Which of `dialogs` it sits in.
    #[serde(default)]
    pub dialog: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct PageDialog {
    #[serde(default)]
    pub title: Option<String>,
}

/// One read of the tab in front of one browser profile.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct PageRead {
    pub generation: u64,
    pub title: String,
    /// Width and height of what the window shows of the page, in page pixels.
    pub view: [f64; 2],
    #[serde(default)]
    pub dialogs: Vec<PageDialog>,
    pub nodes: Vec<PageNode>,
    pub tab: i64,
    /// The profile's window has the keyboard.
    pub focused: bool,
}

/// A page control as it was put in the tree: what `act` finds it by.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub n: u32,
    pub role: String,
    pub title: Option<String>,
    pub label: Option<String>,
    pub rect: [i64; 4],
}

fn non_empty(s: &Option<String>) -> Option<String> {
    s.as_ref().filter(|t| !t.trim().is_empty()).cloned()
}

/// The page's nodes as tree nodes, in the pixels `doc` is in (the document
/// node's rectangle shows exactly what the page calls its view). None when
/// the two do not describe the same rectangle: then nothing is taken.
pub fn page_nodes(page: &PageRead, doc: [i64; 4], owner: Option<TargetBinding>) -> Option<(Vec<AxNode>, Vec<Shown>)> {
    let (vw, vh) = (page.view[0], page.view[1]);
    if vw < 1.0 || vh < 1.0 || doc[2] < 1 || doc[3] < 1 {
        return None;
    }
    let (sx, sy) = (doc[2] as f64 / vw, doc[3] as f64 / vh);
    // One zoom for both directions; a bar the page does not count (the
    // downloads shelf, a side panel) shifts this by a little, not by a lot.
    if !(0.2..=8.0).contains(&sx) || (sx / sy - 1.0).abs() > 0.12 {
        return None;
    }
    let place = |r: [f64; 4]| -> [i64; 4] {
        [
            doc[0] + (r[0] * sx).round() as i64,
            doc[1] + (r[1] * sy).round() as i64,
            ((r[2] * sx).round() as i64).max(1),
            ((r[3] * sy).round() as i64).max(1),
        ]
    };
    let mut top: Vec<AxNode> = Vec::new();
    let mut in_dialog: Vec<Vec<AxNode>> = page.dialogs.iter().map(|_| Vec::new()).collect();
    let mut shown = Vec::new();
    for p in &page.nodes {
        let secure = p.role == "secure";
        let rect = place(p.rect);
        let node = AxNode {
            role: if secure { "field".into() } else { p.role.clone() },
            title: non_empty(&p.title),
            label: non_empty(&p.label),
            placeholder: non_empty(&p.placeholder),
            id: None,
            value: if secure { None } else { non_empty(&p.value) },
            enabled: p.enabled.unwrap_or(true),
            secure,
            owner,
            rect,
            dialog: false,
            children: Vec::new(),
        };
        if let (Some(n), false) = (p.n, secure) {
            shown.push(Shown {
                n,
                role: node.role.clone(),
                title: node.title.clone(),
                label: node.label.clone(),
                rect,
            });
        }
        match p.dialog.and_then(|i| in_dialog.get_mut(i)) {
            Some(d) => d.push(node),
            None => top.push(node),
        }
    }
    for (d, children) in page.dialogs.iter().zip(in_dialog) {
        if children.is_empty() {
            continue;
        }
        let (l, t) = (
            children.iter().map(|c| c.rect[0]).min().unwrap_or(doc[0]),
            children.iter().map(|c| c.rect[1]).min().unwrap_or(doc[1]),
        );
        let (r, b) = (
            children.iter().map(|c| c.rect[0] + c.rect[2]).max().unwrap_or(l + 1),
            children.iter().map(|c| c.rect[1] + c.rect[3]).max().unwrap_or(t + 1),
        );
        top.push(AxNode {
            role: "group".into(),
            title: non_empty(&d.title),
            label: None,
            placeholder: None,
            id: None,
            value: None,
            enabled: true,
            secure: false,
            owner,
            rect: [l, t, r - l, b - t],
            dialog: true,
            children,
        });
    }
    Some((top, shown))
}

/// The titles of the pages in the tree: document nodes that are not inside
/// another document (those are frames of a page).
pub fn page_titles(tree: &[AxNode]) -> Vec<String> {
    fn walk(n: &AxNode, out: &mut Vec<String>) {
        if n.role == "document" {
            if let Some(t) = n.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                out.push(t.to_string());
            }
            return;
        }
        for c in &n.children {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    for n in tree {
        walk(n, &mut out);
    }
    out
}

/// Puts the page's own nodes under the one document node that has its
/// title. The frames UI Automation read inside it are kept: the page cannot
/// see into another site's frame (a payment form), UI Automation can. None,
/// and the tree untouched, when no document or more than one has the title.
pub fn merge(tree: &mut [AxNode], page: &PageRead) -> Option<Vec<Shown>> {
    fn count(n: &AxNode, title: &str) -> usize {
        if n.role == "document" {
            return usize::from(n.title.as_deref().map(str::trim) == Some(title));
        }
        n.children.iter().map(|c| count(c, title)).sum()
    }
    fn frames(n: AxNode, out: &mut Vec<AxNode>) {
        if n.role == "document" {
            out.push(n);
        } else {
            for c in n.children {
                frames(c, out);
            }
        }
    }
    fn put(n: &mut AxNode, title: &str, page: &PageRead) -> Option<Option<Vec<Shown>>> {
        if n.role == "document" {
            if n.title.as_deref().map(str::trim) != Some(title) {
                return None;
            }
            let Some((mut nodes, shown)) = page_nodes(page, n.rect, n.owner) else {
                return Some(None);
            };
            let mut kept = Vec::new();
            for c in std::mem::take(&mut n.children) {
                frames(c, &mut kept);
            }
            nodes.extend(kept);
            n.children = nodes;
            return Some(Some(shown));
        }
        n.children.iter_mut().find_map(|c| put(c, title, page))
    }
    let title = page.title.trim();
    if title.is_empty() || tree.iter().map(|n| count(n, title)).sum::<usize>() != 1 {
        return None;
    }
    tree.iter_mut().find_map(|n| put(n, title, page)).flatten()
}

/// The page control the element is, by what the table said of it. None when
/// it is not one (a tab, the address bar, a frame's field) or when two fit.
pub fn locate(shown: &[Shown], el: &AxElement) -> Option<u32> {
    let close = |a: i64, b: i64| (a - b).abs() <= 1;
    let mut fits = shown.iter().filter(|s| {
        s.role == el.role
            && (s.title.as_ref(), s.label.as_ref()) == (el.title.as_ref(), el.label.as_ref())
            && close(s.rect[0], el.x)
            && close(s.rect[1], el.y)
            && close(s.rect[2], el.w)
            && close(s.rect[3], el.h)
    });
    let first = fits.next()?;
    fits.next().is_none().then_some(first.n)
}

struct Conn {
    id: u64,
    out: TcpStream,
    answers: Receiver<Value>,
}

/// The pages of the browsers that connected, one connection per profile.
pub struct PageServer {
    conns: Arc<Mutex<Vec<Conn>>>,
    file: PathBuf,
    asked: Mutex<u64>,
}

/// One message of the bridge's framing: four bytes of length, then JSON no
/// longer than [`MAX_FRAME`]. None when the other side is gone or sent
/// anything else.
pub fn read_frame(s: &mut TcpStream) -> Option<Value> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len).ok()?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return None;
    }
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn write_frame(s: &mut TcpStream, v: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(v)?;
    let mut all = (body.len() as u32).to_le_bytes().to_vec();
    all.extend(body);
    s.write_all(&all)?;
    s.flush()
}

/// The first line a bridge sends, without the line break: at most 128 bytes.
fn token_line(s: &mut TcpStream) -> Option<String> {
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while line.len() <= 128 {
        s.read_exact(&mut b).ok()?;
        if b[0] == b'\n' {
            return String::from_utf8(line).ok();
        }
        line.push(b[0]);
    }
    None
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

impl PageServer {
    /// Listens on the loopback and writes where, with a fresh token, to
    /// `file` (in the user's own data folder: nobody else reads it).
    pub fn start(file: &Path) -> Result<PageServer, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("page bridge: {e}"))?;
        let addr = listener.local_addr().map_err(|e| format!("page bridge: {e}"))?;
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| format!("page bridge: no random bytes: {e}"))?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("page bridge: {e}"))?;
        }
        std::fs::write(file, format!("{addr}\n{token}\n")).map_err(|e| format!("page bridge: {e}"))?;
        let conns: Arc<Mutex<Vec<Conn>>> = Arc::default();
        let held = conns.clone();
        thread::Builder::new()
            .name("page-bridge".into())
            .spawn(move || {
                let mut next = 0u64;
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let _ = stream.set_read_timeout(Some(TOKEN_WAIT));
                    if !token_line(&mut stream).is_some_and(|t| same(t.trim_end_matches('\r'), &token)) {
                        continue; // not our bridge: closed, nothing said
                    }
                    let (Ok(()), Ok(mut reader)) = (stream.set_read_timeout(None), stream.try_clone()) else {
                        continue;
                    };
                    let _ = stream.set_nodelay(true);
                    let (tx, rx) = channel();
                    thread::spawn(move || {
                        while let Some(v) = read_frame(&mut reader) {
                            if tx.send(v).is_err() {
                                break;
                            }
                        }
                    });
                    next += 1;
                    if let Ok(mut c) = held.lock() {
                        c.push(Conn {
                            id: next,
                            out: stream,
                            answers: rx,
                        });
                    }
                }
            })
            .map_err(|e| format!("page bridge: {e}"))?;
        Ok(PageServer {
            conns,
            file: file.to_path_buf(),
            asked: Mutex::new(0),
        })
    }

    /// Asks one connection and waits for its answer. A connection that is
    /// gone is dropped; one that is late keeps its place (its late answer is
    /// thrown away by number).
    fn ask(&self, conns: &mut Vec<Conn>, conn: u64, mut body: Value, wait: Duration) -> Option<Value> {
        let id = {
            let mut n = self.asked.lock().ok()?;
            *n += 1;
            *n
        };
        body["id"] = json!(id);
        let at = conns.iter().position(|c| c.id == conn)?;
        if write_frame(&mut conns[at].out, &body).is_err() {
            conns.remove(at);
            return None;
        }
        let until = Instant::now() + wait;
        loop {
            match conns[at]
                .answers
                .recv_timeout(until.saturating_duration_since(Instant::now()))
            {
                Ok(v) if v.get("id").and_then(Value::as_u64) == Some(id) => return Some(v),
                Ok(_) => {} // the hello, or the answer to a question given up on
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => {
                    conns.remove(at);
                    return None;
                }
            }
        }
    }

    /// How many browser profiles are connected now.
    pub fn connected(&self) -> usize {
        self.conns.lock().map(|c| c.len()).unwrap_or(0)
    }

    /// The page in front, when exactly one connected profile has the focus
    /// on a tab with one of `titles`. With it, the connection it came from.
    pub fn read_front(&self, titles: &[String]) -> Option<(u64, PageRead)> {
        let mut conns = self.conns.lock().ok()?;
        let ids: Vec<u64> = conns.iter().map(|c| c.id).collect();
        let mut found = Vec::new();
        for id in ids {
            let Some(v) = self.ask(&mut conns, id, json!({"op": "read"}), READ_WAIT) else {
                continue;
            };
            if v.get("ok").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            if let Ok(p) = serde_json::from_value::<PageRead>(v)
                && p.focused
                && titles.iter().any(|t| t == p.title.trim())
            {
                found.push((id, p));
            }
        }
        (found.len() == 1).then(|| found.remove(0))
    }

    /// Press, focus or fill control `n` of that read. Ok(via) or the page's
    /// own error; no answer in time is `stale_target`: look again, never a
    /// second try that could press twice.
    pub fn act(&self, conn: u64, page: &PageRead, n: u32, action: &AxAction) -> Result<&'static str, String> {
        let (what, text, via) = match action {
            AxAction::Press => ("press", None, "page-press"),
            AxAction::Focus => ("focus", None, "page-focus"),
            AxAction::Insert(t) => ("insert", Some(t.as_str()), "page-insert"),
        };
        let mut conns = self.conns.lock().map_err(|_| "stale_target".to_string())?;
        let v = self
            .ask(
                &mut conns,
                conn,
                json!({"op": "act", "tab": page.tab, "generation": page.generation, "n": n, "do": what, "text": text}),
                ACT_WAIT,
            )
            .ok_or("stale_target")?;
        if v.get("ok").and_then(Value::as_bool) == Some(true) {
            // "press" on a field focuses it, as with UI Automation.
            return Ok(match v.get("via").and_then(Value::as_str) {
                Some("page-focus") => "page-focus",
                _ => via,
            });
        }
        Err(v
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("stale_target")
            .chars()
            .take(200)
            .collect())
    }
}

impl Drop for PageServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

/// UI Automation, with the page's own word for what is inside a page.
pub struct PagedAx {
    inner: Box<dyn Accessibility>,
    pages: Arc<PageServer>,
    /// Is the target a browser the extension runs in.
    browser: Box<dyn Fn(TargetBinding) -> bool>,
    last: Option<(u64, PageRead, Vec<Shown>)>,
}

impl PagedAx {
    pub fn new(
        inner: Box<dyn Accessibility>,
        pages: Arc<PageServer>,
        browser: Box<dyn Fn(TargetBinding) -> bool>,
    ) -> PagedAx {
        PagedAx {
            inner,
            pages,
            browser,
            last: None,
        }
    }
}

impl Accessibility for PagedAx {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.last = None;
        let mut tree = self.inner.tree(target, region, frame)?;
        if self.pages.connected() == 0 || !(self.browser)(target) {
            return Ok(tree);
        }
        let titles = page_titles(&tree);
        if titles.is_empty() {
            return Ok(tree);
        }
        if let Some((conn, page)) = self.pages.read_front(&titles)
            && let Some(shown) = merge(&mut tree, &page)
        {
            self.last = Some((conn, page, shown));
        }
        Ok(tree)
    }

    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        if let Some((conn, page, shown)) = &self.last
            && let Some(n) = locate(shown, element)
        {
            return self.pages.act(*conn, page, n, action);
        }
        self.inner.act(target, element, action)
    }

    fn front(&mut self) -> Option<TargetBinding> {
        self.inner.front()
    }

    fn open_windows(&mut self) -> Vec<(String, String, bool)> {
        self.inner.open_windows()
    }
}
