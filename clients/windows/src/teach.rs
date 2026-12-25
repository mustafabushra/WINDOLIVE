//! Teach mode: the person does a job once while Windolive watches; their
//! clicks, typing and keys become command lines Live can follow next time
//! (`windolive memory learn`). Pure: `crate::win::teach` records the events.
//!
//! What is never kept: anything typed in a password field (the field is
//! still clicked, and the step says the person types the password there),
//! Windolive's own windows, and the Esc presses that end the recording.

/// One thing the person did.
#[derive(Debug, Clone, PartialEq)]
pub enum Ev {
    /// A left click on the element under the pointer: its UI Automation
    /// name and control type ("Send", "button"), the app in front.
    Click {
        name: String,
        kind: String,
        app: String,
        password: bool,
        double: bool,
        on: Surface,
    },
    /// Another app's window came to the front (its name, as `open` takes it).
    App(String),
    /// The Start menu, search or the taskbar came to the front.
    Shell,
    /// A typed character (after the keyboard layout: Arabic works).
    Char(char),
    /// A key that is not text, with the modifiers held ("ctrl", "shift"...).
    Key { name: String, mods: Vec<&'static str> },
    /// The wheel over an element; `dy` positive is down, in notches.
    Scroll { name: String, kind: String, dy: i32 },
}

/// What was clicked: something in an app, an icon on the desktop, or the
/// taskbar, Start and Windows' own panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    #[default]
    App,
    Desktop,
    Shell,
}

/// The most steps one recording keeps, as many as memory does. A longer job
/// is refused: its last steps alone would be another job.
pub const MAX_STEPS: usize = 40;
const MAX_TEXT: usize = 200;

pub fn quote(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The text in the quotes of `"..."` or `@"..."`, as it was before [`quote`].
pub fn inside(s: &str) -> String {
    let s = s.trim().trim_start_matches('@');
    let end = s.rfind('"').unwrap_or(s.len());
    let mut out = String::new();
    let mut chars = s.get(1..end).unwrap_or(s).chars();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' { chars.next().unwrap_or(c) } else { c });
    }
    out
}

/// How the element is named in a step: `"Send button"`, `"Search box"`.
/// An element with no name is described by its kind and app.
fn target(name: &str, kind: &str, app: &str) -> String {
    let name: String = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(60)
        .collect();
    let kind = kind.trim().to_lowercase();
    let t = match (name.is_empty(), kind.is_empty()) {
        (false, false) if !name.to_lowercase().ends_with(&kind) => format!("{name} {kind}"),
        (false, _) => name,
        (true, false) if !app.is_empty() => format!("{kind} in {app}"),
        (true, false) => kind,
        (true, true) => format!("the spot clicked in {app}"),
    };
    quote(&t)
}

/// `label` ("Outlook - 1 running window", "أوتلوك") names the app `app`.
fn means(label: &str, app: &str) -> bool {
    let of = |s: &str| -> Vec<String> {
        crate::names::normalize(s)
            .split_whitespace()
            .filter(|w| w.chars().count() >= 3)
            .map(str::to_string)
            .collect()
    };
    let (label_words, app_words) = (of(label), of(app));
    (!app_words.is_empty() && app_words.iter().all(|w| label_words.contains(w)))
        || matches!(
            crate::names::pick(label, &[app.to_string()]),
            crate::names::Pick::One(_)
        )
}

/// A recording turned into command lines, one event at a time.
#[derive(Default)]
struct Steps {
    out: Vec<String>,
    text: String,
    /// Typing goes into a password field.
    secret: bool,
    /// The app in front.
    app: String,
    /// It was in front already, or was brought there without a step: opened
    /// by name once something is done in it.
    to_open: bool,
    /// Where the way to another app began (Start, the taskbar, Alt+Tab), and
    /// the last thing clicked on it.
    way: Option<(usize, Option<(String, Surface)>)>,
    /// The last step may open another window by itself (a link, a file).
    caused: bool,
}

impl Steps {
    fn flush(&mut self) {
        if !self.text.is_empty() {
            if !self.secret {
                self.ready();
                let t: String = self.text.chars().take(MAX_TEXT).collect();
                self.out.push(format!("type \"{}\"", quote(&t)));
            }
            self.text.clear();
        }
    }

    /// Before a step in an app: that app is opened by its name first.
    fn ready(&mut self) {
        if self.way.is_none() && std::mem::take(&mut self.to_open) && !self.app.is_empty() {
            self.out.push(format!("open \"{}\"", quote(&self.app)));
        }
    }

    fn leave(&mut self) {
        self.flush();
        self.way.get_or_insert((self.out.len(), None));
    }

    /// `name`'s window is in front now.
    fn front(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        self.flush();
        let same = name.eq_ignore_ascii_case(&self.app);
        if let Some((from, last)) = self.way.take() {
            let named = last.as_ref().is_some_and(|(label, _)| means(label, name));
            let a_file = !named && matches!(last, Some((_, Surface::Desktop)));
            // However it was found, `open` finds it surer. A file on the
            // desktop, or a panel that was used and closed, stays as shown.
            if named || (!same && !a_file) {
                self.out.truncate(from);
                self.out.push(format!("open \"{}\"", quote(name)));
                self.to_open = false;
            } else if !same {
                self.to_open = false;
            }
        } else if !same {
            self.to_open = !self.caused;
        }
        self.caused = false;
        self.app = name.to_string();
    }

    fn event(&mut self, e: &Ev) {
        match e {
            Ev::App(name) => self.front(name),
            Ev::Shell => self.leave(),
            Ev::Click {
                name,
                kind,
                app,
                password,
                double,
                on,
            } => {
                self.flush();
                if *on == Surface::App {
                    if !app.is_empty() && (self.way.is_some() || !app.eq_ignore_ascii_case(&self.app)) {
                        self.caused = false; // clicked by the person, not opened by a step
                        self.front(app);
                    }
                    self.ready();
                    self.caused = true;
                } else {
                    self.leave();
                    if let Some((_, last)) = self.way.as_mut() {
                        *last = Some((name.clone(), *on));
                    }
                }
                let verb = if *double { "double" } else { "click" };
                let line = format!("{verb} @\"{}\"", target(name, kind, app));
                // Two quick clicks on the same thing: one double click.
                if *double
                    && self
                        .out
                        .last()
                        .is_some_and(|l| l == &line.replacen("double", "click", 1))
                {
                    self.out.pop();
                }
                self.out.push(line);
                self.secret = *password;
                if *password {
                    self.out
                        .push("say \"Type your password here, then say continue\"".into());
                }
            }
            Ev::Char(c) => {
                if !c.is_control() {
                    self.text.push(*c);
                }
            }
            Ev::Key { name, mods } => {
                let shortcut = mods.iter().any(|m| *m != "shift");
                if name == "backspace" && !shortcut && !self.text.is_empty() {
                    self.text.pop();
                    return;
                }
                self.flush();
                if mods.contains(&"win") || (mods.contains(&"alt") && name == "tab") {
                    self.leave();
                }
                self.ready();
                let mut keys: Vec<&str> = mods.to_vec();
                keys.push(name);
                self.out.push(format!("press {}", keys.join("+")));
                self.caused = name == "return";
                if name == "return" || name == "tab" {
                    self.secret = false;
                }
            }
            Ev::Scroll { name, kind, dy } => {
                self.flush();
                self.ready();
                let t = target(name, kind, &self.app);
                let prefix = format!("scroll @\"{t}\" 0 ");
                // Wheel notches in a row on the same element: one scroll.
                if let Some(last) = self.out.last_mut()
                    && let Some(n) = last.strip_prefix(&prefix).and_then(|n| n.parse::<i32>().ok())
                {
                    *last = format!("{prefix}{}", n + dy * 3);
                    return;
                }
                self.out.push(format!("{prefix}{}", dy * 3));
            }
        }
    }
}

/// The command lines for a recording, in order. Clicks become
/// `click @"target"` (UI Automation names, never coordinates: windows move),
/// going to another app, whichever way, becomes `open "App"`, runs of
/// characters become one `type "..."`, other keys `press ...`.
pub fn steps(events: &[Ev]) -> Vec<String> {
    let mut s = Steps::default();
    for e in events {
        s.event(e);
    }
    s.flush();
    s.out
}

/// Takes the last step back, as if the person had not done it. False when
/// there is none. What they do next is read from where they are now: the
/// recorder tells again which window is in front.
pub fn undo(events: &mut Vec<Ev>) -> bool {
    let had = steps(events).len();
    if had == 0 {
        return false;
    }
    // One step can come from many events (typing, the way to another app).
    while steps(events).len() >= had {
        events.pop();
    }
    // A way to another app that no longer leads anywhere.
    while matches!(events.last(), Some(Ev::Shell)) {
        events.pop();
    }
    true
}

/// The app a window belongs to, by the name `open` knows it: from its
/// program's own description ("Microsoft Outlook" for olk.exe).
pub fn app_name(description: &str, exe: &str) -> String {
    let d = description.trim();
    let d = if d.is_empty() { exe.trim() } else { d };
    let d = d
        .strip_suffix(".exe")
        .or_else(|| d.strip_suffix(".EXE"))
        .unwrap_or(d)
        .trim();
    let short = d.strip_prefix("Microsoft ").unwrap_or(d);
    let short = short.strip_prefix("Office ").unwrap_or(short);
    let mut c = short.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// The app part of a window's title: "Downloads" of "Downloads - File
/// Explorer" (`first`), "Photos" of "holiday.jpg - Photos".
pub fn titled(title: &str, first: bool) -> String {
    let parts = [" - ", " \u{2013} ", " \u{2014} "];
    let cut = parts.iter().filter_map(|p| {
        if first {
            title.find(p).map(|i| &title[..i])
        } else {
            title.rfind(p).map(|i| &title[i + p.len()..])
        }
    });
    cut.min_by_key(|s| s.len()).unwrap_or(title).trim().to_string()
}

/// A step as the person reads it before saving.
pub fn plain(step: &str, arabic: bool) -> String {
    let (verb, rest) = step.split_once(' ').unwrap_or((step, ""));
    let inner = inside;
    match (verb, arabic) {
        ("open", true) => format!("أفتح {}", inner(rest)),
        ("open", false) => format!("Open {}", inner(rest)),
        ("click", true) => format!("أضغط على {}", inner(rest)),
        ("click", false) => format!("Click {}", inner(rest)),
        ("double", true) => format!("أضغط مرتين على {}", inner(rest)),
        ("double", false) => format!("Double-click {}", inner(rest)),
        ("scroll", _) => {
            let up = rest.rsplit(' ').next().is_some_and(|n| n.starts_with('-'));
            match (arabic, up) {
                (true, true) => "أطلع لفوق في الصفحة".into(),
                (true, false) => "أنزل لتحت في الصفحة".into(),
                (false, true) => "Scroll up".into(),
                (false, false) => "Scroll down".into(),
            }
        }
        ("type", true) => format!("أكتب: {}", inner(rest)),
        ("type", false) => format!("Type: {}", inner(rest)),
        ("press", true) => format!("أضغط {}", key_said(rest)),
        ("press", false) => format!("Press {}", key_said(rest)),
        ("say", true) => "أوقف عشان تكتب كلمة السر بنفسك".into(),
        ("say", false) => "Stop so you type the password yourself".into(),
        _ => step.to_string(),
    }
}

/// A key or a shortcut as it is written on the keyboard: "Ctrl+S", "Enter".
fn key_said(keys: &str) -> String {
    let one = |k: &str| match k {
        "return" => "Enter".to_string(),
        "escape" => "Esc".to_string(),
        k => {
            let mut c = k.chars();
            c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        }
    };
    keys.split('+').map(one).collect::<Vec<_>>().join("+")
}

/// The name of a non-text key for `press`, or None for keys that only
/// modify (shift, ctrl...) or that the recording ignores.
pub fn key_name(vk: u32) -> Option<&'static str> {
    Some(match vk {
        0x08 => "backspace",
        0x09 => "tab",
        0x0D => "return",
        0x1B => "escape",
        0x21 => "pageup",
        0x22 => "pagedown",
        0x23 => "end",
        0x24 => "home",
        0x25 => "left",
        0x26 => "up",
        0x27 => "right",
        0x28 => "down",
        0x2E => "delete",
        0x70..=0x7B => [
            "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
        ][(vk - 0x70) as usize],
        _ => return None,
    })
}

/// A letter or digit key pressed with ctrl or alt: `press ctrl+c`.
pub fn shortcut_char(vk: u32) -> Option<char> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(|c| c.to_ascii_lowercase()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(name: &str, kind: &str, app: &str) -> Ev {
        Ev::Click {
            name: name.into(),
            kind: kind.into(),
            app: app.into(),
            password: false,
            double: false,
            on: Surface::App,
        }
    }
    fn at(name: &str, on: Surface, double: bool) -> Ev {
        Ev::Click {
            name: name.into(),
            kind: String::new(),
            app: String::new(),
            password: false,
            double,
            on,
        }
    }
    fn app(name: &str) -> Ev {
        Ev::App(name.into())
    }
    fn chars(s: &str) -> Vec<Ev> {
        s.chars().map(Ev::Char).collect()
    }
    fn key(name: &str, mods: &[&'static str]) -> Ev {
        Ev::Key {
            name: name.into(),
            mods: mods.to_vec(),
        }
    }

    #[test]
    fn the_last_step_can_be_taken_back() {
        let mut ev = vec![app("Notepad"), click("Text editor", "document", "Notepad")];
        ev.extend(chars("hello"));
        ev.push(key("s", &["ctrl"]));
        let all = steps(&ev);
        assert_eq!(all.len(), 4, "{all:?}"); // open, click, type, press
        assert!(undo(&mut ev));
        assert_eq!(steps(&ev), all[..3]);
        assert!(undo(&mut ev), "a run of typing is one step");
        assert_eq!(steps(&ev), all[..2]);
        // The first thing done in an app brought its "open" along.
        assert!(undo(&mut ev));
        assert!(steps(&ev).is_empty());
        assert!(!undo(&mut ev), "nothing left");
        // Doing something else there opens the app again by itself.
        ev.push(click("File", "menu item", "Notepad"));
        assert_eq!(steps(&ev), ["open \"Notepad\"", "click @\"File menu item\""]);
    }

    #[test]
    fn taking_back_the_way_to_an_app_leaves_nothing_of_it() {
        let mut ev = vec![app("Notepad"), click("File", "menu item", "Notepad")];
        let before = steps(&ev);
        ev.extend([Ev::Shell, at("Outlook", Surface::Shell, false), app("Outlook")]);
        assert_eq!(steps(&ev).len(), before.len() + 1);
        assert!(undo(&mut ev));
        assert_eq!(steps(&ev), before);
        // The recorder says again what is in front: still no step by itself.
        ev.push(app("Outlook"));
        assert_eq!(steps(&ev), before);
        // A password field takes its note along.
        let mut ev = vec![Ev::Click {
            name: "Password".into(),
            kind: "edit".into(),
            app: "Bank".into(),
            password: true,
            double: false,
            on: Surface::App,
        }];
        ev.extend(chars("secret"));
        assert!(undo(&mut ev));
        assert!(steps(&ev).is_empty());
    }

    #[test]
    fn a_search_becomes_click_type_press() {
        let mut ev = vec![click("Search", "edit", "Chrome")];
        ev.extend(chars("windolive\"s"));
        ev.push(key("backspace", &[]));
        ev.push(key("backspace", &[]));
        ev.push(key("return", &[]));
        ev.push(click("", "button", "Chrome"));
        ev.push(click("Mail", "list item", "Outlook"));
        ev.push(key("c", &["ctrl"]));
        assert_eq!(
            steps(&ev),
            vec![
                "open \"Chrome\"",
                "click @\"Search edit\"",
                "type \"windolive\"",
                "press return",
                "click @\"button in Chrome\"",
                "open \"Outlook\"",
                "click @\"Mail list item\"",
                "press ctrl+c",
            ]
        );
    }

    #[test]
    fn passwords_are_never_kept() {
        let mut ev = vec![Ev::Click {
            name: "Password".into(),
            kind: "edit".into(),
            app: "Edge".into(),
            password: true,
            double: false,
            on: Surface::App,
        }];
        ev.extend(chars("hunter2"));
        ev.push(key("return", &[]));
        ev.extend(chars("after"));
        let s = steps(&ev);
        assert!(s.iter().all(|l| !l.contains("hunter2")), "{s:?}");
        assert_eq!(s.last().unwrap(), "type \"after\"");
        assert!(s.iter().any(|l| l.starts_with("say ")));
    }

    #[test]
    fn scrolls_merge_and_double_clicks_replace_the_click() {
        let ev = vec![
            Ev::Scroll {
                name: "Results".into(),
                kind: "list".into(),
                dy: 1,
            },
            Ev::Scroll {
                name: "Results".into(),
                kind: "list".into(),
                dy: 2,
            },
            click("Report.xlsx", "list item", "Explorer"),
            Ev::Click {
                name: "Report.xlsx".into(),
                kind: "list item".into(),
                app: "Explorer".into(),
                password: false,
                double: true,
                on: Surface::App,
            },
        ];
        assert_eq!(
            steps(&ev),
            vec![
                "scroll @\"Results list\" 0 9",
                "open \"Explorer\"",
                "double @\"Report.xlsx list item\""
            ]
        );
    }

    #[test]
    fn keys_and_caps() {
        assert_eq!(key_name(0x0D), Some("return"));
        assert_eq!(key_name(0x10), None); // shift
        assert_eq!(shortcut_char(0x43), Some('c'));
    }

    #[test]
    fn however_an_app_is_reached_it_is_opened_by_its_name() {
        let open = vec!["open \"Outlook\"".to_string()];
        // From the taskbar, whatever was in front before.
        let button = at("Outlook - 1 running window", Surface::Shell, false);
        assert_eq!(steps(&[app("Chrome"), button.clone(), app("Outlook")]), open);
        // Its button while it was in front already (minimized, then back).
        assert_eq!(steps(&[app("Outlook"), button, app("Outlook")]), open);
        // Typed in Start.
        let mut ev = vec![app("Chrome"), Ev::Shell];
        ev.extend(chars("outl"));
        ev.extend([key("return", &[]), app("Outlook")]);
        assert_eq!(steps(&ev), open);
        // Its shortcut on the desktop, in Arabic too; Alt+Tab.
        for label in ["Outlook", "أوتلوك"] {
            let ev = [
                app("Chrome"),
                key("d", &["win"]),
                at(label, Surface::Desktop, false),
                at(label, Surface::Desktop, true),
                app("Outlook"),
            ];
            assert_eq!(steps(&ev), open, "{label}");
        }
        assert_eq!(steps(&[app("Chrome"), key("tab", &["alt"]), app("Outlook")]), open);
    }

    #[test]
    fn a_file_on_the_desktop_or_a_panel_stays_as_shown() {
        let ev = [
            app("Chrome"),
            key("d", &["win"]),
            at("Budget.xlsx", Surface::Desktop, true),
            app("Excel"),
            click("Save", "button", "Excel"),
        ];
        assert_eq!(
            steps(&ev),
            ["press win+d", "double @\"Budget.xlsx\"", "click @\"Save button\""]
        );
        // Quick Settings, then back in the same app: Wi-Fi was the job.
        let ev = [
            app("Chrome"),
            key("a", &["win"]),
            at("Wi-Fi", Surface::Shell, false),
            app("Chrome"),
        ];
        assert_eq!(steps(&ev), ["press win+a", "click @\"Wi-Fi\""]);
    }

    #[test]
    fn a_window_a_step_opened_is_not_opened_again() {
        let ev = [
            app("Outlook"),
            click("the report", "hyperlink", "Outlook"),
            app("Chrome"),
            click("Download", "button", "Chrome"),
        ];
        assert_eq!(
            steps(&ev),
            [
                "open \"Outlook\"",
                "click @\"the report hyperlink\"",
                "click @\"Download button\""
            ]
        );
        // Looked at and left alone: not a step.
        assert!(steps(&[app("Chrome"), app("Word")]).is_empty());
    }

    #[test]
    fn apps_are_named_as_open_knows_them() {
        assert_eq!(app_name("Microsoft Outlook", "olk"), "Outlook");
        assert_eq!(app_name("Google Chrome", "chrome"), "Google Chrome");
        assert_eq!(app_name("Notepad.exe", "Notepad"), "Notepad");
        assert_eq!(app_name("", "spotify"), "Spotify");
        assert_eq!(titled("Downloads - File Explorer", true), "Downloads");
        assert_eq!(titled("a - b.jpg - Photos", false), "Photos");
        assert_eq!(titled("Calculator", false), "Calculator");
    }

    #[test]
    fn steps_read_as_words() {
        assert_eq!(plain("open \"Outlook\"", true), "أفتح Outlook");
        assert_eq!(plain("click @\"Send button\"", false), "Click Send button");
        assert_eq!(plain("type \"a \\\"b\\\"\"", false), "Type: a \"b\"");
        assert_eq!(plain("scroll @\"x\" 0 -9", false), "Scroll up");
        assert_eq!(plain("press return", true), "أضغط Enter");
        assert_eq!(plain("press ctrl+s", false), "Press Ctrl+S");
        for step in [
            "open \"A\"",
            "click @\"A\"",
            "type \"A\"",
            "press win+d",
            "say \"A\"",
            "double @\"A\"",
            "scroll @\"A\" 0 3",
        ] {
            assert!(plain(step, true).chars().any(|c| c > '\u{600}'), "{step}");
        }
    }
}
