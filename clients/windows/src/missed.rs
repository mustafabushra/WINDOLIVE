//! "ما فهمني": requests Windolive got wrong, kept on this PC only.
//!
//! One press on the bar writes down the last request and what was done for
//! it, in words. Text that was typed into an app is left out, no picture is
//! kept, and nothing is ever sent: the person copies the report themselves
//! if they want to show it to someone.

use std::path::Path;

use crate::cmdlog::{Entry, Kind};

/// Requests kept; the oldest go first.
pub const KEEP: usize = 50;
const GAP: &str = "\r\n\r\n";

/// The last request in the command log and everything done for it. None
/// when nothing was asked yet.
pub fn last_request(entries: &[Entry], arabic: bool) -> Option<String> {
    request_at(entries, last_start(entries)?, arabic)
}

/// Where the last request starts in the command log.
pub fn last_start(entries: &[Entry]) -> Option<usize> {
    let task = entries.iter().rposition(|e| e.kind == Kind::Task);
    let you = entries.iter().rposition(|e| e.kind == Kind::You);
    // In a conversation the words said come before the task made of them.
    match (you, task) {
        (Some(y), Some(t)) if y < t => Some(entries[..t].iter().rposition(|e| e.kind == Kind::You).unwrap_or(t)),
        (Some(y), _) => Some(y),
        (None, Some(t)) => Some(t),
        (None, None) => None,
    }
}

/// The request that starts at `from` and everything done for it, up to the
/// next request. "It got me wrong" is often pressed before the step it is
/// about has come back, so the record is written a moment later from here:
/// taken at the press it held the words and no step (0.9.10).
pub fn request_at(entries: &[Entry], from: usize, arabic: bool) -> Option<String> {
    let rest = entries.get(from..)?;
    let mut tasks = 0;
    let mut end = rest.len();
    for (i, e) in rest.iter().enumerate() {
        let next = match e.kind {
            Kind::You => i > 0,
            // The task made of the words said is this request's own.
            Kind::Task => {
                tasks += 1;
                tasks > 1 || (i > 0 && rest[0].kind == Kind::Task)
            }
            _ => false,
        };
        if next {
            end = i;
            break;
        }
    }
    let lines: Vec<String> = rest[..end].iter().map(|e| line(e, arabic)).collect();
    (!lines.is_empty()).then(|| lines.join("\r\n"))
}

fn line(e: &Entry, arabic: bool) -> String {
    let text = match e.kind {
        Kind::Step(_) => without_typed(&e.text),
        _ => e.text.clone(),
    };
    format!("{}   {}{}", e.at, crate::cmdlog::lead(&e.kind, arabic), text)
}

/// A step without the text it typed (it may be a message or a password).
pub(crate) fn without_typed(step: &str) -> String {
    for (lead, said, unit) in [("كتابة: ", "كتابة نص", "حرف"), ("Type ", "Type", "letters")] {
        if let Some(t) = step.strip_prefix(lead) {
            return format!("{said} ({} {unit})", t.chars().count());
        }
    }
    step.to_string()
}

fn split(all: &str) -> Vec<&str> {
    all.split(GAP).map(str::trim).filter(|b| !b.is_empty()).collect()
}

pub fn count(all: &str) -> usize {
    split(all).len()
}

/// `all` with `one` added under `day`, the oldest dropped past [`KEEP`].
/// The same request twice in a row is kept once.
pub fn added(all: &str, day: &str, one: &str) -> String {
    let block = format!("[{day}]\r\n{one}");
    let mut blocks = split(all);
    if blocks.last() != Some(&block.trim()) {
        blocks.push(block.trim());
    }
    let from = blocks.len().saturating_sub(KEEP);
    blocks[from..].join(GAP)
}

/// What the person copies: the version, then the requests.
pub fn report(all: &str, version: &str, model: &str) -> String {
    format!("Windolive {version}, {model}{GAP}{}\r\n", split(all).join(GAP))
}

pub fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

pub fn save(path: &Path, day: &str, one: &str) -> Result<usize, String> {
    let all = added(&read(path), day, one);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, &all).map_err(|e| format!("The request could not be saved: {e}"))?;
    Ok(count(&all))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmdlog::Log;

    fn log(lines: &[&str]) -> Log {
        let mut l = Log::default();
        for x in lines {
            l.push(x, "10:00:00", true);
        }
        l
    }

    #[test]
    fn the_last_request_and_what_was_done_without_typed_text() {
        let l = log(&[
            "you: افتح المفكرة",
            "task: افتح المفكرة",
            "step 1: open notepad (done)",
            "you: اكتب لأحمد",
            "task: اكتب لأحمد مرحبا",
            "step 1: type my secret (done)",
            "say: كتبتها",
        ]);
        let one = last_request(&l.entries(), true).unwrap();
        assert!(one.contains("اكتب لأحمد") && one.contains("كتبتها"), "{one}");
        assert!(!one.contains("secret") && one.contains("كتابة نص (9 حرف)"), "{one}");
        assert!(!one.contains("المفكرة"), "only the last request: {one}");
        // Typed requests have no "you" line; nothing asked is nothing to keep.
        let one = last_request(&log(&["task: Open Word", "error: x"]).entries(), false).unwrap();
        assert!(one.contains("Open Word"));
        assert_eq!(last_request(&log(&["say: hi"]).entries(), true), None);
    }

    #[test]
    fn the_record_is_one_request_with_the_steps_that_came_after_the_press() {
        // Pressed right after "task": the step and the result arrive later.
        let mut l = log(&["task: Open Word"]);
        let at = last_start(&l.entries()).unwrap();
        for line in [
            "step 1: open \"Word\" (done)",
            "say: opened",
            "task: Open Paint",
            "step 1: open \"Paint\" (done)",
        ] {
            l.push(line, "10:00:01", false);
        }
        let one = request_at(&l.entries(), at, false).unwrap();
        assert!(one.contains("Word") && one.contains("opened"), "{one}");
        assert!(!one.contains("Paint"), "{one}");
        assert_eq!(request_at(&l.entries(), 99, false), None);
    }

    #[test]
    fn kept_on_this_pc_and_never_more_than_fifty() {
        let mut all = String::new();
        for i in 0..KEEP + 7 {
            all = added(&all, "2026-01-01", &format!("a{i}\r\nb"));
        }
        assert_eq!(count(&all), KEEP);
        assert!(!all.contains("a6\r") && all.contains("a7\r"));
        assert_eq!(added(&all, "2026-01-01", &format!("a{}\r\nb", KEEP + 6)), all, "once");
        let r = report(&all, "0.9.7", "Gemini");
        assert!(r.starts_with("Windolive 0.9.7, Gemini\r\n\r\n[2026-01-01]"));

        let dir = std::env::temp_dir().join(format!("windolive-missed-{}", std::process::id()));
        let path = dir.join("missed.txt");
        assert_eq!(save(&path, "d", "x"), Ok(1));
        assert_eq!(save(&path, "d", "y"), Ok(2));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
