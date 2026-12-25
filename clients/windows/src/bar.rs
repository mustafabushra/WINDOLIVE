//! The floating control bar: what state Windolive is in (its color and
//! word), where its buttons sit, which ones work right now, and what
//! a click on it means. The window itself is `win::bar`; everything it
//! decides is here, tested on any OS.

use crate::paint::Rgba;

/// What Windolive is doing, as the bar's color shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Shown, nothing running (a message, or the shortcut just pressed).
    Idle,
    /// The microphone is open: talk now.
    Listening,
    /// Windolive is working out what to do.
    Thinking,
    /// Windolive is clicking and typing on the PC.
    Acting,
    /// Windolive is talking back.
    Speaking,
    /// Teach mode: the person shows a job, Windolive only watches.
    Teaching,
    /// Teach mode, not watching until the person goes on.
    Paused,
    Done,
    Problem,
}

impl Phase {
    /// The state's color: one per state, readable on the dark bar.
    pub fn color(self) -> Rgba {
        match self {
            Phase::Idle => Rgba::rgb(138, 148, 168),
            Phase::Listening => Rgba::rgb(0, 180, 255),
            Phase::Thinking => Rgba::rgb(124, 92, 255),
            Phase::Acting => Rgba::rgb(255, 138, 0),
            Phase::Speaking => Rgba::rgb(0, 214, 200),
            Phase::Teaching => Rgba::rgb(255, 92, 200),
            Phase::Paused => Rgba::rgb(255, 200, 60),
            Phase::Done => Rgba::rgb(46, 204, 113),
            Phase::Problem => Rgba::rgb(255, 72, 88),
        }
    }

    /// The state's word on the bar (English; `i18n::tr` gives the Arabic).
    pub fn word(self) -> &'static str {
        match self {
            Phase::Idle => "Windolive",
            Phase::Listening => "Listening",
            Phase::Thinking => "Thinking",
            Phase::Acting => "Working",
            Phase::Speaking => "Speaking",
            Phase::Teaching => "Learning",
            Phase::Paused => "Paused",
            Phase::Done => "Done",
            Phase::Problem => "Heads up",
        }
    }

    /// Windolive is busy (the dot pulses).
    pub fn active(self) -> bool {
        matches!(
            self,
            Phase::Listening | Phase::Thinking | Phase::Acting | Phase::Speaking | Phase::Teaching
        )
    }
}

/// The state a progress line of the run (`runner::progress_lines`,
/// `runner::live_lines`) puts the bar in. None: the line changes nothing.
pub fn phase_of(line: &str) -> Option<Phase> {
    let (kind, rest) = line.split_once(": ").unwrap_or((line, ""));
    let rest = rest.trim();
    Some(match kind {
        "live" if rest == "on" => Phase::Listening,
        "error" => Phase::Problem,
        "say" | "agent" => Phase::Speaking,
        "task" | "you" => Phase::Thinking,
        "status" if matches!(rest, "Listening" | "Paused" | "Ready" | "") => return None,
        "status" => Phase::Thinking,
        k if k.starts_with("step ") => {
            if rest.contains("(not done") {
                Phase::Problem
            } else {
                Phase::Acting
            }
        }
        _ => return None,
    })
}

/// In a Live conversation, after a step, a thought or a reply with nothing
/// new for this long, the bar goes back to listening.
pub const LIVE_SETTLE_MS: u64 = 2500;

/// The phase Live settles back to, `quiet_ms` after the last change.
/// `muted`: the person muted the microphone, so nothing listens.
pub fn live_settle(phase: Phase, quiet_ms: u64, agent_talking: bool, muted: bool) -> Phase {
    if agent_talking {
        return Phase::Speaking;
    }
    if muted {
        return if phase == Phase::Speaking { Phase::Idle } else { phase };
    }
    match phase {
        Phase::Thinking | Phase::Acting | Phase::Speaking | Phase::Idle if quiet_ms >= LIVE_SETTLE_MS => {
            Phase::Listening
        }
        p => p,
    }
}

/// The bar's buttons, in reading order after the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// Live: mute or unmute the microphone. Otherwise: start talking, or
    /// send what was said.
    Mic,
    /// Answers out loud or silently (text on the bar only); the work is the
    /// same either way.
    Voice,
    /// Stop now, as Esc twice: lets go of every key and button at once.
    Stop,
    /// "It got me wrong": write the last request down on this PC, stop it
    /// from running that way again, and ask for it in other words.
    Missed,
    /// Open the type box (during a conversation too: it goes on).
    Type,
    /// End the conversation (or the task) and hide the bar.
    End,
}

pub const BUTTONS: [Button; 6] = [
    Button::Mic,
    Button::Voice,
    Button::Missed,
    Button::Stop,
    Button::Type,
    Button::End,
];

impl Button {
    /// The glyph in Segoe MDL2 Assets / Segoe Fluent Icons.
    pub fn glyph(self, s: &State) -> char {
        match self {
            Button::Mic if s.teaching && s.paused => '\u{E768}', // Play
            Button::Mic if s.teaching => '\u{E769}',             // Pause
            Button::Missed if s.teaching => '\u{E7A7}',          // Undo
            Button::Mic if s.live && s.muted => '\u{EC54}',      // MicOff
            Button::Mic => '\u{E720}',                           // Microphone
            Button::Voice if s.silent => '\u{E74F}',             // Mute
            Button::Voice => '\u{E767}',                         // Volume
            Button::Missed => '\u{E8E0}',                        // Dislike
            Button::Stop => '\u{E71A}',                          // Stop
            Button::Type => '\u{E765}',                          // KeyboardClassic
            Button::End => '\u{E711}',                           // Cancel
        }
    }

    /// What the button does, said when the pointer is on it.
    pub fn tip(self, s: &State) -> &'static str {
        match self {
            Button::Mic if s.teaching && s.paused => "Go on watching me",
            Button::Mic if s.teaching => "Pause: do not watch for now",
            Button::Missed if s.teaching => "Delete the last step",
            Button::Stop if s.teaching => "Done: show me what you learned",
            Button::End if s.teaching => "Stop teaching without saving",
            Button::Mic if s.live && s.muted => "Unmute the microphone",
            Button::Mic if s.live => "Mute the microphone",
            Button::Mic if s.recording => "Send what I said",
            Button::Mic => "Talk",
            Button::Voice if s.silent => "Answer out loud again",
            Button::Voice => "Work silently (answers as text only)",
            Button::Stop => "Stop now (same as Esc twice)",
            Button::Missed => "It got me wrong (saved on this PC only)",
            Button::Type => "Type a request",
            Button::End if s.live => "End the conversation",
            Button::End if s.busy => "Stop the task and hide the bar",
            Button::End => "Hide the bar",
        }
    }
}

/// "queue: 2 open Word" (`runner::progress_lines`): how many requests wait
/// their turn, and the words of the next one.
pub fn queue_of(line: &str) -> Option<(u32, &str)> {
    let rest = line.strip_prefix("queue: ")?;
    let (count, next) = rest.split_once(' ').unwrap_or((rest, ""));
    Some((count.parse().ok()?, next.trim()))
}

/// The bar's small second line while requests wait: the next one, and how
/// many come after it. Empty when nothing waits.
pub fn next_line(count: u32, next: &str, arabic: bool) -> String {
    if count == 0 {
        return String::new();
    }
    let next = next.trim();
    let more = count - 1;
    match (arabic, next.is_empty(), more) {
        (true, true, _) => format!("ينتظر دوره: {count}"),
        (true, false, 0) => format!("بعدها: {next}"),
        (true, false, n) => format!("بعدها: {next} (+{n})"),
        (false, true, _) => format!("Waiting: {count}"),
        (false, false, 0) => format!("Next: {next}"),
        (false, false, n) => format!("Next: {next} (+{n})"),
    }
}

/// Requests typed while one runs, outside a Live conversation: each is its
/// own run, so they wait here and start one after another. Stop empties it.
#[derive(Debug, Default)]
pub struct Pending(pub std::collections::VecDeque<String>);

/// As many as the brain lets wait in a conversation (queue_session.py).
pub const MAX_PENDING: usize = 8;

impl Pending {
    /// Its place in the line. The same words are not added twice; a full
    /// line refuses one more.
    pub fn push(&mut self, text: &str) -> Result<usize, &'static str> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return Err("empty");
        }
        if let Some(at) = self.0.iter().position(|t| *t == text) {
            return Ok(at + 1);
        }
        if self.0.len() >= MAX_PENDING {
            return Err("full");
        }
        self.0.push_back(text);
        Ok(self.0.len())
    }

    pub fn pop(&mut self) -> Option<String> {
        self.0.pop_front()
    }

    /// Drop them all. How many there were.
    pub fn clear(&mut self) -> usize {
        let n = self.0.len();
        self.0.clear();
        n
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn line(&self, arabic: bool) -> String {
        next_line(self.0.len() as u32, self.0.front().map_or("", String::as_str), arabic)
    }
}

/// What the buttons depend on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct State {
    /// A Live conversation is on.
    pub live: bool,
    /// The microphone is muted (Live).
    pub muted: bool,
    /// A task runs (typed, spoken or Live).
    pub busy: bool,
    /// Push to talk is recording.
    pub recording: bool,
    /// Windolive answers as text only, without its voice (Settings, or the
    /// bar's speaker button).
    pub silent: bool,
    /// Something was asked since the app started.
    pub asked: bool,
    /// Teach mode: the microphone's button pauses it, "it got me wrong"
    /// deletes the last step; "done" and "stop without saving" end it.
    pub teaching: bool,
    /// Teach mode is paused.
    pub paused: bool,
    /// Teach mode saw at least one step.
    pub steps: bool,
    /// A typed or spoken request runs outside a conversation: what is typed
    /// now waits its turn.
    pub running: bool,
}

/// Whether `b` does something now (a button that cannot is drawn dim).
pub fn enabled(b: Button, s: &State) -> bool {
    if s.teaching {
        return match b {
            Button::Mic | Button::Stop | Button::End => true,
            Button::Missed => s.steps,
            Button::Voice | Button::Type => false,
        };
    }
    match b {
        Button::Mic => s.live || s.recording || !s.busy,
        Button::Voice => true,
        Button::Missed => s.asked,
        Button::Stop => s.busy || s.recording,
        Button::Type => s.live || !s.busy || s.running,
        Button::End => true,
    }
}

/// A rectangle in bar pixels: left, top, width, height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    /// This rectangle flipped in a bar `width` wide (Arabic layout).
    pub fn mirrored(self, width: i32) -> Rect {
        Rect {
            x: width - self.x - self.w,
            ..self
        }
    }
}

/// Where everything sits on the bar, in device pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub w: i32,
    pub h: i32,
    /// Room around the pill for its shadow.
    pub margin: i32,
    /// The pill itself.
    pub pill: Rect,
    /// The state dot and word.
    pub badge: Rect,
    pub text: Rect,
    pub buttons: [(Button, Rect); BUTTONS.len()],
}

/// The bar's size at 96 DPI (without its shadow margin).
pub const WIDTH: i32 = 712;
pub const HEIGHT: i32 = 60;

/// The layout at `scale` (DPI / 96). `rtl`: Arabic, everything mirrored
/// (the badge on the right, the buttons on the left).
pub fn layout(scale: f32, rtl: bool) -> Layout {
    let k = |v: i32| (v as f32 * scale).round() as i32;
    let margin = k(14);
    let (pw, ph) = (k(WIDTH), k(HEIGHT));
    let (w, h) = (pw + 2 * margin, ph + 2 * margin);
    let pill = Rect {
        x: margin,
        y: margin,
        w: pw,
        h: ph,
    };
    let size = k(40);
    let gap = k(6);
    let pad = k(10);
    let top = margin + (ph - size) / 2;
    let badge = Rect {
        x: margin + pad,
        y: margin,
        w: k(118),
        h: ph,
    };
    let n = BUTTONS.len() as i32;
    let first = margin + pw - pad - n * size - (n - 1) * gap;
    let buttons = BUTTONS.map(|b| {
        let i = BUTTONS.iter().position(|x| *x == b).unwrap_or(0) as i32;
        (
            b,
            Rect {
                x: first + i * (size + gap),
                y: top,
                w: size,
                h: size,
            },
        )
    });
    let text = Rect {
        x: badge.x + badge.w + k(8),
        y: margin,
        w: first - k(12) - (badge.x + badge.w + k(8)),
        h: ph,
    };
    let mut out = Layout {
        w,
        h,
        margin,
        pill,
        badge,
        text,
        buttons,
    };
    if rtl {
        out.badge = out.badge.mirrored(w);
        out.text = out.text.mirrored(w);
        // Mirrored one by one: the reading order runs right to left, so the
        // first button (the microphone) sits next to the text on the right.
        for (_, r) in out.buttons.iter_mut() {
            *r = r.mirrored(w);
        }
    }
    out
}

/// What is under (`x`, `y`): a button, the pill (drag it), or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Button(Button),
    Drag,
    Outside,
}

pub fn hit(l: &Layout, x: i32, y: i32) -> Hit {
    if let Some((b, _)) = l.buttons.iter().find(|(_, r)| r.contains(x, y)) {
        return Hit::Button(*b);
    }
    if l.pill.contains(x, y) { Hit::Drag } else { Hit::Outside }
}

/// Where the bar goes: the saved spot if it still fits on a screen (the
/// work area `work`, left top right bottom), else centered near the bottom.
pub fn place(saved: Option<(i32, i32)>, size: (i32, i32), work: [i32; 4], lift: i32) -> (i32, i32) {
    let [l, t, r, b] = work;
    if let Some((x, y)) = saved
        && x >= l - size.0 / 2
        && y >= t
        && x + size.0 / 2 <= r
        && y + size.1 <= b
    {
        return (x, y);
    }
    (l + (r - l - size.0) / 2, (b - size.1 - lift).max(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_says_what_runs_next() {
        assert_eq!(queue_of("queue: 2 افتح الوورد"), Some((2, "افتح الوورد")));
        assert_eq!(queue_of("queue: 0"), Some((0, "")));
        assert_eq!(queue_of("queue: many"), None);
        assert_eq!(queue_of("task: queue: 2 x"), None);
        assert_eq!(next_line(0, "x", true), "");
        assert_eq!(next_line(1, "افتح الوورد", true), "بعدها: افتح الوورد");
        assert_eq!(next_line(3, "افتح الوورد", true), "بعدها: افتح الوورد (+2)");
        assert_eq!(next_line(2, "open Word", false), "Next: open Word (+1)");
        assert_eq!(next_line(2, "", true), "ينتظر دوره: 2");
    }

    #[test]
    fn typed_requests_wait_in_order_and_stop_empties_them() {
        let mut p = Pending::default();
        assert_eq!(p.push("افتح  الوورد "), Ok(1));
        assert_eq!(p.push("افتح الحاسبة"), Ok(2));
        assert_eq!(p.push("افتح الوورد"), Ok(1)); // said again: not twice
        assert_eq!(p.len(), 2);
        assert_eq!(p.line(true), "بعدها: افتح الوورد (+1)");
        assert_eq!(p.push("  "), Err("empty"));
        assert_eq!(p.pop().as_deref(), Some("افتح الوورد"));
        assert_eq!(p.line(true), "بعدها: افتح الحاسبة");
        for i in 0..MAX_PENDING {
            let _ = p.push(&format!("طلب {i}"));
        }
        assert_eq!(p.len(), MAX_PENDING);
        assert_eq!(p.push("واحد زيادة"), Err("full"));
        assert_eq!(p.clear(), MAX_PENDING);
        assert!(p.is_empty() && p.line(true).is_empty());
    }

    #[test]
    fn lines_set_the_phase() {
        assert_eq!(phase_of("live: on"), Some(Phase::Listening));
        assert_eq!(phase_of("you: open notepad"), Some(Phase::Thinking));
        assert_eq!(phase_of("task: Open Notepad"), Some(Phase::Thinking));
        assert_eq!(phase_of("status: Looking at the screen"), Some(Phase::Thinking));
        assert_eq!(phase_of("status: Listening"), None);
        assert_eq!(phase_of("step 2: click at 10, 20 (done)"), Some(Phase::Acting));
        assert_eq!(phase_of("step 2: would click at 10, 20"), Some(Phase::Acting));
        assert_eq!(
            phase_of("step 3: press enter (not done, ok=false: blocked)"),
            Some(Phase::Problem)
        );
        assert_eq!(phase_of("say: Done, Notepad is open"), Some(Phase::Speaking));
        assert_eq!(phase_of("error: no key"), Some(Phase::Problem));
        assert_eq!(phase_of("log: whatever"), None);
        assert_eq!(phase_of("live: off"), None);
    }

    #[test]
    fn live_settles_back_to_listening() {
        assert_eq!(live_settle(Phase::Acting, 100, false, false), Phase::Acting);
        assert_eq!(
            live_settle(Phase::Acting, LIVE_SETTLE_MS, false, false),
            Phase::Listening
        );
        assert_eq!(live_settle(Phase::Listening, 9999, true, false), Phase::Speaking);
        assert_eq!(live_settle(Phase::Problem, 9999, false, false), Phase::Problem);
        // Muted: never back to "listening" on its own.
        assert_eq!(live_settle(Phase::Idle, 9999, false, true), Phase::Idle);
        assert_eq!(live_settle(Phase::Speaking, 9999, false, true), Phase::Idle);
        // Every state has its own color.
        let all = [
            Phase::Idle,
            Phase::Listening,
            Phase::Thinking,
            Phase::Acting,
            Phase::Speaking,
            Phase::Teaching,
            Phase::Paused,
            Phase::Done,
            Phase::Problem,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.color(), b.color(), "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn buttons_work_when_they_can() {
        let idle = State::default();
        assert!(enabled(Button::Mic, &idle));
        assert!(!enabled(Button::Stop, &idle));
        assert!(enabled(Button::Type, &idle));
        let teach = State {
            teaching: true,
            asked: true,
            ..idle
        };
        let on: Vec<Button> = BUTTONS.into_iter().filter(|b| enabled(*b, &teach)).collect();
        assert_eq!(on, [Button::Mic, Button::Stop, Button::End], "it only watches");
        assert!(enabled(Button::Missed, &State { steps: true, ..teach }));
        let paused = State { paused: true, ..teach };
        assert_ne!(Button::Mic.glyph(&teach), Button::Mic.glyph(&paused));
        assert_ne!(Button::Mic.tip(&teach), Button::Mic.tip(&paused));
        assert_eq!(Button::Missed.tip(&teach), "Delete the last step");
        let task = State { busy: true, ..idle };
        assert!(!enabled(Button::Mic, &task), "no talking over a running task");
        assert!(enabled(Button::Stop, &task));
        assert!(!enabled(Button::Type, &task));
        let live = State {
            busy: true,
            live: true,
            ..idle
        };
        assert!(enabled(Button::Mic, &live));
        assert!(enabled(Button::Type, &live));
        assert_eq!(Button::Mic.tip(&live), "Mute the microphone");
        let muted = State { muted: true, ..live };
        assert_eq!(Button::Mic.tip(&muted), "Unmute the microphone");
        assert_ne!(Button::Mic.glyph(&live), Button::Mic.glyph(&muted));
        assert!(!enabled(Button::Missed, &live), "nothing was asked yet");
        assert!(enabled(Button::Missed, &State { asked: true, ..live }));
        let silent = State { silent: true, ..live };
        assert_ne!(Button::Voice.glyph(&live), Button::Voice.glyph(&silent));
        assert_eq!(Button::Voice.tip(&silent), "Answer out loud again");
        assert!(enabled(
            Button::Voice,
            &State {
                busy: true,
                ..Default::default()
            }
        ));
        assert!(enabled(Button::End, &idle));
    }

    #[test]
    fn layout_fits_and_mirrors() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for rtl in [false, true] {
                let l = layout(scale, rtl);
                assert!(l.text.w > (200.0 * scale) as i32, "room for text at {scale}");
                for (_, r) in &l.buttons {
                    assert!(r.x >= l.pill.x && r.x + r.w <= l.pill.x + l.pill.w);
                    assert!(!r.contains(l.text.x + l.text.w / 2, l.text.y + l.text.h / 2));
                }
                // Nothing overlaps.
                let mut boxes: Vec<Rect> = l.buttons.iter().map(|(_, r)| *r).collect();
                boxes.push(l.text);
                boxes.push(l.badge);
                for (i, a) in boxes.iter().enumerate() {
                    for b in &boxes[i + 1..] {
                        let apart = a.x + a.w <= b.x || b.x + b.w <= a.x;
                        assert!(apart, "{a:?} {b:?} at {scale} rtl={rtl}");
                    }
                }
            }
        }
        let ltr = layout(1.0, false);
        let rtl = layout(1.0, true);
        assert!(ltr.badge.x < ltr.text.x, "English: badge on the left");
        assert!(rtl.badge.x > rtl.text.x, "Arabic: badge on the right");
        let mic = |l: &Layout| l.buttons[0].1;
        assert_eq!(mic(&rtl), mic(&ltr).mirrored(ltr.w));
        let (b, r) = rtl.buttons[1];
        assert_eq!(hit(&rtl, r.x + 2, r.y + 2), Hit::Button(b));
        assert_eq!(hit(&rtl, rtl.text.x + 5, rtl.text.y + 5), Hit::Drag);
        assert_eq!(hit(&rtl, 0, 0), Hit::Outside, "the shadow margin passes clicks on");
    }

    #[test]
    fn placement() {
        let work = [0, 0, 1920, 1040];
        assert_eq!(place(None, (600, 80), work, 20), (660, 940));
        assert_eq!(place(Some((100, 200)), (600, 80), work, 20), (100, 200));
        // A spot on a screen that is gone (unplugged monitor): back to default.
        assert_eq!(place(Some((5000, 200)), (600, 80), work, 20), (660, 940));
        assert_eq!(place(Some((100, 1000)), (600, 80), work, 20), (660, 940));
    }
}
