//! "دروسي" (My lessons): what the person taught Windolive, by showing a job
//! once or by saying what a phrase means, and the changes they can make to
//! it. Pure: `win::lessons` is the window, and every change is written by
//! the brain (`windolive lessons edit|delete`), which checks it again.

use serde_json::{Value, json};

use crate::teach::{inside, quote};

/// The longest value a step or a phrase may get here (the brain's own
/// limits are a little higher).
pub const MAX_VALUE: usize = 200;
/// The longest name of a lesson (memory.py's MAX_NAME_CHARS).
pub const MAX_NAME: usize = 60;

#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// Shown once in teach mode: its command lines.
    Shown(Vec<String>),
    /// Said in words: what the phrase means.
    Said(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lesson {
    pub name: String,
    pub what: What,
}

/// The lessons in memory.json and fast-phrases.json, newest first. What
/// Windolive kept on its own is not a lesson; a broken file has none.
pub fn read(memory: &str, phrases: &str) -> Vec<Lesson> {
    let list = |text: &str, key: &str| -> Vec<Value> {
        serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|v| v.get(key)?.as_array().cloned())
            .unwrap_or_default()
    };
    let text = |v: &Value, key: &str| -> Option<String> {
        let t = v.get(key)?.as_str()?.split_whitespace().collect::<Vec<_>>().join(" ");
        (!t.is_empty()).then_some(t)
    };
    let when = |v: &Value| v.get("t").and_then(Value::as_f64).unwrap_or(0.0);
    let mut out: Vec<(f64, Lesson)> = Vec::new();
    for w in list(memory, "ways") {
        if w.get("shown").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let steps: Vec<String> = w
            .get("steps")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        if let (Some(name), false) = (text(&w, "name"), steps.is_empty()) {
            let what = What::Shown(steps);
            out.push((when(&w), Lesson { name, what }));
        }
    }
    for p in list(phrases, "taught") {
        if let (Some(name), Some(means)) = (text(&p, "text").or_else(|| text(&p, "key")), text(&p, "means")) {
            let what = What::Said(means);
            out.push((when(&p), Lesson { name, what }));
        }
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.into_iter().map(|(_, l)| l).collect()
}

/// "3 steps", as it is said.
pub fn count(n: usize, arabic: bool) -> String {
    match (n, arabic) {
        (1, false) => "1 step".into(),
        (n, false) => format!("{n} steps"),
        (1, true) => "خطوة وحدة".into(),
        (2, true) => "خطوتين".into(),
        (3..=10, true) => format!("{n} خطوات"),
        (n, true) => format!("{n} خطوة"),
    }
}

/// The line under a lesson's name.
pub fn about(l: &Lesson, arabic: bool) -> String {
    match &l.what {
        What::Shown(steps) => {
            let sep = if arabic { "، " } else { ", " };
            let first: Vec<String> = steps.iter().take(4).map(|s| crate::teach::plain(s, arabic)).collect();
            format!("{}: {}", count(steps.len(), arabic), first.join(sep))
        }
        What::Said(means) if arabic => format!("يعني: {means}"),
        What::Said(means) => format!("Means: {means}"),
    }
}

/// The part of a step the person can write anew: the app opened, the text
/// typed, the name of what is clicked. None: a key, a scroll, a password.
pub fn value(step: &str) -> Option<String> {
    let (verb, rest) = step.split_once(' ')?;
    matches!(verb, "open" | "type" | "click" | "double").then(|| inside(rest))
}

/// `step` with that part written anew; None when it cannot be.
pub fn with_value(step: &str, new: &str) -> Option<String> {
    value(step)?;
    let new = new.split_whitespace().collect::<Vec<_>>().join(" ");
    if new.is_empty() || new.chars().count() > MAX_VALUE {
        return None;
    }
    let verb = step.split(' ').next()?;
    let at = if matches!(verb, "click" | "double") { "@" } else { "" };
    Some(format!("{verb} {at}\"{}\"", quote(&new)))
}

/// Moves step `i` one place up or down; false at the ends.
pub fn move_step(steps: &mut [String], i: usize, up: bool) -> bool {
    let j = if up { i.checked_sub(1) } else { Some(i + 1) };
    match j {
        Some(j) if i < steps.len() && j < steps.len() => {
            steps.swap(i, j);
            true
        }
        _ => false,
    }
}

fn kind(l: &Lesson) -> &'static str {
    match l.what {
        What::Shown(_) => "shown",
        What::Said(_) => "said",
    }
}

/// What `windolive lessons edit` reads: `old` becomes `new`.
pub fn edit_request(old: &Lesson, new: &Lesson) -> String {
    let mut v = json!({ "kind": kind(old), "old": old.name, "name": new.name });
    match &new.what {
        What::Shown(steps) => v["steps"] = json!(steps),
        What::Said(means) => v["means"] = json!(means),
    }
    v.to_string()
}

pub fn delete_request(l: &Lesson) -> String {
    json!({ "kind": kind(l), "old": l.name }).to_string()
}

/// Why a change was refused, from the brain's one line on stderr.
pub fn refusal(stderr: &str) -> &'static str {
    let why = stderr.lines().last().unwrap_or("").trim();
    let why = why.strip_prefix("error: ").unwrap_or(why);
    match why.split(':').next().unwrap_or("") {
        "taken" => "Another lesson has this name. Choose a different one.",
        "gone" => "This lesson is not there any more.",
        "same" => "The phrase and what it means are the same.",
        _ => "It was not saved. Nothing was changed.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMORY: &str = r#"{"version": 1, "facts": [{"text": "x", "t": 1}], "ways": [
        {"name": "own", "steps": ["open \"A\""], "t": 9, "shown": false},
        {"name": "تقرير  الشهر", "steps": ["open \"Chrome\"", "press return"], "t": 2, "shown": true},
        {"name": "empty", "steps": [], "t": 3, "shown": true}]}"#;
    const PHRASES: &str = r#"{"version": 2, "learned": [{"key": "k", "text": "auto", "lines": ["open \"B\""]}],
        "taught": [{"key": "شغل", "text": "الشغل", "means": "افتح التنزيلات", "t": 5}]}"#;

    #[test]
    fn only_what_was_taught_newest_first() {
        let l = read(MEMORY, PHRASES);
        let names: Vec<&str> = l.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["الشغل", "تقرير الشهر"]);
        assert_eq!(l[0].what, What::Said("افتح التنزيلات".into()));
        assert_eq!(about(&l[0], true), "يعني: افتح التنزيلات");
        assert_eq!(about(&l[1], true), "خطوتين: أفتح Chrome، أضغط Enter");
        assert_eq!(about(&l[1], false), "2 steps: Open Chrome, Press Enter");
        for broken in ["", "[]", "{", r#"{"ways": 3, "taught": {}}"#] {
            assert!(read(broken, broken).is_empty());
        }
        assert_eq!(count(1, true), "خطوة وحدة");
        assert_eq!(count(7, true), "7 خطوات");
        assert_eq!(count(12, true), "12 خطوة");
    }

    #[test]
    fn a_step_is_written_anew_and_stays_a_step() {
        assert_eq!(value(r#"type "say \"hi\" C:\\x""#).as_deref(), Some(r#"say "hi" C:\x"#));
        for step in [
            r#"open "Chrome""#,
            r#"type "a""#,
            r#"click @"Send button""#,
            r#"double @"x""#,
        ] {
            let new = with_value(step, " a \"b\"  c\\ ").unwrap();
            assert_eq!(value(&new).as_deref(), Some(r#"a "b" c\"#), "{new}");
            assert_eq!(new.split(' ').next(), step.split(' ').next());
            assert_eq!(new.contains('@'), step.contains('@'));
            assert_eq!(with_value(step, "  "), None);
            assert_eq!(with_value(step, &"x".repeat(MAX_VALUE + 1)), None);
        }
        for step in ["press ctrl+s", r#"scroll @"list" 0 3"#, r#"say "Type your password""#] {
            assert_eq!(value(step), None, "{step}");
        }
    }

    #[test]
    fn steps_change_places() {
        let mut s: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        assert!(move_step(&mut s, 2, true));
        assert_eq!(s, ["a", "c", "b"]);
        assert!(!move_step(&mut s, 0, true));
        assert!(!move_step(&mut s, 2, false));
        assert!(!move_step(&mut s, 9, true));
    }

    #[test]
    fn what_the_brain_is_asked_and_what_it_answers() {
        let l = read(MEMORY, PHRASES);
        let mut new = l[1].clone();
        new.name = "التقرير".into();
        let v: Value = serde_json::from_str(&edit_request(&l[1], &new)).unwrap();
        assert_eq!(v["kind"], "shown");
        assert_eq!(
            (v["old"].as_str(), v["name"].as_str()),
            (Some("تقرير الشهر"), Some("التقرير"))
        );
        assert_eq!(v["steps"].as_array().unwrap().len(), 2);
        let v: Value = serde_json::from_str(&delete_request(&l[0])).unwrap();
        assert_eq!((v["kind"].as_str(), v["old"].as_str()), (Some("said"), Some("الشغل")));
        assert!(refusal("error: taken: another lesson has this name\r\n").starts_with("Another"));
        assert!(refusal("error: gone: x").contains("not there"));
        assert!(refusal("").starts_with("It was not saved"));
    }
}
