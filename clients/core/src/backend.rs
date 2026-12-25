//! The OS seams. Each client implements these for its platform; `fakes`
//! implements them for tests on any OS.

use crate::marks::Mark;
use crate::plan::PlannedEvent;
use crate::privacy::{AxNode, CapturePlan, ProcessProbe, TargetBinding, WindowInfo};
use crate::protocol::{AxElement, Device, DisplayInfo, Mode};

/// One encoded frame.
#[derive(Debug, Clone)]
pub struct Frame {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The process the pixels came from: Some(binding) for a Private-mode
    /// frame built only from that process's windows, None for full screen.
    pub owner: Option<TargetBinding>,
}

pub trait Capture {
    /// Re-read the display layout before bounds are used for a frame
    /// (#748). Default: no-op for backends that already read live
    /// coordinates (X11) or cannot change (portal snapshots). The session
    /// calls this at the top of every capture cycle.
    fn refresh(&mut self) {}
    fn displays(&self) -> Vec<DisplayInfo>;
    /// `[x, y, w, h]` of a display in global points.
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]>;
    /// Top-level windows with their owning process (for Private mode).
    fn windows(&self) -> Vec<WindowInfo>;
    /// Capture what `plan` allows: its region, masked to `plan.keep` when set.
    /// Windows: Windows.Graphics.Capture (per window in Private mode).
    /// Linux: X11 per-window capture, or the ScreenCast portal on Wayland.
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum AxAction {
    Press,
    Focus,
    Insert(String),
}

/// Something asked of a window's controls.
#[derive(Debug, Clone)]
pub enum AxAsk {
    Tree {
        target: TargetBinding,
        region: [f64; 4],
        frame: [u32; 2],
    },
    Act {
        target: TargetBinding,
        element: Box<AxElement>,
        action: AxAction,
    },
}

#[derive(Debug)]
pub enum AxSaid {
    Tree(Result<Vec<AxNode>, String>),
    Act(Result<&'static str, String>),
}

/// Answered at once, or later under this number (`Accessibility::said`).
#[derive(Debug)]
pub enum Asked {
    Now(AxSaid),
    Later(u64),
}

/// The line was dropped before any part of it ran, because a program that
/// does not answer held things up. Nothing was done.
pub const APP_BUSY: &str = "app_busy: not started";
/// The program was asked to do it and has not answered: it may still do it.
pub const APP_SLOW: &str = "app_slow: sent, no answer yet";

pub trait Accessibility {
    /// The bound target's accessibility tree, rects in pixels of the frame
    /// that shows `region` at `frame` size. Reads only that process.
    /// Windows: UI Automation. Linux: AT-SPI.
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String>;
    /// Act on an element without the pointer (invoke, focus, set value).
    /// Returns the `observed.via` value: ax-press, ax-focus, ax-insert, ax-value.
    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String>;
    /// `tree` or `act`.
    fn run(&mut self, what: AxAsk) -> AxSaid {
        match what {
            AxAsk::Tree { target, region, frame } => AxSaid::Tree(self.tree(target, region, frame)),
            AxAsk::Act {
                target,
                element,
                action,
            } => AxSaid::Act(self.act(target, &element, &action)),
        }
    }
    /// Ask without waiting for a program that may never answer (`aside`).
    /// A backend that does not know how answers at once.
    fn ask(&mut self, what: AxAsk) -> Asked {
        Asked::Now(self.run(what))
    }
    /// An answer that came since, to a question still open.
    fn said(&mut self) -> Option<(u64, AxSaid)> {
        None
    }
    /// Nobody waits for this answer any more. True when it had begun, so it
    /// may still happen; false when it never will.
    fn give_up(&mut self, _id: u64) -> bool {
        true
    }
    /// The program's name, for the log on this PC only.
    fn app(&mut self, _target: TargetBinding) -> Option<String> {
        None
    }
    /// The app in front (full screen, where nothing is bound): its buttons
    /// and fields are read so the brain finds them by name instead of from
    /// the picture. None: not known, or Windolive itself is in front.
    fn front(&mut self) -> Option<TargetBinding> {
        None
    }
    /// The windows that are open now (full screen), the one in front first:
    /// each program's name and window title, as the person sees them.
    /// `privacy::open_for_wire` decides what of it may be sent.
    fn open_windows(&mut self) -> Vec<(String, String, bool)> {
        Vec::new()
    }
}

/// What `Accessibility::act` answers to an insert when the element takes no
/// text that way, but is the page of a word processor and has the keyboard
/// focus: the session then types it. Nothing was changed.
pub const TYPE_KEYS: &str = "type_keys";

/// `observed.typed` of a `type` line: "seen" when the text is where the
/// keyboard went, "differs" when what is there changed and is not that text
/// (0.9.13: 31 Arabic letters came out as repeats of later ones, and the
/// line said done), "unread" when nobody can tell: the box cannot be read, or
/// what it says did not change at all (a cell or a game shows typed text
/// somewhere else). Line breaks and tabs are keys, so they are left out.
pub fn typed_state(before: Option<&str>, after: Option<&str>, typed: &str) -> &'static str {
    let plain = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    let (Some(after), typed) = (after.map(plain), plain(typed)) else {
        return "unread";
    };
    if typed.is_empty() {
        "unread"
    } else if after.contains(&typed) && before.map(plain).is_none_or(|b| b != after || !b.contains(&typed)) {
        "seen"
    } else if before.map(plain).is_none_or(|b| b == after) {
        "unread"
    } else {
        "differs"
    }
}

/// Whether these keys are a copy or a cut: the two presses whose whole result
/// is the clipboard, which no screenshot shows.
pub fn takes_to_clipboard(keys: &[String]) -> bool {
    let has = |k: &str| keys.iter().any(|x| x.eq_ignore_ascii_case(k));
    keys.len() == 2 && (has("control") || has("ctrl")) && (has("c") || has("x"))
}

pub trait Input {
    /// `input_backend` in session.create.
    fn name(&self) -> &'static str;
    /// `open "..."`: start or switch to an app, a folder or a link, with no
    /// input events. Returns the `observed.via` value.
    fn open(&mut self, _target: &str) -> Result<&'static str, String> {
        Err("bad_command: this client cannot open apps or folders yet".into())
    }
    /// `window ACTION "name"` (`lines::WINDOW_ACTIONS`): change a window the
    /// way its title bar buttons do, and check that it changed. "" is the
    /// window in front. Returns the `observed.via` value.
    fn window(&mut self, _action: &str, _name: &str) -> Result<&'static str, String> {
        Err("bad_command: this client cannot change windows yet".into())
    }
    /// What the device is doing now, for `CommandResult.device`; None when
    /// this backend cannot tell.
    fn device(&self) -> Option<Device> {
        None
    }
    /// Whether `open` and `window` may move the pointer to show the person
    /// where it happens: only when the agent has the screen (Drive mode).
    fn may_point(&mut self, _may: bool) {}

    /// Every command that was sent together has been run: what a backend
    /// kept for the lines after an `open` (a window still to come) is over.
    fn batch_done(&mut self) {}
    /// Draw `marks` over the screen, added to what is drawn already; empty
    /// takes every mark away. A picture for the person: it never takes a
    /// click or the focus, and it is not in the frames the brain gets.
    fn show(&mut self, _marks: &[Mark]) {}
    /// Post events. Background mode delivers to `target` only (no pointer
    /// takeover); drive mode posts system input. Returns `observed.via`.
    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String>;
    /// The text of the box or page the keyboard goes to now, for checking
    /// that typed text came out as it was sent ([`typed_state`]). None when it
    /// cannot be read (no such box, a password, a program that does not
    /// say). It never leaves the client: only the verdict does.
    fn focused_text(&mut self) -> Option<String> {
        None
    }
    /// A number that changes whenever the clipboard is given new content, so
    /// that "copied" is said only when something was. None when the system
    /// has no such count.
    fn clipboard_count(&mut self) -> Option<u32> {
        None
    }
    /// Keys and buttons the agent holds down now (`plan::Held::names`). A
    /// backend that posts system input tracks them, leaves them out of its
    /// "user holds a modifier" check, and lets go of them in `release_all`.
    fn held(&self) -> Vec<String> {
        Vec::new()
    }
    /// Let go of everything the agent holds; returns what was released. The
    /// session calls it on Esc twice, user takeover, a failed post, `release
    /// all` and exit. A backend whose post fails part way through also
    /// releases before returning the error.
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    /// Let go as a stop does (Esc twice, takeover, a failed post, exit): a
    /// held mouse button first goes back to where it went down
    /// (`Held::let_go_events`), so the control it was dragged onto does not
    /// fire. Backends that hold a button override it.
    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release_all()
    }
}

/// Every OS seam a client needs, boxed so the session is OS-neutral.
pub struct Backends {
    pub capture: Box<dyn Capture>,
    pub ax: Box<dyn Accessibility>,
    pub input: Box<dyn Input>,
    pub probe: Box<dyn ProcessProbe>,
}

#[cfg(test)]
mod typed_tests {
    use super::{takes_to_clipboard, typed_state};

    #[test]
    fn only_a_copy_or_a_cut_is_checked_against_the_clipboard() {
        let keys = |k: &[&str]| k.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert!(takes_to_clipboard(&keys(&["control", "c"])));
        assert!(takes_to_clipboard(&keys(&["Control", "X"])));
        assert!(!takes_to_clipboard(&keys(&["control", "v"])));
        assert!(!takes_to_clipboard(&keys(&["control", "shift", "c"])));
        assert!(!takes_to_clipboard(&keys(&["c"])));
    }

    #[test]
    fn typed_text_is_seen_only_where_it_shows() {
        // A new page: the text is there.
        assert_eq!(typed_state(Some(""), Some("سامي الأحمد"), "سامي الأحمد"), "seen");
        assert_eq!(
            typed_state(Some("one\r\n"), Some("one\r\ntwo\r\nthree"), "two\nthree"),
            "seen"
        );
        assert_eq!(typed_state(None, Some("hello"), "hello"), "seen");
        // 0.9.13: the same number of letters, most of them wrong.
        assert_eq!(typed_state(Some(""), Some("ببببة مممم"), "تجربة في"), "differs");
        // Nothing can be read, or what can be read did not change at all:
        // nobody can tell, which is neither "seen" nor "differs".
        assert_eq!(typed_state(Some(""), None, "hello"), "unread");
        assert_eq!(typed_state(Some("A1"), Some("A1"), "hello"), "unread");
        assert_eq!(typed_state(Some("hello"), Some("hello"), "hello"), "unread");
        assert_eq!(typed_state(Some("x"), Some("y"), "\n"), "unread");
    }
}
