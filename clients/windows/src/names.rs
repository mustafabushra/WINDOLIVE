//! Which app, window or browser profile a spoken name means, decided without
//! the OS so it is tested on any OS.
//!
//! A name is matched by its words first ("photoshop" in "Adobe Photoshop
//! CC 2019"). A name said in Arabic letters ("كلاود كود", "انتي قرافيتي",
//! "مصطفى") is matched by its consonants, because the same English name is
//! written many ways in Arabic and vowels are the part that changes. One
//! match is used; several are never guessed between: the caller asks.

/// What a name matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// Exactly one (its index in the list the caller gave).
    One(usize),
    /// Several different names fit as well: ask which.
    Many(Vec<String>),
    None,
}

/// At most this many choices are read out.
const MAX_CHOICES: usize = 8;
const MAX_CHOICE_CHARS: usize = windolive_client_core::lines::MAX_OPEN_CHARS;
/// Fewer consonants than this say too little ("كود" would be any "code").
const MIN_SOUNDS: usize = 3;

/// The one of `have` (file names) that `want` means: the whole name, or the
/// name without its ending. Err: how many fit (0 or several).
pub fn file(want: &str, have: &[String]) -> Result<String, usize> {
    let wanted = normalize(want);
    let stem = |n: &str| n.rsplit_once('.').map_or(n, |(s, _)| s).to_string();
    let fits = |by: &dyn Fn(&str) -> String| -> Vec<&String> {
        have.iter()
            .filter(|n| !wanted.is_empty() && normalize(&by(n)) == wanted)
            .collect()
    };
    let whole = fits(&|n| n.to_string());
    let hits = if whole.is_empty() { fits(&stem) } else { whole };
    if hits.is_empty() {
        return near(&wanted, have);
    }
    match hits[..] {
        [one] => Ok(one.clone()),
        _ => Err(hits.len()),
    }
}

/// A name that was heard, not read: every word said is in the file's name,
/// one letter off at most ("العلم" and "علم"). Only when one file fits.
fn near(wanted: &str, have: &[String]) -> Result<String, usize> {
    // A number is part of the name however short it is: "Report 2" is never
    // "Report" (0.9.18). Other single letters are slips of the ear.
    let number = |w: &str| w.chars().all(|c| c.is_ascii_digit());
    let said: Vec<&str> = wanted
        .split(' ')
        .filter(|w| w.chars().count() > 1 || number(w))
        .collect();
    // One short word fits too much.
    if said.iter().map(|w| w.chars().count()).sum::<usize>() < 4 {
        return Err(0);
    }
    let hits: Vec<&String> = have
        .iter()
        .filter(|n| {
            let name = normalize(n);
            let words: Vec<&str> = name.split(' ').collect();
            said.iter().all(|s| words.iter().any(|w| one_off(s, w)))
        })
        .collect();
    match hits[..] {
        [one] => Ok(one.clone()),
        _ => Err(hits.len()),
    }
}

/// The same word, or a long enough one with a single letter added, left out
/// or changed. Numbers are never "nearly" the same.
fn one_off(a: &str, b: &str) -> bool {
    let bare = |w: &str| {
        w.strip_prefix("ال")
            .filter(|r| r.chars().count() > 2)
            .unwrap_or(w)
            .to_string()
    };
    let (a, b) = (bare(a), bare(b));
    if a == b {
        return true;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().min(b.len()) < 4 || a.len().abs_diff(b.len()) > 1 || a.iter().chain(&b).any(|c| c.is_numeric()) {
        return false;
    }
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
    start + end + 1 >= a.len().max(b.len())
}

/// Lowercase words only: "Google Chrome.exe" -> "google chrome", and
/// "Notepad++" -> "notepad plus plus", which is not Notepad. Arabic
/// letters written more than one way become one (أ إ آ -> ا, ة -> ه, ى -> ي).
pub fn normalize(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    let lower = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".lnk"))
        .unwrap_or(&lower)
        .replace("++", " plus plus ");
    lower
        .chars()
        .filter(|c| !matches!(c, '\u{64b}'..='\u{65f}' | '\u{670}' | '\u{640}' | '\u{200c}'..='\u{200f}'))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            c if c.is_alphanumeric() => c,
            _ => ' ',
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Written in Arabic letters?
pub fn arabic(name: &str) -> bool {
    name.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c))
}

/// The consonants of one word as sound classes: letters that Arabic writes
/// for each other are one class (p/b, v/f, g/j/k/q). Vowels, و, ي, ه, ح and
/// ع carry nothing.
fn word_sounds(word: &str) -> String {
    let w: Vec<char> = word.chars().collect();
    let mut out = String::new();
    // The class of the letter just before: "ck", "ll", "ss" are one sound.
    let mut last = ' ';
    let mut i = 0;
    while i < w.len() {
        let next = w.get(i + 1).copied().unwrap_or(' ');
        let after = w.get(i + 2).copied().unwrap_or(' ');
        let mut used = 1;
        let s = match w[i] {
            't' if next == 'i' && after == 'o' => "C", // "Notion"
            'c' if next == 'h' => {
                used = 2;
                if matches!(after, 'r' | 'l') { "K" } else { "C" }
            }
            's' if next == 'h' => {
                used = 2;
                "C"
            }
            'p' if next == 'h' => {
                used = 2;
                "F"
            }
            'ت' if next == 'ش' => {
                used = 2;
                "C"
            }
            'c' if matches!(next, 'e' | 'i' | 'y') => "S",
            'x' => "KS",
            'b' | 'p' | 'ب' | 'پ' => "B",
            't' | 'ت' | 'ط' | 'ث' => "T",
            'd' | 'د' | 'ض' | 'ذ' => "D",
            'c' | 'k' | 'q' | 'g' | 'j' | 'ك' | 'ق' | 'ج' | 'غ' | 'خ' | 'گ' | 'چ' => "K",
            's' | 'z' | 'س' | 'ص' | 'ز' | 'ظ' => "S",
            'ش' => "C",
            'f' | 'v' | 'ف' | 'ڤ' => "F",
            'l' | 'ل' => "L",
            'r' | 'ر' => "R",
            'm' | 'م' => "M",
            'n' | 'ن' => "N",
            c if c.is_ascii_digit() => {
                out.push(c);
                last = ' ';
                i += 1;
                continue;
            }
            _ => "",
        };
        for c in s.chars() {
            if c != last {
                out.push(c);
            }
            last = c;
        }
        if s.is_empty() {
            last = ' ';
        }
        i += used;
    }
    out
}

fn without_article(word: &str) -> &str {
    match word.strip_prefix("ال") {
        Some(rest) if rest.chars().count() >= 3 => rest,
        _ => word,
    }
}

fn sounds(name: &str) -> Vec<String> {
    normalize(name)
        .split(' ')
        .map(|w| word_sounds(without_article(w)))
        .collect()
}

/// Equal, or equal but for a plural "s" ("افتر افكت" is "After Effects").
fn same_sounds(a: &str, b: &str) -> bool {
    a == b || a.strip_suffix('S') == Some(b) || b.strip_suffix('S') == Some(a)
}

/// How well a name said in Arabic letters sounds like `have`: 2 the whole
/// name, 1 some of its words in a row, 0 not.
fn sounds_like(want: &str, have: &str) -> u8 {
    let said = sounds(want).concat();
    if said.len() < MIN_SOUNDS {
        return 0;
    }
    let parts = sounds(have);
    if same_sounds(&said, &parts.concat()) {
        return 2;
    }
    let run = (0..parts.len()).any(|i| (i + 1..=parts.len()).any(|j| same_sounds(&said, &parts[i..j].concat())));
    u8::from(run)
}

/// How well `want` names `have` (both normalized): 3 exact, 2 every word of
/// `want` starts a word of `have`, 1 contained; 0 no match.
pub fn score(want: &str, have: &str) -> u8 {
    if want.is_empty() {
        return 0;
    }
    if want == have {
        return 3;
    }
    if !want.contains("plus") && have.contains(&format!("{want} plus plus")) {
        return 0; // "Notepad" is never Notepad++
    }
    let words: Vec<&str> = have.split(' ').collect();
    if want.split(' ').all(|w| words.iter().any(|h| h.starts_with(w))) {
        return 2;
    }
    u8::from(want.len() >= 4 && have.contains(want))
}

/// Is `want` the whole of `have`, as written or by its sound?
pub fn same(want: &str, have: &str) -> bool {
    normalize(want) == normalize(have) || (arabic(want) && sounds_like(want, have) == 2)
}

/// The one name of `have` that `want` means. Entries with the same name are
/// one app (a shortcut and its Start menu entry).
pub fn pick(want: &str, have: &[String]) -> Pick {
    let want_n = normalize(want);
    let mut scored: Vec<(u8, usize, String)> = have
        .iter()
        .enumerate()
        .map(|(i, h)| (score(&want_n, &normalize(h)), i, normalize(h)))
        .filter(|(s, _, _)| *s >= 2)
        .collect();
    if scored.is_empty() && arabic(want) {
        scored = have
            .iter()
            .enumerate()
            .map(|(i, h)| (sounds_like(want, h), i, normalize(h)))
            .filter(|(s, _, _)| *s >= 1)
            .collect();
    }
    let Some(top) = scored.iter().map(|(s, _, _)| *s).max() else {
        return Pick::None;
    };
    scored.retain(|(s, _, _)| *s == top);
    // One entry per name, the first wins.
    let mut distinct: Vec<(usize, String)> = Vec::new();
    for (_, i, n) in scored {
        if !distinct.iter().any(|(_, d)| *d == n) {
            distinct.push((i, n));
        }
    }
    if distinct.len() > 1 {
        // "Teams" with "Microsoft Teams" and "Microsoft Teams (work or
        // school)": the plain name is meant when every other one only adds
        // words after it.
        let (i, short) = distinct
            .iter()
            .min_by_key(|(_, n)| n.len())
            .cloned()
            .unwrap_or_default();
        let plain = format!("{short} ");
        if distinct.iter().all(|(_, n)| *n == short || n.starts_with(&plain)) {
            return Pick::One(i);
        }
        return Pick::Many(distinct.iter().map(|(i, _)| have[*i].clone()).collect());
    }
    distinct.first().map_or(Pick::None, |(i, _)| Pick::One(*i))
}

/// A name as a list of names shows it: one line, without the list's own `|`.
fn one_line(name: &str) -> String {
    let plain = name.replace(|c: char| c == '|' || c.is_control(), " ");
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Is `given` this `title` as a list showed it: with its `|` taken out, or
/// cut at its end? A long title comes back from the brain that way, and it
/// means that one window. Shorter than the shortest cut (the list of open
/// windows, 48), the words are a person's and are matched as such.
pub fn as_listed(given: &str, title: &str) -> bool {
    const CUT: usize = 40;
    let (given, shown) = (one_line(given), one_line(title));
    given == shown && title.contains('|') || given.chars().count() >= CUT && shown.starts_with(&given)
}

/// `choose_app: Claude | Claude Dev`: the refusal that names the choices, for
/// the brain to ask the person.
pub fn choose(code: &str, names: &[String]) -> String {
    let list: Vec<String> = names
        .iter()
        .take(MAX_CHOICES)
        .map(|n| {
            let one: String = one_line(n).chars().take(MAX_CHOICE_CHARS).collect();
            one.trim_end().to_string()
        })
        .collect();
    format!("{code}: {}", list.join(" | "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_file_is_found_by_what_was_heard() {
        let have = names(&[
            "يا كاتب قصة البحر لا تتعب.docx",
            "Report 2025.xlsx",
            "Report 2026.xlsx",
            "Budget.xlsx",
        ]);
        assert_eq!(file("يا كاتب القصة لا تتعب", &have), Ok(have[0].clone()));
        assert_eq!(file("يا كاتبة قصة البحر لا تتعب", &have), Ok(have[0].clone()));
        assert_eq!(file("budgets", &have), Ok(have[3].clone()));
        assert_eq!(file("report", &have), Err(2), "two fit: nobody guesses");
        assert_eq!(file("report 2026", &have), Ok(have[2].clone()));
        assert_eq!(file("report 2027", &have), Err(0));
        assert_eq!(file("تقرير", &have), Err(0));
    }

    #[test]
    fn a_number_in_a_name_is_part_of_it() {
        let have = names(&["Report.docx", "تقرير.docx"]);
        assert_eq!(file("Report 2", &have), Err(0));
        assert_eq!(file("تقرير 2", &have), Err(0));
        let have = names(&["Report.docx", "Report 2.docx", "تقرير.docx", "تقرير 2.docx"]);
        assert_eq!(file("Report 2", &have), Ok(have[1].clone()));
        assert_eq!(file("تقرير ٢", &have), Ok(have[3].clone()));
        assert_eq!(file("تقرير", &have), Ok(have[2].clone()));
    }

    #[test]
    fn notepad_is_not_notepad_plus_plus() {
        let apps = names(&["Notepad++", "Paint 3D"]);
        assert_eq!(pick("Notepad", &apps), Pick::None);
        for said in ["Notepad++", "notepad ++", "notepad plus plus"] {
            assert_eq!(pick(said, &apps), Pick::One(0), "{said}");
        }
        assert_eq!(normalize("notepad++.exe"), "notepad plus plus");
    }

    #[test]
    fn arabic_spellings_find_the_english_name() {
        let apps = names(&[
            "Adobe Photoshop CC 2019",
            "Antigravity",
            "Comet",
            "Google Chrome",
            "PairDrop",
            "Visual Studio Code",
            "YalaTask",
            "Claude",
            "OBS Studio",
            "Adobe After Effects 2025",
            "Adobe Premiere Pro 2025",
            "Notion",
            "Figma",
            "Canva",
            "Cursor",
            "Slack",
            "Telegram Desktop",
            "Excel",
            "Discord",
            "ChatGPT",
        ]);
        for (said, app) in [
            ("فوتوشوب", 0),
            ("الفوتوشوب", 0),
            ("انتي قرافيتي", 1),
            ("انتيغرافيتي", 1),
            ("كوميت", 2),
            ("كروم", 3),
            ("قوقل كروم", 3),
            ("بير دروب", 4),
            ("يلا تاسك", 6),
            ("كلاود", 7),
            ("كلود", 7),
            ("او بي اس ستوديو", 8),
            ("افتر افكت", 9),
            ("بريمير برو", 10),
            ("نوشن", 11),
            ("فيقما", 12),
            ("كانفا", 13),
            ("كيرسر", 14),
            ("سلاك", 15),
            ("تيليجرام", 16),
            ("تلغرام", 16),
            ("اكسل", 17),
            ("ديسكورد", 18),
        ] {
            assert_eq!(pick(said, &apps), Pick::One(app), "{said}");
        }
    }

    #[test]
    fn everyday_words_open_nothing() {
        let apps = names(&[
            "Claude",
            "Google Chrome",
            "Visual Studio Code",
            "Paint",
            "Word",
            "Settings",
        ]);
        for said in [
            "كود",
            "الملف",
            "الباب",
            "الرسالة",
            "السيارة",
            "المحاسبة",
            "صورة",
            "البنك",
        ] {
            assert_eq!(pick(said, &apps), Pick::None, "{said}");
        }
    }

    #[test]
    fn several_that_fit_are_asked_about_never_guessed() {
        let apps = names(&["Adobe Photoshop 2024", "Adobe Photoshop 2025", "Claude", "iCloud"]);
        assert_eq!(
            pick("photoshop", &apps),
            Pick::Many(names(&["Adobe Photoshop 2024", "Adobe Photoshop 2025"]))
        );
        assert_eq!(pick("كلاود", &apps), Pick::Many(names(&["Claude", "iCloud"])));
        assert_eq!(pick("claude", &apps), Pick::One(2));
        // The plain name wins over the same name with more words after it.
        let teams = names(&["Microsoft Teams (work or school)", "Microsoft Teams"]);
        assert_eq!(pick("teams", &teams), Pick::One(1));
        // One app listed twice is one app.
        assert_eq!(pick("claude", &names(&["Claude", "Claude"])), Pick::One(0));
    }

    #[test]
    fn people_and_profiles() {
        let p = names(&["Mustafa", "Work", "Sarah"]);
        assert_eq!(pick("مصطفى", &p), Pick::One(0));
        assert_eq!(pick("mustafa", &p), Pick::One(0));
        assert_eq!(pick("خالد", &p), Pick::None);
    }

    #[test]
    fn a_choice_is_one_clean_line() {
        assert_eq!(
            choose("choose_window", &names(&["a | b\nc", "Two"])),
            "choose_window: a b c | Two"
        );
    }

    #[test]
    fn a_file_is_only_the_one_with_that_name() {
        let have: Vec<String> = ["Budget.xlsx", "Budget 2.xlsx", "صورة العائلة", "Trip.jpg", "Trip.pdf"]
            .map(String::from)
            .to_vec();
        assert_eq!(file("budget", &have).unwrap(), "Budget.xlsx");
        assert_eq!(file("صوره العائله", &have).unwrap(), "صورة العائلة");
        assert_eq!(file("trip.pdf", &have).unwrap(), "Trip.pdf");
        assert_eq!(file("trip", &have), Err(2), "asked, never picked");
        assert_eq!(file("bud", &have), Err(0), "part of a name is not a name");
        assert_eq!(file("", &have), Err(0));
    }
}
