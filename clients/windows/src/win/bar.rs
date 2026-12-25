//! The floating control bar and the colored ring around the pointer.
//!
//! The bar is a small pill that appears with the talk shortcut: its color
//! and word say what Windolive is doing (listening, thinking, working,
//! speaking), a line says what it heard or does, and four buttons mute the
//! microphone, stop now, switch to typing and end. It can be dragged
//! anywhere and remembers where. It is drawn with per-pixel alpha, never
//! takes the keyboard focus, and is left out of the screenshots the brain
//! gets. While Windolive's own clicks are sent, it lets clicks through
//! ([`pass_through`]) so it never catches one meant for the app below.
//!
//! The ring follows the pointer while Windolive works the mouse, so the
//! person always sees which pointer moves on its own.
//!
//! Every decision is in [`crate::bar`]; this module draws and listens.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::time::Instant;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_TOP, DT_VCENTER, DeleteObject, HFONT,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::ui::{self, Dib, color};
use crate::bar::{self, Button, Hit, Phase};
use crate::i18n::tr;
use crate::paint::{Canvas, Rgba};

/// Posted to the main window: a bar button was clicked (`wparam`: its index
/// in [`bar::BUTTONS`]).
pub const WM_BAR_BUTTON: u32 = WM_APP + 20;
/// Posted to the main window: the bar was dragged to (`wparam`, `lparam`).
pub const WM_BAR_MOVED: u32 = WM_APP + 21;
/// The bar's own: draw again (posted from any thread).
const WM_BAR_DRAW: u32 = WM_APP + 1;
/// The bar's own: show (`wparam` 1) or hide (0).
const WM_BAR_SHOW: u32 = WM_APP + 2;

const TIMER_ANIM: usize = 1;
const TIMER_RING: usize = 2;
const ANIM_MS: u32 = 66;
const RING_MS: u32 = 15;

static BAR: AtomicIsize = AtomicIsize::new(0);
static RING: AtomicIsize = AtomicIsize::new(0);
static MAIN: AtomicIsize = AtomicIsize::new(0);
/// Windolive's clicks are being sent: the bar lets clicks through.
static PASSING: AtomicU32 = AtomicU32::new(0);
/// The live model's voice is playing.
static TALKING: AtomicBool = AtomicBool::new(false);
/// The ring is wanted (Settings) and Windolive drives the real pointer.
static RING_ON: AtomicBool = AtomicBool::new(true);

struct Model {
    text: String,
    phase: Phase,
    changed: Instant,
    state: bar::State,
    hover: Option<Button>,
    pressed: Option<Button>,
    /// Where the person put the bar (window position), once dragged.
    at: Option<(i32, i32)>,
    shown: bool,
    started: Instant,
    /// Requests wait their turn: the small second line (`bar::next_line`).
    next: String,
}

static MODEL: Mutex<Option<Model>> = Mutex::new(None);
/// The last frame drawn (the screenshot check saves it).
static LAST: Mutex<Option<Canvas>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Model) -> R) -> Option<R> {
    MODEL.lock().ok()?.as_mut().map(f)
}

fn hwnd(a: &AtomicIsize) -> Option<HWND> {
    let v = a.load(Ordering::SeqCst);
    (v != 0).then_some(HWND(v as _))
}

fn post(to: &AtomicIsize, msg: u32, w: usize, l: isize) {
    if let Some(h) = hwnd(to) {
        // SAFETY: posting to our own window; a closed one only drops it.
        unsafe {
            let _ = PostMessageW(Some(h), msg, WPARAM(w), LPARAM(l));
        }
    }
}

/// Makes the bar and the ring (hidden). `main` gets the bar's clicks.
pub fn create(instance: HINSTANCE, main: HWND, at: Option<(i32, i32)>) -> Result<(), String> {
    *MODEL.lock().map_err(|_| "bar: poisoned")? = Some(Model {
        text: String::new(),
        phase: Phase::Idle,
        changed: Instant::now(),
        state: bar::State::default(),
        hover: None,
        pressed: None,
        at,
        shown: false,
        started: Instant::now(),
        next: String::new(),
    });
    MAIN.store(main.0 as isize, Ordering::SeqCst);
    // SAFETY: window classes and windows of this thread.
    unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        for (name, proc_) in [
            (
                w!("WindoliveControlBar"),
                bar_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
            ),
            (w!("WindolivePointerRing"), ring_proc),
        ] {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: instance,
                hCursor: cursor,
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                return Err("bar: cannot register the window class".into());
            }
        }
        let bar = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
            w!("WindoliveControlBar"),
            w!("Windolive"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(|e| format!("bar window: {e}"))?;
        let ring = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            w!("WindolivePointerRing"),
            w!(""),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(|e| format!("pointer ring: {e}"))?;
        // Never in a screenshot the brain gets (Windows 10 2004 and later).
        if std::env::var("WINDOLIVE_APP_SHOTS").is_err() {
            let _ = SetWindowDisplayAffinity(bar, WDA_EXCLUDEFROMCAPTURE);
            let _ = SetWindowDisplayAffinity(ring, WDA_EXCLUDEFROMCAPTURE);
        }
        BAR.store(bar.0 as isize, Ordering::SeqCst);
        RING.store(ring.0 as isize, Ordering::SeqCst);
        draw_ring(ring);
    }
    Ok(())
}

/// The bar's window (for the screenshot check).
pub fn window() -> Option<HWND> {
    hwnd(&BAR)
}

/// Says `text` in `phase` on the bar and shows it (from any thread).
pub fn set(text: &str, phase: Phase) {
    with(|m| {
        if m.phase != phase {
            m.changed = Instant::now();
        }
        m.text = text.to_string();
        m.phase = phase;
        if text.is_empty() {
            m.changed = Instant::now();
        }
    });
    post(&BAR, WM_BAR_SHOW, 1, 0);
}

/// Changes only the state (the text stays), e.g. when an action starts.
pub fn set_phase(phase: Phase) {
    let changed = with(|m| {
        let c = m.phase != phase;
        if c {
            m.phase = phase;
            m.changed = Instant::now();
        }
        c
    });
    if changed == Some(true) {
        post(&BAR, WM_BAR_DRAW, 0, 0);
    }
}

pub fn phase() -> Phase {
    with(|m| m.phase).unwrap_or(Phase::Idle)
}

/// Updates what the buttons depend on (from any thread).
/// What waits its turn, as the bar's second line; "" when nothing does.
pub fn next(line: &str) {
    with(|m| m.next = line.to_string());
    post(&BAR, WM_BAR_DRAW, 0, 0);
}

pub fn state(f: impl FnOnce(&mut bar::State)) {
    with(|m| f(&mut m.state));
    post(&BAR, WM_BAR_DRAW, 0, 0);
}

pub fn get_state() -> bar::State {
    with(|m| m.state).unwrap_or_default()
}

pub fn hide() {
    post(&BAR, WM_BAR_SHOW, 0, 0);
}

/// The live model's voice is playing (or stopped).
pub fn talking(on: bool) {
    TALKING.store(on, Ordering::SeqCst);
}

/// The colored ring around the pointer while Windolive works (Settings).
pub fn ring_wanted(on: bool) {
    RING_ON.store(on, Ordering::SeqCst);
}

/// While this lives, the bar lets every click through to the window under
/// it: Windolive's own clicks never land on its bar.
pub struct PassThrough(());

pub fn pass_through() -> PassThrough {
    if PASSING.fetch_add(1, Ordering::SeqCst) == 0 {
        set_transparent(true);
    }
    PassThrough(())
}

impl Drop for PassThrough {
    fn drop(&mut self) {
        if PASSING.fetch_sub(1, Ordering::SeqCst) == 1 {
            set_transparent(false);
        }
    }
}

fn set_transparent(on: bool) {
    let Some(bar) = hwnd(&BAR) else { return };
    // SAFETY: another thread may change our window's extended style; the
    // flag only changes hit testing.
    unsafe {
        let ex = GetWindowLongPtrW(bar, GWL_EXSTYLE);
        let t = WS_EX_TRANSPARENT.0 as isize;
        let new = if on { ex | t } else { ex & !t };
        if new != ex {
            SetWindowLongPtrW(bar, GWL_EXSTYLE, new);
        }
    }
}

fn scale(h: HWND) -> f32 {
    // SAFETY: a window of this process.
    let dpi = unsafe { GetDpiForWindow(h) }.max(96);
    dpi as f32 / 96.0
}

fn layout(h: HWND) -> bar::Layout {
    bar::layout(scale(h), crate::i18n::arabic())
}

/// Fonts for one frame, deleted when dropped.
struct Fonts {
    word: HFONT,
    text: HFONT,
    small: HFONT,
    icon: HFONT,
}

impl Fonts {
    fn new(k: f32) -> Fonts {
        let px = |v: f32| (v * k).round() as i32;
        Fonts {
            word: ui::font(px(14.0), 600, "Segoe UI"),
            text: ui::font(px(15.0), 400, "Segoe UI"),
            small: ui::font(px(12.5), 400, "Segoe UI"),
            icon: ui::icon_font(px(16.0)),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        // SAFETY: fonts we made, no longer selected anywhere.
        unsafe {
            for f in [self.word, self.text, self.small, self.icon] {
                let _ = DeleteObject(f.into());
            }
        }
    }
}

fn rect(r: bar::Rect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    }
}

/// Draws the bar as it is now into a canvas (the bar's size at its DPI).
fn frame(k: f32, l: &bar::Layout) -> Option<Canvas> {
    let m = MODEL.lock().ok()?;
    let m = m.as_ref()?;
    let px = |v: f32| v * k;
    let mut c = Canvas::new(l.w, l.h);
    let p = l.pill;
    let (x, y, w, h) = (p.x as f32, p.y as f32, p.w as f32, p.h as f32);
    c.shadow(x, y + px(3.0), w, h, h / 2.0, l.margin as f32 * 0.9, Rgba(0, 0, 0, 120));
    c.round_rect(x, y, w, h, h / 2.0, Rgba(14, 19, 33, 255));
    c.round_rect_line(x, y, w, h, h / 2.0, px(1.0), Rgba(255, 255, 255, 34));
    let tint = m.phase.color();
    // The badge: the state's color around a dot that pulses while busy.
    let b = l.badge;
    let bh = px(32.0);
    let by = b.y as f32 + (b.h as f32 - bh) / 2.0;
    c.round_rect(b.x as f32, by, b.w as f32, bh, bh / 2.0, tint.with_alpha(40));
    let rtl = crate::i18n::arabic();
    let dot_x = if rtl {
        (b.x + b.w) as f32 - px(16.0)
    } else {
        b.x as f32 + px(16.0)
    };
    let dot_y = b.y as f32 + b.h as f32 / 2.0;
    if m.phase.active() {
        let t = m.started.elapsed().as_secs_f32();
        let wave = ((t * std::f32::consts::TAU / 1.4).sin() * 0.5 + 0.5) * 150.0;
        c.glow(dot_x, dot_y, px(5.0), px(8.0), tint.with_alpha(wave as u8));
    }
    c.circle(dot_x, dot_y, px(5.0), tint);
    // The buttons.
    for (button, r) in &l.buttons {
        let on = bar::enabled(*button, &m.state);
        let hover = on && m.hover == Some(*button);
        let fill = match button {
            Button::Mic if m.state.live && m.state.muted => color::BAD.with_alpha(if hover { 150 } else { 110 }),
            Button::Mic if m.state.live || m.state.recording => color::CYAN.with_alpha(if hover { 90 } else { 55 }),
            Button::Mic if m.state.paused => m.phase.color().with_alpha(if hover { 110 } else { 70 }),
            Button::Voice if m.state.silent => color::ACCENT.with_alpha(if hover { 120 } else { 80 }),
            Button::Stop if on => color::BAD.with_alpha(if hover { 120 } else { 70 }),
            Button::End if hover => color::BAD.with_alpha(110),
            _ if !on => Rgba(255, 255, 255, 8),
            _ if hover => Rgba(255, 255, 255, 46),
            _ => Rgba(255, 255, 255, 20),
        };
        let rr = r.w as f32 / 2.0;
        c.circle(r.x as f32 + rr, r.y as f32 + rr, rr, fill);
    }
    let saved = c.alphas();
    let mut dib = Dib::new(l.w, l.h)?;
    dib.load(&c);
    let f = Fonts::new(k);
    let dc = dib.dc();
    let word_rect = if rtl {
        RECT {
            left: b.x + px(8.0) as i32,
            top: b.y,
            right: (dot_x - px(12.0)) as i32,
            bottom: b.y + b.h,
        }
    } else {
        RECT {
            left: (dot_x + px(12.0)) as i32,
            top: b.y,
            right: b.x + b.w - px(8.0) as i32,
            bottom: b.y + b.h,
        }
    };
    let align = if rtl { DT_RIGHT } else { DT_LEFT };
    ui::text(
        dc,
        f.word,
        &tr(if super::film::on() { "Recording" } else { m.phase.word() }),
        word_rect,
        tint.mix(Rgba::rgb(255, 255, 255), 0.25),
        align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
    let (line, line_color) = match m.hover {
        Some(b) => (tr(b.tip(&m.state)), color::ON_DARK_MUTED),
        None => (m.text.clone(), color::ON_DARK),
    };
    let line_align = if crate::app::right_to_left(&line) {
        DT_RIGHT
    } else {
        DT_LEFT
    };
    // Teach mode: the last step, and under it how to finish.
    // Otherwise, while requests wait their turn: the next one.
    let under = match (m.state.teaching && m.hover.is_none(), m.state.paused) {
        (false, _) if m.hover.is_none() && !m.next.is_empty() => Some(m.next.clone()),
        (false, _) => None,
        (true, false) => Some(tr("Finished? Press Esc twice.")),
        (true, true) => Some(tr("I see nothing until you go on.")),
    };
    let mut at = rect(l.text);
    if let Some(under) = under {
        let mid = (at.top + at.bottom) / 2 + px(3.0) as i32;
        let low = RECT { top: mid, ..at };
        at.bottom = mid;
        ui::text(
            dc,
            f.small,
            &under,
            low,
            color::ON_DARK_MUTED,
            align | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        at.top += px(8.0) as i32;
    }
    ui::text(
        dc,
        f.text,
        &line,
        at,
        line_color,
        line_align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
    for (button, r) in &l.buttons {
        let on = bar::enabled(*button, &m.state);
        let glyph = button.glyph(&m.state).to_string();
        let ink = if on {
            Rgba::rgb(240, 244, 250)
        } else {
            Rgba::rgb(92, 102, 122)
        };
        ui::text(
            dc,
            f.icon,
            &glyph,
            rect(*r),
            ink,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }
    dib.store(&mut c);
    c.restore_alpha(&saved);
    Some(c)
}

fn draw(h: HWND) {
    let k = scale(h);
    let l = layout(h);
    let Some(c) = frame(k, &l) else { return };
    let Some(mut dib) = Dib::new(c.w, c.h) else { return };
    dib.load(&c);
    let mut r = RECT::default();
    // SAFETY: our own window.
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    ui::update_layered(h, &dib, r.left, r.top);
    if let Ok(mut last) = LAST.lock() {
        *last = Some(c);
    }
}

/// The last frame drawn (premultiplied BGRA), for the screenshot check.
pub fn last_frame() -> Option<Canvas> {
    LAST.lock().ok()?.clone()
}

fn show(h: HWND) {
    let l = layout(h);
    let at = with(|m| m.at).flatten();
    let (cx, cy) = match at {
        Some((x, y)) => (x + l.w / 2, y + l.h / 2),
        None => {
            let mut p = POINT::default();
            // SAFETY: a plain read.
            unsafe {
                let _ = GetCursorPos(&mut p);
            }
            (p.x, p.y)
        }
    };
    let work = ui::work_area_at(cx, cy);
    let lift = (24.0 * scale(h)) as i32;
    let (x, y) = bar::place(at, (l.w, l.h), work, lift);
    let was = with(|m| std::mem::replace(&mut m.shown, true)).unwrap_or(false);
    // SAFETY: our own window.
    unsafe {
        if !was {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, l.w, l.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            SetTimer(Some(h), TIMER_ANIM, ANIM_MS, None);
        } else {
            // Keep it above windows that came to the front since.
            let _ = SetWindowPos(
                h,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
        }
    }
    draw(h);
}

fn hide_now(h: HWND) {
    with(|m| {
        m.shown = false;
        m.hover = None;
    });
    // SAFETY: our own windows.
    unsafe {
        let _ = KillTimer(Some(h), TIMER_ANIM);
        let _ = ShowWindow(h, SW_HIDE);
    }
    show_ring(false);
}

fn screen_to_bar(h: HWND, lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xffff) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
    let mut r = RECT::default();
    // SAFETY: our own window.
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    (x - r.left, y - r.top)
}

fn client_point(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam.0 & 0xffff) as i16 as i32,
        ((lparam.0 >> 16) & 0xffff) as i16 as i32,
    )
}

fn button_at(h: HWND, x: i32, y: i32) -> Option<Button> {
    match bar::hit(&layout(h), x, y) {
        Hit::Button(b) => Some(b),
        _ => None,
    }
}

unsafe extern "system" fn bar_proc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match std::panic::catch_unwind(|| bar_inner(h, msg, wparam, lparam)) {
        Ok(r) => r,
        // SAFETY: default handling of our own window's message.
        Err(_) => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
}

fn bar_inner(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_BAR_SHOW => {
            if wparam.0 == 1 {
                show(h);
            } else {
                hide_now(h);
            }
            LRESULT(0)
        }
        WM_BAR_DRAW => {
            if with(|m| m.shown) == Some(true) {
                draw(h);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let (x, y) = screen_to_bar(h, lparam);
            LRESULT(match bar::hit(&layout(h), x, y) {
                Hit::Button(_) => HTCLIENT as isize,
                Hit::Drag => HTCAPTION as isize,
                Hit::Outside => HTTRANSPARENT as isize,
            })
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xffff) as u32 == HTCLIENT {
                // SAFETY: a system cursor.
                unsafe {
                    if let Ok(hand) = LoadCursorW(None, IDC_HAND) {
                        SetCursor(Some(hand));
                    }
                }
                return LRESULT(1);
            }
            // SAFETY: default handling.
            unsafe { DefWindowProcW(h, msg, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            let (x, y) = client_point(lparam);
            let b = button_at(h, x, y);
            let changed = with(|m| std::mem::replace(&mut m.hover, b) != b).unwrap_or(false);
            let mut t = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            // SAFETY: `t` lives for the call.
            unsafe {
                let _ = TrackMouseEvent(&mut t);
            }
            if changed {
                draw(h);
            }
            LRESULT(0)
        }
        0x02A3 /* WM_MOUSELEAVE */ => {
            if with(|m| m.hover.take().is_some()) == Some(true) {
                draw(h);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = client_point(lparam);
            let b = button_at(h, x, y);
            with(|m| m.pressed = b);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = client_point(lparam);
            let b = button_at(h, x, y);
            let pressed = with(|m| m.pressed.take()).flatten();
            let state = get_state();
            if let Some(b) = b
                && pressed == Some(b)
                && bar::enabled(b, &state)
                && let Some(i) = bar::BUTTONS.iter().position(|x| *x == b)
            {
                post(&MAIN, WM_BAR_BUTTON, i, 0);
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            let mut r = RECT::default();
            // SAFETY: our own window.
            unsafe {
                let _ = GetWindowRect(h, &mut r);
            }
            with(|m| m.at = Some((r.left, r.top)));
            post(&MAIN, WM_BAR_MOVED, r.left as isize as usize, r.top as isize);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_ANIM => {
            tick(h);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            draw(h);
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
}

/// Every frame while shown: Live settles back to listening, the dot
/// pulses, and the ring shows while Windolive works the pointer.
fn tick(h: HWND) {
    let talking = TALKING.load(Ordering::SeqCst);
    let (redraw, acting) = with(|m| {
        let mut redraw = m.phase.active();
        if m.state.live {
            let quiet = m.changed.elapsed().as_millis() as u64;
            let next = bar::live_settle(m.phase, quiet, talking, m.state.muted);
            if next != m.phase {
                m.phase = next;
                m.changed = Instant::now();
                redraw = true;
            }
        }
        (redraw, m.phase == Phase::Acting)
    })
    .unwrap_or((false, false));
    show_ring(acting && RING_ON.load(Ordering::SeqCst));
    if redraw {
        draw(h);
    }
}

// ------------------------------------------------------------------ the ring

const RING_SIZE: f32 = 64.0;

fn draw_ring(h: HWND) {
    let k = scale(h);
    let size = (RING_SIZE * k).round() as i32;
    let mut c = Canvas::new(size, size);
    let mid = size as f32 / 2.0;
    let tint = Phase::Acting.color();
    c.glow(mid, mid, 15.0 * k, 12.0 * k, tint.with_alpha(110));
    c.ring(mid, mid, 17.0 * k, 3.0 * k, tint);
    c.ring(mid, mid, 14.0 * k, 1.0 * k, Rgba(255, 255, 255, 140));
    let Some(mut dib) = Dib::new(size, size) else { return };
    dib.load(&c);
    let mut p = POINT::default();
    // SAFETY: a plain read.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    ui::update_layered(h, &dib, p.x - size / 2, p.y - size / 2);
}

static RING_SHOWN: AtomicBool = AtomicBool::new(false);

fn show_ring(on: bool) {
    let Some(ring) = hwnd(&RING) else { return };
    if RING_SHOWN.swap(on, Ordering::SeqCst) == on {
        return;
    }
    // SAFETY: our own window, on this (the UI) thread.
    unsafe {
        if on {
            draw_ring(ring);
            let _ = SetWindowPos(
                ring,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            SetTimer(Some(ring), TIMER_RING, RING_MS, None);
        } else {
            let _ = KillTimer(Some(ring), TIMER_RING);
            let _ = ShowWindow(ring, SW_HIDE);
        }
    }
}

unsafe extern "system" fn ring_proc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_TIMER && wparam.0 == TIMER_RING {
        let mut p = POINT::default();
        let mut r = RECT::default();
        // SAFETY: plain reads and a move of our own window.
        unsafe {
            let _ = GetCursorPos(&mut p);
            let _ = GetWindowRect(h, &mut r);
            let (w, hh) = (r.right - r.left, r.bottom - r.top);
            let (x, y) = (p.x - w / 2, p.y - hh / 2);
            if (x, y) != (r.left, r.top) {
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE);
            }
        }
        return LRESULT(0);
    }
    if msg == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    // SAFETY: default handling.
    unsafe { DefWindowProcW(h, msg, wparam, lparam) }
}
