//! The Settings window: a side panel with four sections (AI model, Voice,
//! Control, General) and one section shown at a time, on white cards.
//!
//! Every text is measured with the font it is drawn in before anything is
//! placed, so nothing is cut off or broken inside a word, in Arabic or in
//! English, at any DPI: a label gets the lines its words need, and the
//! window is as tall as its tallest section. Arabic mirrors the whole
//! window (the side panel on the right). Shapes are drawn in software with
//! smooth edges ([`crate::paint`]), text by GDI, inputs are Windows' own
//! controls (with the app's manifest, the modern ones).
//!
//! What the controls hold, and Save, stay in `win::app`; this module makes
//! the window, lays it out, paints it and runs its switches and sections.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateSolidBrush, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DeleteObject,
    EndPaint, GetLayout, HBRUSH, HDC, HFONT, InvalidateRect, LAYOUT_BITMAPORIENTATIONPRESERVED, LAYOUT_RTL,
    PAINTSTRUCT, SRCCOPY, SetBkMode, SetLayout, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::ui::{self, Dib, color, wide};
use crate::i18n::{self, tr};
use crate::paint::{Canvas, Rgba};

// Control ids (the install check drives 200, 201 and IDOK by id).
pub const ID_S_PROVIDER: i32 = 200;
pub const ID_S_KEY: i32 = 201;
pub const ID_S_GETKEY: i32 = 202;
pub const ID_S_STATUS: i32 = 203;
pub const ID_S_MODEL: i32 = 204;
pub const ID_S_DRIVE: i32 = 205;
pub const ID_S_HOTKEY: i32 = 206;
pub const ID_S_LOGIN: i32 = 207;
pub const ID_S_TALK: i32 = 209;
pub const ID_S_CAREFUL: i32 = 210;
pub const ID_S_MIC: i32 = 211;
pub const ID_S_LANG: i32 = 212;
pub const ID_S_VOICE: i32 = 213;
pub const ID_S_SPEED: i32 = 214;
pub const ID_S_POINTER: i32 = 215;
pub const ID_S_SILENT: i32 = 220;
pub const ID_S_COUNT: i32 = 221;
pub const ID_S_TOUR: i32 = 216;
pub const ID_S_CMDLOG: i32 = 217;
pub const ID_S_MEMORY: i32 = 222;
pub const ID_S_PROBLEMS: i32 = 223;
pub const ID_S_UPDATE: i32 = 224;
pub const ID_S_MODEL_NOTE: i32 = 218;
pub const ID_S_VOICE_NOTE: i32 = 219;
/// Static control styles (winuser.h), kept here rather than pull in a
/// whole feature for three numbers.
const SS_LEFT: u32 = 0x0;
const SS_NOPREFIX: u32 = 0x80;
const SS_NOTIFY: u32 = 0x100;

/// The side panel's sections: ID_S_NAV + section number.
pub const ID_S_NAV: i32 = 230;

/// The window's controls that hold settings.
pub struct SettingsUi {
    pub window: HWND,
    pub provider: HWND,
    pub key: HWND,
    pub status: HWND,
    pub model: HWND,
    pub model_note: HWND,
    pub drive: HWND,
    pub hotkey: HWND,
    pub talk: HWND,
    pub voice: HWND,
    pub voice_note: HWND,
    pub speed: HWND,
    pub careful: HWND,
    pub pointer: HWND,
    pub silent: HWND,
    pub count: HWND,
    pub login: HWND,
    pub mic: HWND,
    pub lang: HWND,
}

/// How a control's text is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    PageTitle,
    PageSub,
    Label,
    Note,
    ToggleTitle,
    ToggleNote,
    Info,
    Nav(usize),
    Primary,
    Secondary,
    Switch,
}

/// One row of a card.
enum Row {
    /// A label over an input, an optional button beside it, an optional
    /// note under it (`notes`: every text it can show, to keep room for the
    /// longest).
    Field {
        label: HWND,
        input: HWND,
        input_h: i32,
        side: Option<(HWND, i32)>,
        note: Option<(HWND, Vec<String>)>,
    },
    /// A title and a note, with an on/off switch at the far side.
    Toggle { title: HWND, note: HWND, switch: HWND },
    /// A button, with a note under it.
    Action {
        button: HWND,
        width: i32,
        note: Option<HWND>,
    },
    /// A line of information.
    Info { text: HWND },
}

struct Page {
    title: HWND,
    sub: HWND,
    nav: HWND,
    glyph: char,
    cards: Vec<Vec<Row>>,
    /// Laid out: each card's box, and where rows are divided.
    boxes: Vec<RECT>,
    dividers: Vec<(i32, i32, i32)>,
}

struct Look {
    window: HWND,
    pages: Vec<Page>,
    current: usize,
    roles: HashMap<isize, Role>,
    /// A switch's title and note toggle it too.
    partners: HashMap<isize, HWND>,
    fonts: Fonts,
    page_brush: HBRUSH,
    card_brush: HBRUSH,
    k: f32,
    width: i32,
    height: i32,
    footer: i32,
    save: HWND,
    cancel: HWND,
    version: String,
}

struct Fonts {
    title: HFONT,
    sub: HFONT,
    label: HFONT,
    body: HFONT,
    note: HFONT,
    nav: HFONT,
    brand: HFONT,
    small: HFONT,
    icon: HFONT,
    button: HFONT,
}

impl Fonts {
    fn new(k: f32) -> Fonts {
        let px = |v: f32| (v * k).round() as i32;
        Fonts {
            title: ui::font(px(24.0), 600, "Segoe UI"),
            sub: ui::font(px(14.5), 400, "Segoe UI"),
            label: ui::font(px(14.5), 600, "Segoe UI"),
            body: ui::font(px(15.0), 400, "Segoe UI"),
            note: ui::font(px(13.5), 400, "Segoe UI"),
            nav: ui::font(px(15.0), 600, "Segoe UI"),
            brand: ui::font(px(18.0), 700, "Segoe UI"),
            small: ui::font(px(12.5), 400, "Segoe UI"),
            icon: ui::icon_font(px(17.0)),
            button: ui::font(px(14.5), 600, "Segoe UI"),
        }
    }

    fn all(&self) -> [HFONT; 10] {
        [
            self.title,
            self.sub,
            self.label,
            self.body,
            self.note,
            self.nav,
            self.brand,
            self.small,
            self.icon,
            self.button,
        ]
    }
}

thread_local! {
    /// Every Settings window's look, newest last: while the language changes
    /// the new window is made before the old one goes.
    static LOOK: RefCell<Vec<Look>> = const { RefCell::new(Vec::new()) };
}

/// The sections: (title, line under it, glyph).
const PAGES: [(&str, &str, char); 6] = [
    (
        "AI model",
        "Windolive thinks with the AI company you choose. Your key stays on this PC.",
        '\u{E945}',
    ),
    ("Voice", "How you talk to Windolive.", '\u{E720}'),
    (
        "Answers",
        "How Windolive answers you: its voice and speed, or silently in writing.",
        '\u{E8BD}',
    ),
    (
        "Control",
        "What Windolive may do on your PC, and when it asks first.",
        '\u{EA18}',
    ),
    ("General", "Language and starting with Windows.", '\u{E713}'),
    (
        "More",
        "What I remember, what I did, what went wrong, updates and help.",
        '\u{E712}',
    ),
];

// Logical sizes (96 DPI).
const W: i32 = 880;
const SIDE: i32 = 232;
const PAD: i32 = 32;
const CARD_PAD: i32 = 20;
const FOOTER: i32 = 72;

/// Makes the Settings window (hidden) in the app's language.
pub fn create(instance: HINSTANCE, version: &str) -> Result<SettingsUi, String> {
    let arabic = i18n::arabic();
    // SAFETY: windows of this thread; strings live for each call.
    unsafe {
        let k = GetDpiForSystem().max(96) as f32 / 96.0;
        let px = |v: i32| (v as f32 * k).round() as i32;
        let ex = if arabic {
            WS_EX_LAYOUTRTL | WS_EX_DLGMODALFRAME
        } else {
            WS_EX_DLGMODALFRAME
        };
        let title = wide(&tr("Windolive Settings"));
        let window = CreateWindowExW(
            ex,
            w!("WindoliveSettings"),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
            0,
            0,
            px(W),
            px(600),
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(|e| format!("settings window: {e}"))?;
        let fonts = Fonts::new(k);
        let roles = RefCell::new(HashMap::new());
        let partners = RefCell::new(HashMap::new());
        let make = |class: PCWSTR, text: &str, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, id: i32, font: HFONT| {
            let text = wide(&tr(text));
            let hwnd = CreateWindowExW(
                ex,
                class,
                PCWSTR(text.as_ptr()),
                WS_CHILD | style,
                0,
                0,
                px(10),
                px(10),
                Some(window),
                Some(HMENU(id as isize as _)),
                Some(instance),
                None,
            )
            .unwrap_or_default();
            SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            hwnd
        };
        let none = WINDOW_EX_STYLE(0);
        let static_style = WINDOW_STYLE(SS_NOPREFIX | SS_LEFT);
        let label = |text: &str, role: Role, id: i32, font: HFONT| {
            let notify = if matches!(role, Role::ToggleTitle | Role::ToggleNote) {
                WINDOW_STYLE(SS_NOTIFY)
            } else {
                WINDOW_STYLE(0)
            };
            let h = make(w!("STATIC"), text, static_style | notify, none, id, font);
            roles.borrow_mut().insert(h.0 as isize, role);
            h
        };
        let combo_style = WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32);
        let combo = |id: i32| {
            let h = make(w!("COMBOBOX"), "", combo_style, none, id, fonts.body);
            // The closed box's height and each item's, so text never touches its edges.
            SendMessageW(
                h,
                CB_SETITEMHEIGHT,
                Some(WPARAM(usize::MAX)),
                Some(LPARAM(px(28) as isize)),
            );
            SendMessageW(h, CB_SETITEMHEIGHT, Some(WPARAM(0)), Some(LPARAM(px(26) as isize)));
            h
        };
        let owner = WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32);
        let button = |text: &str, id: i32, role: Role| {
            let h = make(w!("BUTTON"), text, owner, none, id, fonts.button);
            roles.borrow_mut().insert(h.0 as isize, role);
            h
        };
        let mut pages: Vec<Page> = Vec::new();
        for (i, (t, s, glyph)) in PAGES.iter().enumerate() {
            let nav = button(t, ID_S_NAV + i as i32, Role::Nav(i));
            pages.push(Page {
                title: label(t, Role::PageTitle, -1, fonts.title),
                sub: label(s, Role::PageSub, -1, fonts.sub),
                nav,
                glyph: *glyph,
                cards: Vec::new(),
                boxes: Vec::new(),
                dividers: Vec::new(),
            });
        }
        let field_h = px(34);
        // ---- AI model
        let provider = combo(ID_S_PROVIDER);
        let getkey = button("Get a key…", ID_S_GETKEY, Role::Secondary);
        let key = make(
            w!("EDIT"),
            "",
            WS_TABSTOP | WS_BORDER | WINDOW_STYLE((ES_AUTOHSCROLL | ES_PASSWORD) as u32),
            none,
            ID_S_KEY,
            fonts.body,
        );
        let status = label("", Role::Note, ID_S_STATUS, fonts.note);
        let model = combo(ID_S_MODEL);
        let model_note = label("", Role::Note, ID_S_MODEL_NOTE, fonts.note);
        let statuses = crate::app::key_status_texts().into_iter().map(|t| tr(&t)).collect();
        let notes = crate::app::PROVIDERS
            .iter()
            .flat_map(|p| p.models.iter().map(|(s, _)| tr(crate::app::model_note(s))))
            .collect();
        let getkey_w = px(40) + ui::width_of(fonts.button, &tr("Get a key…"));
        pages[0].cards = vec![
            vec![
                Row::Field {
                    label: label("AI company", Role::Label, -1, fonts.label),
                    input: provider,
                    input_h: field_h,
                    side: Some((getkey, getkey_w)),
                    note: None,
                },
                Row::Field {
                    label: label("Your key", Role::Label, -1, fonts.label),
                    input: key,
                    input_h: field_h,
                    side: None,
                    note: Some((status, statuses)),
                },
            ],
            vec![Row::Field {
                label: label("Model", Role::Label, -1, fonts.label),
                input: model,
                input_h: field_h,
                side: None,
                note: Some((model_note, notes)),
            }],
        ];
        // ---- Voice
        let talk = combo(ID_S_TALK);
        let talk_note = label(crate::app::TALK_NOTE, Role::Note, -1, fonts.note);
        let hotkey = combo(ID_S_HOTKEY);
        let voice = combo(ID_S_VOICE);
        let voice_note = label("", Role::Note, ID_S_VOICE_NOTE, fonts.note);
        let speed = combo(ID_S_SPEED);
        let toggle = |title: &str, note: &str, id: i32| {
            let t = label(title, Role::ToggleTitle, -1, fonts.label);
            let n = label(note, Role::ToggleNote, -1, fonts.note);
            let s = button(title, id, Role::Switch);
            partners.borrow_mut().insert(t.0 as isize, s);
            partners.borrow_mut().insert(n.0 as isize, s);
            (t, n, s)
        };
        let (st, sn, silent) = toggle(
            "Work silently",
            "Windolive does the work without talking and writes its answers on the bar. The speaker button on the bar switches this too.",
            ID_S_SILENT,
        );
        let (mt, mn, mic) = toggle(
            "Allow the microphone",
            "Turns on Windows' microphone access for desktop apps.",
            ID_S_MIC,
        );
        let voice_notes = [crate::app::VOICE_NOTE, crate::app::NO_VOICE_CHOICE]
            .iter()
            .map(|t| tr(t))
            .collect();
        let half = |a: &str| label(a, Role::Label, -1, fonts.label);
        pages[1].cards = vec![
            vec![
                Row::Field {
                    label: half("How to talk"),
                    input: talk,
                    input_h: field_h,
                    side: None,
                    note: Some((talk_note, vec![tr(crate::app::TALK_NOTE)])),
                },
                Row::Field {
                    label: half("Talk shortcut"),
                    input: hotkey,
                    input_h: field_h,
                    side: None,
                    note: None,
                },
            ],
            vec![Row::Toggle {
                title: mt,
                note: mn,
                switch: mic,
            }],
        ];
        pages[2].cards = vec![
            vec![
                Row::Field {
                    label: half("Windolive's voice"),
                    input: voice,
                    input_h: field_h,
                    side: None,
                    note: Some((voice_note, voice_notes)),
                },
                Row::Field {
                    label: half("Speaking speed"),
                    input: speed,
                    input_h: field_h,
                    side: None,
                    note: None,
                },
            ],
            vec![Row::Toggle {
                title: st,
                note: sn,
                switch: silent,
            }],
        ];
        // ---- Control
        let (dt, dn, drive) = toggle(crate::app::DRIVE_TITLE, crate::app::DRIVE_NOTE, ID_S_DRIVE);
        let (ct, cn, careful) = toggle(
            "Ask before every Enter or Space",
            "Not only before sending, deleting or paying. Safer, but slower.",
            ID_S_CAREFUL,
        );
        let (pt, pn, pointer) = toggle(
            "Colored ring around the pointer",
            "While Windolive moves the mouse, a ring shows it is Windolive and not you.",
            ID_S_POINTER,
        );
        let stop_info = label(
            "Press Esc twice, or Stop on the bar, to stop everything at once.",
            Role::Info,
            -1,
            fonts.body,
        );
        pages[3].cards = vec![
            vec![
                Row::Toggle {
                    title: dt,
                    note: dn,
                    switch: drive,
                },
                Row::Toggle {
                    title: ct,
                    note: cn,
                    switch: careful,
                },
                Row::Toggle {
                    title: pt,
                    note: pn,
                    switch: pointer,
                },
            ],
            vec![Row::Info { text: stop_info }],
        ];
        // ---- General
        let lang = combo(ID_S_LANG);
        let (lt, ln, login) = toggle(
            "Start Windolive when I sign in to Windows",
            "It waits next to the clock, ready for the shortcut.",
            ID_S_LOGIN,
        );
        let (nt, nn, count) = toggle(
            "Count me anonymously",
            "Once a day, download a tiny file from GitHub named after this version, so the project can count \
versions. Nothing about you or this PC is sent.",
            ID_S_COUNT,
        );
        let action_w = |t: &str| px(44) + ui::width_of(fonts.button, &tr(t));
        let keys_info = label(
            "Keys are kept encrypted for your Windows account on this PC, and are only sent to the company \
they belong to.",
            Role::Info,
            -1,
            fonts.note,
        );
        pages[4].cards = vec![
            vec![
                Row::Field {
                    label: half("Language"),
                    input: lang,
                    input_h: field_h,
                    side: None,
                    note: None,
                },
                Row::Toggle {
                    title: lt,
                    note: ln,
                    switch: login,
                },
                Row::Toggle {
                    title: nt,
                    note: nn,
                    switch: count,
                },
            ],
            vec![Row::Info { text: keys_info }],
        ];
        // ---- More: what the icon's menu used to hold.
        let action = |text: &'static str, id: i32, note: &str| Row::Action {
            button: button(text, id, Role::Secondary),
            width: action_w(text),
            note: (!note.is_empty()).then(|| label(note, Role::Note, -1, fonts.note)),
        };
        pages[5].cards = vec![
            vec![
                action(
                    "My memory",
                    ID_S_MEMORY,
                    "Your own words and the programs you prefer. Your word wins over mine.",
                ),
                action(
                    "See what Windolive did",
                    ID_S_CMDLOG,
                    "What Windolive heard and did in this session, in your language.",
                ),
                action(
                    "Recent problems",
                    ID_S_PROBLEMS,
                    "What you asked that did not work, and why. The last 5 runs, on this PC only.",
                ),
            ],
            vec![
                action("Check for updates now", ID_S_UPDATE, ""),
                action("Show the welcome tour", ID_S_TOUR, ""),
            ],
        ];
        let save = button("Save", IDOK.0, Role::Primary);
        let cancel = button("Cancel", IDCANCEL.0, Role::Secondary);
        // The choices.
        let add = |combo: HWND, items: &mut dyn Iterator<Item = String>| {
            for item in items {
                let item = wide(&item);
                SendMessageW(combo, CB_ADDSTRING, None, Some(LPARAM(item.as_ptr() as isize)));
            }
        };
        add(provider, &mut crate::app::PROVIDERS.iter().map(|p| p.name.to_string()));
        add(hotkey, &mut crate::app::HOTKEYS.iter().map(|h| h.label.to_string()));
        add(talk, &mut crate::app::TALK_CHOICES.iter().map(|(_, l)| tr(l)));
        add(speed, &mut crate::app::SPEEDS.iter().map(|(_, l)| tr(l)));
        add(lang, &mut i18n::LANGUAGES.iter().map(|(_, l)| l.to_string()));
        let page_brush = CreateSolidBrush(COLORREF(color::PAGE.colorref()));
        let card_brush = CreateSolidBrush(COLORREF(color::CARD.colorref()));
        let mut look = Look {
            window,
            pages,
            current: 0,
            roles: roles.into_inner(),
            partners: partners.into_inner(),
            fonts,
            page_brush,
            card_brush,
            k,
            width: px(W),
            height: px(600),
            footer: px(FOOTER),
            save,
            cancel,
            version: version.to_string(),
        };
        place(&mut look);
        // The client area is the layout's; the frame comes on top of it.
        let style = WINDOW_STYLE(GetWindowLongW(window, GWL_STYLE) as u32);
        let exstyle = WINDOW_EX_STYLE(GetWindowLongW(window, GWL_EXSTYLE) as u32);
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: look.width,
            bottom: look.height,
        };
        let _ = AdjustWindowRectEx(&mut frame, style, false, exstyle);
        let (fw, fh) = (frame.right - frame.left, frame.bottom - frame.top);
        let work = ui::work_area_at(0, 0);
        let x = work[0] + ((work[2] - work[0]) - fw).max(0) / 2;
        let y = work[1] + ((work[3] - work[1]) - fh).max(0) / 2;
        let _ = SetWindowPos(window, None, x, y, fw, fh, SWP_NOZORDER | SWP_NOACTIVATE);
        LOOK.with(|l| l.borrow_mut().push(look));
        show_page(0);
        Ok(SettingsUi {
            window,
            provider,
            key,
            status,
            model,
            model_note,
            drive,
            hotkey,
            talk,
            voice,
            voice_note,
            speed,
            careful,
            pointer,
            silent,
            count,
            login,
            mic,
            lang,
        })
    }
}

fn move_to(h: HWND, x: i32, y: i32, w: i32, hh: i32) {
    // SAFETY: a child window of this thread.
    unsafe {
        let _ = MoveWindow(h, x, y, w, hh, false);
    }
}

/// Places every control, measuring each text with its own font, and sets
/// the window's height to the tallest section's.
fn place(l: &mut Look) {
    let k = l.k;
    let px = |v: i32| (v as f32 * k).round() as i32;
    let x0 = px(SIDE + PAD);
    let cw = px(W - SIDE - 2 * PAD);
    let iw = cw - 2 * px(CARD_PAD);
    let ix = x0 + px(CARD_PAD);
    let gap = px(14);
    let label_gap = px(8);
    let note_gap = px(6);
    let switch = (px(46), px(26));
    let mut tallest = 0;
    let fonts = &l.fonts;
    let font_of = |role: Role| match role {
        Role::PageTitle => fonts.title,
        Role::PageSub => fonts.sub,
        Role::Label | Role::ToggleTitle => fonts.label,
        Role::Info => fonts.body,
        _ => fonts.note,
    };
    let text_of = |h: HWND| {
        let mut buf = vec![0u16; 1024];
        // SAFETY: our own control; `buf` lives for the call.
        let n = unsafe { GetWindowTextW(h, &mut buf) }.max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    };
    for page in l.pages.iter_mut() {
        let mut y = px(28);
        let th = ui::measure(fonts.title, &text_of(page.title), cw);
        move_to(page.title, x0, y, cw, th);
        y += th + px(4);
        let sh = ui::measure(fonts.sub, &text_of(page.sub), cw);
        move_to(page.sub, x0, y, cw, sh);
        y += sh + px(20);
        page.boxes.clear();
        page.dividers.clear();
        for card in &page.cards {
            let top = y;
            y += px(CARD_PAD) - px(2);
            for (i, row) in card.iter().enumerate() {
                if i > 0 {
                    page.dividers
                        .push((x0 + px(CARD_PAD), x0 + cw - px(CARD_PAD), y + gap / 2));
                    y += gap;
                }
                match row {
                    Row::Field {
                        label,
                        input,
                        input_h,
                        side,
                        note,
                    } => {
                        let lh = ui::measure(fonts.label, &text_of(*label), iw);
                        move_to(*label, ix, y, iw, lh);
                        y += lh + label_gap;
                        let input_w = match side {
                            Some((b, bw)) => {
                                move_to(*b, ix + iw - bw, y, *bw, *input_h);
                                iw - bw - px(10)
                            }
                            None => iw,
                        };
                        // A combo box's height is its list's; its closed box follows its items.
                        // SAFETY: our own control's class name.
                        let is_combo = unsafe {
                            let mut c = [0u16; 16];
                            let n = GetClassNameW(*input, &mut c);
                            String::from_utf16_lossy(&c[..n.max(0) as usize]).eq_ignore_ascii_case("ComboBox")
                        };
                        let h = if is_combo { px(320) } else { *input_h };
                        move_to(*input, ix, y, input_w, h);
                        y += input_h;
                        if let Some((n, texts)) = note {
                            let nh = texts.iter().map(|t| ui::measure(fonts.note, t, iw)).max().unwrap_or(0);
                            y += note_gap;
                            move_to(*n, ix, y, iw, nh);
                            y += nh;
                        }
                    }
                    Row::Toggle { title, note, switch: s } => {
                        let tw = iw - switch.0 - px(18);
                        let th = ui::measure(fonts.label, &text_of(*title), tw);
                        // The lines are broken here: at some scales the label
                        // itself broke an Arabic word in two.
                        let broken = crate::app::break_lines(&text_of(*note), tw, |t| ui::width_of(fonts.note, t));
                        let wide: Vec<u16> = broken.encode_utf16().chain([0]).collect();
                        // SAFETY: our own control; `wide` lives for the call.
                        let _ = unsafe { SetWindowTextW(*note, PCWSTR(wide.as_ptr())) };
                        let nh = ui::measure(fonts.note, &broken, tw);
                        move_to(*title, ix, y, tw, th);
                        move_to(*note, ix, y + th + px(3), tw, nh);
                        move_to(*s, ix + iw - switch.0, y + (th - switch.1) / 2, switch.0, switch.1);
                        y += (th + px(3) + nh).max(switch.1);
                    }
                    Row::Action { button, width, note } => {
                        move_to(*button, ix, y, *width, px(36));
                        y += px(36);
                        if let Some(n) = note {
                            let nh = ui::measure(fonts.note, &text_of(*n), iw);
                            y += note_gap;
                            move_to(*n, ix, y, iw, nh);
                            y += nh;
                        }
                    }
                    Row::Info { text } => {
                        let role = l_role(&l.roles, *text);
                        let f = font_of(role);
                        let h = ui::measure(f, &text_of(*text), iw);
                        move_to(*text, ix, y, iw, h);
                        y += h;
                    }
                }
            }
            y += px(CARD_PAD);
            page.boxes.push(RECT {
                left: x0,
                top,
                right: x0 + cw,
                bottom: y,
            });
            y += px(16);
        }
        tallest = tallest.max(y);
    }
    let height = (tallest + px(FOOTER)).max(px(560));
    l.height = height;
    // The side panel's sections.
    for (i, page) in l.pages.iter().enumerate() {
        move_to(page.nav, px(14), px(112) + i as i32 * px(52), px(SIDE - 28), px(44));
    }
    // Save and Cancel, at the far end of the footer.
    let bw = px(40) + ui::width_of(fonts.button, &window_text(l.save)).max(px(70));
    let cw2 = px(40) + ui::width_of(fonts.button, &window_text(l.cancel)).max(px(60));
    let by = height - px(FOOTER) + (px(FOOTER) - px(38)) / 2;
    let right = px(W - PAD);
    move_to(l.cancel, right - cw2, by, cw2, px(38));
    move_to(l.save, right - cw2 - px(10) - bw, by, bw, px(38));
}

fn l_role(roles: &HashMap<isize, Role>, h: HWND) -> Role {
    roles.get(&(h.0 as isize)).copied().unwrap_or(Role::Note)
}

fn window_text(h: HWND) -> String {
    let mut buf = vec![0u16; 512];
    // SAFETY: our own control; `buf` lives for the call.
    let n = unsafe { GetWindowTextW(h, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn page_controls(p: &Page) -> Vec<HWND> {
    let mut out = vec![p.title, p.sub];
    for card in &p.cards {
        for row in card {
            match row {
                Row::Field {
                    label,
                    input,
                    side,
                    note,
                    ..
                } => {
                    out.extend([*label, *input]);
                    if let Some((b, _)) = side {
                        out.push(*b);
                    }
                    if let Some((n, _)) = note {
                        out.push(*n);
                    }
                }
                Row::Toggle { title, note, switch } => out.extend([*title, *note, *switch]),
                Row::Action { button, note, .. } => {
                    out.push(*button);
                    if let Some(n) = note {
                        out.push(*n);
                    }
                }
                Row::Info { text } => out.push(*text),
            }
        }
    }
    out
}

/// Shows section `n` (0..4) and hides the others.
pub fn show_page(n: usize) {
    // Gathered first: showing a window sends messages that read LOOK too.
    let Some((window, show, hide)) = LOOK.with(|l| {
        let mut l = l.borrow_mut();
        let l = l.last_mut()?;
        let n = n.min(l.pages.len() - 1);
        l.current = n;
        let mut show = vec![l.save, l.cancel];
        let mut hide = Vec::new();
        for (i, p) in l.pages.iter().enumerate() {
            show.push(p.nav);
            if i == n { &mut show } else { &mut hide }.extend(page_controls(p));
        }
        Some((l.window, show, hide))
    }) else {
        return;
    };
    // SAFETY: windows of this thread.
    unsafe {
        for h in hide {
            let _ = ShowWindow(h, SW_HIDE);
        }
        for h in show {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = InvalidateRect(Some(h), None, false);
        }
        let _ = InvalidateRect(Some(window), None, true);
    }
}

pub fn current_page() -> usize {
    LOOK.with(|l| l.borrow().last().map_or(0, |l| l.current))
}

/// A switch's state (kept in the button itself).
pub fn checked(h: HWND) -> bool {
    // SAFETY: our own control.
    unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) != 0 }
}

pub fn check(h: HWND, on: bool) {
    // SAFETY: our own control.
    unsafe {
        SetWindowLongPtrW(h, GWLP_USERDATA, on as isize);
        let _ = InvalidateRect(Some(h), None, false);
    }
}

/// The Settings window's own messages: painting, colors, its switches and
/// its sections. None: `win::app` handles the message.
pub fn handle(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_ERASEBKGND => Some(LRESULT(1)),
        // Not ours yet (still being made): the default paint validates it.
        WM_PAINT => paint(hwnd).then_some(LRESULT(0)),
        WM_CTLCOLORSTATIC => {
            let dc = HDC(wparam.0 as _);
            let child = HWND(lparam.0 as _);
            LOOK.with(|l| {
                let l = l.borrow();
                let l = l.iter().find(|l| l.window == hwnd)?;
                let role = l.roles.get(&(child.0 as isize)).copied().unwrap_or(Role::Note);
                let (ink, brush) = match role {
                    Role::PageTitle => (color::INK, l.page_brush),
                    Role::PageSub => (color::MUTED, l.page_brush),
                    Role::Label | Role::ToggleTitle | Role::Info => (color::INK, l.card_brush),
                    _ => (color::MUTED, l.card_brush),
                };
                // SAFETY: the DC the control paints with, for this message.
                unsafe {
                    SetBkMode(dc, TRANSPARENT);
                    SetTextColor(dc, COLORREF(ink.colorref()));
                }
                Some(LRESULT(brush.0 as isize))
            })
        }
        WM_DRAWITEM => {
            // SAFETY: for WM_DRAWITEM, lparam points to a DRAWITEMSTRUCT.
            let d = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
            draw_item(hwnd, d);
            Some(LRESULT(1))
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as i32;
            let code = ((wparam.0 >> 16) & 0xffff) as u32;
            let from = HWND(lparam.0 as _);
            if (ID_S_NAV..ID_S_NAV + PAGES.len() as i32).contains(&id) {
                show_page((id - ID_S_NAV) as usize);
                return Some(LRESULT(0));
            }
            // A switch, or a click on its title or note.
            let switch = LOOK.with(|l| {
                let l = l.borrow();
                let l = l.iter().find(|l| l.window == hwnd)?;
                if l.roles.get(&(from.0 as isize)) == Some(&Role::Switch) && code == BN_CLICKED {
                    return Some(from);
                }
                if code == STN_CLICKED {
                    return l.partners.get(&(from.0 as isize)).copied();
                }
                None
            });
            if let Some(s) = switch {
                check(s, !checked(s));
                // SAFETY: tells our own window the switch changed, as a check box would.
                unsafe {
                    let id = GetDlgCtrlID(s);
                    let _ = PostMessageW(
                        Some(hwnd),
                        WM_COMMAND,
                        WPARAM(((BN_CLICKED as usize) << 16) | (id as usize & 0xffff) | (1 << 31)),
                        LPARAM(s.0 as isize),
                    );
                }
                return Some(LRESULT(0));
            }
            None
        }
        // The last message, after the children are gone.
        WM_NCDESTROY => {
            LOOK.with(|l| {
                let mut all = l.borrow_mut();
                if let Some(i) = all.iter().position(|l| l.window == hwnd) {
                    let old = all.remove(i);
                    // SAFETY: brushes and fonts we made; the window is going.
                    unsafe {
                        let _ = DeleteObject(old.page_brush.into());
                        let _ = DeleteObject(old.card_brush.into());
                        for f in old.fonts.all() {
                            let _ = DeleteObject(f.into());
                        }
                    }
                }
            });
            None
        }
        _ => None,
    }
}

/// A switch's own WM_COMMAND that [`handle`] posts after toggling it (high
/// bit set): `win::app` may react to it, never toggles again.
pub fn is_echo(wparam: WPARAM) -> bool {
    wparam.0 & (1 << 31) != 0
}

fn paint(hwnd: HWND) -> bool {
    LOOK.with(|l| {
        let l = l.borrow();
        let Some(l) = l.iter().find(|l| l.window == hwnd) else {
            return false;
        };
        let k = l.k;
        let px = |v: f32| v * k;
        let mut ps = PAINTSTRUCT::default();
        // SAFETY: painting our own window between BeginPaint and EndPaint.
        unsafe {
            let dc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let (w, h) = (rc.right, rc.bottom);
            let mut c = Canvas::new(w, h);
            c.fill(color::PAGE);
            // The side panel.
            let side = px(SIDE as f32);
            c.round_rect(0.0, 0.0, side, h as f32, 0.0, color::NAVY);
            c.gradient(0, 0, side as i32, px(90.0) as i32, color::NAVY_2, color::NAVY);
            let p = &l.pages[l.current];
            for b in &p.boxes {
                let (x, y, bw, bh) = (
                    b.left as f32,
                    b.top as f32,
                    (b.right - b.left) as f32,
                    (b.bottom - b.top) as f32,
                );
                c.shadow(x, y + px(2.0), bw, bh, px(14.0), px(10.0), Rgba(16, 24, 49, 22));
                c.round_rect(x, y, bw, bh, px(14.0), color::CARD);
                c.round_rect_line(x, y, bw, bh, px(14.0), px(1.0), color::LINE);
            }
            for (x1, x2, y) in &p.dividers {
                c.round_rect(
                    *x1 as f32,
                    *y as f32,
                    (*x2 - *x1) as f32,
                    px(1.0).max(1.0),
                    0.0,
                    color::LINE,
                );
            }
            // The footer's line.
            let fy = (h - l.footer) as f32;
            c.round_rect(side, fy, w as f32 - side, px(1.0).max(1.0), 0.0, color::LINE);
            if let Some(mut dib) = Dib::new(w, h) {
                dib.load(&c);
                let _ = BitBlt(dc, 0, 0, w, h, Some(dib.dc()), 0, 0, SRCCOPY);
            }
            // The brand at the top of the side panel.
            let icon = super::app::app_icon(32);
            let (ix, iy) = (px(22.0) as i32, px(30.0) as i32);
            let layout = GetLayout(dc);
            if layout & LAYOUT_RTL.0 != 0 {
                // Mirrored windows flip pictures: keep the logo as it is.
                SetLayout(
                    dc,
                    windows::Win32::Graphics::Gdi::DC_LAYOUT(layout | LAYOUT_BITMAPORIENTATIONPRESERVED.0),
                );
            }
            let _ = DrawIconEx(dc, ix, iy, icon, px(36.0) as i32, px(36.0) as i32, 0, None, DI_NORMAL);
            SetLayout(dc, windows::Win32::Graphics::Gdi::DC_LAYOUT(layout));
            let tx = ix + px(48.0) as i32;
            ui::text(
                dc,
                l.fonts.brand,
                "WINDOLIVE",
                RECT {
                    left: tx,
                    top: px(26.0) as i32,
                    right: side as i32 - px(8.0) as i32,
                    bottom: px(50.0) as i32,
                },
                color::ON_DARK,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER,
            );
            ui::text(
                dc,
                l.fonts.small,
                &l.version,
                RECT {
                    left: tx,
                    top: px(50.0) as i32,
                    right: side as i32 - px(8.0) as i32,
                    bottom: px(70.0) as i32,
                },
                color::ON_DARK_MUTED,
                DT_LEFT | DT_SINGLELINE | DT_VCENTER,
            );
            let _ = EndPaint(hwnd, &ps);
        }
        true
    })
}

/// Draws an owner-drawn button: a section in the side panel, a switch, or
/// a primary or secondary button.
fn draw_item(hwnd: HWND, d: &DRAWITEMSTRUCT) {
    LOOK.with(|l| {
        let l = l.borrow();
        let Some(l) = l.iter().find(|l| l.window == hwnd) else {
            return;
        };
        let role = l
            .roles
            .get(&(d.hwndItem.0 as isize))
            .copied()
            .unwrap_or(Role::Secondary);
        let r = d.rcItem;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let pressed = d.itemState.0 & ODS_SELECTED.0 != 0;
        let focus = d.itemState.0 & ODS_FOCUS.0 != 0;
        let disabled = d.itemState.0 & ODS_DISABLED.0 != 0;
        let k = l.k;
        let (wf, hf) = (w as f32, h as f32);
        let mut c = Canvas::new(w, h);
        let mut text_ink = color::INK;
        let mut font = l.fonts.button;
        let mut label = window_text(d.hwndItem);
        let mut align = DT_CENTER;
        let mut glyph: Option<(char, Rgba)> = None;
        match role {
            Role::Nav(i) => {
                c.fill(color::NAVY);
                let on = i == l.current;
                if on {
                    c.round_rect(0.0, 0.0, wf, hf, 10.0 * k, Rgba(0, 160, 255, 46));
                    c.round_rect(0.0, hf * 0.22, 3.0 * k, hf * 0.56, 1.5 * k, color::CYAN);
                } else if pressed {
                    c.round_rect(0.0, 0.0, wf, hf, 10.0 * k, Rgba(255, 255, 255, 18));
                }
                text_ink = if on { color::ON_DARK } else { color::ON_DARK_MUTED };
                glyph = Some((l.pages[i].glyph, if on { color::CYAN } else { color::ON_DARK_MUTED }));
                font = l.fonts.nav;
                align = DT_LEFT;
            }
            Role::Switch => {
                c.fill(color::CARD);
                let on = checked(d.hwndItem);
                let track = if on { color::ACCENT } else { Rgba::rgb(196, 203, 216) };
                c.round_rect(0.0, 0.0, wf, hf, hf / 2.0, track);
                let knob = hf / 2.0 - 3.0 * k;
                let cx = if on { wf - hf / 2.0 } else { hf / 2.0 };
                c.circle(cx, hf / 2.0 + 0.5 * k, knob, Rgba(0, 0, 0, 40));
                c.circle(cx, hf / 2.0, knob, Rgba::rgb(255, 255, 255));
                if focus {
                    c.round_rect_line(0.0, 0.0, wf, hf, hf / 2.0, 2.0 * k, color::INK.with_alpha(120));
                }
                label.clear();
            }
            Role::Primary => {
                c.fill(color::CARD.mix(color::PAGE, 1.0));
                let fill = if pressed { color::ACCENT_HOVER } else { color::ACCENT };
                c.round_rect(0.0, 0.0, wf, hf, 9.0 * k, fill);
                if focus {
                    c.round_rect_line(1.0, 1.0, wf - 2.0, hf - 2.0, 8.0 * k, 1.5 * k, Rgba(255, 255, 255, 170));
                }
                text_ink = Rgba::rgb(255, 255, 255);
            }
            _ => {
                // Secondary: on a card (white) or the footer (page color).
                let bg = if d.CtlID as i32 == IDCANCEL.0 {
                    color::PAGE
                } else {
                    color::CARD
                };
                c.fill(bg);
                let fill = if pressed {
                    Rgba::rgb(232, 237, 246)
                } else {
                    Rgba::rgb(255, 255, 255)
                };
                c.round_rect(0.0, 0.0, wf, hf, 9.0 * k, fill);
                c.round_rect_line(0.0, 0.0, wf, hf, 9.0 * k, 1.0 * k, Rgba::rgb(200, 208, 222));
                if focus {
                    c.round_rect_line(1.0, 1.0, wf - 2.0, hf - 2.0, 8.0 * k, 1.5 * k, color::ACCENT);
                }
                text_ink = if disabled { color::MUTED } else { color::ACCENT };
            }
        }
        let Some(mut dib) = Dib::new(w, h) else { return };
        dib.load(&c);
        // SAFETY: the item's DC, for this message.
        unsafe {
            let _ = BitBlt(d.hDC, r.left, r.top, w, h, Some(dib.dc()), 0, 0, SRCCOPY);
        }
        let mut tr_rect = r;
        if let Some((g, ink)) = glyph {
            let gx = r.left + (14.0 * k) as i32;
            let gr = RECT {
                left: gx,
                right: gx + (24.0 * k) as i32,
                ..r
            };
            ui::text(
                d.hDC,
                l.fonts.icon,
                &g.to_string(),
                gr,
                ink,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            tr_rect.left = gr.right + (10.0 * k) as i32;
        }
        if !label.is_empty() {
            ui::text(
                d.hDC,
                font,
                &label,
                tr_rect,
                text_ink,
                align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }
    });
}
