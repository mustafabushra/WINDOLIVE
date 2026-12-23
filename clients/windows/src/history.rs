//! What Windolive was asked and did, kept on this PC across restarts: the
//! last few runs of the app, each under its version, date and clock time.
//! "آخر المشاكل" (Recent problems) reads it: the requests where a step
//! failed, with what failed and why.
//!
//! One JSON object per line, added as things happen, so a crash loses
//! nothing. Text that was typed into an app is never kept (it may be a
//! message or a password), no picture is kept, and nothing is ever sent.
//! Pure: `win::cmdlog` writes the file and `win::lessons` shows the page.

use serde_json::{Value, json};

use crate::cmdlog::{Entry, Kind, Outcome};

/// The file, next to app.log.
pub const FILE: &str = "history.jsonl";
/// Runs of the app that are kept; the oldest go first.
pub const RUNS: usize = 5;
/// Lines of one run that are kept.
pub const LINES: usize = 600;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Run {
    pub version: String,
    /// "2026-12-22", local.
    pub day: String,
    /// "21:44:10", local: when the app started.
    pub at: String,
    pub entries: Vec<Entry>,
}

/// One request that went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub at: String,
    /// What was asked, in the person's words.
    pub asked: String,
    /// What failed and why, one line each, in the order it happened.
    pub what: Vec<String>,
}

/// The line that opens a run.
pub fn head(version: &str, day: &str, at: &str) -> String {
    json!({"run": 1, "version": version, "day": day, "at": at}).to_string()
}

fn code(kind: &Kind) -> &'static str {
    match kind {
        Kind::You => "you",
        Kind::Task => "task",
        Kind::Step(Outcome::Done) => "done",
        Kind::Step(Outcome::Failed) => "failed",
        Kind::Step(Outcome::Preview) => "preview",
        Kind::Said => "said",
        Kind::Problem => "problem",
    }
}

fn kind(code: &str) -> Option<Kind> {
    Some(match code {
        "you" => Kind::You,
        "task" => Kind::Task,
        "done" => Kind::Step(Outcome::Done),
        "failed" => Kind::Step(Outcome::Failed),
        "preview" => Kind::Step(Outcome::Preview),
        "said" => Kind::Said,
        "problem" => Kind::Problem,
        _ => return None,
    })
}

/// The line that keeps `e`.
pub fn line(e: &Entry) -> String {
    let text = match e.kind {
        Kind::Step(_) => crate::missed::without_typed(&e.text),
        _ => e.text.clone(),
    };
    json!({"at": e.at, "k": code(&e.kind), "text": text}).to_string()
}

/// The runs in the file, oldest first. A line nobody can read is skipped.
pub fn read(text: &str) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for l in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l.trim()) else {
            continue;
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        if v.get("run").is_some() {
            runs.push(Run {
                version: s("version"),
                day: s("day"),
                at: s("at"),
                entries: Vec::new(),
            });
        } else if let (Some(run), Some(kind)) = (runs.last_mut(), kind(&s("k"))) {
            let (at, text) = (s("at"), s("text"));
            // The same line twice in a row is one line.
            let twice = run.entries.last().is_some_and(|e| e.kind == kind && e.text == text);
            if !text.is_empty() && !twice && run.entries.len() < LINES {
                run.entries.push(Entry { at, kind, text });
            }
        }
    }
    runs
}

/// The file as a new run starts: the newest `RUNS - 1` runs that hold
/// something, and the new run's head.
pub fn started(old: &str, version: &str, day: &str, at: &str) -> String {
    let runs: Vec<Run> = read(old).into_iter().filter(|r| !r.entries.is_empty()).collect();
    let skip = runs.len().saturating_sub(RUNS - 1);
    let mut out = String::new();
    for r in &runs[skip..] {
        out.push_str(&head(&r.version, &r.day, &r.at));
        out.push('\n');
        for e in &r.entries {
            out.push_str(&line(e));
            out.push('\n');
        }
    }
    out.push_str(&head(version, day, at));
    out.push('\n');
    out
}

/// How a step that ended in a question to the person reads (`choose_`).
const ASKS: [&str; 2] = [
    "There are several, so I am asking which one.",
    "فيه أكثر من واحد، فبسألك أي واحد.",
];

fn asked(e: &Entry) -> String {
    let t = e.text.as_str();
    t.strip_prefix("أنت: ")
        .or_else(|| t.strip_prefix("You: "))
        .unwrap_or(t)
        .to_string()
}

/// The requests of `run` where something failed, oldest first.
pub fn problems(run: &Run) -> Vec<Problem> {
    let mut out: Vec<Problem> = Vec::new();
    let mut now: Option<Problem> = None;
    let mut tasks = 0;
    let close = |p: Option<Problem>, out: &mut Vec<Problem>| {
        if let Some(p) = p
            && !p.what.is_empty()
        {
            out.push(p);
        }
    };
    for e in &run.entries {
        match e.kind {
            Kind::You => {
                close(now.take(), &mut out);
                tasks = 0;
                now = Some(Problem {
                    at: e.at.clone(),
                    asked: asked(e),
                    what: Vec::new(),
                });
            }
            Kind::Task => {
                tasks += 1;
                // The task made of the words just said is that request's own.
                if now.is_none() || tasks > 1 {
                    close(now.take(), &mut out);
                    tasks = 1;
                    now = Some(Problem {
                        at: e.at.clone(),
                        asked: asked(e),
                        what: Vec::new(),
                    });
                }
            }
            // A question to the person is not a problem.
            Kind::Step(Outcome::Failed) if ASKS.iter().any(|a| e.text.contains(a)) => {}
            Kind::Step(Outcome::Failed) | Kind::Problem => {
                let p = now.get_or_insert_with(|| Problem {
                    at: e.at.clone(),
                    asked: String::new(),
                    what: Vec::new(),
                });
                if !p.what.contains(&e.text) {
                    p.what.push(e.text.clone());
                }
            }
            _ => {}
        }
    }
    close(now, &mut out);
    out
}

/// One request and everything that was done for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Did {
    pub at: String,
    pub asked: String,
    /// Each step in the order it ran, and whether it worked. A preview and a
    /// question to the person are steps too: nothing was done by them.
    pub steps: Vec<(Outcome, String)>,
}

/// Every request of `run` with its steps, oldest first: the whole record,
/// where [`problems`] is only what failed.
pub fn requests(run: &Run) -> Vec<Did> {
    let mut out: Vec<Did> = Vec::new();
    let mut tasks = 0;
    let new = |e: &Entry, asked: String| Did {
        at: e.at.clone(),
        asked,
        steps: Vec::new(),
    };
    for e in &run.entries {
        match &e.kind {
            Kind::You => {
                tasks = 0;
                out.push(new(e, asked(e)));
            }
            Kind::Task => {
                tasks += 1;
                // The task made of the words just said is that request's own.
                if out.is_empty() || tasks > 1 {
                    tasks = 1;
                    out.push(new(e, asked(e)));
                }
            }
            Kind::Step(_) | Kind::Problem => {
                let how = match &e.kind {
                    Kind::Step(Outcome::Done) => Outcome::Done,
                    Kind::Step(Outcome::Preview) => Outcome::Preview,
                    _ => Outcome::Failed,
                };
                if out.is_empty() {
                    out.push(new(e, String::new()));
                }
                if let Some(d) = out.last_mut()
                    && !d.steps.iter().any(|(_, t)| t == &e.text)
                {
                    d.steps.push((how, e.text.clone()));
                }
            }
            Kind::Said => {}
        }
    }
    out.retain(|d| !d.steps.is_empty());
    out
}

/// "Version 0.9.11 · 2026-12-22 · 21:44", as a run is headed.
pub fn title(run: &Run, arabic: bool) -> String {
    let at = run.at.get(..5).unwrap_or(&run.at);
    if arabic {
        format!("نسخة {} · {} · {}", run.version, run.day, at)
    } else {
        format!("Version {} · {} · {}", run.version, run.day, at)
    }
}

/// Everything "آخر المشاكل" shows, as text to copy: newest run first.
pub fn report(runs: &[Run], arabic: bool) -> String {
    let mut out: Vec<String> = Vec::new();
    for run in runs.iter().rev() {
        let found = problems(run);
        if found.is_empty() {
            continue;
        }
        out.push(title(run, arabic));
        for p in found.iter().rev() {
            let lead = if arabic { "طلبت" } else { "Asked" };
            out.push(format!(
                "{}   {lead}: {}",
                p.at,
                if p.asked.is_empty() { "-" } else { &p.asked }
            ));
            out.extend(p.what.iter().map(|w| format!("    - {w}")));
        }
        out.push(String::new());
    }
    out.join("\r\n").trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(at: &str, kind: Kind, text: &str) -> Entry {
        Entry {
            at: at.into(),
            kind,
            text: text.into(),
        }
    }

    fn file(runs: &[(&str, Vec<Entry>)]) -> String {
        let mut out = String::new();
        for (v, entries) in runs {
            out = started(&out, v, "2026-12-22", "21:44:10");
            for x in entries {
                out.push_str(&line(x));
                out.push('\n');
            }
        }
        out
    }

    #[test]
    fn everything_done_for_each_request_is_listed_in_order() {
        let text = file(&[(
            "0.9.14",
            vec![
                e("21:45:00", Kind::You, "You: open Downloads"),
                e("21:45:00", Kind::Task, "open Downloads"),
                e("21:45:01", Kind::Step(Outcome::Done), "Opened Downloads"),
                e("21:45:02", Kind::Said, "Done"),
                e("21:46:00", Kind::You, "You: save it"),
                e("21:46:01", Kind::Step(Outcome::Done), "Pressed Ctrl+S"),
                e("21:46:03", Kind::Step(Outcome::Failed), "The file was not saved"),
                e("21:47:00", Kind::You, "You: hello"),
            ],
        )]);
        let all = requests(&read(&text)[0]);
        assert_eq!(all.len(), 2, "a request with no step is talk, not something done");
        assert_eq!(all[0].asked, "open Downloads");
        assert_eq!(all[0].steps, [(Outcome::Done, "Opened Downloads".to_string())]);
        assert_eq!(
            all[1].steps,
            [
                (Outcome::Done, "Pressed Ctrl+S".to_string()),
                (Outcome::Failed, "The file was not saved".to_string())
            ]
        );
    }

    #[test]
    fn a_run_is_read_back_as_it_was_written_and_a_doubled_line_once() {
        let text = file(&[(
            "0.9.11",
            vec![
                e("21:44:29", Kind::You, "أنت: اعلي السطوع"),
                e("21:44:29", Kind::Task, "اعلي السطوع"),
                e("21:44:30", Kind::Step(Outcome::Done), "ضبط سطوع الشاشة: +10"),
                e("21:44:30", Kind::Step(Outcome::Done), "ضبط سطوع الشاشة: +10"),
                e("21:44:31", Kind::Said, "تمام"),
            ],
        )]);
        let runs = read(&format!(
            "{text}not json at all\n{{\"k\":\"nothing\",\"text\":\"x\"}}\n"
        ));
        assert_eq!(runs.len(), 1);
        assert_eq!(
            (runs[0].version.as_str(), runs[0].day.as_str(), runs[0].at.as_str()),
            ("0.9.11", "2026-12-22", "21:44:10")
        );
        assert_eq!(runs[0].entries.len(), 4);
        assert!(problems(&runs[0]).is_empty());
    }

    #[test]
    fn only_the_last_runs_are_kept_and_an_empty_run_is_dropped() {
        let mut text = String::new();
        for n in 0..8 {
            text = started(&text, &format!("0.9.{n}"), "2026-12-22", "10:00:00");
            if n != 6 {
                text.push_str(&line(&e("10:00:01", Kind::Task, "open notepad")));
                text.push('\n');
            }
        }
        let runs = read(&started(&text, "0.9.99", "2026-12-23", "09:00:00"));
        let versions: Vec<&str> = runs.iter().map(|r| r.version.as_str()).collect();
        assert_eq!(versions, ["0.9.3", "0.9.4", "0.9.5", "0.9.7", "0.9.99"]);
    }

    #[test]
    fn typed_text_never_reaches_the_file() {
        let l = line(&e("10:00:00", Kind::Step(Outcome::Done), "كتابة: كلمة السر 1234"));
        assert!(!l.contains("1234") && l.contains("كتابة نص ("), "{l}");
        let l = line(&e("10:00:00", Kind::Step(Outcome::Failed), "Type my secret"));
        assert!(!l.contains("secret"), "{l}");
    }

    #[test]
    fn a_problem_is_the_request_what_failed_and_why() {
        let run = Run {
            version: "0.9.11".into(),
            day: "2026-12-22".into(),
            at: "17:00:00".into(),
            entries: vec![
                e("17:13:50", Kind::You, "أنت: افتح التنزيلات"),
                e("17:13:50", Kind::Task, "افتح التنزيلات"),
                e("17:13:51", Kind::Step(Outcome::Done), "فتح: التنزيلات"),
                e("17:13:53", Kind::You, "أنت: نقصي السطوع إلى 10%"),
                e("17:13:53", Kind::Task, "نقصي السطوع إلى 10%"),
                e(
                    "17:13:53",
                    Kind::Step(Outcome::Failed),
                    "ضبط سطوع الشاشة: 10 (ما تمّت: الشاشة ما تغيّرت)",
                ),
                e("17:13:54", Kind::Problem, "ما تم ضبط السطوع على 10%"),
                e("17:13:54", Kind::Problem, "ما تم ضبط السطوع على 10%"),
                e("17:13:56", Kind::Said, "حاضر"),
                e("17:20:00", Kind::Task, "typed with no words before it"),
                e(
                    "17:20:01",
                    Kind::Step(Outcome::Failed),
                    "Open \"x\" (not done: no such program)",
                ),
            ],
        };
        let found = problems(&run);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].asked, "نقصي السطوع إلى 10%");
        assert_eq!(found[0].at, "17:13:53");
        assert_eq!(found[0].what.len(), 2);
        assert_eq!(found[1].asked, "typed with no words before it");
        let text = report(&[run], true);
        assert!(text.starts_with("نسخة 0.9.11 · 2026-12-22 · 17:00"), "{text}");
        // Newest first, and the request that worked is not there.
        assert!(text.find("typed with no words").unwrap() < text.find("نقصي").unwrap());
        assert!(!text.contains("التنزيلات"));
    }

    /// 0.9.11: "which Chrome profile?" was listed among his problems.
    #[test]
    fn a_question_to_the_person_is_not_a_problem() {
        let mut run = Run {
            version: "0.9.11".into(),
            day: "2026-12-23".into(),
            at: "01:15:00".into(),
            entries: vec![
                e("01:20:30", Kind::Task, "افتحي كروم"),
                e(
                    "01:20:30",
                    Kind::Step(Outcome::Failed),
                    "فتح: \"Chrome profile ?\" (ما تمّت: فيه أكثر من واحد، فبسألك أي واحد.)",
                ),
            ],
        };
        assert!(problems(&run).is_empty());
        run.entries[1].text =
            "Open \"Chrome profile ?\" (not done: There are several, so I am asking which one.)".into();
        assert!(problems(&run).is_empty());
        run.entries[1].text = "Open \"Chrome\" (not done: no such program)".into();
        assert_eq!(problems(&run).len(), 1);
    }
}
