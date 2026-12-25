//! The command log: what Windolive heard, decided and did in this session,
//! one line each, in the app's language. Kept in memory only (never on
//! disk) and gone when the app quits. Also gives the bar its Arabic step
//! lines. OS-neutral and tested on any OS.

use std::collections::VecDeque;

/// How a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed,
    /// Preview mode: shown, nothing clicked or typed.
    Preview,
}

/// One progress line of the run as the log shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// What the person asked for (typed or heard).
    You,
    /// The task's title.
    Task,
    /// One step on the PC.
    Step(Outcome),
    /// Windolive's own words.
    Said,
    Problem,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// "14:03:27", local time.
    pub at: String,
    pub kind: Kind,
    pub text: String,
}

/// Lines kept; the oldest go first.
pub const KEEP: usize = 400;

#[derive(Debug, Default)]
pub struct Log {
    entries: VecDeque<Entry>,
}

impl Log {
    pub const fn new() -> Log {
        Log {
            entries: VecDeque::new(),
        }
    }

    /// Adds what `line` (a progress line of the run) says, if it is one the
    /// log keeps. `arabic`: the app speaks Arabic.
    pub fn push(&mut self, line: &str, at: &str, arabic: bool) -> bool {
        let Some((kind, text)) = entry(line, arabic) else {
            return false;
        };
        // A Live reply arrives in pieces that repeat the same line: once.
        if let Some(last) = self.entries.back()
            && last.kind == kind
            && last.text == text
        {
            return false;
        }
        if self.entries.len() == KEEP {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry {
            at: at.to_string(),
            kind,
            text,
        });
        true
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn entries(&self) -> Vec<Entry> {
        self.entries.iter().cloned().collect()
    }

    /// The newest line is a request.
    pub fn just_asked(&self) -> bool {
        matches!(self.entries.back().map(|e| &e.kind), Some(Kind::You | Kind::Task))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The whole log as text, newest last, one entry per line (CRLF, for a
    /// Windows edit box).
    pub fn text(&self, arabic: bool) -> String {
        if self.entries.is_empty() {
            return if arabic {
                "ما فيه أوامر للحين. اللي يسويه Windolive في هالجلسة يظهر هنا.".into()
            } else {
                "No commands yet. What Windolive does in this session shows up here.".into()
            };
        }
        self.entries
            .iter()
            .map(|e| format!("{}   {}{}", e.at, lead(&e.kind, arabic), e.text))
            .collect::<Vec<_>>()
            .join("\r\n")
    }
}

/// The words in front of a line (plain text: every font has them).
pub fn lead(kind: &Kind, arabic: bool) -> &'static str {
    match (kind, arabic) {
        (Kind::Task, true) => "المهمة: ",
        (Kind::Task, false) => "Task: ",
        (Kind::Said, true) => "Windolive: ",
        (Kind::Said, false) => "Windolive: ",
        (Kind::Problem, true) => "تنبيه: ",
        (Kind::Problem, false) => "Problem: ",
        (Kind::Step(_), _) => "  - ",
        (Kind::You, _) => "",
    }
}

/// What the log keeps of one progress line, in the app's language.
pub fn entry(line: &str, arabic: bool) -> Option<(Kind, String)> {
    let (kind, rest) = line.split_once(": ")?;
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    let you = |t: &str| {
        if arabic {
            format!("أنت: {t}")
        } else {
            format!("You: {t}")
        }
    };
    Some(match kind {
        "you" => (Kind::You, you(rest)),
        "task" => (Kind::Task, rest.lines().next().unwrap_or_default().to_string()),
        "say" | "agent" => (Kind::Said, rest.to_string()),
        "error" => (
            Kind::Problem,
            crate::i18n::tr_if(arabic, &crate::app::plain_problem(rest)),
        ),
        k if k.starts_with("step ") => {
            let (outcome, text) = step(rest, arabic);
            (Kind::Step(outcome), text)
        }
        _ => return None,
    })
}

/// One step line's text ("click at 10, 20 (done)", "would press enter",
/// "type hi (not done, ok=false: why)") as the person reads it.
pub fn step(rest: &str, arabic: bool) -> (Outcome, String) {
    let (body, outcome, why) = if let Some(b) = rest.strip_suffix(" (done)") {
        (b, Outcome::Done, None)
    } else if let Some((b, tail)) = rest.split_once(" (not done") {
        let why = tail
            .split_once(": ")
            .map(|(_, w)| w.trim_end_matches(')').trim().to_string())
            .filter(|w| !w.is_empty());
        (b, Outcome::Failed, why)
    } else if let Some(b) = rest.strip_prefix("would ") {
        (b, Outcome::Preview, None)
    } else {
        (rest, Outcome::Done, None)
    };
    let what = if arabic { describe_ar(body) } else { capitalized(body) };
    let text = match (outcome, why) {
        (Outcome::Preview, _) if arabic => format!("{what} (معاينة، ما تنفّذ)"),
        (Outcome::Preview, _) => format!("{what} (preview, not done)"),
        (Outcome::Failed, Some(why)) => {
            let why = crate::i18n::tr_if(arabic, &crate::app::plain_problem(&why));
            if arabic {
                format!("{what} (ما تمّت: {why})")
            } else {
                format!("{what} (not done: {why})")
            }
        }
        (Outcome::Failed, None) if arabic => format!("{what} (ما تمّت)"),
        (Outcome::Failed, None) => format!("{what} (not done)"),
        _ => what,
    };
    (outcome, text)
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// "10, 20" as Arabic writes it: "10، 20" (digits stay as they are).
fn point(s: &str) -> String {
    s.replace(", ", "، ")
}

fn window_ar(action: &str) -> Option<&'static str> {
    Some(match action {
        "minimize" => "تصغير نافذة",
        "maximize" => "تكبير نافذة",
        "restore" => "استعادة نافذة",
        "front" => "إظهار نافذة",
        "close" => "إغلاق نافذة",
        "left" => "نقل لليسار نافذة",
        "right" => "نقل لليمين نافذة",
        "desktop" => "إظهار سطح المكتب",
        "restore_all" => "إرجاع كل النوافذ",
        "sort_date" => "ترتيب بالتاريخ",
        "sort_name" => "ترتيب بالاسم",
        "sort_size" => "ترتيب بالحجم",
        "sort_type" => "ترتيب بالنوع",
        "brighter" => "رفع سطوع الشاشة",
        "dimmer" => "خفض سطوع الشاشة",
        "undo_files" => "إرجاع آخر تغيير في الملفات",
        _ => return None,
    })
}

/// A step in Arabic: `runner::describe_line`'s English, word for word.
/// Anything it does not know stays as it is.
pub fn describe_ar(what: &str) -> String {
    let w = what.trim();
    let after = |p: &str| w.strip_prefix(p).map(str::trim);
    if let Some(at) = after("click at") {
        return format!("ضغط عند {}", point(at));
    }
    if let Some(at) = after("right-click at") {
        return format!("ضغط يمين عند {}", point(at));
    }
    if let Some(at) = after("middle-click at") {
        return format!("ضغط بالزر الأوسط عند {}", point(at));
    }
    if let Some(at) = after("double-click at") {
        return format!("ضغط مزدوج عند {}", point(at));
    }
    if matches!(w, "click" | "double-click") {
        return if w == "click" {
            "ضغط".into()
        } else {
            "ضغط مزدوج".into()
        };
    }
    if let Some(to) = after("move the pointer to") {
        return format!("تحريك المؤشر إلى {}", point(to));
    }
    if let Some(rest) = after("drag from")
        && let Some((a, b)) = rest.split_once(" to ")
    {
        return format!("سحب من {} إلى {}", point(a), point(b));
    }
    match w {
        "scroll up" => return "تمرير لفوق".into(),
        "scroll down" => return "تمرير لتحت".into(),
        "scroll" => return "تمرير".into(),
        _ => {}
    }
    if let Some(t) = after("type") {
        return format!("كتابة: {t}");
    }
    if let Some(k) = after("press") {
        return format!("ضغط الأزرار: {k}");
    }
    if let Some(k) = after("hold") {
        return format!("ضغط مستمر: {k}");
    }
    if let Some(k) = after("let go of") {
        return format!("إفلات: {k}");
    }
    if let Some(ms) = after("wait").and_then(|r| r.strip_suffix("ms")) {
        return format!("انتظار {} ملّي ثانية", ms.trim());
    }
    for (en, ar) in [
        ("set volume", "ضبط الصوت"),
        ("set brightness", "ضبط سطوع الشاشة"),
        ("move the files to", "نقل الملفات إلى"),
        ("copy the files to", "نسخ الملفات إلى"),
        ("save the file as", "حفظ الملف باسم"),
    ] {
        if let Some(level) = after(en) {
            return format!("{ar}: {}", level.trim_matches('"'));
        }
    }
    for (en, ar) in [("move file", "نقل"), ("copy file", "نسخ")] {
        if let Some((what, to)) = after(en).and_then(|r| r.rsplit_once(" to ")) {
            return format!("{ar} {what} إلى {}", to.trim_matches('"'));
        }
    }
    if let Some(what) = after("delete").and_then(|r| r.strip_suffix(" to the Recycle Bin")) {
        return format!("حذف {} إلى سلة المحذوفات", what.trim());
    }
    match w {
        "turn Bluetooth on" => return "تشغيل البلوتوث".into(),
        "turn Bluetooth off" => return "إيقاف البلوتوث".into(),
        "start teach mode" => return "بدء وضع التعليم".into(),
        "open a new message" => return "فتح رسالة جديدة".into(),
        "open My lessons" => return "فتح دروسي".into(),
        "open Windolive's settings" => return "فتح إعدادات Windolive".into(),
        "open My memory" => return "فتح ذاكرتي".into(),
        "open Latest problems" => return "فتح آخر المشاكل".into(),
        "show where the files went" => return "عرض مكان الملفات اللي نقلتها".into(),
        "mute the sound" => return "كتم الصوت".into(),
        "unmute the sound" => return "إرجاع الصوت".into(),
        "empty the Recycle Bin" => return "تفريغ سلة المحذوفات".into(),
        "hide the desktop icons" => return "إخفاء أيقونات سطح المكتب".into(),
        "show the desktop icons" => return "إظهار أيقونات سطح المكتب".into(),
        "start recording the screen" => return "بدء تسجيل الشاشة".into(),
        "stop recording the screen" => return "إيقاف تسجيل الشاشة".into(),
        _ => {}
    }
    if let Some((action, name)) = w.split_once(" window")
        && let Some(said) = window_ar(action)
    {
        return format!("{said} {}", name.trim()).trim_end().to_string();
    }
    if let Some(t) = after("open") {
        return format!("فتح: {t}");
    }
    if let Some(t) = after("focus element") {
        return format!("تحديد العنصر {t}");
    }
    if let Some(t) = after("say") {
        return format!("قول: {t}");
    }
    if let Some(t) = after("finish:") {
        return format!("إنهاء: {t}");
    }
    if w == "run a command" {
        return "تنفيذ أمر".into();
    }
    if let Some(t) = after("show") {
        return format!("إشارة على الشاشة: {t}");
    }
    w.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_in_arabic() {
        assert_eq!(describe_ar("click at 640, 360"), "ضغط عند 640، 360");
        assert_eq!(describe_ar("right-click at 1, 2"), "ضغط يمين عند 1، 2");
        assert_eq!(describe_ar("double-click at 1, 2"), "ضغط مزدوج عند 1، 2");
        assert_eq!(describe_ar("drag from 1, 2 to 3, 4"), "سحب من 1، 2 إلى 3، 4");
        assert_eq!(describe_ar("type hello world"), "كتابة: hello world");
        assert_eq!(describe_ar("press ctrl+s"), "ضغط الأزرار: ctrl+s");
        assert_eq!(describe_ar("wait 500 ms"), "انتظار 500 ملّي ثانية");
        assert_eq!(describe_ar("open notepad"), "فتح: notepad");
        assert_eq!(describe_ar("minimize window Downloads"), "تصغير نافذة Downloads");
        assert_eq!(describe_ar("close window"), "إغلاق نافذة");
        assert_eq!(describe_ar(r#"set volume "50""#), "ضبط الصوت: 50");
        assert_eq!(describe_ar("mute the sound"), "كتم الصوت");
        assert_eq!(
            describe_ar(r#"move the files to "Desktop""#),
            "نقل الملفات إلى: Desktop"
        );
        assert_eq!(describe_ar("hide the desktop icons"), "إخفاء أيقونات سطح المكتب");
        assert_eq!(describe_ar("show the desktop icons"), "إظهار أيقونات سطح المكتب");
        assert_eq!(
            describe_ar(r#"save the file as "Desktop/Trip""#),
            "حفظ الملف باسم: Desktop/Trip"
        );
        assert_eq!(describe_ar("empty the Recycle Bin"), "تفريغ سلة المحذوفات");
        assert_eq!(
            describe_ar(r#"delete "Old report" to the Recycle Bin"#),
            r#"حذف "Old report" إلى سلة المحذوفات"#
        );
        assert_eq!(describe_ar("scroll down"), "تمرير لتحت");
        assert_eq!(describe_ar("let go of shift"), "إفلات: shift");
        assert_eq!(describe_ar("finish: all set"), "إنهاء: all set");
        assert_eq!(describe_ar("something new"), "something new");
    }

    #[test]
    fn step_outcomes() {
        assert_eq!(
            step("click at 1, 2 (done)", true),
            (Outcome::Done, "ضغط عند 1، 2".into())
        );
        assert_eq!(
            step("would press enter", true),
            (Outcome::Preview, "ضغط الأزرار: enter (معاينة، ما تنفّذ)".into())
        );
        let (o, t) = step("press enter (not done, ok=false: no reason given)", false);
        assert_eq!(o, Outcome::Failed);
        assert!(t.starts_with("Press enter (not done: "), "{t}");
        assert_eq!(step("click at 1, 2 (done)", false).1, "Click at 1, 2");
    }

    #[test]
    fn the_log_keeps_what_matters_once() {
        let mut log = Log::default();
        assert!(log.text(true).contains("ما فيه أوامر"));
        assert!(log.push("you: افتح المفكرة", "10:00:00", true));
        assert!(log.push("task: Open Notepad", "10:00:01", true));
        assert!(
            !log.push("status: Listening", "10:00:01", true),
            "idle labels are not kept"
        );
        assert!(log.push("step 1: open notepad (done)", "10:00:02", true));
        assert!(log.push("say: Notepad is open", "10:00:03", true));
        assert!(
            !log.push("say: Notepad is open", "10:00:03", true),
            "a repeat is kept once"
        );
        assert!(!log.push("log: internal", "10:00:03", true));
        let text = log.text(true);
        let lines: Vec<&str> = text.split("\r\n").collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], "10:00:00   أنت: افتح المفكرة");
        assert_eq!(lines[1], "10:00:01   المهمة: Open Notepad");
        assert_eq!(lines[2], "10:00:02     - فتح: notepad");
        for i in 0..KEEP + 5 {
            log.push(&format!("you: {i}"), "t", false);
        }
        assert_eq!(log.len(), KEEP);
        log.clear();
        assert!(log.is_empty());
    }
}
