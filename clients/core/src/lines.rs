//! The command lines the brain sends in `computer.commands`, the same grammar
//! as the Python and Swift parsers:
//!
//! ```text
//! move X Y            click X Y [left|right|middle] [xN]    double X Y
//! drag X1 Y1 X2 Y2    scroll X Y DX DY                       type "text"
//! press KEY[+KEY]     hold KEY | release KEY                 wait MS
//! press #N            type #N "text"                         focus #N
//! open "App or folder"
//! inspect/say/done/note/task ...   (no input: acknowledged as noop)
//! ```
//!
//! The brain strips bullets, backticks and `click(...)` brackets, then sends
//! most lines as the model wrote them: `hotkey ctrl+t`, `click 10, 20` and
//! `type hello` arrive like that and must mean here what the brain checked.
//! Element lines always arrive in the form above.
//!
//! Drawing: `point X Y "label"`, `point #N`, `circle`, `arrow`, `highlight`
//! and `clear` go to `Input::show` (marks.rs). The newer shapes (step, card,
//! pen, answer; `x-draw` in protocol/windolive-protocol.v1.json) need the
//! `draw` capability, which these clients do not send.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

use crate::marks::Shape;

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Move {
        x: i64,
        y: i64,
    },
    Click {
        x: i64,
        y: i64,
        button: Button,
        count: u32,
    },
    Double {
        x: i64,
        y: i64,
    },
    Drag {
        x1: i64,
        y1: i64,
        x2: i64,
        y2: i64,
    },
    Scroll {
        x: i64,
        y: i64,
        dx: i64,
        dy: i64,
    },
    Type {
        text: String,
    },
    Press {
        keys: Vec<String>,
    },
    Hold {
        key: String,
    },
    Release {
        key: String,
    },
    Wait {
        ms: u64,
    },
    PressElement {
        n: u32,
    },
    TypeElement {
        n: u32,
        text: String,
    },
    FocusElement {
        n: u32,
    },
    /// Open or bring forward an app, or open a folder, by name. Posts no input
    /// events, but it acts.
    Open {
        target: String,
    },
    /// Minimize, maximize, restore, bring forward, close or snap a window by
    /// name; "" is the one in front. Posts no input events, but it acts.
    Window {
        action: String,
        name: String,
    },
    /// `point X Y "label"`, `point #N "label"`, `circle X Y R`,
    /// `arrow X1 Y1 X2 Y2`, `highlight X Y W H`, `clear`: drawn over the
    /// screen for the person. Posts no input and touches no app.
    Show(Shape),
    /// say, done, note, task, inspect, `point "words"`: nothing is posted.
    NoInput {
        verb: String,
    },
}

/// What `window volume "..."` and `window brightness "..."` ask for, in
/// percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// "50"
    To(u8),
    /// "+10", "-10"
    By(i8),
    /// "up 80": raise it to 80. When it is above that already, by 80.
    Up(u8),
    /// "down 20": lower it to 20. When it is below that already, by 20.
    Down(u8),
    /// "back": as it was before the last change.
    Back,
}

impl Level {
    pub fn parse(s: &str) -> Option<Level> {
        let number = |d: &str| -> Option<u8> {
            let plain = (1..=3).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit());
            plain.then(|| d.parse().ok()).flatten().filter(|n| *n <= 100)
        };
        let s = s.trim();
        if s == "back" {
            Some(Level::Back)
        } else if let Some(d) = s.strip_prefix("up ") {
            number(d).map(Level::Up)
        } else if let Some(d) = s.strip_prefix("down ") {
            number(d).map(Level::Down)
        } else if let Some(d) = s.strip_prefix('+') {
            number(d).map(|n| Level::By(n as i8))
        } else if let Some(d) = s.strip_prefix('-') {
            number(d).map(|n| Level::By(-(n as i8)))
        } else {
            number(s).map(Level::To)
        }
    }

    /// The level to set, from the one it is at now and the one before.
    pub fn aim(self, now: u8, before: Option<u8>) -> Option<u8> {
        Some(match self {
            Level::To(n) => n,
            Level::By(d) => (i16::from(now) + i16::from(d)).clamp(0, 100) as u8,
            Level::Up(n) if n >= now => n,
            Level::Up(n) => now.saturating_add(n).min(100),
            Level::Down(n) if n <= now => n,
            Level::Down(n) => now.saturating_sub(n),
            Level::Back => return before,
        })
    }
}

/// What `window` can do to a window.
pub const WINDOW_ACTIONS: [&str; 41] = [
    "minimize",
    "maximize",
    "restore",
    "front",
    "close",
    "left",
    "right",
    "desktop",
    "restore_all",
    "sort_date",
    "sort_name",
    "sort_size",
    "sort_type",
    "undo_files",
    "brighter",
    "dimmer",
    "volume",
    "brightness",
    "mute",
    "unmute",
    "move_files",
    "copy_files",
    "rename_file",
    "rename_back",
    "delete_files",
    "latest_file",
    "select_file",
    "empty_bin",
    "record_start",
    "record_stop",
    "hide_icons",
    "show_icons",
    "save_as",
    "teach",
    "lessons",
    "settings",
    "memory",
    "problems",
    "show_moved",
    "bluetooth_on",
    "bluetooth_off",
];
pub const MAX_TYPE_CHARS: usize = 2_000;
pub const MAX_WAIT_MS: u64 = 10_000;
pub const MAX_OPEN_CHARS: usize = 200;
/// A link is longer than a name: a search in Arabic takes six characters of
/// address for every letter.
pub const MAX_LINK_CHARS: usize = 2000;

/// How long the target of `open` may be: a link's limit, or a name's.
pub fn open_limit(target: &str) -> usize {
    let lower = target.to_ascii_lowercase();
    if ["https://", "http://", "mailto:"].iter().any(|s| lower.starts_with(s)) {
        MAX_LINK_CHARS
    } else {
        MAX_OPEN_CHARS
    }
}

impl Line {
    pub fn is_element(&self) -> bool {
        matches!(
            self,
            Line::PressElement { .. } | Line::TypeElement { .. } | Line::FocusElement { .. }
        )
    }
    /// The frame-pixel point a pointer line acts on (first point for drag).
    pub fn point(&self) -> Option<(i64, i64)> {
        match *self {
            Line::Move { x, y } | Line::Click { x, y, .. } | Line::Double { x, y } | Line::Scroll { x, y, .. } => {
                Some((x, y))
            }
            Line::Drag { x1, y1, .. } => Some((x1, y1)),
            _ => None,
        }
    }
    pub fn posts_input(&self) -> bool {
        !matches!(self, Line::NoInput { .. } | Line::Wait { .. } | Line::Show(_))
    }
}

/// Arguments, separated by spaces or commas.
fn tokens(rest: &str) -> impl Iterator<Item = &str> {
    rest.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
}

/// A whole or decimal number in the i32 range, rounded half to even like the
/// Python and Swift parsers. No exponents.
fn int(tok: Option<&str>) -> Result<i64, String> {
    let t = tok.ok_or("missing number")?;
    let unsigned = t.strip_prefix('-').unwrap_or(t);
    let (whole, part) = unsigned.split_once('.').unwrap_or((unsigned, "0"));
    if [whole, part]
        .iter()
        .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("not a number".into());
    }
    let v = t.parse::<f64>().map_err(|_| "not a number")?;
    if !(i32::MIN as f64..=i32::MAX as f64).contains(&v) {
        return Err("number out of range".into());
    }
    Ok(v.round_ties_even() as i64)
}

/// `#N` and what follows it.
fn element_id(rest: &str) -> Result<(u32, &str), String> {
    let digits = rest.strip_prefix('#').ok_or("missing #N")?;
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    let (n, tail) = digits.split_at(end);
    match n.parse::<u32>() {
        Ok(n) if (1..=100_000).contains(&n) && !tail.starts_with(is_word) => Ok((n, tail.trim())),
        _ => Err("bad element id".into()),
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_quoted(s: &str) -> bool {
    s.len() >= 2 && s.starts_with(['"', '\'']) && s.chars().next() == s.chars().last()
}

/// The text of a line: quoted (`"` or `'`, with `\\ \" \' \n \t` escapes) or as
/// written. An unknown escape stays as it is, so the client types exactly the
/// text the brain checked.
fn unquote(s: &str) -> Result<String, String> {
    let s = s.trim();
    let Some(quote) = s.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
        return Ok(s.into());
    };
    let mut escaped = false;
    let closed = s[1..].chars().any(|c| {
        let end = !escaped && c == quote;
        escaped = !escaped && c == '\\';
        end
    });
    if !closed {
        return Err("unterminated string".into());
    }
    if !is_quoted(s) {
        return Ok(s.into());
    }
    let mut out = String::new();
    let mut chars = s[1..s.len() - 1].chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(c @ ('"' | '\'' | '\\')) => out.push(c),
            Some(c) => out.extend(['\\', c]),
            None => out.push('\\'),
        }
    }
    Ok(out)
}

fn typed(text: String) -> Result<String, String> {
    match text.chars().count() {
        0 => Err("type needs text".into()),
        n if n > MAX_TYPE_CHARS => Err("text too long".into()),
        _ => Ok(text),
    }
}

/// `cmd+shift+t`, `ctrl + t`, `cmd++` (cmd and "+").
fn combo(rest: &str) -> Result<Vec<String>, String> {
    if !rest.contains('+') {
        return Ok(vec![tokens(rest).next().ok_or("missing key")?.to_ascii_lowercase()]);
    }
    let text = rest.split_whitespace().collect::<String>().to_ascii_lowercase();
    let mut keys: Vec<String> = text.split('+').map(String::from).collect();
    if text.ends_with("++") {
        keys.truncate(keys.len() - 2);
        keys.push("+".into());
    }
    if keys.iter().any(String::is_empty) {
        return Err("empty key in combo".into());
    }
    Ok(keys)
}

/// Other names the brain accepts for a verb and sends on unchanged.
fn canonical(verb: &str) -> &str {
    match verb {
        "doubleclick" | "double_click" | "dblclick" => "double",
        "rightclick" | "right_click" => "click",
        "mouse_move" | "hover" => "move",
        "key" | "hotkey" | "keypress" => "press",
        "sleep" => "wait",
        "finish" => "done",
        "write" => "type",
        v => v,
    }
}

pub fn parse(line: &str) -> Result<Line, String> {
    let line = line.trim();
    let end = line
        .find(|c: char| !(c.is_ascii_alphabetic() || c == '_'))
        .unwrap_or(line.len());
    let (word, rest) = line.split_at(end);
    if rest.starts_with(is_word) {
        return Err(format!(
            "unknown verb {}",
            line.split_whitespace().next().unwrap_or_default()
        ));
    }
    let word = word.to_ascii_lowercase();
    let right = matches!(word.as_str(), "rightclick" | "right_click");
    let verb = canonical(&word);
    let rest = rest.trim();
    if verb == "focus" || (matches!(verb, "press" | "click" | "type") && rest.starts_with('#')) {
        return element(verb, right, rest);
    }
    let quoted = rest.strip_prefix(':').unwrap_or(rest); // `type: "text"` is accepted too
    let mut toks = tokens(rest);
    Ok(match verb {
        "move" => Line::Move {
            x: int(toks.next())?,
            y: int(toks.next())?,
        },
        "click" => {
            let (x, y) = (int(toks.next())?, int(toks.next())?);
            let mut button = if right { Button::Right } else { Button::Left };
            let mut count = 1;
            for t in toks {
                match t.to_ascii_lowercase().as_str() {
                    "left" => button = Button::Left,
                    "right" => button = Button::Right,
                    "middle" => button = Button::Middle,
                    "x1" => count = 1,
                    "x2" => count = 2,
                    "x3" => count = 3,
                    _ => return Err(format!("unknown click option {t}")),
                }
            }
            Line::Click { x, y, button, count }
        }
        "double" => Line::Double {
            x: int(toks.next())?,
            y: int(toks.next())?,
        },
        "drag" => Line::Drag {
            x1: int(toks.next())?,
            y1: int(toks.next())?,
            x2: int(toks.next())?,
            y2: int(toks.next())?,
        },
        "scroll" => Line::Scroll {
            x: int(toks.next())?,
            y: int(toks.next())?,
            dx: int(toks.next())?,
            dy: int(toks.next())?,
        },
        "type" => Line::Type {
            text: typed(unquote(quoted)?)?,
        },
        "press" => Line::Press { keys: combo(rest)? },
        "hold" | "release" => {
            let mut key = toks.next().ok_or("missing key")?.to_ascii_lowercase();
            if key == "mouse" {
                // hold mouse [left|right|middle] / release mouse [...]: a button, left by default.
                let button = toks
                    .next()
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_else(|| "left".into());
                if !matches!(button.as_str(), "left" | "right" | "middle") {
                    return Err(format!("unknown mouse button {button:?}"));
                }
                key = format!("mouse_{button}");
            }
            if verb == "hold" {
                Line::Hold { key }
            } else {
                Line::Release { key }
            }
        }
        "wait" => match int(toks.next())? {
            ms if (0..=MAX_WAIT_MS as i64).contains(&ms) => Line::Wait { ms: ms as u64 },
            _ => return Err("wait out of range".into()),
        },
        "open" => {
            let target = unquote(quoted)?;
            if target.trim().is_empty()
                || target.chars().count() > open_limit(&target)
                || target.chars().any(char::is_control)
            {
                return Err("open needs an app or folder name".into());
            }
            Line::Open { target }
        }
        "window" => {
            let (action, name) = quoted
                .trim()
                .split_once(char::is_whitespace)
                .unwrap_or((quoted.trim(), ""));
            let action = action.to_ascii_lowercase();
            if !WINDOW_ACTIONS.contains(&action.as_str()) {
                return Err(format!("unknown window action {action:?}"));
            }
            let name = unquote(name)?;
            if name.chars().count() > MAX_OPEN_CHARS || name.chars().any(char::is_control) {
                return Err("bad window name".into());
            }
            if matches!(action.as_str(), "volume" | "brightness") && Level::parse(&name).is_none() {
                return Err(format!(
                    "{action} needs a level: \"50\", \"+10\", \"-10\", \"up 80\", \"down 20\" or \"back\""
                ));
            }
            if action == "save_as"
                && !name
                    .split_once('/')
                    .is_some_and(|(to, n)| !to.trim().is_empty() && !n.trim().is_empty())
            {
                return Err("save_as needs a folder and a name: \"Desktop/Report\"".into());
            }
            if matches!(action.as_str(), "delete_files" | "latest_file" | "select_file")
                && !name
                    .rsplit_once('/')
                    .is_some_and(|(at, n)| !at.trim().is_empty() && !n.trim().is_empty())
            {
                return Err(format!("{action} needs a folder and a name: \"Desktop/Old report\""));
            }
            if action == "rename_file"
                && !match name.rsplit_once(" > ") {
                    Some((what, new)) => {
                        !new.trim().is_empty()
                            && what
                                .rsplit_once('/')
                                .is_some_and(|(at, n)| !at.trim().is_empty() && !n.trim().is_empty())
                    }
                    None => !name.trim().is_empty() && !name.contains(['/', '>']),
                }
            {
                return Err("rename_file needs a folder, a name and the new name: \"Desktop/Old > New\"".into());
            }
            if matches!(action.as_str(), "move_files" | "copy_files") && name.trim().is_empty() {
                return Err(format!("{action} needs a folder: \"Desktop\""));
            }
            Line::Window {
                action,
                name: name.trim().to_string(),
            }
        }
        "point" if rest.starts_with('#') => {
            let (n, tail) = element_id(rest)?;
            Line::Show(Shape::Element {
                n,
                label: unquote(tail)?,
            })
        }
        "point" if rest.starts_with(|c: char| c.is_ascii_digit() || c == '-') => {
            let words = rest.find(['"', '\'']).map_or("", |at| &rest[at..]);
            Line::Show(Shape::Point {
                x: int(toks.next())?,
                y: int(toks.next())?,
                label: unquote(words)?,
            })
        }
        // Options after the numbers (a label, a color) are the brain's; the
        // shape is drawn without them.
        "circle" => Line::Show(Shape::Circle {
            x: int(toks.next())?,
            y: int(toks.next())?,
            r: int(toks.next())?,
        }),
        "arrow" => Line::Show(Shape::Arrow {
            x1: int(toks.next())?,
            y1: int(toks.next())?,
            x2: int(toks.next())?,
            y2: int(toks.next())?,
        }),
        "highlight" => Line::Show(Shape::Highlight {
            x: int(toks.next())?,
            y: int(toks.next())?,
            w: int(toks.next())?,
            h: int(toks.next())?,
        }),
        "clear" => Line::Show(Shape::Clear),
        "inspect" | "say" | "done" | "note" | "task" | "point" => Line::NoInput { verb: verb.into() },
        "" => return Err("empty line".into()),
        other => return Err(format!("unknown verb {other}")),
    })
}

/// `press #N`, `click #N`, `type #N "text"`, `focus #N`.
fn element(verb: &str, right: bool, rest: &str) -> Result<Line, String> {
    let (n, tail) = element_id(rest)?;
    if verb == "type" {
        if !is_quoted(tail) {
            return Err("type #N needs quoted text".into());
        }
        return Ok(Line::TypeElement {
            n,
            text: typed(unquote(tail)?)?,
        });
    }
    if right || !tail.is_empty() {
        return Err(format!("{verb} #N takes no options"));
    }
    Ok(if verb == "focus" {
        Line::FocusElement { n }
    } else {
        Line::PressElement { n }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.9.11: an Arabic search of seven words is over 200 characters once
    /// it is a link, and the whole job failed.
    #[test]
    fn a_link_may_be_longer_than_a_name() {
        let link = format!("https://www.google.com/search?q={}", "%D8%AA".repeat(100));
        assert!(link.len() > MAX_OPEN_CHARS);
        assert!(matches!(parse(&format!("open \"{link}\"")), Ok(Line::Open { .. })));
        let long = format!("https://example.com/{}", "a".repeat(MAX_LINK_CHARS));
        assert!(parse(&format!("open \"{long}\"")).is_err());
        assert!(parse(&format!("open \"{}\"", "a".repeat(MAX_OPEN_CHARS + 1))).is_err());
    }

    #[test]
    fn parses_the_demo_script_and_elements() {
        assert_eq!(parse("move 640 360").unwrap(), Line::Move { x: 640, y: 360 });
        assert_eq!(
            parse("click 640 360 right x2").unwrap(),
            Line::Click {
                x: 640,
                y: 360,
                button: Button::Right,
                count: 2
            }
        );
        assert_eq!(
            parse(r#"type "hello \"you\"\n""#).unwrap(),
            Line::Type {
                text: "hello \"you\"\n".into()
            }
        );
        assert_eq!(
            parse("press cmd+Space").unwrap(),
            Line::Press {
                keys: vec!["cmd".into(), "space".into()]
            }
        );
        assert_eq!(parse("press #3").unwrap(), Line::PressElement { n: 3 });
        assert_eq!(parse("click #3").unwrap(), Line::PressElement { n: 3 });
        assert_eq!(
            parse(r#"type #2 "Jev""#).unwrap(),
            Line::TypeElement {
                n: 2,
                text: "Jev".into()
            }
        );
        assert_eq!(parse("focus #9").unwrap(), Line::FocusElement { n: 9 });
        assert_eq!(
            parse(r#"say "This is a dry run.""#).unwrap(),
            Line::NoInput { verb: "say".into() }
        );
        assert_eq!(parse("drag 1 2 3 4").unwrap().point(), Some((1, 2)));
        assert_eq!(parse("hold Control").unwrap(), Line::Hold { key: "control".into() });
        assert_eq!(
            parse("hold mouse").unwrap(),
            Line::Hold {
                key: "mouse_left".into()
            }
        );
        assert_eq!(
            parse("hold mouse right").unwrap(),
            Line::Hold {
                key: "mouse_right".into()
            }
        );
        assert_eq!(
            parse("release mouse").unwrap(),
            Line::Release {
                key: "mouse_left".into()
            }
        );
        assert_eq!(parse("release all").unwrap(), Line::Release { key: "all".into() });
        assert!(parse("hold mouse sideways").is_err());
    }

    #[test]
    fn drawing_lines_are_marks_and_post_nothing() {
        for (line, shape) in [
            (
                r#"point 100 200 "اضغط هنا""#,
                Shape::Point {
                    x: 100,
                    y: 200,
                    label: "اضغط هنا".into(),
                },
            ),
            (
                r#"point #7 "Save""#,
                Shape::Element {
                    n: 7,
                    label: "Save".into(),
                },
            ),
            ("circle 10 20 30", Shape::Circle { x: 10, y: 20, r: 30 }),
            (
                "arrow 1 2 3 4",
                Shape::Arrow {
                    x1: 1,
                    y1: 2,
                    x2: 3,
                    y2: 4,
                },
            ),
            ("highlight 1, 2, 3, 4", Shape::Highlight { x: 1, y: 2, w: 3, h: 4 }),
            ("clear", Shape::Clear),
        ] {
            let got = parse(line).unwrap();
            assert_eq!(got, Line::Show(shape), "{line}");
            assert!(!got.posts_input());
        }
        // The pointer model's own instruction stays words.
        assert_eq!(
            parse(r#"point "Click Apply""#).unwrap(),
            Line::NoInput { verb: "point".into() }
        );
        assert!(parse("circle 10 20").is_err());
    }

    /// Lines the Python parser accepts and sends on unchanged.
    #[test]
    fn reads_lines_as_models_write_them() {
        let click = |x, y, button| Line::Click { x, y, button, count: 1 };
        assert_eq!(parse("CLICK 10, 20").unwrap(), click(10, 20, Button::Left));
        assert_eq!(parse("click 10.6 20.5").unwrap(), click(11, 20, Button::Left)); // half to even
        assert_eq!(parse("right_click 3 4").unwrap(), click(3, 4, Button::Right));
        assert_eq!(parse("double_click 3 4").unwrap(), Line::Double { x: 3, y: 4 });
        assert_eq!(parse("hover 3 4").unwrap(), Line::Move { x: 3, y: 4 });
        assert_eq!(parse("sleep 250 ms").unwrap(), Line::Wait { ms: 250 });
        for (line, keys) in [
            ("hotkey ctrl + t", ["ctrl", "t"]),
            ("press cmd++", ["cmd", "+"]),
            ("press cmd+,", ["cmd", ","]),
        ] {
            assert_eq!(
                parse(line).unwrap(),
                Line::Press {
                    keys: keys.map(String::from).into()
                },
                "{line}"
            );
        }
        for (line, text) in [
            ("type hello", "hello"),
            ("write 'hi'", "hi"),
            (r#"type: "a""#, "a"),
            (r#"type "it\'s""#, "it's"),
            (r#"type "C:\dir""#, r"C:\dir"),
            (r#"type "a" b"#, r#""a" b"#),
        ] {
            assert_eq!(parse(line).unwrap(), Line::Type { text: text.into() }, "{line}");
        }
    }

    #[test]
    fn parses_window() {
        let w = |action: &str, name: &str| {
            Ok(Line::Window {
                action: action.into(),
                name: name.into(),
            })
        };
        assert_eq!(parse(r#"window minimize "Downloads""#), w("minimize", "Downloads"));
        assert_eq!(parse("window Maximize"), w("maximize", ""));
        assert_eq!(parse(r#"window volume "50""#), w("volume", "50"));
        assert_eq!(parse(r#"window move_files "Desktop""#), w("move_files", "Desktop"));
        assert_eq!(parse("window empty_bin"), w("empty_bin", ""));
        assert_eq!(
            parse(r#"window delete_files "Desktop/Old report""#),
            w("delete_files", "Desktop/Old report")
        );
        // Never without a name: that would be "whatever is selected".
        assert!(parse("window delete_files").is_err());
        assert!(parse(r#"window delete_files "Desktop""#).is_err());
        assert_eq!(parse("window hide_icons"), w("hide_icons", ""));
        assert_eq!(
            parse(r#"window rename_file "Desktop/تقرير > تقرير نهائي""#),
            w("rename_file", "Desktop/تقرير > تقرير نهائي")
        );
        assert_eq!(parse(r#"window rename_file "Trip""#), w("rename_file", "Trip"));
        for bad in ["", "Report > Final", "Desktop/Report > ", "Desktop/Report", " > Final"] {
            assert!(parse(&format!("window rename_file {bad:?}")).is_err(), "{bad}");
        }
        assert_eq!(
            parse(r#"window save_as "Desktop/قصيدة""#),
            w("save_as", "Desktop/قصيدة")
        );
        for bad in ["", "Desktop", "/x", "Desktop/ "] {
            assert!(parse(&format!("window save_as {bad:?}")).is_err(), "{bad}");
        }
        assert_eq!(parse(r#"window brightness "up 80""#), w("brightness", "up 80"));
        assert_eq!(parse("window mute"), w("mute", ""));
        assert_eq!(parse(r#"window sort_date "التنزيلات""#), w("sort_date", "التنزيلات"));
        for bad in [
            "window",
            "window explode",
            "window close \"a\nb\"",
            "window close \"open",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse("window desktop").unwrap().posts_input(), "the mode gate applies");
    }

    #[test]
    fn parses_open() {
        let open = parse(r#"open "Notepad""#).unwrap();
        assert_eq!(
            open,
            Line::Open {
                target: "Notepad".into()
            }
        );
        assert!(open.posts_input(), "open acts, so the mode gate applies");
    }

    #[test]
    fn rejects_malformed_lines() {
        for bad in [
            "",
            "click",
            "click 1",
            "click 1 2 sideways",
            "click 1 2 x9",
            "click 1e3 2",
            "click1 2",
            r#"type "cut off"#,
            r#"type """#,
            "press",
            "press a++b",
            "press +",
            "focus 3",
            "press #0",
            "press #3 x2",
            "right_click #3",
            "type #2 hello",
            "hold mouse sideways",
            "wait 99999",
            "scroll 0 0 0 2147483648",
            r#"open """#,
            "open \"a\nb\"",
            "rm -rf /",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let long = format!("type \"{}\"", "a".repeat(MAX_TYPE_CHARS + 1));
        assert!(parse(&long).is_err());
    }

    #[test]
    fn a_level_is_a_percentage_and_nothing_else() {
        for (said, level) in [
            ("50", Level::To(50)),
            ("0", Level::To(0)),
            ("100", Level::To(100)),
            ("+10", Level::By(10)),
            ("-100", Level::By(-100)),
            ("up 80", Level::Up(80)),
            ("down 20", Level::Down(20)),
            ("back", Level::Back),
        ] {
            assert_eq!(Level::parse(said), Some(level), "{said}");
        }
        for bad in ["", "101", "1000", "50%", "loud", "+", "--5", "+-5", "up", "up +5", "٥٠"] {
            assert_eq!(Level::parse(bad), None, "{bad}");
            assert!(parse(&format!("window volume \"{bad}\"")).is_err(), "{bad}");
        }
        assert!(parse("window volume").is_err());
    }

    #[test]
    fn a_level_goes_the_way_it_was_said() {
        assert_eq!(Level::To(50).aim(90, None), Some(50));
        assert_eq!(Level::By(10).aim(95, None), Some(100));
        assert_eq!(Level::By(-10).aim(5, None), Some(0));
        assert_eq!(Level::Up(80).aim(40, None), Some(80));
        assert_eq!(Level::Up(80).aim(80, None), Some(80));
        assert_eq!(Level::Up(10).aim(40, None), Some(50), "raising never lowers");
        assert_eq!(Level::Down(20).aim(60, None), Some(20));
        assert_eq!(Level::Down(20).aim(15, None), Some(0), "lowering never raises");
        assert_eq!(Level::Back.aim(50, Some(30)), Some(30));
        assert_eq!(Level::Back.aim(50, None), None);
    }
}
