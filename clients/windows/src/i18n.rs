//! The app's words in Arabic. English is written in the code; [`tr`] swaps a
//! whole text, or each of its sentences, for its Arabic when Arabic is on.
//! `{}` in a table entry stands for any text (a shortcut, a version, a name)
//! that is carried over as it is. A sentence with no entry stays English, so
//! a missing line never hides a message.

use std::sync::atomic::{AtomicBool, Ordering};

static ARABIC: AtomicBool = AtomicBool::new(false);

/// The language choices of Settings: (saved value, label).
pub const LANGUAGES: [(&str, &str); 3] = [
    ("auto", "Same as Windows / مثل ويندوز"),
    ("ar", "العربية"),
    ("en", "English"),
];

/// `choice` is Settings' saved value; `windows_arabic` is Windows' display
/// language. True when the app speaks Arabic.
pub fn wants_arabic(choice: Option<&str>, windows_arabic: bool) -> bool {
    match choice {
        Some("ar") => true,
        Some("en") => false,
        _ => windows_arabic,
    }
}

pub fn set_arabic(on: bool) {
    ARABIC.store(on, Ordering::Relaxed);
}

pub fn arabic() -> bool {
    ARABIC.load(Ordering::Relaxed)
}

/// `en` in the app's language.
pub fn tr(en: &str) -> String {
    if arabic() { to_arabic(en) } else { en.to_string() }
}

/// `en` in Arabic when `arabic`, else as it is (for code that is told the
/// language instead of reading the app's).
pub fn tr_if(arabic: bool, en: &str) -> String {
    if arabic { to_arabic(en) } else { en.to_string() }
}

/// `en` in Arabic, as far as the table goes.
pub fn to_arabic(en: &str) -> String {
    if let Some(ar) = lookup(en.trim()) {
        return ar;
    }
    let mut out = String::new();
    for (piece, sep) in sentences(en) {
        let p = piece.trim();
        if !p.is_empty() {
            out.push_str(&lookup(p).unwrap_or_else(|| p.to_string()));
        }
        out.push_str(sep);
    }
    out.trim_end().to_string()
}

/// `text` cut after each `.`, `?` or `!` followed by a space, and at line
/// breaks: (sentence, what came after it).
fn sentences(text: &str) -> Vec<(&str, &'static str)> {
    let mut out = Vec::new();
    let mut start = 0;
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\n' {
            out.push((&text[start..i], "\n"));
            start = i + 1;
        } else if matches!(b[i], b'.' | b'?' | b'!' | b')') && b.get(i + 1) == Some(&b' ') {
            out.push((&text[start..=i], " "));
            start = i + 2;
            i += 1;
        }
        i += 1;
    }
    if start < text.len() {
        out.push((&text[start..], ""));
    }
    out
}

fn lookup(en: &str) -> Option<String> {
    if let Some((_, v)) = TABLE.iter().find(|(k, _)| *k == en) {
        return Some((*v).to_string());
    }
    for (k, v) in TABLE.iter().filter(|(k, _)| k.contains("{}")) {
        if let Some(parts) = capture(k, en) {
            let mut out = String::new();
            let mut rest = *v;
            for part in parts {
                let Some(at) = rest.find("{}") else { break };
                out.push_str(&rest[..at]);
                out.push_str(part);
                rest = &rest[at + 2..];
            }
            out.push_str(rest);
            return Some(out);
        }
    }
    None
}

/// The texts that `pattern`'s `{}` stand for in `text`, when it matches.
fn capture<'a>(pattern: &str, text: &'a str) -> Option<Vec<&'a str>> {
    let lits: Vec<&str> = pattern.split("{}").collect();
    let first = lits[0];
    let last = lits[lits.len() - 1];
    if !text.starts_with(first) || !text[first.len()..].ends_with(last) || text.len() < first.len() + last.len() {
        return None;
    }
    let body = &text[first.len()..text.len() - last.len()];
    let mut out = Vec::new();
    let mut rest = body;
    for lit in &lits[1..lits.len() - 1] {
        let at = rest.find(lit)?;
        out.push(&rest[..at]);
        rest = &rest[at + lit.len()..];
    }
    out.push(rest);
    out.iter().all(|s| !s.is_empty() && !s.contains('\n')).then_some(out)
}

const TABLE: &[(&str, &str)] = &[
    (
        "Windows blocks clicks there (admin app, UAC prompt or lock screen). Do that step yourself.",
        "ويندوز يمنع الضغط هنا (برنامج كمسؤول أو نافذة صلاحيات أو شاشة القفل). سوّ هالخطوة بنفسك.",
    ),
    (
        "Windolive's brain was slow to start (slow PC or antivirus scan). Press the shortcut again.",
        "عقل Windolive تأخر في التشغيل (جهاز بطيء أو برنامج حماية يفحصه). اضغط الاختصار مرة ثانية.",
    ),
    (
        "Windolive's own engine did not answer. Close Windolive, open it and try again.",
        "محرك Windolive نفسه ما رد. سكّر Windolive وافتحه وجرّب مرة ثانية.",
    ),
    (
        "Windows or an antivirus blocked part of Windolive. Allow it in the antivirus or reinstall.",
        "ويندوز أو برنامج الحماية وقّف جزء من Windolive. اسمح له في برنامج الحماية، أو ثبّته من جديد.",
    ),
    (
        "No internet, or the AI company is not answering. Check the connection and try again.",
        "ما فيه إنترنت، أو شركة الذكاء الاصطناعي ما ترد. تأكد من الاتصال وجرب مرة ثانية.",
    ),
    (
        "The AI company refused the key. Check it in Settings (the company and the key).",
        "شركة الذكاء الاصطناعي رفضت المفتاح. راجعه في الإعدادات (الشركة والمفتاح).",
    ),
    (
        "The account behind this key has no credit left. Add credit or use another key in Settings.",
        "الحساب اللي عليه المفتاح خلص رصيده. اشحن رصيد أو حط مفتاح ثاني في الإعدادات.",
    ),
    (
        "Too many requests, or the free daily limit is used up. Try again in a little while.",
        "طلبات كثيرة، أو خلص الحد المجاني اليومي. جرب بعد شوي.",
    ),
    (
        "The AI service is busy right now. Windolive tried its other models; try again in a minute.",
        "خدمة الذكاء الاصطناعي مضغوطة الحين. Windolive جرب موديلاته الثانية؛ جرب بعد دقيقة.",
    ),
    (
        "The model chosen in Settings is not available. Pick another one in Settings.",
        "الموديل المختار في الإعدادات مو متوفر. اختر غيره من الإعدادات.",
    ),
    (
        "Another program is using Windolive's port (8765). Close it or restart the PC, then try again.",
        "فيه برنامج ثاني ماسك منفذ Windolive (8765). سكّره أو أعد تشغيل الجهاز وجرب مرة ثانية.",
    ),
    (
        "The voice conversation dropped and did not come back. Press the shortcut to talk again.",
        "انقطعت المحادثة الصوتية وما رجعت. اضغط الاختصار عشان نكمل.",
    ),
    ("The task took too long, so it was stopped.", "المهمة طولت، فوقفتها."),
    (
        "I did not find a right way to do that, so I did nothing. Say it in other words.",
        "ما لقيت طريقة صحيحة أسويها، فما سويت شي. قلها لي بكلام ثاني.",
    ),
    (
        "I do not open command windows such as CMD or PowerShell. That keeps your PC safe.",
        "ما أفتح نوافذ الأوامر مثل CMD وباور شيل، عشان سلامة جهازك.",
    ),
    (
        "The same step kept repeating, so I stopped. Tell me what to change, or do it and say go on.",
        "نفس الخطوة تتكرر وما يتغير شي، فوقفت. قل لي وش أغيّر، أو سوّ هالخطوة بيدك وقل لي كمّل.",
    ),
    (
        "I could not see that it worked. Look at the screen, and tell me if it did not.",
        "ما قدرت أتأكد إنها نفعت. شوف الشاشة، وقل لي إذا ما ضبطت.",
    ),
    (
        "I tried many steps and did not finish. Say it another way, or in smaller parts.",
        "جربت خطوات كثيرة وما خلصت. قلها بطريقة ثانية، أو جزء جزء.",
    ),
    (
        "Still working on the last task. Say stop first, or wait a moment.",
        "لسه أشتغل على الطلب الأخير. قل وقف أول، أو انتظر لحظة.",
    ),
    (
        "The screen did not reach me, so nothing was done. Try again.",
        "ما وصلتني صورة الشاشة، فما سويت شي. جرب مرة ثانية.",
    ),
    (
        "Something went wrong. The details are in the fault log (right-click the icon by the clock).",
        "صار خطأ غير متوقع. التفاصيل في السجل (زر يمين على الأيقونة جنب الساعة).",
    ),
    // Tray menu.
    ("Type a request…", "اكتب طلب…"),
    ("Real control (mouse and keyboard)", "تحكم فعلي (الماوس والكيبورد)"),
    ("Stop watching (save the job)", "وقّف المشاهدة (احفظ المهمة)"),
    ("Teach a job (watch me do it once)…", "علّمه مهمة (شوفني أسويها مرة)…"),
    ("What Windolive remembers…", "وش يتذكر Windolive…"),
    ("Update now to {}", "حدّث الحين إلى {}"),
    ("Update now", "حدّث الحين"),
    (
        "Settings (key, model, shortcut)…",
        "الإعدادات (المفتاح، الموديل، الاختصار)…",
    ),
    ("Fault log (for support)", "سجل الأعطال (للدعم)"),
    ("Quit Windolive", "اقفل Windolive"),
    // Settings window.
    ("Windolive Settings", "إعدادات Windolive"),
    ("AI company:", "شركة الذكاء:"),
    ("Get a key…", "جيب مفتاح…"),
    ("Paste your key:", "الصق مفتاحك:"),
    ("Model:", "الموديل:"),
    ("Talk shortcut:", "اختصار الكلام:"),
    ("How to talk:", "طريقة الكلام:"),
    ("Language:", "اللغة:"),
    ("Save", "حفظ"),
    ("Cancel", "إلغاء"),
    (
        "Let Windolive click and type for me. It asks before risky steps (sending, deleting, paying). Off: it only shows the steps.",
        "خلّ Windolive يضغط ويكتب عني. يسألني قبل الخطوات الحساسة (الإرسال، الحذف، الدفع). لو مقفول: يعرض الخطوات بس.",
    ),
    (
        "Ask me before every Enter or Space, not only before sending, deleting or paying (slower)",
        "اسألني قبل كل Enter أو مسافة، مو بس قبل الإرسال والحذف والدفع (أبطأ)",
    ),
    (
        "Start Windolive when I sign in to Windows",
        "شغّل Windolive لما أدخل ويندوز",
    ),
    (
        "Allow the microphone (turns on Windows' microphone access for desktop apps)",
        "اسمح بالمايك (يشغّل وصول تطبيقات سطح المكتب للمايك في ويندوز)",
    ),
    (
        "Count me anonymously: once a day, download a tiny file from GitHub named after this version, so the project can count versions. Nothing about you or this PC is sent.",
        "احسبني بدون ما تعرفني: مرة في اليوم ينزّل ملف صغير من GitHub اسمه رقم النسخة، عشان نعرف عدد كل نسخة. ما ينرسل أي شي عنك أو عن جهازك.",
    ),
    (
        "Keys are kept encrypted for your Windows account on this PC, and are only sent to the company they belong to.",
        "المفاتيح محفوظة مشفّرة لحسابك في ويندوز على هذا الجهاز، وما تنرسل إلا للشركة صاحبة المفتاح.",
    ),
    (
        "Live conversation: press once, talk, press again to end",
        "محادثة مباشرة: اضغط مرة، تكلم، واضغط مرة ثانية للإنهاء",
    ),
    (
        "Push to talk: hold the shortcut while you speak",
        "اضغط وتكلم: اضغط الاختصار وأنت تتكلم",
    ),
    // Welcome and key status.
    (
        "Click the Windolive icon and type what you want done.",
        "اضغط أيقونة Windolive واكتب وش تبي.",
    ),
    (
        "Press {} once and just talk: Windolive answers out loud and works on the PC while you watch.",
        "اضغط {} مرة وتكلم بس: Windolive يرد بصوته ويشتغل على الجهاز وأنت تشوف.",
    ),
    ("Press {} again to end.", "اضغط {} مرة ثانية للإنهاء."),
    ("Or click the icon and type.", "أو اضغط الأيقونة واكتب."),
    (
        "Hold {}, say what you want done, then let go.",
        "اضغط {} مع الاستمرار، قل وش تبي، وبعدين اتركه.",
    ),
    ("Or click the icon and type it.", "أو اضغط الأيقونة واكتبه."),
    (
        "Windolive runs next to the clock (no window).",
        "Windolive يشتغل جنب الساعة (بدون نافذة).",
    ),
    (
        "If you do not see its icon, click the ^ arrow there.",
        "إذا ما شفت أيقونته، اضغط السهم ^ هناك.",
    ),
    (
        "Press Esc twice to stop a task at any time.",
        "اضغط Esc مرتين عشان توقف أي مهمة بأي وقت.",
    ),
    ("A key is saved.", "فيه مفتاح محفوظ."),
    ("Paste a new one to replace it.", "الصق مفتاح جديد عشان تبدله."),
    (
        "Using the key from your Windows environment (setx).",
        "يستخدم المفتاح من متغيرات ويندوز (setx).",
    ),
    ("Paste one here to replace it.", "الصق واحد هنا عشان تبدله."),
    ("No key yet.", "ما فيه مفتاح للحين."),
    (
        "Click Get a key, copy it, and paste it above.",
        "اضغط جيب مفتاح، انسخه، والصقه فوق.",
    ),
    ("Voice is ready.", "الصوت جاهز."),
    ("This key also turns on voice.", "هذا المفتاح يشغّل الصوت بعد."),
    (
        "This key is all you need: voice runs on this PC.",
        "هذا المفتاح يكفي: الصوت يشتغل على جهازك.",
    ),
    ("Voice runs on this PC.", "الصوت يشتغل على جهازك."),
    (
        "(A free Gemini key adds live two-way conversation.)",
        "(مفتاح Gemini المجاني يضيف محادثة مباشرة.)",
    ),
    (
        "This key does not look like a {} key. Check that you picked the right company.",
        "هذا المفتاح ما يشبه مفاتيح {}. تأكد إنك اخترت الشركة الصح.",
    ),
    // Saving.
    ("Saved.", "تم الحفظ."),
    (
        "Windolive still needs a key: open Settings from its icon.",
        "Windolive يحتاج مفتاح: افتح الإعدادات من أيقونته.",
    ),
    (
        "Click the Windolive icon next to the clock and type a request.",
        "اضغط أيقونة Windolive جنب الساعة واكتب طلبك.",
    ),
    ("Press {} once and talk to me.", "اضغط {} مرة وكلمني."),
    ("Press it again to end.", "اضغطه مرة ثانية للإنهاء."),
    (
        "Press {}, talk, then press it again.",
        "اضغط {}، تكلم، وبعدين اضغطه مرة ثانية.",
    ),
    ("Could not save: {}", "ما قدرت أحفظ: {}"),
    ("The microphone is on.", "المايك اشتغل."),
    (
        "Windows still blocks the microphone for the whole PC. Turn it on in the Settings page that just opened.",
        "ويندوز مانع المايك للجهاز كامل. شغّله من صفحة الإعدادات اللي انفتحت الحين.",
    ),
    (
        "Windows has the microphone turned off for Windolive. Turn it on in the Settings page that just opened.",
        "ويندوز مطفّي المايك عن Windolive. شغّله من صفحة الإعدادات اللي انفتحت الحين.",
    ),
    ("Save it anyway?", "تحفظه على كل حال؟"),
    ("That does not look like a {} key.", "هذا ما يشبه مفتاح {}."),
    (
        "Copy the whole key (a long line of letters and numbers, no spaces) and paste it again.",
        "انسخ المفتاح كامل (سطر طويل من حروف وأرقام بدون مسافات) والصقه مرة ثانية.",
    ),
    ("{} is taken by another program.", "{} مستخدم في برنامج ثاني."),
    ("Windolive uses {} instead.", "Windolive بيستخدم {} بداله."),
    // Tray tips and the bar.
    ("Windolive is ready", "Windolive جاهز"),
    ("Windolive: click to type a request", "Windolive: اضغط عشان تكتب طلب"),
    (
        "Windolive: hold {} and speak, or click to type",
        "Windolive: اضغط {} وتكلم، أو اضغط عشان تكتب",
    ),
    ("Windolive: what should I do?", "Windolive: وش أسوي؟"),
    (
        "Click this icon and type what you want done.",
        "اضغط هالأيقونة واكتب وش تبي.",
    ),
    (
        "Hold {} and say what you want done, or click this icon and type it.",
        "اضغط {} وقل وش تبي، أو اضغط هالأيقونة واكتبه.",
    ),
    ("Esc twice stops a task.", "Esc مرتين يوقف المهمة."),
    ("Listening", "أسمعك"),
    ("Listening…", "أسمعك…"),
    (
        "Listening… press the shortcut again when you are done (or hold it while you talk).",
        "أسمعك… اضغط الاختصار مرة ثانية لما تخلص (أو اضغطه مع الاستمرار وأنت تتكلم).",
    ),
    (
        "Listening… press the shortcut again when you are done.",
        "أسمعك… اضغط الاختصار مرة ثانية لما تخلص.",
    ),
    ("No speech heard", "ما سمعت كلام"),
    (
        "The stop is not confirmed yet: the app has not answered. Nothing new starts until it does.",
        "طلبت التوقف، بس لسه ما تأكد إنه وقف. ما راح يبدأ شي جديد لين يتأكد.",
    ),
    (
        "No speech heard. Is the mic on? (Windows Settings > Privacy > Microphone)",
        "ما سمعت كلام. المايك شغّال؟ (إعدادات ويندوز > الخصوصية > الميكروفون)",
    ),
    ("I did not catch that.", "ما فهمت."),
    (
        "Press the shortcut, talk, then press it again.",
        "اضغط الاختصار، تكلم، وبعدين اضغطه مرة ثانية.",
    ),
    ("Working on: {}", "أشتغل على: {}"),
    ("You: {}", "أنت: {}"),
    (
        "Done (preview: nothing was clicked or typed)",
        "خلصت (معاينة: ما ضغطت ولا كتبت شي)",
    ),
    ("Something went wrong", "صار خطأ"),
    ("Starting…", "يشتغل…"),
    ("Still working on the last task.", "للحين أشتغل على المهمة اللي قبل."),
    ("Press Esc twice to stop it.", "اضغط Esc مرتين عشان توقفها."),
    ("Too many requests are waiting.", "فيه طلبات كثيرة تنتظر."),
    (
        "Wait for one to finish, or press Esc twice to stop them all.",
        "انتظر واحد يخلص، أو اضغط Esc مرتين عشان توقفها كلها.",
    ),
    (
        "Stopping the task, then quitting…",
        "أوقف المهمة، وبعدين أقفل البرنامج…",
    ),
    ("Connecting the live conversation…", "أوصّل المحادثة المباشرة…"),
    (
        "I can hear you, go ahead. Still connecting…",
        "أسمعك، تكلّم. لسّه أوصّل المحادثة…",
    ),
    ("Live: I'm listening.", "مباشر: أسمعك."),
    (
        "Preview only: real control is off, so I only show the steps.",
        "معاينة فقط: التحكم الحقيقي مقفل، فأنا بس أوريك الخطوات.",
    ),
    (
        "Right-click the icon by the clock and choose Real control to let me click and type.",
        "اضغط بالزر الأيمن على الأيقونة جنب الساعة واختر Real control عشان أضغط وأكتب بنفسي.",
    ),
    ("Talk to me.", "كلمني."),
    ("({} or Esc twice to end)", "({} أو Esc مرتين للإنهاء)"),
    ("Ending the conversation…", "أنهي المحادثة…"),
    ("Conversation ended", "انتهت المحادثة"),
    ("Live mode stopped", "توقف الوضع المباشر"),
    ("No microphone", "ما فيه مايك"),
    (
        "Starting the Windolive brain (the first start can take a minute)…",
        "أشغّل عقل Windolive (أول مرة ممكن تاخذ دقيقة)…",
    ),
    (
        "Real control is on: Windolive clicks and types.",
        "التحكم الفعلي شغّال: Windolive يضغط ويكتب.",
    ),
    ("Esc twice stops it.", "Esc مرتين يوقفه."),
    (
        "Preview only: Windolive shows each step and does nothing.",
        "معاينة بس: Windolive يعرض كل خطوة وما يسوي شي.",
    ),
    (
        "First choose in Settings, then hold the keys again and speak.",
        "اختر من الإعدادات أول، وبعدين اضغط الاختصار وتكلم.",
    ),
    (
        "First choose in Settings, then press the keys again.",
        "اختر من الإعدادات أول، وبعدين اضغط الاختصار مرة ثانية.",
    ),
    // Voice and microphone.
    (
        "Getting voice ready on this PC. You can type meanwhile: click the icon by the clock.",
        "أجهّز الصوت على جهازك. تقدر تكتب إلى ذاك الوقت: اضغط الأيقونة جنب الساعة.",
    ),
    (
        "Voice is ready. Press the shortcut, talk, and press it again to send.",
        "الصوت جاهز. اضغط الاختصار، تكلم، واضغطه مرة ثانية عشان ترسل.",
    ),
    (
        "The voice download did not finish (check the internet). It tries again the next time you press the shortcut. You can type meanwhile.",
        "تجهيز الصوت ما كمل. يحاول مرة ثانية لما تضغط الاختصار. تقدر تكتب إلى ذاك الوقت.",
    ),
    (
        "To talk out loud, add a free Gemini key in Settings (Google Gemini, Get a key). For now, click the icon by the clock and type.",
        "عشان تتكلم بصوتك، أضف مفتاح Gemini مجاني من الإعدادات (Google Gemini، جيب مفتاح). الحين اضغط الأيقونة جنب الساعة واكتب.",
    ),
    ("Windows is blocking the microphone.", "ويندوز مانع المايك."),
    (
        "In the Settings page that just opened, turn on Microphone access and Let desktop apps access your microphone, then press the shortcut again.",
        "في صفحة الإعدادات اللي انفتحت، شغّل الوصول إلى الميكروفون والسماح لتطبيقات سطح المكتب، وبعدين اضغط الاختصار مرة ثانية.",
    ),
    (
        "Or click the Windolive icon and type.",
        "أو اضغط أيقونة Windolive واكتب.",
    ),
    (
        "Windolive hears only silence from the microphone.",
        "Windolive ما يسمع من المايك إلا صمت.",
    ),
    (
        "In the Settings page that just opened, check that desktop apps may use the microphone, and that the right microphone is the default and not muted.",
        "في صفحة الإعدادات اللي انفتحت، تأكد إن تطبيقات سطح المكتب مسموح لها بالمايك، وإن المايك الصح هو الافتراضي ومو مكتوم.",
    ),
    (
        "No microphone found. Plug one in (or turn it on in Windows sound settings), or click the Windolive icon and type.",
        "ما لقيت مايك. وصّل واحد (أو شغّله من إعدادات الصوت في ويندوز)، أو اضغط أيقونة Windolive واكتب.",
    ),
    (
        "The microphone is busy in another app (a call or a recorder). Close it and try again, or click the Windolive icon and type.",
        "المايك مشغول في برنامج ثاني (مكالمة أو مسجّل). اقفله وجرب مرة ثانية، أو اضغط أيقونة Windolive واكتب.",
    ),
    (
        "The microphone did not open (Windows code {}). Check it in Windows sound settings, or click the Windolive icon and type.",
        "المايك ما انفتح (رمز ويندوز {}). شيّك عليه في إعدادات الصوت، أو اضغط أيقونة Windolive واكتب.",
    ),
    ("The microphone did not start.", "المايك ما اشتغل."),
    (
        "Your key works: it does the thinking and the clicking.",
        "مفتاحك شغّال: يفكّر ويضغط.",
    ),
    (
        "To talk out loud, also add a free Gemini key: in AI company pick Google Gemini, click Get a key, paste it, Save.",
        "عشان تتكلم بصوتك، أضف مفتاح Gemini مجاني: في شركة الذكاء اختر Google Gemini، اضغط جيب مفتاح، الصقه، واحفظ.",
    ),
    (
        "Until then, click the Windolive icon next to the clock and type what you want.",
        "إلى ذاك الوقت، اضغط أيقونة Windolive جنب الساعة واكتب وش تبي.",
    ),
    // Teaching.
    ("Already watching.", "أشوفك من قبل."),
    (
        "Name the job you will show me (e.g. weekly ads report), then press Enter.",
        "سمّ المهمة اللي بتوريني ياها (مثلاً تقرير الإعلانات الأسبوعي)، وبعدين اضغط Enter.",
    ),
    (
        "You moved the mouse or pressed a key, so I stopped.",
        "حركت الماوس أو ضغطت زر، فوقفت.",
    ),
    ("You stopped it.", "أنت وقفتها."),
    (
        "There is no app or folder with that name on this PC.",
        "ما فيه برنامج أو مجلد بهذا الاسم على جهازك.",
    ),
    (
        "The screen changed before I pressed, so I look again.",
        "الشاشة تغيّرت قبل ما أضغط، فأشوفها من جديد.",
    ),
    (
        "That box did not take the text that way.",
        "الخانة ما قبلت الكتابة بهذي الطريقة.",
    ),
    (
        "Windows could not open it. The app may need a repair or an update.",
        "ويندوز ما قدر يفتحه. يمكن البرنامج يحتاج إصلاح أو تحديث.",
    ),
    ("No open window has that name.", "ما فيه نافذة مفتوحة بهذا الاسم."),
    (
        "The window did not change. It may be asking you something.",
        "النافذة ما تغيّرت. يمكن تسألك عن شي.",
    ),
    (
        "There are several, so I am asking which one.",
        "فيه أكثر من واحد، فبسألك أي واحد.",
    ),
    (
        "No file is selected. Click the file once, then tell me again.",
        "ما فيه ملف محدد. اضغط على الملف مرة وقل لي من جديد.",
    ),
    (
        "I could not see which file is selected. Click it once, then tell me again.",
        "ما قدرت أعرف أي ملف محدد. اضغط عليه مرة وقل لي من جديد.",
    ),
    ("It is in that folder already.", "موجود في هذاك المجلد من قبل."),
    (
        "That is one of your main folders, and I never delete those.",
        "هذا واحد من مجلداتك الأساسية، وما أحذفه.",
    ),
    (
        "Nothing there has that name, and nothing else was touched.",
        "ما لقيت شي بهذا الاسم هناك، وما لمست غيره.",
    ),
    (
        "Several things there have that name. Say the whole name.",
        "فيه أكثر من واحد بهذا الاسم. قل الاسم كامل.",
    ),
    (
        "Windows did not finish it. The file may be open, large or protected.",
        "ويندوز ما كمّلها. يمكن الملف مفتوح أو كبير أو محمي.",
    ),
    (
        "I did not understand which folder. Say its name, like: the folder Trip on the desktop.",
        "ما فهمت أي مجلد. قل اسمه، مثل: مجلد الرحلة اللي على سطح المكتب.",
    ),
    ("The brightness did not change this time.", "السطوع ما تغيّر هالمرة."),
    (
        "Windows found no sound output it can set.",
        "ويندوز ما لقى سماعة يقدر يضبط صوتها.",
    ),
    ("Windows did not empty the Recycle Bin.", "ويندوز ما فرّغ السلة."),
    (
        "Windows did not change the desktop icons.",
        "ويندوز ما غيّر أيقونات سطح المكتب.",
    ),
    (
        "A file with that name is there already, so it was kept.",
        "فيه ملف بنفس الاسم هناك، وما استبدلته.",
    ),
    (
        "The document is not saved yet. Look whether the program is asking you something.",
        "المستند لسه ما انحفظ. شوف إذا البرنامج يسألك عن شي.",
    ),
    (
        "I found no folder with that name in your folders.",
        "ما لقيت مجلد بهذا الاسم في مجلداتك.",
    ),
    (
        "Windows' own recorder is open. Stop it with its own Stop button.",
        "أداة التسجيل حقت ويندوز مفتوحة. وقفها من زر الإيقاف اللي فيها.",
    ),
    (
        "The recording did not work, and there is no video.",
        "التسجيل ما ضبط، وما فيه فيديو.",
    ),
    ("There is no file of that kind there.", "ما فيه ملف من هذا النوع هناك."),
    (
        "The app is on this PC, but Windows could not open it. I opened nothing else instead.",
        "البرنامج موجود على جهازك، بس ويندوز ما قدر يفتحه. ما فتحت شي ثاني بداله.",
    ),
    (
        "OneDrive is not set up on this PC, so I opened nothing.",
        "ون درايف مو مفعّل على جهازك، فما فتحت شي.",
    ),
    (
        "I pressed the screenshot keys, but Windows saved no new picture.",
        "ضغطت اختصار اللقطة، بس ويندوز ما حفظ صورة جديدة.",
    ),
    (
        "Something there has that name already, and I did not replace it.",
        "فيه شي بهذا الاسم هناك من قبل، وما استبدلته.",
    ),
    ("That is its name already.", "اسمه كذا من قبل."),
    ("Nothing is being recorded now.", "ما فيه تسجيل شغال الحين."),
    (
        "Look for the recording box on the screen.",
        "شوف مربع التسجيل على الشاشة.",
    ),
    (
        "I do not click taskbar icons by guessing.",
        "ما أضغط أيقونات الشريط بالتخمين.",
    ),
    (
        "The program I opened has not shown its window yet, so I typed nothing. Try again in a moment.",
        "البرنامج اللي فتحته ما ظهرت نافذته لسه، فما كتبت شي. جرب بعد لحظة.",
    ),
    (
        "Something with that name is there already.",
        "فيه شي بنفس الاسم هناك من قبل.",
    ),
    (
        "Teach mode did not start. Try it from the icon by the clock.",
        "وضع التعليم ما بدأ. جربه من الأيقونة جنب الساعة.",
    ),
    ("Learning", "أتعلم"),
    ("Recording", "أسجل الشاشة"),
    ("Done: show me what you learned", "خلصت: ورّني وش تعلمت"),
    ("Stop teaching without saving", "وقف التعليم بدون حفظ"),
    ("This is what I learned for \"{}\":", "هذا اللي تعلمته لـ «{}»:"),
    ("Learned: \"{}\".", "تعلمت: «{}»."),
    ("Ask for it by name and I will do it.", "اطلبها باسمها وأسويها."),
    (
        "It was not saved, so I did not learn it.",
        "ما انحفظت، يعني ما تعلمتها.",
    ),
    ("Try again.", "جرب مرة ثانية."),
    (
        "That was a long job, so nothing was saved.",
        "المهمة طويلة، فما حفظت شي.",
    ),
    ("Teach it to me in smaller parts.", "علّمني إياها على أجزاء أصغر."),
    ("Watching only: do the job now.", "أشوفك بس: سوّ المهمة الحين."),
    ("Save it?", "أحفظها؟"),
    ("Next time, ask for it by name.", "المرة الجاية اطلبها باسمها."),
    (
        "This PC has no Bluetooth that Windows can switch.",
        "ما لقيت بلوتوث يقدر ويندوز يشغله في هذا الجهاز.",
    ),
    ("Windows did not switch Bluetooth.", "ويندوز ما غيّر البلوتوث."),
    ("Nothing to teach without a name.", "لازم تسمّي المهمة."),
    ("Finished? Press Esc twice.", "خلصت؟ اضغط Esc مرتين."),
    ("I see nothing until you go on.", "ما أشوف شي لين تكمّل."),
    ("Paused", "وقفة"),
    ("Go on watching me", "كمّل: ارجع شوفني"),
    ("Pause: do not watch for now", "وقفة: لا تشوفني الحين"),
    ("Delete the last step", "امسح آخر خطوة"),
    (
        "I did not see any clicks or typing, so nothing was saved.",
        "ما شفت أي ضغط أو كتابة، فما حفظت شي.",
    ),
    ("Not saved.", "ما انحفظ."),
    (
        "Could not watch the keyboard and mouse.",
        "ما قدرت أراقب الكيبورد والماوس.",
    ),
    // Confirmations and updates.
    ("Windolive wants to: {}", "Windolive يبي: {}"),
    ("Allow this step?", "تسمح بهالخطوة؟"),
    ("Updated to Windolive {}.", "تحدّث إلى Windolive {}."),
    ("Windolive {} is ready.", "Windolive {} جاهز."),
    (
        "Right-click the icon and choose Update now.",
        "كلك يمين على الأيقونة واختر حدّث الحين.",
    ),
    ("The update could not start: {}", "التحديث ما بدأ: {}"),
    ("Check for updates now", "افحص عن تحديث الحين"),
    ("Checking for updates.", "أفحص عن تحديثات."),
    (
        "A new version is downloaded and checked before it is offered, which can take a few minutes.",
        "النسخة الجديدة تتنزّل وتتفحص قبل ما أعرضها عليك، وهذا ممكن ياخذ كم دقيقة.",
    ),
    ("Windolive is up to date ({}).", "عندك آخر نسخة من Windolive ({})."),
    ("Could not check for updates: {}", "ما قدرت أفحص عن تحديثات: {}"),
    (
        "The Microsoft Store updates Windolive. Its updates page just opened.",
        "متجر مايكروسوفت هو اللي يحدّث Windolive. فتحت لك صفحة التحديثات فيه.",
    ),
    (
        "Update checks are off on this PC (WINDOLIVE_NO_UPDATE=1).",
        "فحص التحديثات مطفّى على هالجهاز (WINDOLIVE_NO_UPDATE=1).",
    ),
    (
        "This copy of Windolive cannot check for updates.",
        "هالنسخة من Windolive ما تقدر تفحص عن تحديثات.",
    ),
    (
        "Download new versions from the releases page.",
        "نزّل النسخ الجديدة من صفحة الإصدارات.",
    ),
    (
        "Windolive {} did not start on this PC before, so it is not offered again.",
        "Windolive {} ما اشتغل على هالجهاز قبل، فما راح أعرضه مرة ثانية.",
    ),
    ("Wait for the next version.", "انتظر النسخة اللي بعدها."),
    (
        "The downloaded update to {} changed after it was checked, so it was not installed and will be downloaded again. You are still on {}.",
        "ملف التحديث إلى {} تغيّر بعد ما انفحص، فما ثبّته وراح يتنزّل من جديد. أنت للحين على {}.",
    ),
    (
        "The update to {} did not install (code {}); you are still on {}.",
        "التحديث إلى {} ما تثبّت (رمز {})؛ أنت للحين على {}.",
    ),
    (
        "Windolive {} did not start, so it went back to {} on its own.",
        "Windolive {} ما اشتغل، فرجع لحاله إلى {}.",
    ),
    ("It will not be offered again.", "وما راح ينعرض مرة ثانية."),
    (
        "Windolive {} did not start and going back to {} failed (code {}).",
        "Windolive {} ما اشتغل، والرجوع إلى {} فشل (رمز {}).",
    ),
    ("Reinstall it from the releases page.", "ثبّته من جديد من صفحة الإصدارات."),
    ("Windolive cannot start: {}", "Windolive ما يقدر يشتغل: {}"),
    // The redesigned Settings, control bar, tour and command log.
    ("AI model", "الذكاء الاصطناعي"),
    (
        "Windolive thinks with the AI company you choose.",
        "Windolive يفكر بشركة الذكاء الاصطناعي اللي تختارها.",
    ),
    ("Your key stays on this PC.", "مفتاحك يبقى على جهازك."),
    ("Voice", "الصوت"),
    (
        "How you talk to Windolive, and how it answers.",
        "كيف تكلّم Windolive، وكيف يرد عليك.",
    ),
    ("Control", "التحكم"),
    (
        "What Windolive may do on your PC, and when it asks first.",
        "وش يقدر Windolive يسوي في جهازك، ومتى يستأذنك.",
    ),
    ("General", "عام"),
    (
        "Language, starting with Windows, and help.",
        "اللغة، التشغيل مع ويندوز، والمساعدة.",
    ),
    ("AI company", "شركة الذكاء الاصطناعي"),
    ("Your key", "مفتاحك"),
    ("Model", "النموذج"),
    ("Allow the microphone", "اسمح بالمايك"),
    (
        "Turns on Windows' microphone access for desktop apps.",
        "يفعّل وصول برامج سطح المكتب للمايك في ويندوز.",
    ),
    ("How to talk", "طريقة الكلام"),
    ("Talk shortcut", "اختصار الكلام"),
    ("Windolive's voice", "صوت Windolive"),
    ("Speaking speed", "سرعة الكلام"),
    ("Ask before every Enter or Space", "استأذن قبل كل Enter أو Space"),
    (
        "Not only before sending, deleting or paying.",
        "مو بس قبل الإرسال أو الحذف أو الدفع.",
    ),
    ("Safer, but slower.", "أأمن، بس أبطأ."),
    ("Colored ring around the pointer", "دائرة ملوّنة حول المؤشر"),
    (
        "While Windolive moves the mouse, a ring shows it is Windolive and not you.",
        "لما Windolive يحرك الماوس، تطلع دائرة توضّح إنه هو مو أنت.",
    ),
    (
        "Press Esc twice, or Stop on the bar, to stop everything at once.",
        "اضغط Esc مرتين، أو زر الإيقاف في الشريط، ويوقف كل شي فوراً.",
    ),
    (
        "It waits next to the clock, ready for the shortcut.",
        "يجلس جنب الساعة، جاهز للاختصار.",
    ),
    ("Show the welcome tour", "اعرض الجولة التعريفية"),
    ("See what Windolive did", "شوف وش سوى Windolive"),
    (
        "What Windolive heard and did in this session, in your language.",
        "وش سمع Windolive ووش سوّى في هالجلسة، بلغتك.",
    ),
    ("Kept only until you quit.", "ينحفظ بس لين تقفل البرنامج."),
    ("Language", "اللغة"),
    ("Version", "الإصدار"),
    ("Let Windolive click and type for me", "خلّ Windolive يضغط ويكتب عني"),
    (
        "It asks before risky steps (sending, deleting, paying).",
        "يستأذنك قبل الخطوات الخطيرة (الإرسال، الحذف، الدفع).",
    ),
    (
        "Off: it only shows the steps it would take.",
        "إذا طفيته: يعرض الخطوات بس وما ينفذها.",
    ),
    ("Live conversation", "محادثة مباشرة"),
    ("Push to talk", "اضغط وتكلم"),
    (
        "Live conversation: press the shortcut once and just talk; Windolive answers out loud and you can cut in.",
        "المحادثة المباشرة: اضغط الاختصار مرة وتكلم على طول؛ Windolive يرد بصوت وتقدر تقاطعه.",
    ),
    (
        "Push to talk: hold the shortcut while you speak, or tap it, talk, and tap it again.",
        "اضغط وتكلم: اضغط الاختصار وأنت تتكلم، أو اضغطه مرة، تكلم، واضغطه مرة ثانية.",
    ),
    (
        "The voice Windolive answers with in a live conversation.",
        "الصوت اللي يرد فيه Windolive في المحادثة المباشرة.",
    ),
    (
        "Windolive talks back in a live conversation, which needs a Gemini or OpenAI key (Gemini's is free).",
        "Windolive يرد بصوت في المحادثة المباشرة، وهذي تحتاج مفتاح Gemini أو OpenAI (مفتاح Gemini مجاني).",
    ),
    ("Default voice", "الصوت الافتراضي"),
    ("Slower", "أبطأ"),
    ("Normal", "عادي"),
    ("Faster", "أسرع"),
    ("Kore (firm, clear)", "Kore (ثابت وواضح)"),
    ("Puck (upbeat)", "Puck (حيوي)"),
    ("Charon (calm, informative)", "Charon (هادي ومعلوماتي)"),
    ("Aoede (light, breezy)", "Aoede (خفيف ولطيف)"),
    ("Fenrir (lively)", "Fenrir (نشيط)"),
    ("Leda (young)", "Leda (شبابي)"),
    ("Orus (firm, deep)", "Orus (ثابت وعميق)"),
    ("Zephyr (bright)", "Zephyr (مشرق)"),
    ("Marin (natural)", "Marin (طبيعي)"),
    ("Cedar (warm, deep)", "Cedar (دافي وعميق)"),
    ("Coral (friendly)", "Coral (ودود)"),
    ("Sage (calm)", "Sage (هادي)"),
    ("Verse (expressive)", "Verse (معبّر)"),
    ("Ash (clear)", "Ash (واضح)"),
    ("{} (recommended)", "{} (ننصح فيه)"),
    (
        "Plans the big jobs carefully; Live does the quick ones.",
        "يخطط للمهام الكبيرة بدقة؛ والمحادثة المباشرة تسوي السريعة.",
    ),
    ("Faster, less careful.", "أسرع، بس أقل دقة."),
    (
        "Fastest and cheapest, makes more mistakes.",
        "الأسرع والأرخص، بس يغلط أكثر.",
    ),
    (
        "OpenAI's model for seeing the screen and acting.",
        "نموذج OpenAI لقراءة الشاشة والتنفيذ.",
    ),
    (
        "Sees the screen best, fewest mistakes.",
        "يشوف الشاشة أحسن شي، وأقل أخطاء.",
    ),
    ("Faster and cheaper, guesses more.", "أسرع وأرخص، بس يخمّن أكثر."),
    (
        "Google's fast model, through OpenRouter.",
        "نموذج Google السريع، عن طريق OpenRouter.",
    ),
    ("DeepSeek's fast model.", "نموذج DeepSeek السريع."),
    ("Thinking", "يفكر"),
    ("Working", "يشتغل"),
    ("Waiting for you", "ينتظر ردك"),
    ("Speaking", "يتكلم"),
    ("Done", "تم"),
    ("Heads up", "تنبيه"),
    ("Unmute the microphone", "شغّل المايك"),
    ("Mute the microphone", "اكتم المايك"),
    ("Send what I said", "أرسل اللي قلته"),
    ("Talk", "تكلم"),
    ("Stop now (same as Esc twice)", "وقّف الحين (مثل Esc مرتين)"),
    (
        "It got me wrong (saved on this PC only)",
        "ما فهمني (تنحفظ في جهازك بس)",
    ),
    (
        "Noted, on this PC only. Say it another way, or type it.",
        "سجّلتها عندك في الجهاز بس. قلها بطريقة ثانية، أو اكتبها.",
    ),
    (
        "Copied. Nothing was sent: paste it wherever you like.",
        "انتسخت. ما انرسل شي: الصقها وين ما تبي.",
    ),
    (
        "Requests you marked \"It got me wrong\": {}, on this PC only",
        "طلبات ضغطت عليها \"ما فهمني\": {}، في جهازك بس",
    ),
    (
        "Copy these requests (to paste to support yourself)",
        "انسخ هالطلبات (تلصقها أنت للدعم)",
    ),
    ("Delete these requests from this PC", "امسح هالطلبات من جهازك"),
    // My lessons.
    ("OK", "تمام"),
    ("My memory", "ذاكرتي"),
    ("Copy them", "انسخها"),
    ("Delete them", "احذفها"),
    (
        "Requests you marked \"It got me wrong\": {}",
        "طلبات علّمت عليها \"ما فهمني\": {}",
    ),
    ("On this PC only.", "على جهازك بس."),
    (
        "Copy them to show someone yourself; nothing is sent.",
        "انسخها لو تبي توريها أحد بنفسك، وما ينرسل شي.",
    ),
    (
        "Delete the requests you marked from this PC?",
        "أحذف الطلبات اللي علّمت عليها من جهازك؟",
    ),
    ("Could not delete.", "ما قدرت أحذف."),
    ("Recent problems", "آخر المشاكل"),
    ("A word of mine", "كلمة من عندي"),
    ("A note", "ملاحظة"),
    ("Choose", "اختر"),
    ("Change", "غيّر"),
    ("The technical file", "الملف التقني"),
    ("Everything I did", "كل اللي سويته"),
    ("Problems only", "المشاكل بس"),
    ("Undo the last command", "تراجع عن آخر أمر"),
    ("Nothing done yet.", "ما سويت شي للحين."),
    (
        "Every request shows up here with each step and whether it worked.",
        "كل طلب يطلع هنا مع كل خطوة وهل نجحت أو لا.",
    ),
    ("Try again in a moment.", "جرب بعد شوي."),
    ("Clear the record", "امسح السجل"),
    (
        "Write your word, then =, then what it means.",
        "اكتب كلمتك، ثم =، ثم معناها.",
    ),
    ("Like: work = the Projects folder", "مثال: شغلي = مجلد المشاريع"),
    ("Write something I should know about you.", "اكتب شي لازم أعرفه عنك."),
    ("It runs nothing.", "ما تنفذ أي أمر."),
    ("The program I open for you", "البرنامج اللي أفتحه لك"),
    (
        "Not chosen: I open the one Windows uses.",
        "ما اخترت: أفتح اللي ويندوز يستخدمه.",
    ),
    ("My own words", "كلماتي أنا"),
    ("Notes for the model", "ملاحظات للنموذج"),
    ("No notes yet.", "ما فيه ملاحظات للحين."),
    (
        "Press \"A note\" and write what I should know about you.",
        "اضغط \"ملاحظة\" واكتب اللي لازم أعرفه عنك.",
    ),
    ("What I learned from your answers", "اللي تعلمته من أجوبتك"),
    ("Nothing learned yet.", "ما تعلمت شي للحين."),
    (
        "When you give me the same answer twice where I ask which one, I keep it here and stop asking.",
        "لما تجاوبني نفس الجواب مرتين على «أي واحد؟» أحفظه هنا وما أسألك مرة ثانية.",
    ),
    ("People and their email", "الأشخاص وإيميلاتهم"),
    ("Nobody yet.", "ما فيه أحد للحين."),
    (
        "Write me a person's name and email address.",
        "اكتب لي مثلاً: ايميل سامي هو، وبعدها العنوان.",
    ),
    (
        "I never keep an address I only heard.",
        "ما أحفظ عنوان سمعته وما شفته مكتوب.",
    ),
    ("No words yet.", "ما فيه كلمات للحين."),
    (
        "Press \"A word of mine\", or say: when I say work I mean the Projects folder.",
        "اضغط \"كلمة من عندي\"، أو قل: لما أقول شغلي أقصد مجلد المشاريع.",
    ),
    ("(no words)", "(بدون كلام)"),
    ("What you told me about yourself.", "اللي قلته لي عن نفسك."),
    (
        "Your word wins over mine, and I use it at once.",
        "كلمتك تغلب كلمتي، وأستخدمها على طول.",
    ),
    ("What you asked that did not work, and why.", "اللي طلبته وما تم، وليش."),
    (
        "Kept on this PC only; nothing is sent.",
        "محفوظ على جهازك بس، وما ينرسل شي.",
    ),
    ("Delete \"{}\" from My memory?", "أحذف \"{}\" من ذاكرتي؟"),
    ("Copied.", "انتسخ."),
    ("Paste it wherever you like.", "الصقه وين ما تبي."),
    ("Could not copy.", "ما قدرت أنسخ."),
    ("Clear the record of what I did?", "أمسح سجل اللي سويته؟"),
    (
        "The problems on this page go with it.",
        "المشاكل اللي في هالصفحة تروح معه.",
    ),
    ("Cleared", "انمسح"),
    (
        "Write the word, then =, then what it means.",
        "اكتب الكلمة، ثم =، ثم معناها.",
    ),
    ("This word already has a meaning.", "هالكلمة لها معنى من قبل."),
    ("Change that one instead.", "غيّر ذاك بدالها."),
    ("This entry is not there any more.", "هذي ما عادت موجودة."),
    ("My memory is full.", "ذاكرتي امتلت."),
    ("Delete something first.", "احذف شي أول."),
    (
        "This word is a command of its own (like stop).",
        "هالكلمة أمر لحالها (مثل وقف).",
    ),
    ("Pick another word.", "اختر كلمة ثانية."),
    ("Write the word and what it means.", "اكتب الكلمة ومعناها."),
    ("That could not be saved.", "ما قدرت أحفظها."),
    ("Nothing was changed.", "ما تغيّر شي."),
    ("More", "المزيد"),
    ("Settings…", "الإعدادات…"),
    ("Language and starting with Windows.", "اللغة والتشغيل مع ويندوز."),
    (
        "What I remember, what I did, what went wrong, updates and help.",
        "وش أتذكر، ووش سويت، ووش ما تم، والتحديثات والمساعدة.",
    ),
    (
        "Your own words and the programs you prefer.",
        "كلماتك أنت والبرامج اللي تفضلها.",
    ),
    ("Your word wins over mine.", "كلمتك تغلب كلمتي."),
    ("The last 5 runs, on this PC only.", "آخر 5 تشغيلات، على جهازك بس."),
    ("No problems in the last {} runs.", "ما فيه مشاكل في آخر {} تشغيلات."),
    (
        "A request that fails shows up here: what you asked, what failed, and why.",
        "لو طلب ما تم تلقاه هنا: وش طلبت، ووش اللي ما تم، وليش.",
    ),
    ("My lessons", "دروسي"),
    ("My lessons…", "دروسي…"),
    (
        "Only what you taught me. Ask for a lesson by its name and I do it.",
        "بس اللي علمتني إياه. اطلب الدرس باسمه وأسويه.",
    ),
    (
        "Change a step, move it or delete it. Nothing changes until you save.",
        "عدّل الخطوة أو حرّكها أو احذفها. ما يتغير شي لين تحفظ.",
    ),
    (
        "Nothing yet. Press \"Teach a new lesson\", give it a name, and do the job once in front of me.",
        "ما فيه دروس للحين. اضغط \"علّمني درس جديد\"، وسمّه، وسوّ المهمة قدامي مرة وحدة.",
    ),
    ("Teach a new lesson", "علّمني درس جديد"),
    ("Run", "شغّل"),
    ("Edit", "عدّل"),
    ("Rename", "غيّر الاسم"),
    ("Delete", "احذف"),
    ("Move up", "ارفعها"),
    ("Move down", "نزّلها"),
    ("Change this step", "عدّل هالخطوة"),
    ("Delete this step", "احذف هالخطوة"),
    ("Save the changes", "احفظ التعديل"),
    ("Show it to me again", "علّمني إياه من جديد"),
    ("Back without saving", "رجوع بدون حفظ"),
    ("Saving…", "أحفظ…"),
    ("Write something first, or press Cancel.", "اكتب شي أول، أو اضغط إلغاء."),
    (
        "Delete the lesson \"{}\"? This cannot be undone.",
        "أحذف درس \"{}\"؟ ما يرجع بعد الحذف.",
    ),
    ("Leave without saving what you changed?", "تطلع بدون ما تحفظ تعديلك؟"),
    (
        "Another lesson has this name. Choose a different one.",
        "فيه درس ثاني بنفس الاسم. اختر اسم غيره.",
    ),
    ("This lesson is not there any more.", "هالدرس ما عاد موجود."),
    ("The phrase and what it means are the same.", "الجملة ومعناها نفس الشي."),
    ("It was not saved. Nothing was changed.", "ما انحفظ. ما تغيّر شي."),
    ("Deleted.", "انحذفت."),
    ("Go", "نفّذ"),
    ("Type a request", "اكتب طلب"),
    ("End the conversation", "أنهِ المحادثة"),
    ("Stop the task and hide the bar", "وقّف المهمة وأخفِ الشريط"),
    ("Answers", "الردود"),
    (
        "How Windolive answers you: its voice and speed, or silently in writing.",
        "كيف يرد عليك Windolive: صوته وسرعته، أو بصمت كتابة.",
    ),
    ("How you talk to Windolive.", "كيف تكلّم Windolive."),
    ("Count me anonymously", "احسبني بدون ما تعرفني"),
    (
        "Once a day, download a tiny file from GitHub named after this version, so the project can count versions.",
        "مرة في اليوم ينزّل ملف صغير من GitHub اسمه رقم النسخة، عشان نعرف عدد كل نسخة.",
    ),
    (
        "Nothing about you or this PC is sent.",
        "ما ينرسل أي شي عنك أو عن جهازك.",
    ),
    ("Work silently", "اشتغل بصمت"),
    (
        "Windolive does the work without talking and writes its answers on the bar.",
        "Windolive ينفذ الشغل بدون ما يتكلم ويكتب ردوده في الشريط.",
    ),
    (
        "The speaker button on the bar switches this too.",
        "وزر السماعة في الشريط يبدّلها بعد.",
    ),
    (
        "Working silently: answers appear here as text.",
        "أشتغل بصمت: الردود تطلع هنا كتابة.",
    ),
    ("Answering out loud again.", "رجعت أرد بالصوت."),
    ("Answer out loud again", "رجّع الرد بالصوت"),
    ("Work silently (answers as text only)", "اشتغل بصمت (الرد كتابة بس)"),
    ("Hide the bar", "أخفِ الشريط"),
    ("What Windolive did…", "وش سوى Windolive…"),
    ("Welcome tour", "الجولة التعريفية"),
    (
        "Microphone muted. Windolive does not hear you until you unmute it.",
        "المايك مكتوم. Windolive ما يسمعك لين تشغّله.",
    ),
    ("Microphone on. Talk to me.", "المايك شغّال. كلمني."),
    ("Cancelled: nothing was sent.", "انلغى: ما انرسل شي."),
    ("Stopping now…", "يوقف الحين…"),
    ("Windolive: what it did", "Windolive: وش سوى"),
    ("Copy", "نسخ"),
    ("Clear", "مسح"),
    ("Close", "إغلاق"),
    ("Welcome to Windolive", "هلا فيك في Windolive"),
    (
        "Your assistant that sees the screen and does the work for you.",
        "مساعدك اللي يشوف الشاشة ويسوي الشغل عنك.",
    ),
    (
        "It lives next to the clock: if you do not see its icon, click the ^ arrow there.",
        "مكانه جنب الساعة: إذا ما شفت أيقونته، اضغط السهم ^ هناك.",
    ),
    ("Just ask", "بس اطلب"),
    (
        "Click the Windolive icon next to the clock and type what you want done.",
        "اضغط أيقونة Windolive جنب الساعة واكتب وش تبي يسوي.",
    ),
    ("Just talk", "بس تكلم"),
    ("Press {hotkey} once and talk.", "اضغط {hotkey} مرة وتكلم."),
    (
        "Windolive answers out loud and works on the PC while you watch.",
        "Windolive يرد بصوت ويشتغل على الجهاز وأنت تشوف.",
    ),
    ("You can also click the icon and type.", "وتقدر بعد تضغط الأيقونة وتكتب."),
    ("The control bar", "شريط التحكم"),
    (
        "It appears when you talk, and you can drag it anywhere.",
        "يطلع لما تتكلم، وتقدر تسحبه لأي مكان.",
    ),
    (
        "Its color says what Windolive is doing.",
        "لونه يقول لك وش يسوي Windolive.",
    ),
    (
        "Its buttons mute the microphone, stop, switch to typing and end.",
        "أزراره: كتم المايك، الإيقاف، التحويل للكتابة، والإنهاء.",
    ),
    ("You stay in charge", "التحكم بيدك"),
    (
        "Windolive asks before anything risky: sending, deleting or paying.",
        "Windolive يستأذنك قبل أي شي خطير: الإرسال أو الحذف أو الدفع.",
    ),
    (
        "Press Esc twice, or Stop on the bar, and it stops at once.",
        "اضغط Esc مرتين، أو زر الإيقاف في الشريط، ويوقف فوراً.",
    ),
    ("One last step", "آخر خطوة"),
    (
        "Pick your AI company in Settings and paste its key.",
        "اختر شركة الذكاء الاصطناعي من الإعدادات والصق مفتاحها.",
    ),
    ("Google Gemini's key is free.", "مفتاح Google Gemini مجاني."),
    ("You're all set", "كل شي جاهز"),
    ("Everything is ready.", "كل شي جاهز."),
    (
        "You can change any choice later in Settings.",
        "تقدر تغيّر أي خيار بعدين من الإعدادات.",
    ),
    ("Back", "رجوع"),
    ("Next", "التالي"),
    ("Skip", "تخطي"),
    ("Open Settings", "افتح الإعدادات"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_texts_sentences_and_placeholders() {
        assert_eq!(to_arabic("Fault log (for support)"), "سجل الأعطال (للدعم)");
        assert_eq!(to_arabic("Update now to 0.9.3"), "حدّث الحين إلى 0.9.3");
        assert_eq!(
            to_arabic("Saved. Press Ctrl+Space, talk, then press it again. Voice runs on this PC."),
            "تم الحفظ. اضغط Ctrl+Space، تكلم، وبعدين اضغطه مرة ثانية. الصوت يشتغل على جهازك."
        );
        assert_eq!(
            to_arabic("Windolive wants to: send the mail\n\nAllow this step?"),
            "Windolive يبي: send the mail\n\nتسمح بهالخطوة؟"
        );
        // Unknown sentences stay as they are.
        assert_eq!(
            to_arabic("Brand new words. Voice is ready."),
            "Brand new words. الصوت جاهز."
        );
    }

    #[test]
    fn update_messages_in_arabic() {
        // Every message the update thread and the updater can show.
        let cases = [
            ("Check for updates now", "افحص عن تحديث الحين"),
            (
                "Windolive 1.0.0 is ready. Right-click the icon and choose Update now.",
                "Windolive 1.0.0 جاهز. كلك يمين على الأيقونة واختر حدّث الحين.",
            ),
            (
                "Windolive is up to date (0.9.3).",
                "عندك آخر نسخة من Windolive (0.9.3).",
            ),
            (
                "Could not check for updates: GitHub did not answer within 10 seconds.",
                "ما قدرت أفحص عن تحديثات: GitHub did not answer within 10 seconds.",
            ),
            (
                "Windolive 1.0.0 did not start, so it went back to 0.9.3 on its own. It will not be offered again.",
                "Windolive 1.0.0 ما اشتغل، فرجع لحاله إلى 0.9.3. وما راح ينعرض مرة ثانية.",
            ),
            (
                "The update to 1.0.0 did not install (code 1603); you are still on 0.9.3.",
                "التحديث إلى 1.0.0 ما تثبّت (رمز 1603)؛ أنت للحين على 0.9.3.",
            ),
            (
                "Windolive 1.0.0 did not start and going back to 0.9.3 failed (code -2). Reinstall it from the releases page.",
                "Windolive 1.0.0 ما اشتغل، والرجوع إلى 0.9.3 فشل (رمز -2). ثبّته من جديد من صفحة الإصدارات.",
            ),
            (
                "The downloaded update to 1.0.0 changed after it was checked, so it was not installed and will be downloaded again. You are still on 0.9.3.",
                "ملف التحديث إلى 1.0.0 تغيّر بعد ما انفحص، فما ثبّته وراح يتنزّل من جديد. أنت للحين على 0.9.3.",
            ),
            ("Updated to Windolive 1.0.0.", "تحدّث إلى Windolive 1.0.0."),
        ];
        for (en, ar) in cases {
            assert_eq!(to_arabic(en), ar, "{en}");
        }
    }

    #[test]
    fn every_entry_placeholder_count_matches() {
        for (en, ar) in TABLE {
            assert_eq!(en.matches("{}").count(), ar.matches("{}").count(), "{en}");
        }
    }

    #[test]
    fn the_count_consent_is_in_arabic_whole() {
        let en = crate::app::COUNT_CHECK;
        let ar = to_arabic(en);
        assert!(lookup(en).is_some(), "a whole entry, not pieces: {en}");
        assert!(!ar.contains("named after"), "{ar}");
        assert!(ar.contains("رقم النسخة"), "says what is sent: {ar}");
    }

    #[test]
    fn language_choice() {
        assert!(wants_arabic(None, true));
        assert!(wants_arabic(Some("auto"), true));
        assert!(!wants_arabic(Some("en"), true));
        assert!(wants_arabic(Some("ar"), false));
    }

    /// The sentences of `en` that have no Arabic.
    fn missing(en: &str) -> Vec<String> {
        if lookup(en.trim()).is_some() {
            return Vec::new();
        }
        sentences(en)
            .into_iter()
            .map(|(p, _)| p.trim())
            .filter(|p| !p.is_empty() && lookup(p).is_none())
            .map(str::to_string)
            .collect()
    }

    /// The string literals of Rust source, outside comments and tests.
    fn literals(src: &str) -> Vec<String> {
        let src = src.split("#[cfg(test)]").next().unwrap_or(src);
        let b: Vec<char> = src.chars().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == '/' && b.get(i + 1) == Some(&'/') {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            } else if b[i] == '\'' {
                // A char literal ('x', '\n', '\u{E720}') or a lifetime.
                let end = (i + 1..b.len().min(i + 12)).find(|&j| b[j] == '\'' && b[j - 1] != '\\');
                i = match end {
                    Some(j) if b[i + 1] != '\'' && (j == i + 2 || b[i + 1] == '\\') => j + 1,
                    _ => i + 1,
                };
            } else if b[i] == '"' {
                let mut s = String::new();
                i += 1;
                while i < b.len() && b[i] != '"' {
                    if b[i] == '\\' {
                        match b[i + 1] {
                            // A line continuation (CRLF in a Windows checkout).
                            '\n' | '\r' => {
                                i += 1;
                                while b[i].is_whitespace() {
                                    i += 1;
                                }
                                continue;
                            }
                            'n' => s.push('\n'),
                            c => s.push(c),
                        }
                        i += 2;
                    } else {
                        s.push(b[i]);
                        i += 1;
                    }
                }
                out.push(s);
                i += 1;
            } else {
                i += 1;
            }
        }
        out
    }

    #[test]
    fn the_new_windows_are_all_arabic() {
        // Not words a person reads: class names, fonts, log lines.
        let skip = |t: &str| {
            !t.chars().any(|c| c.is_ascii_lowercase())
                // A command's word ("delete"), never shown.
                || t.chars().all(|c| c.is_ascii_lowercase())
                || t.starts_with("Windolive") && !t.contains(' ')
                || t.contains(": {")
                || t.starts_with('{') && t.ends_with('}')
                || t.contains(": cannot")
                || ["Segoe UI", "ComboBox", "system", "Type"].contains(&t)
        };
        let mut texts: Vec<String> = Vec::new();
        for src in [
            include_str!("win/settings.rs"),
            include_str!("win/tour.rs"),
            include_str!("win/cmdlog.rs"),
            include_str!("win/lessons.rs"),
        ] {
            texts.extend(literals(src).into_iter().filter(|t| !skip(t)));
        }
        let state = |live, muted, busy, recording| crate::bar::State {
            live,
            muted,
            busy,
            recording,
            silent: busy,
            asked: true,
            teaching: false,
            paused: false,
            steps: false,
            running: busy && !live,
        };
        for s in [
            state(false, false, false, false),
            state(true, false, false, false),
            state(true, true, true, false),
            state(false, false, true, false),
            state(false, false, false, true),
        ] {
            for b in crate::bar::BUTTONS {
                let teach = crate::bar::State { teaching: true, ..s };
                texts.push(b.tip(&teach).into());
                texts.push(b.tip(&crate::bar::State { paused: true, ..teach }).into());
                texts.push(b.tip(&s).into());
            }
        }
        use crate::bar::Phase;
        for p in [
            Phase::Listening,
            Phase::Thinking,
            Phase::Acting,
            Phase::Speaking,
            Phase::Teaching,
            Phase::Paused,
            Phase::Done,
            Phase::Problem,
        ] {
            texts.push(p.word().into());
        }
        use crate::app;
        texts.extend(app::REFUSALS.iter().map(|(_, t)| t.to_string()));
        texts.extend(
            [
                "This is what I learned for \"x\":",
                "Save it?",
                "Next time, ask for it by name.",
                "Learned: \"x\". Ask for it by name and I will do it.",
                "It was not saved, so I did not learn it. Try again.",
                "That was a long job, so nothing was saved. Teach it to me in smaller parts.",
                "Watching only: do the job now.",
                "Finished? Press Esc twice.",
                "I see nothing until you go on.",
            ]
            .map(String::from),
        );
        for p in app::PROVIDERS {
            for (spec, label) in p.models {
                texts.push(app::model_note(spec).into());
                if label.contains("(recommended)") {
                    texts.push((*label).into());
                }
            }
        }
        for (_, label) in app::GEMINI_VOICES.iter().chain(&app::OPENAI_VOICES) {
            texts.push((*label).into());
        }
        for (_, label) in app::SPEEDS.iter().chain(&app::TALK_CHOICES) {
            texts.push((*label).into());
        }
        texts.extend(app::key_status_texts());
        for t in [
            app::TALK_NOTE,
            app::VOICE_NOTE,
            app::NO_VOICE_CHOICE,
            app::DRIVE_TITLE,
            app::DRIVE_NOTE,
            // win::app's new lines.
            "Version",
            "What Windolive did…",
            "Welcome tour",
            "Default voice",
            "Microphone muted. Windolive does not hear you until you unmute it.",
            "Microphone on. Talk to me.",
            "Cancelled: nothing was sent.",
            "Stopping now…",
            "Ending the conversation…",
            "Requests you marked \"It got me wrong\": 3, on this PC only",
            "Copy these requests (to paste to support yourself)",
            "Delete these requests from this PC",
            "My lessons…",
            "Settings…",
            "Another lesson has this name. Choose a different one.",
            "This lesson is not there any more.",
            "The phrase and what it means are the same.",
            "It was not saved. Nothing was changed.",
            "Conversation ended",
            "Connecting the live conversation…",
            "I can hear you, go ahead. Still connecting…",
        ] {
            texts.push(t.into());
        }
        let gaps: Vec<String> = texts.iter().flat_map(|t| missing(t)).collect();
        assert!(gaps.is_empty(), "no Arabic for:\n{}", gaps.join("\n"));
    }

    #[test]
    fn english_is_untouched_when_off() {
        set_arabic(false);
        assert_eq!(tr("Fault log (for support)"), "Fault log (for support)");
    }
}
