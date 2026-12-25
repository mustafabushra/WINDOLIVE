//! Input. Background mode: window messages posted to the bound target only
//! (the window under the point, or the target's focused window), checked
//! against the target's pid and start time; the pointer never moves.
//! Drive mode: SendInput records tagged with EVENT_TAG in dwExtraInfo,
//! refused while the user holds a modifier (keys the agent holds aside), kept
//! on the target's window in Private mode; what the agent holds is tracked
//! and released (`keys::drive`, `Input::release_all`). Only what Windows
//! accepted counts as released: a blocked release stays tracked and is
//! retried before the next input (`keys::let_go`).

use std::time::{Duration, Instant};

use windolive_client_core::backend::Input;
use windolive_client_core::plan::{Held, PlannedEvent};
use windolive_client_core::privacy::TargetBinding;
use windolive_client_core::protocol::{Device, Mode};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEINPUT, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GUITHREADINFO, GetAncestor, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics,
    GetWindowThreadProcessId, PostMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_NULL, WindowFromPoint,
};

use super::{monitor, probe};
use crate::background::{self, Msg};
use crate::keys::{self, EXTRA_INFO, Record};
use crate::launch::WindowAction;
use crate::winlist;
use windolive_client_core::lines::Level;

/// Holds what the agent holds down in drive mode, so the modifier guard
/// skips it and `release_all` lets go of it.
#[derive(Default)]
pub struct WinInput {
    held: keys::Hands,
    /// The layout the keys in `held` went down with (public #1561).
    held_layout: keys::HeldLayout<HKL>,
}

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("input: {what}: {e}")
}

/// The window is the bound instance's (same pid, same start time).
fn owned_by(h: HWND, target: TargetBinding) -> bool {
    !h.0.is_null() && probe::pid_of(h) == target.pid && probe::start_time(target.pid) == Some(target.start_time)
}

/// The target's control that takes keys: the thread's focus window; when
/// that is null (the app is in the background, so Windows reports no
/// focus), the caret's window, then the thread's active window, then the
/// topmost window. Each candidate must belong to the target.
fn focus_window(target: TargetBinding) -> Result<HWND, String> {
    let windows = probe::windows();
    let top = winlist::paint_order(&windows, target)
        .last()
        .map(|(h, _)| probe::hwnd(*h))
        .ok_or("off_target_window")?;
    // A Store app's input thread is its CoreWindow's, not the frame host's.
    let top = probe::hwnd(probe::owner_of(top).1);
    // SAFETY: plain queries on a window of the target.
    unsafe {
        let thread = GetWindowThreadProcessId(top, None);
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let candidates = if GetGUIThreadInfo(thread, &mut gui).is_ok() {
            [gui.hwndFocus, gui.hwndCaret, gui.hwndActive].map(|h| h.0 as isize)
        } else {
            [0; 3]
        };
        let h = probe::hwnd(winlist::first_window(&candidates, top.0 as isize));
        if !owned_by(h, target) {
            return Err("off_target_window".into());
        }
        Ok(h)
    }
}

fn post(h: HWND, msg: u32, wparam: usize, lparam: isize) -> Result<(), String> {
    // SAFETY: PostMessageW copies the values; the window was checked to be the target's.
    unsafe { PostMessageW(Some(h), msg, WPARAM(wparam), LPARAM(lparam)) }.map_err(err("post"))
}

/// The bound app's windows, for `background::deliver`.
struct Bound(TargetBinding);

impl background::Windows for Bound {
    type W = HWND;

    fn at(&mut self, x: f64, y: f64) -> Option<HWND> {
        let screen = POINT {
            x: x.floor() as i32,
            y: y.floor() as i32,
        };
        // SAFETY: a plain query; the result is checked before use.
        let h = unsafe { WindowFromPoint(screen) };
        (!h.0.is_null()).then_some(h)
    }

    fn owned(&mut self, w: HWND) -> bool {
        owned_by(w, self.0)
    }

    fn focus(&mut self) -> Result<HWND, String> {
        focus_window(self.0)
    }

    fn post(&mut self, h: HWND, m: &Msg) -> Result<(), String> {
        match *m {
            Msg::Mouse { msg, x, y, wparam } => {
                let mut client = POINT {
                    x: x.floor() as i32,
                    y: y.floor() as i32,
                };
                // SAFETY: valid window and out pointer. On failure the
                // point would stay in screen coordinates and land elsewhere
                // in the window, so nothing is posted.
                if !unsafe { ScreenToClient(h, &mut client) }.as_bool() {
                    return Err("off_target_window: the window is gone".into());
                }
                post(h, msg, wparam, background::point_lparam(client.x, client.y))
            }
            Msg::Wheel { msg, x, y, delta } => post(
                h,
                msg,
                ((delta as u16) as usize) << 16,
                background::point_lparam(x.floor() as i32, y.floor() as i32),
            ),
            Msg::Key { msg, vk } => {
                // SAFETY: a pure mapping call.
                let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) };
                let extended = keys::EXTENDED_VKS.contains(&vk);
                post(h, msg, vk as usize, background::key_lparam(msg, scan, extended))
            }
            Msg::Char { unit } => post(h, background::WM_CHAR, unit as usize, 1),
            Msg::Sleep { .. } => Ok(()),
        }
    }

    fn sleep(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

fn background(events: &[PlannedEvent], target: TargetBinding) -> Result<&'static str, String> {
    let msgs = background::messages(events)?;
    background::deliver(&msgs, &mut Bound(target))?;
    Ok("pid-events")
}

/// The top-level window under a global point (0 for none).
pub(super) fn root_at(x: f64, y: f64) -> isize {
    // SAFETY: plain queries; a null window gives a null root.
    unsafe {
        let h = WindowFromPoint(POINT {
            x: x.floor() as i32,
            y: y.floor() as i32,
        });
        if h.0.is_null() {
            return 0;
        }
        GetAncestor(h, GA_ROOT).0 as isize
    }
}

fn input(r: &Record) -> Option<INPUT> {
    Some(match *r {
        Record::Mouse { dx, dy, data, flags } => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data as u32,
                    dwFlags: MOUSE_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Key { vk, scan, flags } => INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: KEYBD_EVENT_FLAGS(flags),
                    time: 0,
                    dwExtraInfo: EXTRA_INFO,
                },
            },
        },
        Record::Sleep { .. } => return None,
    })
}

/// One SendInput call; returns how many records Windows accepted.
fn send(records: &[Record]) -> usize {
    let inputs: Vec<INPUT> = records.iter().filter_map(input).collect();
    if inputs.is_empty() {
        return records.len();
    }
    // SAFETY: a slice of fully initialized INPUT records.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) as usize }
}

/// Put the pointer on a point of the desktop, marked as our own input.
pub(super) fn move_pointer(x: f64, y: f64) -> bool {
    let (s, _) = screen_and_layout();
    let (Ok(dx), Ok(dy)) = (keys::absolute(x, s[0], s[2]), keys::absolute(y, s[1], s[3])) else {
        return false;
    };
    send(&[Record::Mouse {
        dx,
        dy,
        data: 0,
        flags: keys::MOUSEEVENTF_MOVE | keys::MOUSEEVENTF_ABSOLUTE | keys::MOUSEEVENTF_VIRTUALDESK,
    }]) == 1
}

/// Whether the taskbar is under a point: its icons look alike in a picture,
/// so a click there by position is a guess (0.9.7 opened another app).
fn on_taskbar(x: f64, y: f64) -> bool {
    let root = root_at(x, y);
    root != 0
        && matches!(
            probe::class_name(HWND(root as *mut _)).as_str(),
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        )
}

/// The virtual screen and the foreground thread's keyboard layout.
fn screen_and_layout() -> (keys::VirtualScreen, HKL) {
    // SAFETY: system metrics and the foreground thread's layout are plain reads.
    unsafe {
        let screen = [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        ];
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        (screen, GetKeyboardLayout(thread))
    }
}

fn layout_fn(layout: HKL) -> impl Fn(char) -> Option<i16> {
    move |c| {
        let mut units = [0u16; 2];
        // SAFETY: VkKeyScanExW is a pure lookup in the layout.
        (c.encode_utf16(&mut units).len() == 1).then(|| unsafe { VkKeyScanExW(units[0], layout) })
    }
}

impl WinInput {
    fn drive(&mut self, events: &[PlannedEvent], target: Option<TargetBinding>) -> Result<&'static str, String> {
        // The control bar is left out of screenshots, so the model may aim
        // at what lies under it: let the clicks fall through while we drive.
        let _through = super::bar::pass_through();
        super::cue::stop();
        // SAFETY: GetAsyncKeyState only reads key state.
        keys::modifier_guard(
            &|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0,
            &keys::held_vks(&self.held),
        )?;
        let mut cursor = POINT::default();
        // SAFETY: a plain read.
        let cursor_ok = unsafe { GetCursorPos(&mut cursor) }.is_ok();
        let cursor = (cursor.x as f64, cursor.y as f64);
        // SAFETY: a plain read.
        let front_now = || unsafe { GetForegroundWindow() };
        let on_target_at = |t: TargetBinding| {
            move |x: f64, y: f64| {
                // SAFETY: a plain query; the window is checked against the target.
                owned_by(
                    unsafe {
                        WindowFromPoint(POINT {
                            x: x.floor() as i32,
                            y: y.floor() as i32,
                        })
                    },
                    t,
                )
            }
        };
        if let Some(target) = target {
            // Private mode: the pointer and the keys stay on the bound app,
            // as in background mode. Checked for the whole command before
            // anything is sent, and again before each SendInput call below.
            if !cursor_ok {
                return Err("off_target_window: the pointer position is unknown".into());
            }
            keys::require_on_target(events, cursor, &on_target_at(target), owned_by(front_now(), target))?;
        }
        if target.is_none() && keys::press_points(events, cursor).iter().any(|p| on_taskbar(p.0, p.1)) {
            return Err("taskbar_click: the taskbar's icons are not clicked by position".into());
        }
        // Pressing a selected file once more starts renaming it, and whatever
        // is typed next becomes its name (0.9.9 live test).
        if target.is_none()
            && self.held.is_empty()
            && keys::is_one_click(events)
            && let Some(&(x, y)) = keys::press_points(events, cursor).first()
            && super::shell::selected_at(x.floor() as i32, y.floor() as i32)
        {
            return Ok("selected-already");
        }
        // Full screen: the pointer glides where it goes, so the person sees
        // it move. Private mode keeps the exact path checked above.
        let glided;
        let planned = events;
        let events = if target.is_none() && cursor_ok {
            glided = keys::glide(events, cursor);
            &glided[..]
        } else {
            events
        };
        let (screen, front_layout) = screen_and_layout();
        let layout = self.held_layout.for_batch(front_layout);
        // Checked again before each typed character after the first (#939
        // review): Esc, a takeover, a held modifier or another window in
        // front stops the line within one pause.
        let user_input = monitor::user_input_count;
        // SAFETY: GetAsyncKeyState only reads key state.
        let modifiers =
            |held: &Held| keys::modifier_guard(&|vk| unsafe { GetAsyncKeyState(vk as i32) } < 0, &keys::held_vks(held));
        // SAFETY: a plain read.
        let front = || unsafe { GetForegroundWindow() }.0 as isize;
        let on_target = |w: isize| target.is_none_or(|t| owned_by(HWND(w as *mut _), t));
        let mut watch = keys::TypingWatch::new(&user_input, &modifiers, &front, &on_target);
        // Before every SendInput call: Private mode checks the call's points
        // and the window in front again; full screen checks that the window
        // under each press is still the one there when the command began.
        let root_at: &dyn Fn(f64, f64) -> isize = &root_at;
        let mut presses = keys::PressGuard::new(planned, cursor, root_at);
        let input_at_start = user_input();
        let mut check = |batch: &[PlannedEvent], at: Option<(f64, f64)>| {
            // The user stepped in (a glide's steps included) or the hooks are gone.
            keys::user_interrupted(user_input(), input_at_start)?;
            match target {
                Some(t) => {
                    keys::require_on_target(batch, at.unwrap_or(cursor), &on_target_at(t), owned_by(front_now(), t))
                }
                None if cursor_ok => presses.check(batch, at.unwrap_or(cursor)),
                None => Ok(()),
            }
        };
        let mut run = |events: &[PlannedEvent], held: &mut keys::Hands| {
            keys::drive_checked(
                events,
                screen,
                &layout_fn(layout),
                held,
                &mut send,
                &mut |ms| std::thread::sleep(Duration::from_millis(ms)),
                &mut |ms, held| {
                    caught_up()?;
                    std::thread::sleep(Duration::from_millis(ms));
                    watch.check(held)
                },
                &mut check,
            )
        };
        // A `type` line's text goes over whole, in one paste
        // (`win/paste.rs`); its keys, and text the clipboard cannot be
        // borrowed for, go as keys, in the order planned. Events that move
        // or press the pointer are one command with one path of their own,
        // checked point by point, and are sent as they always were.
        let typing = events.iter().all(|e| {
            matches!(
                e,
                PlannedEvent::Unicode { .. }
                    | PlannedEvent::KeyDown { .. }
                    | PlannedEvent::KeyUp { .. }
                    | PlannedEvent::Sleep { .. }
            )
        });
        let mut pasted: Option<bool> = None;
        let driven = (|| {
            if !typing || events.is_empty() {
                return run(events, &mut self.held);
            }
            // Keys and text are for the window in front: one that was just
            // started has to be there first (`launch::came`).
            if target.is_none() && self.held.is_empty() {
                super::launch::came()?;
            }
            let mut from = 0;
            for (i, e) in events.iter().enumerate() {
                let PlannedEvent::Unicode { text } = e else {
                    continue;
                };
                if from < i {
                    run(&events[from..i], &mut self.held)?;
                }
                from = i + 1;
                for piece in keys::pieces(text) {
                    let keys = match piece {
                        keys::Piece::Paste(words) if self.held.is_empty() => {
                            match paste(&words, &mut run, &mut self.held)? {
                                Some(back) => {
                                    pasted = Some(pasted.unwrap_or(true) && back);
                                    continue;
                                }
                                None => words,
                            }
                        }
                        keys::Piece::Paste(words) | keys::Piece::Keys(words) => words,
                    };
                    run(&[PlannedEvent::Unicode { text: keys }], &mut self.held)?;
                }
            }
            match &events[from..] {
                [] => Ok(()),
                rest => run(rest, &mut self.held),
            }
        })();
        self.held_layout.after_batch(&self.held, layout);
        driven?;
        Ok(match pasted {
            None => "hid-events",
            Some(true) => "paste",
            Some(false) => "paste-clipboard-not-restored",
        })
    }
}

/// Sends events as Drive mode does, with every check before each call.
type Run<'a> = dyn FnMut(&[PlannedEvent], &mut keys::Hands) -> Result<(), String> + 'a;

/// `words` handed to the app in front in one paste: the clipboard is
/// borrowed, Ctrl+V is pressed through `run` (with every check a key press
/// gets), and what the clipboard held is put back once the app has taken the
/// text. Ok(None): the clipboard could not be borrowed and nothing was sent;
/// the caller types the words with keys. Ok(Some(false)): pasted, and what
/// the clipboard held could not be put back (said in the result, not hidden).
/// `type_not_taken`: the program answers and never read the text, so it was
/// not written, and nothing more of the line is sent.
fn paste(words: &str, run: &mut Run<'_>, held: &mut keys::Hands) -> Result<Option<bool>, String> {
    let before = super::ax::focused_text();
    let Some(kept) = super::paste::keep() else {
        return Ok(None);
    };
    let Some(offer) = super::paste::Offer::new(words) else {
        super::paste::restore(&kept);
        return Ok(None);
    };
    // SAFETY: a plain read.
    let reader = probe::pid_of(unsafe { GetForegroundWindow() });
    let key = |key: &str, down: bool| match down {
        true => PlannedEvent::KeyDown { key: key.into() },
        false => PlannedEvent::KeyUp { key: key.into() },
    };
    let sent = run(
        &[
            key("control", true),
            key("v", true),
            key("v", false),
            key("control", false),
        ],
        held,
    );
    // A program that is busy has the keys still ahead of it: it is waited for
    // before "not taken" is said, and before the clipboard changes under it.
    let taken = sent.and_then(|()| {
        if offer.taken(before.as_deref(), reader) {
            return Ok(());
        }
        caught_up()?;
        if offer.taken(before.as_deref(), reader) {
            return Ok(());
        }
        Err("type_not_taken: the program in front did not take the text".to_string())
    });
    let back = super::paste::restore(&kept);
    taken.map(|()| Some(back))
}

/// How long one answer of the app in front is waited for, how many answers
/// make one typed character read, and how long a busy app is waited for
/// before the line fails.
const ANSWER_MS: u32 = 250;
const ANSWERS: usize = 3;
const BUSY_MOST: Duration = Duration::from_secs(5);

/// Waits until the app in front has read the character that was just typed.
///
/// 0.9.13, on a laptop whose antivirus was slowing every program: 31 Arabic
/// letters typed into a new Notepad tab came out as 31 letters, most of them
/// a repeat of a later one ("تجربة" as "ببببة"). The 15 ms between
/// characters (`keys::TYPE_GAP_MS`) is exact while the app keeps up, and
/// Windows 11 Notepad reads a queued Unicode key as whichever character is
/// newest when it gets to it. So the next character is not sent before the
/// app's message loop has gone round [`ANSWERS`] times: a message sent to a
/// window is answered before the next input is read, so three answers are
/// the key down, its character and the key up. An app that does not answer
/// for [`BUSY_MOST`] fails the line, which then says what happened, instead
/// of typing into a queue.
fn caught_up() -> Result<(), String> {
    // SAFETY: a read of the window in front, and WM_NULL, which a window
    // procedure ignores; the call returns at its timeout.
    let answers = |w: HWND| unsafe {
        SendMessageTimeoutW(w, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, ANSWER_MS, None).0 != 0
    };
    let began = std::time::Instant::now();
    let mut got = 0;
    while got < ANSWERS {
        // SAFETY: a plain read.
        let front = unsafe { GetForegroundWindow() };
        if front.0.is_null() {
            return Ok(()); // nothing in front (a switch in progress): the watch decides
        }
        if answers(front) {
            got += 1;
        } else if began.elapsed() > BUSY_MOST {
            return Err(
                "type_app_busy: the app in front stopped reading the keyboard, so the rest was not typed".into(),
            );
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(())
}

impl Input for WinInput {
    fn name(&self) -> &'static str {
        "win32"
    }

    fn open(&mut self, target: &str) -> Result<&'static str, String> {
        match super::launch::in_blank_page(target) {
            Some((h, url)) if self.held.is_empty() => self.go_to(h, &url),
            _ => super::launch::open(target),
        }
    }

    fn device(&self) -> Option<Device> {
        Some(Device {
            recording: Some(super::film::on()),
            writing: Some(super::window::writing()),
            found: super::files::found(),
        })
    }

    fn batch_done(&mut self) {
        super::launch::forget();
    }

    fn may_point(&mut self, may: bool) {
        super::cue::set_on(may && self.held.is_empty());
    }

    fn focused_text(&mut self) -> Option<String> {
        super::ax::focused_text()
    }

    fn clipboard_count(&mut self) -> Option<u32> {
        // SAFETY: takes no arguments and reads one counter of the session.
        // 0 is what a session reads before anything was ever copied, and
        // also what it reads without access to the clipboard: the caller
        // takes a count that stays 0 as "cannot tell".
        Some(unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() })
    }

    fn show(&mut self, marks: &[windolive_client_core::marks::Mark]) {
        super::marks::show(marks);
    }

    fn window(&mut self, action: &str, name: &str) -> Result<&'static str, String> {
        let action = WindowAction::parse(action).ok_or("bad_command: unknown window action")?;
        if action == WindowAction::UndoFiles {
            return self.undo_files();
        }
        match action {
            WindowAction::MoveFiles | WindowAction::CopyFiles => {
                return super::files::send(name, action == WindowAction::CopyFiles);
            }
            WindowAction::RenameFile => return super::files::rename(name),
            WindowAction::RenameBack => return super::files::rename_back(),
            WindowAction::DeleteFiles => return super::files::delete(name),
            WindowAction::LatestFile => return super::files::latest(name),
            WindowAction::SelectFile => return super::files::select(name),
            WindowAction::ShowMoved => return super::files::show_moved(),
            WindowAction::BluetoothOn | WindowAction::BluetoothOff => {
                return super::radio::bluetooth(action == WindowAction::BluetoothOn);
            }
            WindowAction::Teach => return super::app::teach_next(name),
            WindowAction::Lessons => return super::app::open_page(super::app::Page::Lessons),
            WindowAction::OwnSettings => return super::app::open_page(super::app::Page::Settings),
            WindowAction::Memory => return super::app::open_page(super::app::Page::Memory),
            WindowAction::Problems => return super::app::open_page(super::app::Page::Problems),
            WindowAction::EmptyBin => return super::files::empty_bin(),
            WindowAction::RecordStart | WindowAction::RecordStop => {
                return super::record::switch(action == WindowAction::RecordStart, |keys| self.chord(keys));
            }
            WindowAction::HideIcons | WindowAction::ShowIcons => {
                return super::shell::icons(action == WindowAction::ShowIcons);
            }
            WindowAction::SaveAs => return super::save::save_as(name, |keys| self.chord(keys)),
            WindowAction::Close | WindowAction::Minimize if crate::launch::is_start(name) => {
                return super::window::close_start(|keys| self.chord(keys));
            }
            _ => {}
        }
        if action.of_the_pc() {
            let level = || Level::parse(name).ok_or("bad_command: not a level");
            return match action {
                WindowAction::Volume => super::sound::set(level()?),
                WindowAction::Mute | WindowAction::Unmute => super::sound::mute(action == WindowAction::Mute),
                WindowAction::Brightness => super::brightness::set(level()?),
                _ => super::brightness::change(action == WindowAction::Brighter),
            };
        }
        super::window::run(action, name)
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        match mode {
            Mode::Background => background(events, target.ok_or("no_target_app")?),
            // Never by a plain Ctrl+Z: `window undo_files` is the line the
            // user is asked about first.
            Mode::Drive if crate::launch::undoes(events, &self.held.names()) && super::shell::files_in_front() => Err(
                "files_undo: File Explorer is in front, where ctrl+z takes back the last file move, copy, rename \
                     or delete. If the user wants that, write: window undo_files"
                    .into(),
            ),
            Mode::Drive if target.is_none() && crate::launch::opens_explorer(events, &self.held.names()) => {
                self.open_explorer(events)
            }
            Mode::Drive if target.is_none() && crate::launch::saves_screen(events, &self.held.names()) => {
                super::files::screenshot(|| self.drive(events, None))
            }
            Mode::Drive => self.drive(events, target),
            Mode::DryRun | Mode::Guide => Err("bad_command: nothing is posted in this mode".into()),
        }
    }

    fn held(&self) -> Vec<String> {
        self.held.names()
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.release(false)
    }

    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release(true)
    }
}

impl WinInput {
    /// One shortcut, pressed once.
    fn chord(&mut self, keys: &[&str]) -> Result<&'static str, String> {
        let down = keys.iter().map(|k| PlannedEvent::KeyDown { key: k.to_string() });
        let up = keys.iter().rev().map(|k| PlannedEvent::KeyUp { key: k.to_string() });
        self.drive(&down.chain(up).collect::<Vec<_>>(), None)
    }

    /// The address bar of the browser in front, `url`, Return.
    fn go_to(&mut self, h: isize, url: &str) -> Result<&'static str, String> {
        let down = |k: &str| PlannedEvent::KeyDown { key: k.into() };
        let up = |k: &str| PlannedEvent::KeyUp { key: k.into() };
        let events = [
            down("control"),
            down("l"),
            up("l"),
            up("control"),
            PlannedEvent::Unicode { text: url.into() },
            // What the address bar completes by itself is not part of it.
            down("forwarddelete"),
            up("forwarddelete"),
            down("return"),
            up("return"),
        ];
        self.drive(&events, None)?;
        Ok(match super::launch::page_came(h) {
            true => "open-link",
            false => "open-starting",
        })
    }

    /// Win+E, and the folder window it brings: Windows answers the keys at
    /// once and opens the window later, or not at all.
    fn open_explorer(&mut self, events: &[PlannedEvent]) -> Result<&'static str, String> {
        let folders = || -> Vec<isize> {
            let open = super::window::list().into_iter();
            open.filter(|(_, w)| w.folder && !w.minimized).map(|(h, _)| h).collect()
        };
        let before = folders();
        self.drive(events, None)?;
        let came = || folders().iter().any(|h| !before.contains(h));
        // A folder that was open already may take it as a tab of its own.
        // SAFETY: a plain read.
        let in_front = || folders().contains(&(unsafe { GetForegroundWindow() }.0 as isize));
        if super::window::seen(came, Duration::from_secs(4)) || in_front() {
            return Ok("explorer-open");
        }
        Err("window_unchanged: File Explorer did not open".into())
    }

    /// Ctrl+Z in File Explorer, once the user said yes to it: their answer
    /// may have left it a moment before it is in front again.
    fn undo_files(&mut self) -> Result<&'static str, String> {
        let until = Instant::now() + Duration::from_millis(1500);
        while !super::shell::files_in_front() {
            if Instant::now() > until {
                return Err("window_unchanged: no folder is in front, so nothing was undone".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let key = |k: &str| k.to_string();
        let events = [
            PlannedEvent::KeyDown { key: key("control") },
            PlannedEvent::KeyDown { key: key("z") },
            PlannedEvent::KeyUp { key: key("z") },
            PlannedEvent::KeyUp { key: key("control") },
        ];
        self.drive(&events, None)
    }

    /// `back`: a stop's let go (a held button returns to where it went down
    /// first); else `release all`. What Windows refuses stays held and owed,
    /// with the layout it went down with, so the next try maps it the same.
    fn release(&mut self, back: bool) -> Result<Vec<String>, String> {
        if self.held.is_empty() {
            return Ok(Vec::new());
        }
        let (screen, front_layout) = screen_and_layout();
        let layout = self.held_layout.for_release(front_layout);
        let released = keys::let_go(&mut self.held, back, &[], screen, &layout_fn(layout), &mut send);
        self.held_layout.after_batch(&self.held, layout);
        released
    }
}
