//! «ذاكرتي» (My memory): what the person told Windolive about their own
//! words, as the page shows it and changes it. Three kinds: the program
//! they prefer for a kind of work, what a word of theirs means, and a note
//! for the model. Pure: `win::lessons` is the window, and every change is
//! written by the brain (`windolive mine add|edit|delete`), which checks it
//! again (src/windolive/fast/mine.py).

use serde_json::{Value, json};

/// The longest word, meaning and note (the brain's own limits).
pub const MAX_SAY: usize = 60;
pub const MAX_MEAN: usize = 120;
pub const MAX_NOTE: usize = 200;

/// The kinds of program a preference is for: its key in the file, and what
/// the page calls it.
pub const KINDS: [(&str, &str, &str); 4] = [
    ("browser", "Browser", "المتصفح"),
    ("notes", "Notes", "المفكرة"),
    ("mail", "Mail", "الإيميل"),
    ("music", "Music", "الموسيقى"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// The program for a kind of work ([`KINDS`]).
    Prefer { what: String, mean: String, uses: u64 },
    /// "When I say `say` I mean `mean`".
    Means { say: String, mean: String, uses: u64 },
    /// A person's address, kept by name: only ever one the person wrote.
    Person { say: String, mean: String, uses: u64 },
    /// Learned, not told: the answer given twice to "which one?" for `say`
    /// (`what`: "app" or "profile").
    Pick {
        what: String,
        say: String,
        mean: String,
        uses: u64,
    },
    /// Something for the model to know; it runs nothing.
    Note { text: String },
}

fn clean(v: Option<&Value>) -> Option<String> {
    let t = v?.as_str()?.split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty()).then_some(t)
}

/// What my-memory.json and memory.json hold: preferences, then meanings
/// (the newest first), then notes (the newest first). A broken file has
/// nothing.
pub fn read(mine: &str, memory: &str) -> Vec<Item> {
    let list = |text: &str, key: &str| -> Vec<Value> {
        serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|v| v.get(key)?.as_array().cloned())
            .unwrap_or_default()
    };
    let mut prefers = Vec::new();
    let mut means = Vec::new();
    let mut people = Vec::new();
    let mut picks = Vec::new();
    for e in list(mine, "entries") {
        let uses = e.get("uses").and_then(Value::as_u64).unwrap_or(0);
        let Some(mean) = clean(e.get("mean")) else { continue };
        match e.get("kind").and_then(Value::as_str) {
            Some("prefer") => {
                if let Some(what) = clean(e.get("what")).filter(|w| KINDS.iter().any(|k| k.0 == w)) {
                    prefers.push(Item::Prefer { what, mean, uses });
                }
            }
            Some("means") => {
                if let Some(say) = clean(e.get("say")) {
                    means.push(Item::Means { say, mean, uses });
                }
            }
            Some("person") => {
                if let Some(say) = clean(e.get("say")) {
                    people.push(Item::Person { say, mean, uses });
                }
            }
            Some("pick") => {
                let what = clean(e.get("what")).filter(|w| w == "app" || w == "profile");
                if let (Some(what), Some(say)) = (what, clean(e.get("say"))) {
                    picks.push(Item::Pick { what, say, mean, uses });
                }
            }
            _ => {}
        }
    }
    means.reverse();
    people.reverse();
    picks.reverse();
    let mut notes: Vec<Item> = list(memory, "facts")
        .iter()
        .filter_map(|f| clean(f.get("text")))
        .map(|text| Item::Note { text })
        .collect();
    notes.reverse();
    prefers
        .into_iter()
        .chain(means)
        .chain(picks)
        .chain(people)
        .chain(notes)
        .collect()
}

/// The kinds no preference is kept for yet.
pub fn free_kinds(items: &[Item]) -> Vec<&'static str> {
    KINDS
        .iter()
        .map(|k| k.0)
        .filter(|k| {
            !items
                .iter()
                .any(|i| matches!(i, Item::Prefer { what, .. } if what == k))
        })
        .collect()
}

pub fn kind_name(what: &str, arabic: bool) -> &'static str {
    KINDS
        .iter()
        .find(|k| k.0 == what)
        .map_or("", |k| if arabic { k.2 } else { k.1 })
}

/// The card's first line.
pub fn title(item: &Item, arabic: bool) -> String {
    match (item, arabic) {
        (Item::Prefer { what, mean, .. }, true) => format!("{}: {mean}", kind_name(what, true)),
        (Item::Prefer { what, mean, .. }, false) => format!("{}: {mean}", kind_name(what, false)),
        (Item::Means { say, mean, .. }, true) => format!("«{say}» يعني «{mean}»"),
        (Item::Means { say, mean, .. }, false) => format!("“{say}” means “{mean}”"),
        (Item::Person { say, mean, .. }, true) => format!("إيميل {say}: {mean}"),
        (Item::Person { say, mean, .. }, false) => format!("{say}'s email: {mean}"),
        (Item::Pick { what, say, mean, .. }, true) if what == "profile" => format!("{say}: بروفايل «{mean}»"),
        (Item::Pick { what, say, mean, .. }, false) if what == "profile" => format!("{say}: profile “{mean}”"),
        (Item::Pick { say, mean, .. }, true) => format!("«{say}» يعني «{mean}»"),
        (Item::Pick { say, mean, .. }, false) => format!("“{say}” means “{mean}”"),
        (Item::Note { text }, _) => text.clone(),
    }
}

/// The card's second line: what the entry does, and how often it was used.
pub fn about(item: &Item, arabic: bool) -> String {
    let used = |n: u64| match (n, arabic) {
        (0, true) => "ما استخدمتها للحين".to_string(),
        (0, false) => "not used yet".to_string(),
        (1, true) => "استخدمتها مرة".to_string(),
        (2, true) => "استخدمتها مرتين".to_string(),
        (n, true) => format!("استخدمتها {n} مرات"),
        (1, false) => "used once".to_string(),
        (n, false) => format!("used {n} times"),
    };
    match (item, arabic) {
        (Item::Prefer { uses, .. }, true) => format!("برنامجك المفضل · أنت قلته لي · {}", used(*uses)),
        (Item::Prefer { uses, .. }, false) => format!("Your program for this · you told me · {}", used(*uses)),
        (Item::Means { uses, .. }, true) => format!("كلمتك أنت، وتغلب معناها عندي · أنت قلتها لي · {}", used(*uses)),
        (Item::Means { uses, .. }, false) => {
            format!("Your own word; it wins over mine · you told me · {}", used(*uses))
        }
        (Item::Person { uses, .. }, true) => format!("عنوان كتبته أنت، ما أكتب عنوان من السماع · {}", used(*uses)),
        (Item::Person { uses, .. }, false) => {
            format!("An address you wrote; I never write one from hearing · {}", used(*uses))
        }
        (Item::Pick { uses, .. }, true) => {
            format!(
                "تعلمتها من جوابك مرتين على «أي واحد؟» · احذفها وأرجع أسألك · {}",
                used(*uses)
            )
        }
        (Item::Pick { uses, .. }, false) => {
            format!(
                "Learned from your answer, twice, to “which one?” · delete it and I ask again · {}",
                used(*uses)
            )
        }
        (Item::Note { .. }, true) => "ملاحظة للنموذج، ما تنفذ أمر".to_string(),
        (Item::Note { .. }, false) => "A note for the model; it runs nothing".to_string(),
    }
}

fn entry(item: &Item) -> Value {
    match item {
        Item::Prefer { what, mean, .. } => json!({"kind": "prefer", "what": what, "mean": mean}),
        Item::Means { say, mean, .. } => json!({"kind": "means", "say": say, "mean": mean}),
        Item::Person { say, mean, .. } => json!({"kind": "person", "say": say, "mean": mean}),
        Item::Pick { what, say, mean, .. } => json!({"kind": "pick", "what": what, "say": say, "mean": mean}),
        Item::Note { text } => json!({"kind": "note", "text": text}),
    }
}

/// What the brain is asked (JSON on its stdin).
pub fn add_request(new: &Item) -> String {
    json!({"entry": entry(new)}).to_string()
}

pub fn edit_request(old: &Item, new: &Item) -> String {
    json!({"old": entry(old), "entry": entry(new)}).to_string()
}

pub fn delete_request(old: &Item) -> String {
    json!({"old": entry(old)}).to_string()
}

/// `item` with its meaning (or the note's text) changed to `text`.
pub fn with_text(item: &Item, text: &str) -> Item {
    let mut new = item.clone();
    match &mut new {
        Item::Prefer { mean, .. } | Item::Means { mean, .. } | Item::Person { mean, .. } | Item::Pick { mean, .. } => {
            *mean = text.to_string()
        }
        Item::Note { text: t } => *t = text.to_string(),
    }
    new
}

/// What is written in the box when an entry is changed.
pub fn text_of(item: &Item) -> &str {
    match item {
        Item::Prefer { mean, .. } | Item::Means { mean, .. } | Item::Person { mean, .. } | Item::Pick { mean, .. } => {
            mean
        }
        Item::Note { text } => text,
    }
}

/// "شغلي = مجلد المشاريع" as it is written in the "new word" box: the word,
/// then what it means. None when either side is missing.
pub fn typed_meaning(text: &str) -> Option<Item> {
    let (say, mean) = text.split_once('=')?;
    let tidy = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (say, mean) = (tidy(say), tidy(mean));
    (!say.is_empty() && !mean.is_empty() && say.chars().count() <= MAX_SAY && mean.chars().count() <= MAX_MEAN)
        .then_some(Item::Means { say, mean, uses: 0 })
}

/// Why the brain refused a change, in words for the page.
pub fn refusal(stderr: &str) -> &'static str {
    let e = stderr.trim().trim_start_matches("error:").trim();
    if e.starts_with("taken") {
        "This word already has a meaning. Change that one instead."
    } else if e.starts_with("gone") {
        "This entry is not there any more."
    } else if e.starts_with("full") {
        "My memory is full. Delete something first."
    } else if e.starts_with("reserved") {
        "This word is a command of its own (like stop). Pick another word."
    } else if e.starts_with("bad") {
        "Write the word and what it means."
    } else {
        "That could not be saved. Nothing was changed."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINE: &str = r#"{"version":1,"entries":[
        {"kind":"prefer","what":"browser","mean":"Edge","uses":3,"last":1},
        {"kind":"means","say":"شغلي","mean":"مجلد المشاريع","uses":0,"last":0},
        {"kind":"means","say":"المفكرة","mean":"Notepad++","uses":2,"last":5},
        {"kind":"prefer","what":"games","mean":"x"},
        {"kind":"means","say":"","mean":"x"},
        {"kind":"other"}]}"#;
    const MEMORY: &str =
        r#"{"version":1,"facts":[{"text":"I like big text","t":1},{"text":"  my name  is Sam ","t":2}],"ways":[]}"#;

    #[test]
    fn what_was_learned_and_the_people_are_shown_with_where_they_came_from() {
        let mine = r#"{"version":1,"entries":[
            {"kind":"pick","what":"profile","say":"Google Chrome","mean":"Work","uses":4,"last":1},
            {"kind":"pick","what":"app","say":"Notes","mean":"Notepad","uses":0,"last":0},
            {"kind":"pick","what":"window","say":"x","mean":"y"},
            {"kind":"person","say":"Sami","mean":"sami@example.com","uses":1,"last":2}],
            "answers":{"app|notes":["Notepad",2]}}"#;
        let items = read(mine, "");
        let titles: Vec<String> = items.iter().map(|i| title(i, false)).collect();
        assert_eq!(
            titles,
            [
                "“Notes” means “Notepad”",
                "Google Chrome: profile “Work”",
                "Sami's email: sami@example.com"
            ]
        );
        assert!(about(&items[0], true).starts_with("تعلمتها من جوابك مرتين"));
        assert!(about(&items[2], true).starts_with("عنوان كتبته أنت"));
        // A change keeps the kind, so the brain finds the same entry.
        let v: Value = serde_json::from_str(&delete_request(&items[1])).unwrap();
        assert_eq!(
            v["old"],
            json!({"kind":"pick","what":"profile","say":"Google Chrome","mean":"Work"})
        );
        let v: Value = serde_json::from_str(&edit_request(&items[2], &with_text(&items[2], "s@example.com"))).unwrap();
        assert_eq!(v["entry"], json!({"kind":"person","say":"Sami","mean":"s@example.com"}));
    }

    #[test]
    fn the_page_reads_preferences_then_words_then_notes_newest_first() {
        let items = read(MINE, MEMORY);
        let titles: Vec<String> = items.iter().map(|i| title(i, false)).collect();
        assert_eq!(
            titles,
            [
                "Browser: Edge",
                "“المفكرة” means “Notepad++”",
                "“شغلي” means “مجلد المشاريع”",
                "my name is Sam",
                "I like big text"
            ]
        );
        assert_eq!(free_kinds(&items), ["notes", "mail", "music"]);
        assert!(about(&items[0], true).ends_with("استخدمتها 3 مرات"));
        assert!(about(&items[1], true).ends_with("استخدمتها مرتين"));
        assert!(read("{ broken", "also broken").is_empty());
    }

    #[test]
    fn the_brain_is_asked_with_the_entry_as_it_was_and_as_it_should_be() {
        let old = Item::Means {
            say: "شغلي".into(),
            mean: "A".into(),
            uses: 4,
        };
        let new = with_text(&old, "B");
        let v: Value = serde_json::from_str(&edit_request(&old, &new)).unwrap();
        assert_eq!(v["old"], json!({"kind":"means","say":"شغلي","mean":"A"}));
        assert_eq!(v["entry"], json!({"kind":"means","say":"شغلي","mean":"B"}));
        let v: Value = serde_json::from_str(&delete_request(&Item::Note { text: "n".into() })).unwrap();
        assert_eq!(v, json!({"old":{"kind":"note","text":"n"}}));
        let v: Value = serde_json::from_str(&add_request(&Item::Prefer {
            what: "mail".into(),
            mean: "Outlook".into(),
            uses: 0,
        }))
        .unwrap();
        assert_eq!(v, json!({"entry":{"kind":"prefer","what":"mail","mean":"Outlook"}}));
    }

    #[test]
    fn a_new_word_is_written_as_word_equals_meaning() {
        assert_eq!(
            typed_meaning("  شغلي =  مجلد   المشاريع "),
            Some(Item::Means {
                say: "شغلي".into(),
                mean: "مجلد المشاريع".into(),
                uses: 0
            })
        );
        assert_eq!(typed_meaning("شغلي"), None);
        assert_eq!(typed_meaning("= x"), None);
        assert_eq!(typed_meaning("x ="), None);
    }

    #[test]
    fn a_refusal_is_said_in_words() {
        assert!(refusal("error: reserved: this word is a command of its own").contains("command of its own"));
        assert!(refusal("error: taken: x").contains("already"));
        assert!(refusal("Traceback").contains("Nothing was changed"));
    }
}
