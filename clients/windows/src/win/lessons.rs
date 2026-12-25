//! The "دروسي" (My lessons) window: a card for each lesson the person taught,
//! with its own buttons (run, edit, rename, delete), and a lesson's steps to
//! change one by one. What is shown and written is `crate::lessons`; every
//! change is made by the bundled brain on a thread of its own, and is on the
//! page only once it is in the file.
//!
//! The buttons are real (owner-drawn) buttons, so Tab, Space and a screen
//! reader work. They sit in a child window that scrolls under the header.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteObject,
    EndPaint, HBRUSH, HDC, HFONT, InvalidateRect, PAINTSTRUCT, SRCCOPY, SetBkColor, SetTextColor,
};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_SETSEL, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED, SetScrollInfo};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::ui::{self, Dib, color, wide};
use crate::cmdlog::Outcome;
use crate::history::{self, Run};
use crate::i18n::{self, tr};
use crate::lessons::{self, Lesson, What};
use crate::mine::{self, Item};
use crate::paint::{Canvas, Rgba};

static INSTANCE: AtomicIsize = AtomicIsize::new(0);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// What the last change came to, from its thread.
static RESULT: Mutex<Option<Result<(), String>>> = Mutex::new(None);

/// Make the page again from its state (posted, so no button goes away in the
/// middle of its own click).
const WM_AGAIN: u32 = WM_APP + 1;
/// A change is over: [`RESULT`].
const WM_CHANGED: u32 = WM_APP + 2;
/// The first button's control id; the others follow.
const FIRST: i32 = 400;
const EDIT: i32 = 399;

// Logical sizes (96 DPI).
const W: i32 = 780;
const H: i32 = 640;
const HEAD: i32 = 128;
const PAD: i32 = 28;

/// What a button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    TeachNew,
    Run(usize),
    Edit(usize),
    Rename(usize),
    Delete(usize),
    /// The step's own buttons, in the open lesson.
    Up(usize),
    Down(usize),
    Change(usize),
    Remove(usize),
    /// The box being written in.
    Keep,
    Drop,
    /// The open lesson.
    Save,
    Again,
    Back,
    /// «ذاكرتي»: a new word, a new note, the program for a kind of work,
    /// an entry's own buttons.
    NewWord,
    NewNote,
    Pick(usize),
    ChangeItem(usize),
    DeleteItem(usize),
    /// «آخر المشاكل»: the requests marked "it got me wrong", then the page's own.
    MissedCopy,
    MissedClear,
    /// Everything that was done, or only what failed; and "take the last
    /// command back", asked of the brain like the spoken word.
    Everything,
    Undo,
    Copy,
    Technical,
    Clear,
}

/// Which page the window shows: the three look and work alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Book {
    Lessons,
    Memory,
    Problems,
}

/// What the one text box writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Name(usize),
    Means(usize),
    Step(usize),
    /// «ذاكرتي»: an entry's meaning, the program of a kind that has none
    /// yet, a new word ("word = meaning"), a new note.
    Item(usize),
    Kind(usize),
    NewWord,
    NewNote,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Primary,
    Soft,
    Danger,
    Plain,
}

struct Page {
    book: Book,
    items: Vec<Item>,
    runs: Vec<Run>,
    /// «آخر المشاكل»: how many requests are marked "it got me wrong".
    missed: usize,
    /// «آخر المشاكل» shows every request with its steps, not only what failed.
    everything: bool,
    lessons: Vec<Lesson>,
    /// The lesson whose steps are open, and the steps as changed so far.
    open: Option<(usize, Vec<String>)>,
    field: Option<Field>,
    /// A line under the title: what a change came to (bad: in red).
    note: Option<(String, bool)>,
    /// A change is being written.
    busy: bool,
    scroll: i32,
    /// How tall the scrolled part is.
    tall: i32,
    body: HWND,
    edit: HWND,
    buttons: HashMap<i32, Button>,
    cards: Vec<RECT>,
    texts: Vec<Text>,
    badges: Vec<(i32, i32, char)>,
    fonts: Fonts,
    white: HBRUSH,
    k: f32,
}

struct Button {
    act: Act,
    glyph: char,
    label: String,
    style: Style,
    /// On a card (white) or on the page.
    on_card: bool,
    hwnd: HWND,
    /// Its place in the scrolled part (None: in the header, never scrolled).
    at: Option<RECT>,
}

struct Text {
    text: String,
    font: HFONT,
    ink: Rgba,
    r: RECT,
    /// Wrapped lines, or one line cut with "…".
    wrap: bool,
    center: bool,
}

struct Fonts {
    title: HFONT,
    name: HFONT,
    body: HFONT,
    button: HFONT,
    icon: HFONT,
    badge: HFONT,
}

impl Fonts {
    fn new(k: f32) -> Fonts {
        let px = |v: f32| (v * k).round() as i32;
        Fonts {
            title: ui::font(px(26.0), 600, "Segoe UI"),
            name: ui::font(px(17.0), 600, "Segoe UI"),
            body: ui::font(px(14.5), 400, "Segoe UI"),
            button: ui::font(px(14.0), 600, "Segoe UI"),
            icon: ui::icon_font(px(15.0)),
            badge: ui::icon_font(px(20.0)),
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        let f = &self.fonts;
        // SAFETY: fonts and a brush we made; the window is going.
        unsafe {
            for f in [f.title, f.name, f.body, f.button, f.icon, f.badge] {
                let _ = DeleteObject(f.into());
            }
            let _ = DeleteObject(self.white.into());
        }
    }
}

thread_local! {
    static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Page) -> T) -> Option<T> {
    PAGE.with(|p| p.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Registers the window classes (the window is made when opened).
pub fn create(instance: HINSTANCE) -> Result<(), String> {
    INSTANCE.store(instance.0 as isize, Ordering::SeqCst);
    for name in [w!("WindoliveLessons"), w!("WindoliveLessonList")] {
        // SAFETY: a window class of this process.
        unsafe {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: instance,
                hIcon: super::app::app_icon(32),
                hIconSm: super::app::app_icon(16),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                return Err("lessons: cannot register the window class".into());
            }
        }
    }
    Ok(())
}

pub fn window() -> Option<HWND> {
    let v = WINDOW.load(Ordering::SeqCst);
    (v != 0).then_some(HWND(v as _))
}

/// Opens the page (or brings it to the front) with these lessons.
pub fn open(all: Vec<Lesson>) {
    open_book(Book::Lessons, all, Vec::new(), Vec::new());
}

/// «ذاكرتي», with what the files hold now.
pub fn open_memory(items: Vec<Item>) {
    open_book(Book::Memory, Vec::new(), items, Vec::new());
}

/// «آخر المشاكل», with the runs that are kept.
pub fn open_problems(runs: Vec<Run>) {
    open_book(Book::Problems, Vec::new(), Vec::new(), runs);
}

fn book_title(book: Book) -> &'static str {
    match book {
        Book::Lessons => "My lessons",
        Book::Memory => "My memory",
        Book::Problems => "Recent problems",
    }
}

fn open_book(book: Book, all: Vec<Lesson>, items: Vec<Item>, runs: Vec<Run>) {
    close();
    // SAFETY: windows of this thread; strings live for each call.
    unsafe {
        let instance = HINSTANCE(INSTANCE.load(Ordering::SeqCst) as _);
        let k = GetDpiForSystem().max(96) as f32 / 96.0;
        let px = |v: i32| (v as f32 * k).round() as i32;
        let arabic = i18n::arabic();
        let rtl = if arabic { WS_EX_LAYOUTRTL } else { WINDOW_EX_STYLE(0) };
        let ex = rtl | WS_EX_CONTROLPARENT;
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let work = ui::work_area_at(0, 0);
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: px(W),
            bottom: px(H),
        };
        let _ = AdjustWindowRectEx(&mut frame, style, false, ex);
        let fw = (frame.right - frame.left).min(work[2] - work[0]);
        let fh = (frame.bottom - frame.top).min(work[3] - work[1]);
        let title = wide(&tr(book_title(book)));
        let Ok(win) = CreateWindowExW(
            ex,
            w!("WindoliveLessons"),
            PCWSTR(title.as_ptr()),
            style,
            work[0] + (work[2] - work[0] - fw) / 2,
            work[1] + (work[3] - work[1] - fh) / 2,
            fw,
            fh,
            None,
            None,
            Some(instance),
            None,
        ) else {
            return;
        };
        let mut rc = RECT::default();
        let _ = GetClientRect(win, &mut rc);
        let Ok(body) = CreateWindowExW(
            ex,
            w!("WindoliveLessonList"),
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_VSCROLL,
            0,
            px(HEAD),
            rc.right,
            rc.bottom - px(HEAD),
            Some(win),
            None,
            Some(instance),
            None,
        ) else {
            let _ = DestroyWindow(win);
            return;
        };
        let fonts = Fonts::new(k);
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            10,
            10,
            Some(body),
            Some(HMENU(EDIT as isize as _)),
            Some(instance),
            None,
        )
        .unwrap_or_default();
        SendMessageW(edit, WM_SETFONT, Some(WPARAM(fonts.body.0 as usize)), Some(LPARAM(1)));
        PAGE.with(|p| {
            *p.borrow_mut() = Some(Page {
                book,
                items,
                runs,
                missed: if book == Book::Problems {
                    super::app::missed_count()
                } else {
                    0
                },
                everything: false,
                lessons: all,
                open: None,
                field: None,
                note: None,
                busy: false,
                scroll: 0,
                tall: 0,
                body,
                edit,
                buttons: HashMap::new(),
                cards: Vec::new(),
                texts: Vec::new(),
                badges: Vec::new(),
                fonts,
                white: CreateSolidBrush(COLORREF(color::CARD.colorref())),
                k,
            });
        });
        WINDOW.store(win.0 as isize, Ordering::SeqCst);
        make(win);
        let _ = ShowWindow(win, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(win);
    }
}

pub fn close() {
    if let Some(h) = window() {
        // SAFETY: our own window, on its thread.
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

/// The language changed: an open page is made again in the new one.
pub fn relabel() {
    if window().is_some()
        && let Some((book, all, items, runs)) = with(|p| (p.book, p.lessons.clone(), p.items.clone(), p.runs.clone()))
    {
        open_book(book, all, items, runs);
    }
}

/// Opens the steps of lesson `i` (the screenshot check, and Edit).
pub fn show_steps(i: usize) {
    with(|p| {
        if let Some(What::Shown(steps)) = p.lessons.get(i).map(|l| &l.what) {
            p.open = Some((i, steps.clone()));
            (p.field, p.note, p.scroll) = (None, None, 0);
        }
    });
    again();
}

fn again() {
    if let Some(h) = window() {
        // SAFETY: posting to our own window; a closed one only drops it.
        unsafe {
            let _ = PostMessageW(Some(h), WM_AGAIN, WPARAM(0), LPARAM(0));
        }
    }
}

// ------------------------------------------------------------------ the page

/// A button to be made: what it does, its picture and words, and where.
struct Wanted {
    act: Act,
    glyph: char,
    label: String,
    style: Style,
    on_card: bool,
    r: RECT,
    /// Whose it is, for a screen reader: "Delete: weekly report".
    of: String,
    header: bool,
    off: bool,
}

/// Everything on the page, placed for a body `width` pixels wide.
#[derive(Default)]
struct Scene {
    buttons: Vec<Wanted>,
    cards: Vec<RECT>,
    texts: Vec<Text>,
    badges: Vec<(i32, i32, char)>,
    edit: Option<(RECT, String)>,
    tall: i32,
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

impl Page {
    fn px(&self, v: i32) -> i32 {
        (v as f32 * self.k).round() as i32
    }

    /// How wide a button with these words is.
    fn wide(&self, label: &str) -> i32 {
        ui::width_of(self.fonts.button, label) + self.px(if label.is_empty() { 36 } else { 52 })
    }

    fn button(&self, s: &mut Scene, x: i32, y: i32, act: Act, of: &str) -> i32 {
        let (glyph, text, style) = match act {
            Act::TeachNew => ('\u{E710}', "Teach a new lesson", Style::Primary),
            Act::Run(_) => ('\u{E768}', "Run", Style::Primary),
            Act::Edit(_) => ('\u{E70F}', "Edit", Style::Soft),
            Act::Rename(_) => ('\u{E8AC}', "Rename", Style::Soft),
            Act::Delete(_) => ('\u{E74D}', "Delete", Style::Danger),
            Act::Up(_) => ('\u{E70E}', "Move up", Style::Plain),
            Act::Down(_) => ('\u{E70D}', "Move down", Style::Plain),
            Act::Change(_) => ('\u{E70F}', "Change this step", Style::Soft),
            Act::Remove(_) => ('\u{E74D}', "Delete this step", Style::Danger),
            Act::Keep => ('\u{E8FB}', "OK", Style::Primary),
            Act::Drop => ('\u{E711}', "Cancel", Style::Plain),
            Act::Save => ('\u{E74E}', "Save the changes", Style::Primary),
            Act::Again => ('\u{E72C}', "Show it to me again", Style::Soft),
            Act::Back => ('\u{E711}', "Back without saving", Style::Plain),
            Act::NewWord => ('\u{E710}', "A word of mine", Style::Primary),
            Act::NewNote => ('\u{E70B}', "A note", Style::Soft),
            Act::Pick(_) => ('\u{E70F}', "Choose", Style::Soft),
            Act::ChangeItem(_) => ('\u{E70F}', "Change", Style::Soft),
            Act::DeleteItem(_) => ('\u{E74D}', "Delete", Style::Danger),
            Act::MissedCopy => ('\u{E8C8}', "Copy them", Style::Soft),
            Act::MissedClear => ('\u{E74D}', "Delete them", Style::Danger),
            Act::Everything if self.everything => ('\u{E7BA}', "Problems only", Style::Soft),
            Act::Everything => ('\u{E8FD}', "Everything I did", Style::Soft),
            Act::Undo => ('\u{E7A7}', "Undo the last command", Style::Soft),
            Act::Copy => ('\u{E8C8}', "Copy", Style::Primary),
            Act::Technical => ('\u{E7C3}', "The technical file", Style::Soft),
            Act::Clear => ('\u{E74D}', "Clear the record", Style::Danger),
        };
        // A step's buttons are pictures only; their words are for the tip
        // and the screen reader.
        let small = matches!(act, Act::Up(_) | Act::Down(_) | Act::Change(_) | Act::Remove(_));
        let said = tr(text);
        let label = if small { String::new() } else { said.clone() };
        let w = if small { self.px(36) } else { self.wide(&label) };
        let steps = self.open.as_ref().map_or(0, |(_, s)| s.len());
        let off = self.busy
            || match act {
                Act::Up(i) => i == 0,
                Act::Down(i) => i + 1 >= steps,
                Act::Remove(_) => steps < 2,
                Act::Save => !self.changed(),
                Act::Copy => self.runs.iter().all(|r| history::problems(r).is_empty()),
                Act::Clear => self.runs.iter().all(|r| r.entries.is_empty()),
                _ => false,
            };
        let header = matches!(
            act,
            Act::TeachNew
                | Act::Save
                | Act::Again
                | Act::Back
                | Act::NewWord
                | Act::NewNote
                | Act::Copy
                | Act::Everything
                | Act::Undo
                | Act::Technical
                | Act::Clear
        );
        s.buttons.push(Wanted {
            act,
            glyph,
            label,
            style,
            on_card: !header,
            r: rect(x, y, w, self.px(36)),
            of: if of.is_empty() { said } else { format!("{said}: {of}") },
            header,
            off,
        });
        w
    }

    /// The open lesson's steps are not what is saved.
    fn changed(&self) -> bool {
        self.open.as_ref().is_some_and(|(i, steps)| {
            self.lessons
                .get(*i)
                .is_some_and(|l| l.what != What::Shown(steps.clone()))
        })
    }

    fn text(&self, s: &mut Scene, text: String, font: HFONT, ink: Rgba, r: RECT, wrap: bool) {
        s.texts.push(Text {
            text,
            font,
            ink,
            r,
            wrap,
            center: false,
        });
    }

    /// The text box with its OK and Cancel, in a row `w` wide.
    fn write(&self, s: &mut Scene, x: i32, y: i32, w: i32, value: String) {
        let gap = self.px(8);
        let used = self.wide(&tr("OK")) + self.wide(&tr("Cancel")) + 2 * gap;
        let ew = w - used;
        s.edit = Some((rect(x, y + self.px(3), ew, self.px(30)), value));
        let ok = self.button(s, x + ew + gap, y, Act::Keep, "");
        self.button(s, x + ew + 2 * gap + ok, y, Act::Drop, "");
    }

    fn scene(&self, width: i32) -> Scene {
        match self.book {
            Book::Lessons => self.lessons_scene(width),
            Book::Memory => self.memory_scene(width),
            Book::Problems => self.problems_scene(width),
        }
    }

    /// A card with nothing in it but a picture and a line of words.
    fn empty(&self, s: &mut Scene, x0: i32, cw: i32, y: i32, glyph: char, words: String) -> i32 {
        let px = |v: i32| self.px(v);
        let inset = px(18);
        let h = ui::measure(self.fonts.body, &words, cw - 2 * inset).max(px(24));
        s.badges.push((x0 + cw / 2 - px(20), y + px(28), glyph));
        s.texts.push(Text {
            text: words,
            font: self.fonts.body,
            ink: color::MUTED,
            r: rect(x0 + inset, y + px(84), cw - 2 * inset, h),
            wrap: true,
            center: true,
        });
        s.cards.push(rect(x0, y, cw, px(112) + h));
        y + px(128) + h
    }

    /// A line of small words over a group of cards.
    fn heading(&self, s: &mut Scene, x0: i32, cw: i32, y: i32, words: String) -> i32 {
        let px = |v: i32| self.px(v);
        self.text(
            s,
            words,
            self.fonts.button,
            color::MUTED,
            rect(x0 + px(4), y, cw - px(8), px(22)),
            false,
        );
        y + px(30)
    }

    /// «ذاكرتي»: the program for each kind of work, the person's own words,
    /// and their notes for the model.
    fn memory_scene(&self, width: i32) -> Scene {
        let px = |v: i32| self.px(v);
        let arabic = i18n::arabic();
        let mut s = Scene::default();
        let (x0, cw) = (px(PAD), width - 2 * px(PAD));
        let inset = px(18);
        let gap = px(8);
        let hy = px(HEAD) - px(48);
        let mut x = x0;
        for act in [Act::NewWord, Act::NewNote] {
            x += self.button(&mut s, x, hy, act, "") + gap;
        }
        let tx = x0 + inset + px(56);
        let tw = cw - 2 * inset - px(56);
        let mut y = px(6);
        // A new word or note is written at the top, where it will appear.
        if let Some(field @ (Field::NewWord | Field::NewNote)) = self.field {
            let top = y;
            let (glyph, hint) = if field == Field::NewWord {
                (
                    '\u{E8BD}',
                    "Write your word, then =, then what it means. Like: work = the Projects folder",
                )
            } else {
                ('\u{E70B}', "Write something I should know about you. It runs nothing.")
            };
            s.badges.push((x0 + inset, top + px(16), glyph));
            y += px(14);
            self.text(
                &mut s,
                tr(hint),
                self.fonts.body,
                color::MUTED,
                rect(tx, y, tw, px(22)),
                false,
            );
            y += px(30);
            self.write(&mut s, tx, y, tw, String::new());
            y += px(42) + px(14);
            s.cards.push(rect(x0, top, cw, y - top));
            y += px(12);
        }
        y = self.heading(&mut s, x0, cw, y, tr("The program I open for you"));
        for (k, kind) in mine::KINDS.iter().enumerate() {
            let top = y;
            let at = self
                .items
                .iter()
                .position(|i| matches!(i, Item::Prefer { what, .. } if what == kind.0));
            s.badges.push((x0 + inset, top + px(16), '\u{E74C}'));
            y += px(14);
            let name = mine::kind_name(kind.0, arabic).to_string();
            let editing = self.field == Some(Field::Kind(k)) || at.is_some_and(|i| self.field == Some(Field::Item(i)));
            let title = match at {
                Some(i) if !editing => mine::title(&self.items[i], arabic),
                _ => name.clone(),
            };
            self.text(
                &mut s,
                title,
                self.fonts.name,
                color::INK,
                rect(tx, y, tw, px(24)),
                false,
            );
            y += px(26);
            if editing {
                let value = at
                    .map(|i| mine::text_of(&self.items[i]).to_string())
                    .unwrap_or_default();
                self.write(&mut s, tx, y, tw, value);
                y += px(42) + px(12);
            } else {
                let about = match at {
                    Some(i) => mine::about(&self.items[i], arabic),
                    None => tr("Not chosen: I open the one Windows uses."),
                };
                self.text(
                    &mut s,
                    about,
                    self.fonts.body,
                    color::MUTED,
                    rect(tx, y, tw, px(22)),
                    false,
                );
                y += px(32);
                let mut x = tx;
                match at {
                    Some(i) => {
                        for act in [Act::ChangeItem(i), Act::DeleteItem(i)] {
                            x += self.button(&mut s, x, y, act, &name) + gap;
                        }
                    }
                    None => {
                        self.button(&mut s, x, y, Act::Pick(k), &name);
                    }
                }
                y += px(36) + px(16);
            }
            s.cards.push(rect(x0, top, cw, y - top));
            y += px(12);
        }
        // (heading, which entries, what is shown while there are none, its icon)
        let sections: [(&str, u8, &str, char); 4] = [
            (
                "My own words",
                0,
                "No words yet. Press \"A word of mine\", or say: when I say work I mean the Projects folder.",
                '\u{E8BD}',
            ),
            (
                "What I learned from your answers",
                1,
                "Nothing learned yet. When you give me the same answer twice where I ask which one, I keep it here and stop asking.",
                '\u{E82F}',
            ),
            (
                "People and their email",
                2,
                "Nobody yet. Write me a person's name and email address. I never keep an address I only heard.",
                '\u{E77B}',
            ),
            (
                "Notes for the model",
                3,
                "No notes yet. Press \"A note\" and write what I should know about you.",
                '\u{E70B}',
            ),
        ];
        for (words, section, none, icon) in sections {
            let of: Vec<usize> = (0..self.items.len())
                .filter(|&i| {
                    section
                        == match &self.items[i] {
                            Item::Means { .. } => 0,
                            Item::Pick { .. } => 1,
                            Item::Person { .. } => 2,
                            Item::Note { .. } => 3,
                            Item::Prefer { .. } => u8::MAX,
                        }
                })
                .collect();
            let notes = section == 3;
            y = self.heading(&mut s, x0, cw, y + px(6), tr(words));
            if of.is_empty() {
                y = self.empty(&mut s, x0, cw, y, icon, tr(none));
            }
            for i in of {
                let item = &self.items[i];
                let top = y;
                s.badges.push((x0 + inset, top + px(16), icon));
                y += px(14);
                let title = mine::title(item, arabic);
                let th = if notes {
                    ui::measure(self.fonts.name, &title, tw).max(px(24))
                } else {
                    px(24)
                };
                self.text(
                    &mut s,
                    title.clone(),
                    self.fonts.name,
                    color::INK,
                    rect(tx, y, tw, th),
                    notes,
                );
                y += th + px(2);
                if self.field == Some(Field::Item(i)) {
                    self.write(&mut s, tx, y + px(4), tw, mine::text_of(item).to_string());
                    y += px(46) + px(12);
                } else {
                    self.text(
                        &mut s,
                        mine::about(item, arabic),
                        self.fonts.body,
                        color::MUTED,
                        rect(tx, y, tw, px(22)),
                        false,
                    );
                    y += px(32);
                    let mut x = tx;
                    for act in [Act::ChangeItem(i), Act::DeleteItem(i)] {
                        x += self.button(&mut s, x, y, act, &title) + gap;
                    }
                    y += px(36) + px(16);
                }
                s.cards.push(rect(x0, top, cw, y - top));
                y += px(12);
            }
        }
        s.tall = y + px(12);
        s
    }

    /// «آخر المشاكل»: the requests where something failed, newest first,
    /// each run of the app under its version, date and time.
    fn problems_scene(&self, width: i32) -> Scene {
        let px = |v: i32| self.px(v);
        let arabic = i18n::arabic();
        let mut s = Scene::default();
        let (x0, cw) = (px(PAD), width - 2 * px(PAD));
        let inset = px(18);
        let gap = px(8);
        let hy = px(HEAD) - px(48);
        let mut x = x0;
        for act in [Act::Everything, Act::Undo, Act::Copy, Act::Technical, Act::Clear] {
            x += self.button(&mut s, x, hy, act, "") + gap;
        }
        let tx = x0 + inset + px(56);
        let tw = cw - 2 * inset - px(56);
        let mut y = px(6);
        if self.missed > 0 {
            // What the person marked themselves, whether a step failed or not.
            let top = y;
            s.badges.push((x0 + inset, top + px(16), '\u{E783}'));
            y += px(14);
            let title = tr(&format!("Requests you marked \"It got me wrong\": {}", self.missed));
            self.text(
                &mut s,
                title.clone(),
                self.fonts.name,
                color::INK,
                rect(tx, y, tw, px(24)),
                false,
            );
            y += px(26);
            let about = tr("On this PC only. Copy them to show someone yourself; nothing is sent.");
            let h = ui::measure(self.fonts.body, &about, tw).max(px(22));
            self.text(&mut s, about, self.fonts.body, color::MUTED, rect(tx, y, tw, h), true);
            y += h + px(10);
            let mut x = tx;
            for act in [Act::MissedCopy, Act::MissedClear] {
                x += self.button(&mut s, x, y, act, &title) + gap;
            }
            y += px(36) + px(16);
            s.cards.push(rect(x0, top, cw, y - top));
            y += px(12);
        }
        if self.everything {
            y = self.everything_cards(&mut s, x0, cw, y);
            s.tall = y + px(12);
            return s;
        }
        let mut any = false;
        for run in self.runs.iter().rev() {
            let found = history::problems(run);
            if found.is_empty() {
                continue;
            }
            any = true;
            y = self.heading(&mut s, x0, cw, y + px(4), history::title(run, arabic));
            for p in found.iter().rev() {
                let top = y;
                s.badges.push((x0 + inset, top + px(16), '\u{E7BA}'));
                y += px(14);
                let asked = if p.asked.is_empty() {
                    tr("(no words)")
                } else {
                    p.asked.clone()
                };
                let th = ui::measure(self.fonts.name, &asked, tw - px(70)).max(px(24));
                self.text(
                    &mut s,
                    asked,
                    self.fonts.name,
                    color::INK,
                    rect(tx, y, tw - px(70), th),
                    true,
                );
                let at = p.at.get(..5).unwrap_or(&p.at).to_string();
                self.text(
                    &mut s,
                    at,
                    self.fonts.body,
                    color::MUTED,
                    rect(tx + tw - px(60), y + px(2), px(60), px(22)),
                    false,
                );
                y += th + px(6);
                for what in &p.what {
                    let h = ui::measure(self.fonts.body, what, tw).max(px(22));
                    self.text(
                        &mut s,
                        what.clone(),
                        self.fonts.body,
                        color::MUTED,
                        rect(tx, y, tw, h),
                        true,
                    );
                    y += h + px(4);
                }
                y += px(12);
                s.cards.push(rect(x0, top, cw, y - top));
                y += px(12);
            }
        }
        if !any {
            let n = history::RUNS;
            let none = tr(&format!(
                "No problems in the last {n} runs. A request that fails shows up here: what you asked, what failed, and why."
            ));
            y = self.empty(&mut s, x0, cw, y, '\u{E73E}', none);
        }
        s.tall = y + px(12);
        s
    }

    /// «آخر المشاكل» as the whole record: every request, newest first, and
    /// each step done for it with whether it worked.
    fn everything_cards(&self, s: &mut Scene, x0: i32, cw: i32, mut y: i32) -> i32 {
        let px = |v: i32| self.px(v);
        let arabic = i18n::arabic();
        let inset = px(18);
        let tx = x0 + inset + px(56);
        let tw = cw - 2 * inset - px(56);
        let mut any = false;
        for run in self.runs.iter().rev() {
            let all = history::requests(run);
            if all.is_empty() {
                continue;
            }
            any = true;
            y = self.heading(s, x0, cw, y + px(4), history::title(run, arabic));
            for d in all.iter().rev() {
                let top = y;
                let failed = d.steps.iter().any(|(how, _)| *how == Outcome::Failed);
                s.badges
                    .push((x0 + inset, top + px(16), if failed { '\u{E7BA}' } else { '\u{E73E}' }));
                y += px(14);
                let asked = if d.asked.is_empty() {
                    tr("(no words)")
                } else {
                    d.asked.clone()
                };
                let th = ui::measure(self.fonts.name, &asked, tw - px(70)).max(px(24));
                self.text(
                    s,
                    asked,
                    self.fonts.name,
                    color::INK,
                    rect(tx, y, tw - px(70), th),
                    true,
                );
                let at = d.at.get(..5).unwrap_or(&d.at).to_string();
                self.text(
                    s,
                    at,
                    self.fonts.body,
                    color::MUTED,
                    rect(tx + tw - px(60), y + px(2), px(60), px(22)),
                    false,
                );
                y += th + px(6);
                for (how, what) in &d.steps {
                    let mark = match how {
                        Outcome::Done => "✓",
                        Outcome::Failed => "✗",
                        Outcome::Preview => "…",
                    };
                    let line = format!("{mark} {what}");
                    let h = ui::measure(self.fonts.body, &line, tw).max(px(22));
                    self.text(s, line, self.fonts.body, color::MUTED, rect(tx, y, tw, h), true);
                    y += h + px(4);
                }
                y += px(12);
                s.cards.push(rect(x0, top, cw, y - top));
                y += px(12);
            }
        }
        if !any {
            let none = tr("Nothing done yet. Every request shows up here with each step and whether it worked.");
            y = self.empty(s, x0, cw, y, '\u{E8FD}', none);
        }
        y
    }

    fn lessons_scene(&self, width: i32) -> Scene {
        let px = |v: i32| self.px(v);
        let arabic = i18n::arabic();
        let mut s = Scene::default();
        let (x0, cw) = (px(PAD), width - 2 * px(PAD));
        let inset = px(18);
        let gap = px(8);
        // The header's buttons.
        let hy = px(HEAD) - px(48);
        if self.open.is_some() {
            let mut x = x0;
            for act in [Act::Save, Act::Again, Act::Back] {
                x += self.button(&mut s, x, hy, act, "") + gap;
            }
        } else {
            self.button(&mut s, x0, hy, Act::TeachNew, "");
        }
        let mut y = px(6);
        if let Some((_, steps)) = &self.open {
            let top = y;
            y += px(8);
            for (i, step) in steps.iter().enumerate() {
                let row = y;
                let buttons = 4 * px(36) + 3 * px(6);
                let tx = x0 + inset + px(34);
                if self.field == Some(Field::Step(i)) {
                    let value = lessons::value(step).unwrap_or_default();
                    self.write(&mut s, tx, row + px(8), cw - 2 * inset - px(34), value);
                    y += px(52);
                } else {
                    let words = crate::teach::plain(step, arabic);
                    let tw = cw - 2 * inset - px(34) - buttons - px(12);
                    let th = ui::measure(self.fonts.body, &words, tw);
                    let h = px(52).max(th + px(20));
                    self.text(
                        &mut s,
                        words.clone(),
                        self.fonts.body,
                        color::INK,
                        rect(tx, row + (h - th) / 2, tw, th),
                        true,
                    );
                    let mut x = x0 + cw - inset - buttons;
                    for act in [Act::Up(i), Act::Down(i), Act::Change(i), Act::Remove(i)] {
                        if !matches!(act, Act::Change(_)) || lessons::value(step).is_some() {
                            self.button(&mut s, x, row + (h - px(36)) / 2, act, &words);
                        }
                        x += px(42);
                    }
                    y += h;
                }
                let n = rect(x0 + inset, row, px(28), y - row);
                s.texts.push(Text {
                    text: (i + 1).to_string(),
                    font: self.fonts.name,
                    ink: color::ACCENT,
                    r: n,
                    wrap: false,
                    center: true,
                });
            }
            y += px(8);
            s.cards.push(rect(x0, top, cw, y - top));
            y += px(16);
        } else {
            for (i, l) in self.lessons.iter().enumerate() {
                let top = y;
                let tx = x0 + inset + px(56);
                let tw = cw - 2 * inset - px(56);
                s.badges.push((
                    x0 + inset,
                    top + px(16),
                    if matches!(l.what, What::Shown(_)) {
                        '\u{E7B3}'
                    } else {
                        '\u{E8BD}'
                    },
                ));
                y += px(14);
                if self.field == Some(Field::Name(i)) {
                    self.write(&mut s, tx, y, tw, l.name.clone());
                    y += px(42);
                } else {
                    self.text(
                        &mut s,
                        l.name.clone(),
                        self.fonts.name,
                        color::INK,
                        rect(tx, y, tw, px(24)),
                        false,
                    );
                    y += px(26);
                }
                if self.field == Some(Field::Means(i)) {
                    let What::Said(means) = &l.what else { continue };
                    self.write(&mut s, tx, y, tw, means.clone());
                    y += px(42);
                } else {
                    let about = lessons::about(l, arabic);
                    self.text(
                        &mut s,
                        about,
                        self.fonts.body,
                        color::MUTED,
                        rect(tx, y, tw, px(22)),
                        false,
                    );
                    y += px(32);
                }
                let mut x = tx;
                for act in [Act::Run(i), Act::Edit(i), Act::Rename(i), Act::Delete(i)] {
                    x += self.button(&mut s, x, y, act, &l.name) + gap;
                }
                y += px(36) + px(16);
                s.cards.push(rect(x0, top, cw, y - top));
                y += px(12);
            }
            if self.lessons.is_empty() {
                let none = tr(
                    "Nothing yet. Press \"Teach a new lesson\", give it a name, and do the job once in front of me.",
                );
                y = self.empty(&mut s, x0, cw, y, '\u{E7BE}', none);
            }
        }
        s.tall = y + px(12);
        s
    }

    fn title(&self) -> (String, String) {
        match self.book {
            Book::Lessons => {}
            Book::Memory => {
                return (
                    tr("My memory"),
                    tr("What you told me about yourself. Your word wins over mine, and I use it at once."),
                );
            }
            Book::Problems => {
                return (
                    tr("Recent problems"),
                    tr("What you asked that did not work, and why. Kept on this PC only; nothing is sent."),
                );
            }
        }
        match &self.open {
            Some((i, _)) => (
                self.lessons.get(*i).map(|l| l.name.clone()).unwrap_or_default(),
                tr("Change a step, move it or delete it. Nothing changes until you save."),
            ),
            None => (
                tr("My lessons"),
                tr("Only what you taught me. Ask for a lesson by its name and I do it."),
            ),
        }
    }
}

/// Makes the controls the page needs now, in place of the ones it had. The
/// keyboard stays on the same button when it is still there.
fn make(win: HWND) {
    let Some((body, edit, old, had)) = with(|p| {
        // SAFETY: a plain query.
        let focus = unsafe { GetFocus() };
        let had = p.buttons.values().find(|b| b.hwnd == focus).map(|b| b.act);
        let old: Vec<HWND> = p.buttons.drain().map(|(_, b)| b.hwnd).collect();
        (p.body, p.edit, old, had)
    }) else {
        return;
    };
    let mut rc = RECT::default();
    // SAFETY: our own windows, on their thread.
    unsafe {
        for h in old {
            let _ = DestroyWindow(h);
        }
        let _ = GetWindowRect(body, &mut rc);
    }
    // As wide as the page is, less the scroll bar when it needs one.
    let (full, view) = (rc.right - rc.left, rc.bottom - rc.top);
    let Some(scene) = with(|p| {
        let s = p.scene(full);
        if s.tall <= view {
            return s;
        }
        // SAFETY: a plain query.
        p.scene(full - unsafe { GetSystemMetrics(SM_CXVSCROLL) })
    }) else {
        return;
    };
    let instance = HINSTANCE(INSTANCE.load(Ordering::SeqCst) as _);
    let mut made: Vec<(i32, Button)> = Vec::new();
    let mut first = None;
    let mut back = None;
    for (n, b) in scene.buttons.into_iter().enumerate() {
        let id = FIRST + n as i32;
        let name = wide(&b.of);
        // SAFETY: a child of our own window; `name` lives for the call.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                PCWSTR(name.as_ptr()),
                WS_CHILD | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                b.r.left,
                b.r.top,
                b.r.right - b.r.left,
                b.r.bottom - b.r.top,
                Some(if b.header { win } else { body }),
                Some(HMENU(id as isize as _)),
                Some(instance),
                None,
            )
            .unwrap_or_default()
        };
        if b.off {
            // SAFETY: our own control.
            unsafe {
                let _ = EnableWindow(hwnd, false);
            }
        } else {
            first = first.or(Some(hwnd));
            if had == Some(b.act) {
                back = Some(hwnd);
            }
        }
        let button = Button {
            act: b.act,
            glyph: b.glyph,
            label: b.label,
            style: b.style,
            on_card: b.on_card,
            hwnd,
            at: (!b.header).then_some(b.r),
        };
        made.push((id, button));
    }
    let writing = scene.edit.is_some();
    with(|p| {
        p.buttons = made.into_iter().collect();
        (p.cards, p.texts, p.badges, p.tall) = (scene.cards, scene.texts, scene.badges, scene.tall);
    });
    // SAFETY: our own controls; the text lives for the call.
    unsafe {
        match &scene.edit {
            Some((r, value)) => {
                let _ = MoveWindow(edit, r.left, r.top, r.right - r.left, r.bottom - r.top, false);
                let value = wide(value);
                let _ = SetWindowTextW(edit, PCWSTR(value.as_ptr()));
                let most = with(|p| match p.field {
                    Some(Field::Name(_)) => lessons::MAX_NAME,
                    Some(Field::Item(i)) if matches!(p.items.get(i), Some(Item::Note { .. })) => mine::MAX_NOTE,
                    Some(Field::Item(_) | Field::Kind(_)) => mine::MAX_MEAN,
                    Some(Field::NewWord) => mine::MAX_SAY + mine::MAX_MEAN + 3,
                    Some(Field::NewNote) => mine::MAX_NOTE,
                    _ => lessons::MAX_VALUE,
                });
                SendMessageW(edit, 0x00C5 /* EM_LIMITTEXT */, most.map(WPARAM), None);
                with(|p| p.scroll_to(r));
            }
            None => {
                let _ = ShowWindow(edit, SW_HIDE);
            }
        }
    }
    place(scene.edit.map(|(r, _)| r));
    // SAFETY: our own windows.
    unsafe {
        if writing {
            let _ = SetFocus(Some(edit));
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        } else if let Some(h) = back.or(first) {
            let _ = SetFocus(Some(h));
        }
        let _ = InvalidateRect(Some(win), None, false);
        let _ = InvalidateRect(Some(body), None, false);
    }
}

impl Page {
    fn view(&self) -> i32 {
        let mut rc = RECT::default();
        // SAFETY: a plain query of our own window.
        unsafe {
            let _ = GetClientRect(self.body, &mut rc);
        }
        rc.bottom
    }

    /// Scrolls just enough to have `r` in view.
    fn scroll_to(&mut self, r: &RECT) {
        let view = self.view();
        let edge = self.px(12);
        if r.top - edge < self.scroll {
            self.scroll = r.top - edge;
        } else if r.bottom + edge > self.scroll + view {
            self.scroll = r.bottom + edge - view;
        }
    }
}

/// Puts every control where the scroll position has it, and the scroll bar.
fn place(edit_at: Option<RECT>) {
    let Some((body, edit, scroll, list, bar)) = with(|p| {
        let view = p.view();
        p.scroll = p.scroll.clamp(0, (p.tall - view).max(0));
        let bar = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: (p.tall - 1).max(0),
            nPage: view.max(0) as u32,
            nPos: p.scroll,
            nTrackPos: 0,
        };
        let list: Vec<(HWND, RECT)> = p.buttons.values().filter_map(|b| Some((b.hwnd, b.at?))).collect();
        (p.body, p.edit, p.scroll, list, bar)
    }) else {
        return;
    };
    // SAFETY: our own windows, on their thread; `bar` lives for the call.
    unsafe {
        SetScrollInfo(body, SB_VERT, &bar, true);
        for (h, r) in list {
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(h, None, r.left, r.top - scroll, 0, 0, flags);
        }
        if let Some(r) = edit_at {
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(edit, None, r.left, r.top - scroll, 0, 0, flags);
        }
        let headers = with(|p| {
            let all = p.buttons.values().filter(|b| b.at.is_none());
            all.map(|b| b.hwnd).collect::<Vec<_>>()
        });
        for h in headers.unwrap_or_default() {
            let _ = ShowWindow(h, SW_SHOWNA);
        }
    }
}

fn scroll_by(dy: i32) {
    let Some((body, edit, moved)) = with(|p| {
        let was = p.scroll;
        let most = (p.tall - p.view()).max(0);
        p.scroll = (p.scroll + dy).clamp(0, most);
        (p.body, p.field.map(|_| p.edit), p.scroll - was)
    }) else {
        return;
    };
    if moved == 0 {
        return;
    }
    // SAFETY: our own windows; the box is where it was, moved with the rest.
    unsafe {
        if let Some(e) = edit {
            let mut r = [windows::Win32::Foundation::POINT::default(); 2];
            let mut wr = RECT::default();
            let _ = GetWindowRect(e, &mut wr);
            (r[0].x, r[0].y, r[1].x, r[1].y) = (wr.left, wr.top, wr.right, wr.bottom);
            windows::Win32::Graphics::Gdi::MapWindowPoints(None, Some(body), &mut r);
            // Mirrored windows swap left and right.
            let left = r[0].x.min(r[1].x);
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(e, None, left, r[0].y - moved, 0, 0, flags);
        }
        place(None);
        let _ = InvalidateRect(Some(body), None, false);
    }
}

// ------------------------------------------------------------------- actions

fn written() -> String {
    let Some(edit) = with(|p| p.edit) else {
        return String::new();
    };
    let mut buf = vec![0u16; 1024];
    // SAFETY: our own edit box; `buf` lives for the call.
    let n = unsafe { GetWindowTextW(edit, &mut buf) }.max(0) as usize;
    let text = String::from_utf16_lossy(&buf[..n]);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Asks the brain for a change; the page shows it once it is written.
fn change(cmd: &'static str, request: String) {
    let group = if with(|p| p.book) == Some(Book::Memory) {
        "mine"
    } else {
        "lessons"
    };
    with(|p| (p.busy, p.note) = (true, Some((tr("Saving…"), false))));
    again();
    std::thread::spawn(move || {
        let result = super::app::brain_cli(&[group, cmd], &request);
        if let Ok(mut r) = RESULT.lock() {
            *r = Some(result);
        }
        if let Some(h) = window() {
            // SAFETY: posting to our own window; a closed one only drops it.
            unsafe {
                let _ = PostMessageW(Some(h), WM_CHANGED, WPARAM(0), LPARAM(0));
            }
        }
    });
}

fn changed() {
    let Some(result) = RESULT.lock().ok().and_then(|mut r| r.take()) else {
        return;
    };
    let all = super::app::lessons_on_disk();
    let items = super::app::mine_on_disk();
    with(|p| {
        p.busy = false;
        match result {
            // What is shown is what the file holds now.
            Ok(()) if p.book == Book::Memory => {
                p.items = items;
                p.field = None;
                p.note = Some((tr("Done"), false));
            }
            Ok(()) => {
                p.lessons = all;
                (p.open, p.field, p.scroll) = (None, None, 0);
                p.note = Some((tr("Done"), false));
            }
            Err(e) if p.book == Book::Memory => p.note = Some((tr(mine::refusal(&e)), true)),
            Err(e) => p.note = Some((tr(lessons::refusal(&e)), true)),
        }
    });
    again();
}

fn act(a: Act) {
    let lesson = |i: usize| with(|p| p.lessons.get(i).cloned()).flatten();
    match a {
        Act::TeachNew => {
            if super::app::teach_lesson(String::new()) {
                close();
            }
            return;
        }
        Act::Run(i) => {
            if let Some(l) = lesson(i)
                && super::app::run_lesson(l.name)
            {
                close();
            }
            return;
        }
        Act::Edit(i) => match lesson(i).map(|l| l.what) {
            Some(What::Shown(_)) => return show_steps(i),
            Some(What::Said(_)) => {
                with(|p| (p.field, p.note) = (Some(Field::Means(i)), None));
            }
            None => return,
        },
        Act::Rename(i) => {
            with(|p| (p.field, p.note) = (Some(Field::Name(i)), None));
        }
        Act::Delete(i) => {
            if let Some(l) = lesson(i)
                && super::app::sure(&format!("Delete the lesson \"{}\"? This cannot be undone.", l.name))
            {
                change("delete", lessons::delete_request(&l));
            }
            return;
        }
        Act::Up(i) | Act::Down(i) => {
            with(|p| {
                if let Some((_, steps)) = &mut p.open {
                    lessons::move_step(steps, i, a == Act::Up(i));
                }
                (p.field, p.note) = (None, None);
            });
        }
        Act::Change(i) => {
            with(|p| (p.field, p.note) = (Some(Field::Step(i)), None));
        }
        Act::Remove(i) => {
            with(|p| {
                if let Some((_, steps)) = &mut p.open
                    && steps.len() > 1
                    && i < steps.len()
                {
                    steps.remove(i);
                }
                (p.field, p.note) = (None, None);
            });
        }
        Act::Keep => return keep(),
        Act::Drop => {
            with(|p| (p.field, p.note) = (None, None));
        }
        Act::Save => {
            let ask = with(|p| {
                let (i, steps) = p.open.clone()?;
                let old = p.lessons.get(i)?;
                let what = What::Shown(steps);
                let name = old.name.clone();
                Some(lessons::edit_request(old, &Lesson { name, what }))
            });
            if let Some(ask) = ask.flatten() {
                change("edit", ask);
            }
            return;
        }
        Act::Again => {
            let name = with(|p| p.open.as_ref().and_then(|(i, _)| Some(p.lessons.get(*i)?.name.clone())));
            if let Some(name) = name.flatten()
                && super::app::teach_lesson(name)
            {
                close();
            }
            return;
        }
        Act::Back => {
            with(|p| (p.open, p.field, p.note, p.scroll) = (None, None, None, 0));
        }
        Act::NewWord => {
            with(|p| (p.field, p.note, p.scroll) = (Some(Field::NewWord), None, 0));
        }
        Act::NewNote => {
            with(|p| (p.field, p.note, p.scroll) = (Some(Field::NewNote), None, 0));
        }
        Act::Pick(k) => {
            with(|p| (p.field, p.note) = (Some(Field::Kind(k)), None));
        }
        Act::ChangeItem(i) => {
            with(|p| (p.field, p.note) = (Some(Field::Item(i)), None));
        }
        Act::DeleteItem(i) => {
            if let Some(item) = with(|p| p.items.get(i).cloned()).flatten()
                && super::app::sure(&format!(
                    "Delete \"{}\" from My memory?",
                    mine::title(&item, i18n::arabic())
                ))
            {
                change("delete", mine::delete_request(&item));
            }
            return;
        }
        Act::MissedCopy => {
            if let Some(w) = window() {
                super::app::missed_copy(w);
                with(|p| p.note = Some((tr("Copied. Paste it wherever you like."), false)));
            }
        }
        Act::MissedClear => {
            if !super::app::sure("Delete the requests you marked from this PC?") {
                return;
            }
            let gone = super::app::missed_clear();
            with(|p| {
                p.missed = super::app::missed_count();
                p.note = Some((tr(if gone { "Deleted." } else { "Could not delete." }), !gone));
            });
        }
        Act::Copy => {
            let text = with(|p| history::report(&p.runs, i18n::arabic())).unwrap_or_default();
            let copied = window().is_some_and(|w| {
                super::cmdlog::copy(w, &text);
                true
            });
            let said = if copied {
                "Copied. Paste it wherever you like."
            } else {
                "Could not copy."
            };
            with(|p| p.note = Some((tr(said), !copied)));
        }
        Act::Everything => {
            with(|p| (p.everything, p.scroll, p.note) = (!p.everything, 0, None));
        }
        Act::Undo => {
            // The same as saying it: the brain takes back what it can, and
            // says so where it cannot (a deleted or a sent thing).
            let word = if i18n::arabic() { "تراجع" } else { "undo" };
            if super::app::run_lesson(word.to_string()) {
                close();
            } else {
                with(|p| p.note = Some((tr("Still working on the last task. Try again in a moment."), true)));
                again();
            }
            return;
        }
        Act::Technical => {
            super::app::open_technical_log();
            return;
        }
        Act::Clear => {
            if super::app::sure("Clear the record of what I did? The problems on this page go with it.") {
                super::cmdlog::forget_history(env!("CARGO_PKG_VERSION"));
                with(|p| (p.runs, p.scroll) = (super::app::history_on_disk(), 0));
                with(|p| p.note = Some((tr("Cleared"), false)));
            } else {
                return;
            }
        }
    }
    again();
}

/// OK in the text box: a step changes in the open lesson; a name or a
/// meaning is saved at once.
fn keep() {
    let text = written();
    if with(|p| p.book) == Some(Book::Memory) {
        return keep_mine(text);
    }
    let ask = with(|p| {
        let field = p.field?;
        if text.is_empty() {
            p.note = Some((tr("Write something first, or press Cancel."), true));
            return None;
        }
        match field {
            Field::Item(_) | Field::Kind(_) | Field::NewWord | Field::NewNote => None, // keep_mine
            Field::Step(i) => {
                if let Some((_, steps)) = &mut p.open
                    && let Some(step) = steps.get_mut(i)
                    && let Some(new) = lessons::with_value(step, &text)
                {
                    *step = new;
                }
                (p.field, p.note) = (None, None);
                None
            }
            Field::Name(i) | Field::Means(i) => {
                let old = p.lessons.get(i)?.clone();
                let mut new = old.clone();
                if matches!(field, Field::Name(_)) {
                    new.name = text;
                } else {
                    new.what = What::Said(text);
                }
                if new == old {
                    (p.field, p.note) = (None, None);
                    return None;
                }
                Some(lessons::edit_request(&old, &new))
            }
        }
    });
    match ask.flatten() {
        Some(ask) => change("edit", ask),
        None => again(),
    }
}

/// OK in the text box of «ذاكرتي»: saved at once by the brain.
fn keep_mine(text: String) {
    let ask = with(|p| {
        let field = p.field?;
        if text.is_empty() {
            p.note = Some((tr("Write something first, or press Cancel."), true));
            return None;
        }
        match field {
            Field::Item(i) => {
                let old = p.items.get(i)?.clone();
                let new = mine::with_text(&old, &text);
                if new == old {
                    (p.field, p.note) = (None, None);
                    return None;
                }
                Some(("edit", mine::edit_request(&old, &new)))
            }
            Field::Kind(k) => {
                let what = mine::KINDS.get(k)?.0.to_string();
                Some((
                    "add",
                    mine::add_request(&Item::Prefer {
                        what,
                        mean: text,
                        uses: 0,
                    }),
                ))
            }
            Field::NewNote => Some(("add", mine::add_request(&Item::Note { text }))),
            Field::NewWord => match mine::typed_meaning(&text) {
                Some(item) => Some(("add", mine::add_request(&item))),
                None => {
                    p.note = Some((tr("Write the word, then =, then what it means."), true));
                    None
                }
            },
            _ => None,
        }
    });
    match ask.flatten() {
        Some((cmd, ask)) => change(cmd, ask),
        None => again(),
    }
}

/// Esc, one step at a time: the text box, the open lesson, the window.
fn escape(win: HWND) {
    let (writing, open, changed) = with(|p| (p.field.is_some(), p.open.is_some(), p.changed())).unwrap_or_default();
    if writing {
        act(Act::Drop);
    } else if open {
        if !changed || super::app::sure("Leave without saving what you changed?") {
            act(Act::Back);
        }
    } else {
        // SAFETY: our own window.
        unsafe {
            let _ = DestroyWindow(win);
        }
    }
}

// ------------------------------------------------------------------ messages

unsafe extern "system" fn proc_(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match std::panic::catch_unwind(|| inner(h, msg, wparam, lparam)) {
        Ok(r) => r,
        // SAFETY: default handling.
        Err(_) => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
}

fn inner(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let top = window() == Some(h);
    match msg {
        WM_AGAIN => {
            make(h);
            LRESULT(0)
        }
        WM_CHANGED => {
            changed();
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint(h, top);
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let Some(brush) = with(|p| p.white) else {
                return LRESULT(0);
            };
            // SAFETY: the DC the control paints with, for this message.
            unsafe {
                let dc = HDC(wparam.0 as _);
                SetTextColor(dc, COLORREF(color::INK.colorref()));
                SetBkColor(dc, COLORREF(color::CARD.colorref()));
            }
            LRESULT(brush.0 as isize)
        }
        WM_DRAWITEM => {
            // SAFETY: for WM_DRAWITEM, lparam points to a DRAWITEMSTRUCT.
            draw_button(unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) });
            LRESULT(1)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as i32;
            let code = ((wparam.0 >> 16) & 0xffff) as u32;
            if id == IDOK.0 {
                // Enter: in the text box it is OK, on a button it presses it.
                // SAFETY: a plain query.
                let focus = unsafe { GetFocus() };
                let on = with(|p| {
                    if p.field.is_some() && focus == p.edit {
                        return Some(Act::Keep);
                    }
                    p.buttons.values().find(|b| b.hwnd == focus).map(|b| b.act)
                });
                if let Some(a) = on.flatten() {
                    act(a);
                }
            } else if id == IDCANCEL.0 {
                if let Some(win) = window() {
                    escape(win);
                }
            } else if code == BN_CLICKED
                && let Some(a) = with(|p| p.buttons.get(&id).map(|b| b.act)).flatten()
                && with(|p| p.busy) == Some(false)
            {
                act(a);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let notches = ((wparam.0 >> 16) & 0xffff) as i16 as i32;
            let step = with(|p| p.px(90)).unwrap_or(90);
            scroll_by(-notches * step / 120);
            LRESULT(0)
        }
        WM_VSCROLL => {
            let (view, line, at) = with(|p| (p.view(), p.px(60), p.scroll)).unwrap_or((400, 60, 0));
            let code = SCROLLBAR_COMMAND((wparam.0 & 0xffff) as i32);
            let dy = match code {
                SB_LINEUP => -line,
                SB_LINEDOWN => line,
                SB_PAGEUP => -view,
                SB_PAGEDOWN => view,
                SB_THUMBTRACK | SB_THUMBPOSITION => ((wparam.0 >> 16) & 0xffff) as i32 - at,
                SB_TOP => -at,
                SB_BOTTOM => i32::MAX / 2,
                _ => 0,
            };
            scroll_by(dy);
            LRESULT(0)
        }
        WM_CLOSE if top => {
            let lost = with(|p| p.changed()) == Some(true);
            if !lost || super::app::sure("Leave without saving what you changed?") {
                // SAFETY: our own window.
                unsafe {
                    let _ = DestroyWindow(h);
                }
            }
            LRESULT(0)
        }
        WM_NCDESTROY if top => {
            WINDOW.store(0, Ordering::SeqCst);
            // Dropped after the borrow, once its controls are gone.
            let page = PAGE.with(|p| p.try_borrow_mut().ok().and_then(|mut p| p.take()));
            drop(page);
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
}

fn paint(h: HWND, top: bool) {
    let mut ps = PAINTSTRUCT::default();
    let mut rc = RECT::default();
    // SAFETY: painting our own window between BeginPaint and EndPaint.
    let dc = unsafe {
        let dc = BeginPaint(h, &mut ps);
        let _ = GetClientRect(h, &mut rc);
        dc
    };
    with(|p| {
        let k = p.k;
        let mut c = Canvas::new(rc.right, rc.bottom);
        c.fill(color::PAGE);
        if !top {
            for r in &p.cards {
                let (x, y) = (r.left as f32, (r.top - p.scroll) as f32);
                let (w, hh) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
                c.shadow(x, y + 2.0 * k, w, hh, 14.0 * k, 10.0 * k, Rgba(16, 24, 49, 22));
                c.round_rect(x, y, w, hh, 14.0 * k, color::CARD);
                c.round_rect_line(x, y, w, hh, 14.0 * k, k, color::LINE);
            }
            let size = 40.0 * k;
            for (x, y, _) in &p.badges {
                let y = (y - p.scroll) as f32;
                c.round_rect(*x as f32, y, size, size, 12.0 * k, Rgba(255, 92, 200, 34));
            }
        }
        if let Some(mut dib) = Dib::new(rc.right, rc.bottom) {
            dib.load(&c);
            // SAFETY: both DCs live for the call.
            unsafe {
                let _ = BitBlt(dc, 0, 0, rc.right, rc.bottom, Some(dib.dc()), 0, 0, SRCCOPY);
            }
        }
        if top {
            let (title, sub) = p.title();
            let (x, w) = (p.px(PAD), rc.right - 2 * p.px(PAD));
            let one = DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
            ui::text(
                dc,
                p.fonts.title,
                &title,
                rect(x, p.px(12), w, p.px(36)),
                color::INK,
                one,
            );
            let (line, ink) = match &p.note {
                Some((t, true)) => (t.clone(), color::BAD),
                Some((t, false)) => (t.clone(), color::GOOD),
                None => (sub, color::MUTED),
            };
            ui::text(dc, p.fonts.body, &line, rect(x, p.px(48), w, p.px(26)), ink, one);
            return;
        }
        for (x, y, glyph) in &p.badges {
            let r = rect(*x, y - p.scroll, p.px(40), p.px(40));
            let ink = Rgba::rgb(200, 40, 150);
            let mid = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
            ui::text(dc, p.fonts.badge, &glyph.to_string(), r, ink, mid);
        }
        for t in &p.texts {
            let r = RECT {
                top: t.r.top - p.scroll,
                bottom: t.r.bottom - p.scroll,
                ..t.r
            };
            let side = if t.center { DT_CENTER } else { DT_LEFT };
            let how = if t.wrap {
                ui::WRAP
            } else {
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS
            };
            ui::text(dc, t.font, &t.text, r, t.ink, side | how);
        }
    });
    // SAFETY: ends the painting begun above.
    unsafe {
        let _ = EndPaint(h, &ps);
    }
}

fn draw_button(d: &DRAWITEMSTRUCT) {
    with(|p| {
        let Some(b) = p.buttons.get(&(d.CtlID as i32)) else {
            return;
        };
        let k = p.k;
        let r = d.rcItem;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let (wf, hf) = (w as f32, h as f32);
        let on = |s: u32| d.itemState.0 & s != 0;
        let (pressed, focus, off) = (on(ODS_SELECTED.0), on(ODS_FOCUS.0), on(ODS_DISABLED.0));
        let under = if b.on_card { color::CARD } else { color::PAGE };
        let (fill, ink) = match b.style {
            Style::Primary if pressed => (color::ACCENT_HOVER, Rgba::rgb(255, 255, 255)),
            Style::Primary => (color::ACCENT, Rgba::rgb(255, 255, 255)),
            Style::Soft => (color::ACCENT.with_alpha(if pressed { 50 } else { 26 }), color::ACCENT),
            Style::Danger => (color::BAD.with_alpha(if pressed { 50 } else { 22 }), color::BAD),
            Style::Plain => (color::INK.with_alpha(if pressed { 34 } else { 14 }), color::INK),
        };
        let (fill, ink) = if off {
            (color::INK.with_alpha(10), Rgba::rgb(168, 176, 190))
        } else {
            (fill, ink)
        };
        let mut c = Canvas::new(w, h);
        c.fill(under);
        c.round_rect(0.0, 0.0, wf, hf, 9.0 * k, fill);
        if focus {
            let line = if b.style == Style::Primary {
                Rgba(255, 255, 255, 190)
            } else {
                ink.with_alpha(170)
            };
            c.round_rect_line(1.5, 1.5, wf - 3.0, hf - 3.0, 8.0 * k, 1.5 * k, line);
        }
        let Some(mut dib) = Dib::new(w, h) else { return };
        dib.load(&c);
        // SAFETY: the item's DC, for this message.
        unsafe {
            let _ = BitBlt(d.hDC, r.left, r.top, w, h, Some(dib.dc()), 0, 0, SRCCOPY);
        }
        let mid = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        let picture = if b.label.is_empty() {
            r
        } else {
            rect(r.left + p.px(12), r.top, p.px(20), h)
        };
        ui::text(d.hDC, p.fonts.icon, &b.glyph.to_string(), picture, ink, mid);
        if !b.label.is_empty() {
            let words = RECT {
                left: r.left + p.px(34),
                right: r.right - p.px(10),
                ..r
            };
            ui::text(d.hDC, p.fonts.button, &b.label, words, ink, mid);
        }
    });
}

/// For the Windows tests: presses the `n`th button doing `what` ("run",
/// "edit", "rename", "delete", "up", "down", "change", "remove", "keep",
/// "drop", "save", "back"), as a click does; false when it is not there or
/// is off.
#[doc(hidden)]
/// Scroll the page down by `dy` pixels, as the wheel does (the pictures of
/// a page that is taller than its window).
pub fn scroll(dy: i32) {
    scroll_by(dy);
}

pub fn press(what: &str, n: usize) -> bool {
    let a = match what {
        "run" => Act::Run(n),
        "edit" => Act::Edit(n),
        "rename" => Act::Rename(n),
        "delete" => Act::Delete(n),
        "up" => Act::Up(n),
        "down" => Act::Down(n),
        "change" => Act::Change(n),
        "remove" => Act::Remove(n),
        "keep" => Act::Keep,
        "drop" => Act::Drop,
        "save" => Act::Save,
        "back" => Act::Back,
        "word" => Act::NewWord,
        "note" => Act::NewNote,
        "pick" => Act::Pick(n),
        "item" => Act::ChangeItem(n),
        "everything" => Act::Everything,
        _ => return false,
    };
    let Some(h) = with(|p| p.buttons.values().find(|b| b.act == a).map(|b| b.hwnd)).flatten() else {
        return false;
    };
    // SAFETY: our own button.
    unsafe {
        if !windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(h).as_bool() {
            return false;
        }
        SendMessageW(h, BM_CLICK, None, None);
    }
    true
}

/// For the Windows tests: the steps of the open lesson as changed so far.
#[doc(hidden)]
pub fn draft() -> Option<Vec<String>> {
    with(|p| p.open.as_ref().map(|(_, s)| s.clone())).flatten()
}

/// For the Windows tests: writes in the text box.
#[doc(hidden)]
pub fn write(text: &str) {
    if let Some(e) = with(|p| p.edit) {
        let t = wide(text);
        // SAFETY: our own edit box; `t` lives for the call.
        unsafe {
            let _ = SetWindowTextW(e, PCWSTR(t.as_ptr()));
        }
    }
}
