//! The Windows app (`windolive-app.exe`): an icon next to the clock, hold
//! Ctrl+Space and speak, a small bar at the top of the screen says what it
//! heard and what it does. No console window.
//!
//! This module holds every decision the app makes, tested on any OS. The
//! window, tray icon, hotkey, microphone and dialogs are in `win::app`.

use std::path::{Path, PathBuf};

use windolive_client_core::protocol::{DEFAULT_BRAIN_URL, Mode};
use windolive_client_core::runner::Args;

/// The talk shortcuts the person can pick (Settings). Held while they
/// speak; the first free one is used when the chosen one is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub label: &'static str,
    pub ctrl: bool,
    pub alt: bool,
    /// The Windows virtual-key code of the key held with the modifiers.
    pub vk: u16,
}

pub const HOTKEYS: [Hotkey; 3] = [
    Hotkey {
        label: "Ctrl+Space",
        ctrl: true,
        alt: false,
        vk: 0x20,
    },
    Hotkey {
        label: "Ctrl+Alt+Space",
        ctrl: true,
        alt: true,
        vk: 0x20,
    },
    Hotkey {
        label: "F9",
        ctrl: false,
        alt: false,
        vk: 0x78,
    },
];

/// The shortcuts to try, the person's choice first.
pub fn hotkey_order(chosen: Option<&str>) -> Vec<Hotkey> {
    let mut order: Vec<Hotkey> = HOTKEYS.iter().copied().filter(|h| Some(h.label) == chosen).collect();
    order.extend(HOTKEYS.iter().copied().filter(|h| Some(h.label) != chosen));
    order
}
/// How long one task may run.
pub const TASK_SECONDS: u64 = 180;
/// The brain takes PCM16 mono at this rate (`x-media` in the protocol).
pub const SAMPLE_RATE: u32 = 24_000;
/// A shorter press is a slip of the finger, not speech: nothing is sent.
pub const MIN_SPEECH_MS: u64 = 350;
/// The brain transcribes at most 120 s; the app stops listening before.
pub const MAX_SPEECH_MS: u64 = 110_000;
/// The overlay line is cut to this many characters.
pub const OVERLAY_CHARS: usize = 96;

/// The environment variable the brain reads its speech-to-text from.
pub const STT_ENV: &str = "WINDOLIVE_STT";

/// A company whose key the person can paste in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    pub name: &'static str,
    /// The variable the brain reads the key from.
    pub env: &'static str,
    /// The key also turns on push to talk (the company has speech-to-text).
    pub voice: bool,
    /// Where the person makes a key.
    pub url: &'static str,
    /// The planner models offered in Settings (spec, label), the
    /// recommended one first.
    pub models: &'static [(&'static str, &'static str)],
}

pub const PROVIDERS: [Provider; 5] = [
    Provider {
        name: "Google Gemini",
        env: "GEMINI_API_KEY",
        voice: true,
        url: "https://aistudio.google.com/apikey",
        models: &[
            ("gemini:gemini-4-carbon", "Gemini 4 Carbon (recommended)"),
            ("gemini:gemini-3.8-flash", "Gemini 3.8 Flash"),
            ("gemini:gemini-3.5-flash-lite", "Gemini 3.5 Flash-Lite"),
        ],
    },
    Provider {
        name: "OpenAI",
        env: "OPENAI_API_KEY",
        voice: true,
        url: "https://platform.openai.com/api-keys",
        models: &[("openai:gpt-6-luna", "GPT-6 Luna (recommended)")],
    },
    Provider {
        name: "OpenRouter",
        env: "OPENROUTER_API_KEY",
        voice: false,
        url: "https://openrouter.ai/keys",
        models: &[
            (
                "openrouter:anthropic/claude-sonnet-5.5",
                "Claude Sonnet 5.5 (recommended)",
            ),
            ("openrouter:anthropic/claude-haiku-5.5", "Claude Haiku 5.5"),
            ("openrouter:google/gemini-3.8-flash", "Gemini 3.8 Flash"),
        ],
    },
    Provider {
        name: "Anthropic (Claude)",
        env: "ANTHROPIC_API_KEY",
        voice: false,
        url: "https://console.anthropic.com/settings/keys",
        models: &[
            ("anthropic:claude-sonnet-5-5", "Claude Sonnet 5.5 (recommended)"),
            ("anthropic:claude-haiku-5-5", "Claude Haiku 5.5"),
        ],
    },
    Provider {
        name: "DeepSeek",
        env: "DEEPSEEK_API_KEY",
        voice: true,
        url: "https://platform.deepseek.com/api_keys",
        models: &[("deepseek:deepseek-flash", "DeepSeek Flash (recommended)")],
    },
];

/// Settings' line under the model box: what the chosen model is good at.
/// The box itself holds only the model's name, so it is never cut off.
pub fn model_note(spec: &str) -> &'static str {
    match spec {
        "gemini:gemini-4-carbon" => "Plans the big jobs carefully; Live does the quick ones.",
        "gemini:gemini-3.8-flash" => "Faster, less careful.",
        "gemini:gemini-3.5-flash-lite" => "Fastest and cheapest, makes more mistakes.",
        "openai:gpt-6-luna" => "OpenAI's model for seeing the screen and acting.",
        "openrouter:anthropic/claude-sonnet-5.5" | "anthropic:claude-sonnet-5-5" => {
            "Sees the screen best, fewest mistakes."
        }
        "openrouter:anthropic/claude-haiku-5.5" | "anthropic:claude-haiku-5-5" => "Faster and cheaper, guesses more.",
        "openrouter:google/gemini-3.8-flash" => "Google's fast model, through OpenRouter.",
        "deepseek:deepseek-flash" => "DeepSeek's fast model.",
        _ => "",
    }
}

/// The voices Windolive can answer in, for the live model a key allows
/// (`live_provider`): (saved value, label). Empty: no live model.
pub fn voices(env: &dyn Fn(&str) -> Option<String>) -> &'static [(&'static str, &'static str)] {
    match live_provider(env) {
        Some(None) => &GEMINI_VOICES,
        Some(Some(_)) => &OPENAI_VOICES,
        None => &[],
    }
}

/// Gemini Live's prebuilt voices (the first entry: the model's own default).
pub const GEMINI_VOICES: [(&str, &str); 9] = [
    ("", "Default voice"),
    ("Kore", "Kore (firm, clear)"),
    ("Puck", "Puck (upbeat)"),
    ("Charon", "Charon (calm, informative)"),
    ("Aoede", "Aoede (light, breezy)"),
    ("Fenrir", "Fenrir (lively)"),
    ("Leda", "Leda (young)"),
    ("Orus", "Orus (firm, deep)"),
    ("Zephyr", "Zephyr (bright)"),
];

/// OpenAI Realtime's voices.
pub const OPENAI_VOICES: [(&str, &str); 7] = [
    ("", "Default voice"),
    ("marin", "Marin (natural)"),
    ("cedar", "Cedar (warm, deep)"),
    ("coral", "Coral (friendly)"),
    ("sage", "Sage (calm)"),
    ("verse", "Verse (expressive)"),
    ("ash", "Ash (clear)"),
];

/// How fast Windolive talks: (saved value, label).
pub const SPEEDS: [(&str, &str); 3] = [("slow", "Slower"), ("normal", "Normal"), ("fast", "Faster")];

/// The brain's settings for Windolive's voice: the voice chosen in Settings
/// when it belongs to the live model the keys allow, and the speaking speed.
pub fn live_style(settings: &Settings, env: &dyn Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(v) = settings.voice.as_deref().filter(|v| !v.is_empty())
        && voices(env).iter().any(|(id, _)| *id == v)
    {
        out.push(("WINDOLIVE_LIVE_VOICE".to_string(), v.to_string()));
    }
    if let Some(s) = settings.speed.as_deref().filter(|s| *s != "normal")
        && SPEEDS.iter().any(|(id, _)| *id == s)
    {
        out.push(("WINDOLIVE_LIVE_SPEED".to_string(), s.to_string()));
    }
    out
}

/// The models tried after `spec` when it is gone, rate-limited or busy: the
/// other models of its company, strongest first (`WINDOLIVE_PROVIDER_FALLBACKS`).
pub fn planner_fallbacks(spec: &str) -> Option<String> {
    let p = PROVIDERS.iter().find(|p| p.models.iter().any(|(m, _)| *m == spec))?;
    // Through OpenRouter the screen goes to the model's company
    // ("anthropic/..."): a backup never changes who receives it.
    let company = |m: &str| m.split_once('/').map(|(c, _)| c.to_string());
    let rest: Vec<&str> = p
        .models
        .iter()
        .map(|(m, _)| *m)
        .filter(|m| *m != spec && company(m) == company(spec))
        .collect();
    (!rest.is_empty()).then(|| rest.join(","))
}

/// A planner Google closed to new users; saved settings move off it.
const RETIRED_ARGON: &str = "gemini:gemini-4-argon";

/// The planner the bundled brain uses (`WINDOLIVE_PROVIDER`): the model
/// chosen in Settings while its company has a key, else the recommended
/// model of the first company with a key. None: leave it to the brain (no
/// key at all, or the person named one with setx and chose none here).
pub fn planner(chosen: Option<&str>, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let has = |p: &Provider| env(p.env).is_some_and(|v| !v.trim().is_empty());
    if let Some(spec) = chosen
        && let Some(p) = PROVIDERS.iter().find(|p| p.models.iter().any(|(m, _)| *m == spec))
        && has(p)
    {
        return Some(spec.to_string());
    }
    if env("WINDOLIVE_PROVIDER").is_some_and(|v| !v.trim().is_empty()) {
        return None;
    }
    // The order the brain prefers when it picks (first_model.py).
    [
        "OPENAI_API_KEY",
        "OPENROUTER_API_KEY",
        "ANTHROPIC_API_KEY",
        "GEMINI_API_KEY",
        "DEEPSEEK_API_KEY",
    ]
    .iter()
    .filter_map(|e| PROVIDERS.iter().find(|p| p.env == *e))
    .find(|p| has(p))
    .map(|p| p.models[0].0.to_string())
}

/// The keys pasted in Settings, by variable name. Kept on disk encrypted
/// for this Windows user (`win::app`), never in the log or app.json.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Keys(pub std::collections::BTreeMap<String, String>);

impl Keys {
    pub fn from_json(bytes: &[u8]) -> Keys {
        serde_json::from_slice(bytes).unwrap_or_default()
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("keys serialize")
    }

    pub fn get(&self, env: &str) -> Option<&str> {
        self.0.get(env).map(String::as_str).filter(|v| !v.is_empty())
    }

    /// Keep `pasted` for `env`. Returns false when nothing usable was pasted.
    pub fn set(&mut self, env: &str, pasted: &str) -> bool {
        match clean_key(pasted, env) {
            Some(key) => {
                self.0.insert(env.to_string(), key);
                true
            }
            None => false,
        }
    }

    pub fn remove(&mut self, env: &str) {
        self.0.remove(env);
    }

    /// The pairs the bundled brain gets in its environment.
    pub fn env_pairs(&self) -> Vec<(String, String)> {
        self.0
            .iter()
            .filter(|(k, v)| !v.is_empty() && PROVIDERS.iter().any(|p| p.env == k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

/// A pasted key as the provider wants it. People paste more than the key:
/// quotes, spaces, a line break, or the whole `setx NAME "key"` line from the
/// README. None when what is left cannot be a key.
pub fn clean_key(pasted: &str, env: &str) -> Option<String> {
    let mut k = pasted.trim();
    for prefix in ["setx ", "set ", "$env:"] {
        if let Some(head) = k.get(..prefix.len())
            && head.eq_ignore_ascii_case(prefix)
        {
            k = k[prefix.len()..].trim_start();
        }
    }
    if let Some(rest) = k.strip_prefix(env) {
        k = rest.trim_start().trim_start_matches('=').trim_start();
    }
    let k = k.trim().trim_matches(|c| c == '"' || c == '\'' || c == '`').trim();
    let ok = k.len() >= 16 && k.chars().all(|c| c.is_ascii_graphic()) && !k.contains(['"', '\'']);
    ok.then(|| k.to_string())
}

/// The environment the app goes by: a key pasted in Settings, else the
/// variable (setx) of the same name.
pub fn merged<'a>(keys: &'a Keys, env: &'a dyn Fn(&str) -> Option<String>) -> impl Fn(&str) -> Option<String> + 'a {
    move |name| keys.get(name).map(str::to_string).or_else(|| env(name))
}

/// Whether the text reads right to left (its first letter is Arabic or
/// Hebrew): the bar then aligns and orders it that way.
pub fn right_to_left(text: &str) -> bool {
    text.chars()
        .find(|c| c.is_alphabetic())
        .is_some_and(|c| matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF))
}

/// `s` with a line break where the next word would pass `width`, between
/// words only. The space before a break stays, so breaking it again for
/// another width starts from the same words.
pub fn break_lines(s: &str, width: i32, width_of: impl Fn(&str) -> i32) -> String {
    let mut lines: Vec<String> = Vec::new();
    for word in s.split_whitespace() {
        let fits = lines
            .last()
            .map(|line| format!("{line} {word}"))
            .filter(|line| width_of(line) <= width);
        match (fits, lines.last_mut()) {
            (Some(line), Some(last)) => *last = line,
            _ => lines.push(word.to_string()),
        }
    }
    lines.join(" \r\n")
}

/// Whether `text` is drawn right to left: Arabic first, or any Arabic in it
/// while the app speaks Arabic ("Windolive هلا فيك" is an Arabic line).
pub fn reads_right_to_left(text: &str, arabic_ui: bool) -> bool {
    right_to_left(text)
        || arabic_ui
            && text
                .chars()
                .any(|c| matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF))
}

/// The first window's text: where the app lives and how to use it.
pub fn welcome(hotkey: &str, live: bool) -> String {
    let talk = if hotkey.is_empty() {
        "Click the Windolive icon and type what you want done.".to_string()
    } else if live {
        format!(
            "Press {hotkey} once and just talk: Windolive answers out loud and works on the PC while you watch. \
Press {hotkey} again to end. Or click the icon and type."
        )
    } else {
        format!("Hold {hotkey}, say what you want done, then let go. Or click the icon and type it.")
    };
    format!(
        "Windolive runs next to the clock (no window). If you do not see its icon, click the ^ arrow \
there. {talk} Press Esc twice to stop a task at any time."
    )
}

/// Settings' line under the key box for `provider`.
pub fn key_status(provider: &Provider, keys: &Keys, env: &dyn Fn(&str) -> Option<String>) -> String {
    let set = |name: &str| env(name).is_some_and(|v| !v.trim().is_empty());
    let have = if keys.get(provider.env).is_some() {
        KEY_HAVE[0]
    } else if set(provider.env) {
        KEY_HAVE[1]
    } else {
        KEY_HAVE[2]
    };
    let all = merged(keys, env);
    let voice = if voice_ready(&all) {
        KEY_VOICE[0]
    } else if provider.voice {
        KEY_VOICE[1]
    } else {
        KEY_VOICE[2]
    };
    format!("{have} {voice}")
}

const KEY_HAVE: [&str; 3] = [
    "A key is saved. Paste a new one to replace it.",
    "Using the key from your Windows environment (setx). Paste one here to replace it.",
    "No key yet. Click Get a key, copy it, and paste it above.",
];
const KEY_VOICE: [&str; 3] = [
    "Voice is ready.",
    "This key also turns on voice.",
    "This key is all you need: voice runs on this PC. (A free Gemini key adds live two-way conversation.)",
];

/// Every line [`key_status`] can say (Settings keeps room for the longest).
pub fn key_status_texts() -> Vec<String> {
    KEY_HAVE
        .iter()
        .flat_map(|h| KEY_VOICE.iter().map(move |v| format!("{h} {v}")))
        .collect()
}

/// A warning when `key` clearly belongs to another company than
/// `provider` (the person picks the company; this only points out a slip).
pub fn key_mismatch(provider: &Provider, key: &str) -> Option<String> {
    let key = key.trim();
    let owner = if key.starts_with("AIza") {
        "GEMINI_API_KEY"
    } else if key.starts_with("sk-ant-") {
        "ANTHROPIC_API_KEY"
    } else if key.starts_with("sk-or-") {
        "OPENROUTER_API_KEY"
    } else {
        return None;
    };
    (owner != provider.env).then(|| {
        format!(
            "This key does not look like a {} key. Check that you picked the right company.",
            provider.name
        )
    })
}

/// What the person asked for: typed in the app's box, or spoken.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Text(String),
    /// PCM16 little endian, mono, [`SAMPLE_RATE`].
    Speech(Vec<u8>),
}

/// The run for one request. `drive`: real mouse and keyboard (the person
/// allowed it once); otherwise the steps are shown, not done.
pub fn args(brain: &str, request: Request, drive: bool) -> Args {
    let (text, speech) = match request {
        Request::Text(t) => (Some(t), None),
        Request::Speech(pcm) => (None, Some(pcm)),
    };
    Args {
        brain: brain.to_string(),
        text,
        mode: if drive { Mode::Drive } else { Mode::DryRun },
        private: None,
        fake: false,
        seconds: TASK_SECONDS,
        yes: false,
        speech,
        drive_consent: drive,
    }
}

/// The brain URL the app uses (the bundled brain moves to the next free port
/// when another program holds this one).
pub fn brain_url() -> &'static str {
    DEFAULT_BRAIN_URL
}

/// Speech-to-text for push to talk, when the person did not name one.
///
/// The bundled brain sends nothing to a hosted service the person did not
/// name (`--only-named-hosted`), so without this push to talk is off. The
/// app names the speech service of a key the person already set, and the
/// consent dialog names that company before anything is sent.
/// None: the person named one (`WINDOLIVE_STT`), or no key fits; the app
/// then says how to add one.
pub fn speech_service(env: &dyn Fn(&str) -> Option<String>) -> Option<(String, &'static str)> {
    let set = |name: &str| env(name).is_some_and(|v| !v.trim().is_empty());
    if set(STT_ENV) {
        return None;
    }
    if set("OPENAI_API_KEY") {
        return Some(("openai:gpt-4o-mini-transcribe".into(), "OpenAI"));
    }
    if set("GEMINI_API_KEY") || set("GOOGLE_API_KEY") {
        return Some(("gemini:gemini-3.5-flash-lite".into(), "Gemini"));
    }
    if set("DEEPSEEK_API_KEY") {
        return Some(("deepseek:asr".into(), "DeepSeek"));
    }
    // A key with no speech of its own (Claude, OpenRouter): Whisper on this
    // PC, free and offline once downloaded, so one key is enough to talk.
    // Windows' own dictation API has no Arabic, so it is not used.
    if PROVIDERS.iter().any(|p| set(p.env)) {
        return Some((LOCAL_STT.into(), "on-device Whisper"));
    }
    None
}

/// The on-device speech model (about 250 MB, Arabic included).
pub const LOCAL_STT: &str = "whisper:small";

/// Speech runs on this PC: its model must be downloaded once.
pub fn local_speech(env: &dyn Fn(&str) -> Option<String>) -> bool {
    speech_service(env).is_some_and(|(spec, _)| spec == LOCAL_STT)
}

/// Whether push to talk can work: a named speech-to-text or a key for one.
pub fn voice_ready(env: &dyn Fn(&str) -> Option<String>) -> bool {
    env(STT_ENV).is_some_and(|v| !v.trim().is_empty() && v.trim() != "off") || speech_service(env).is_some()
}

/// How long `bytes` of PCM16 mono at [`SAMPLE_RATE`] play.
pub fn pcm_duration(bytes: usize) -> std::time::Duration {
    std::time::Duration::from_micros((bytes / 2) as u64 * 1_000_000 / SAMPLE_RATE as u64)
}

/// Loud enough to be the person talking over the agent, not the agent's
/// own voice coming back from the speakers (PCM16 RMS).
pub const BARGE_IN_RMS: f64 = 2600.0;

/// How long the microphone stays open after the person broke in.
pub const BARGE_IN_HOLD: std::time::Duration = std::time::Duration::from_millis(1500);

pub fn rms(pcm: &[u8]) -> f64 {
    let n = pcm.len() / 2;
    if n == 0 {
        return 0.0;
    }
    let sum: f64 = pcm
        .as_chunks()
        .0
        .iter()
        .map(|b| f64::from(i16::from_le_bytes(*b)).powi(2))
        .sum();
    (sum / n as f64).sqrt()
}

/// What the microphone sends while Live is on. Without echo cancelling the
/// speakers would answer themselves, so while the agent talks only a loud
/// voice gets through (and opens the microphone for a moment); otherwise
/// everything is sent.
#[derive(Debug, Default)]
pub struct MicGate {
    open_until: Option<std::time::Instant>,
    /// Loud sound heard while the agent talks, not yet long enough.
    loud: Vec<u8>,
    /// What was not sent since the agent began to talk: bytes, the loudest
    /// piece and the last one (RMS).
    unsent: (usize, f64, f64),
}

/// What to do with the microphone's sound: `send` goes to the brain;
/// `barge_in`: the person talked over the agent, stop its voice first.
#[derive(Debug, PartialEq, Eq)]
pub struct Heard {
    pub send: Vec<u8>,
    pub barge_in: bool,
}

/// A person talks for longer than a click, a cough or Windows' ding.
pub const BARGE_IN_LOUD: std::time::Duration = std::time::Duration::from_millis(190);

impl MicGate {
    /// `deaf`: a dialog of ours just opened, and Windows may have dinged.
    pub fn chunk(&mut self, pcm: Vec<u8>, agent_talking: bool, deaf: bool, now: std::time::Instant) -> Heard {
        let mut heard = Heard {
            send: Vec::new(),
            barge_in: false,
        };
        if pcm.is_empty() {
            return heard;
        }
        if !agent_talking || self.open_until.is_some_and(|t| now < t) {
            heard.send = std::mem::take(&mut self.loud);
            heard.send.extend(pcm);
        } else if deaf || rms(&pcm) < BARGE_IN_RMS {
            let level = rms(&pcm);
            let (bytes, loudest, _) = self.unsent;
            self.unsent = (
                bytes + self.loud.len() + pcm.len(),
                loudest.max(rms(&self.loud)).max(level),
                level,
            );
            self.loud.clear();
        } else {
            self.loud.extend(pcm);
            if pcm_duration(self.loud.len()) >= BARGE_IN_LOUD {
                self.open_until = Some(now + BARGE_IN_HOLD);
                heard.send = std::mem::take(&mut self.loud);
                heard.barge_in = true;
            }
        }
        heard
    }

    /// For the log, once the agent is quiet: how much sound was kept out
    /// while it talked, and how loud. The words of a person who spoke then,
    /// too low to break in, are in it as well as the agent's own echo.
    pub fn unsent_line(&mut self) -> Option<String> {
        let (bytes, loudest, last) = std::mem::take(&mut self.unsent);
        (bytes > 0).then(|| {
            format!(
                "microphone: {:.1} s not sent while the agent talked (loudest {loudest:.0}, at the end {last:.0}; {BARGE_IN_RMS:.0} breaks in)",
                pcm_duration(bytes).as_secs_f64()
            )
        })
    }
}

/// The start of what the agent says is kept back until there is a little of
/// it: the network brings sound in uneven pieces, and a voice that starts on
/// the first small piece runs dry and stutters.
#[derive(Debug, Default)]
pub struct Cushion {
    kept: Vec<u8>,
    since: Option<std::time::Instant>,
}

/// How much sound is kept back, and the longest it waits.
pub const CUSHION: std::time::Duration = std::time::Duration::from_millis(160);

impl Cushion {
    /// New sound. What the speaker gets now, if anything.
    pub fn push(&mut self, pcm: &[u8], playing: bool, now: std::time::Instant) -> Option<Vec<u8>> {
        self.kept.extend_from_slice(pcm);
        self.since.get_or_insert(now);
        self.ready(playing, now)
    }

    /// Asked again and again: a short word is not kept back for good.
    pub fn ready(&mut self, playing: bool, now: std::time::Instant) -> Option<Vec<u8>> {
        let since = self.since?;
        if !playing && pcm_duration(self.kept.len()) < CUSHION && now.duration_since(since) < CUSHION {
            return None;
        }
        self.since = None;
        Some(std::mem::take(&mut self.kept))
    }

    pub fn holds(&self) -> bool {
        self.since.is_some()
    }

    pub fn clear(&mut self) {
        *self = Cushion::default();
    }
}

/// The confirmation dialog's texts (win/ask.rs).
#[derive(Debug, PartialEq, Eq)]
pub struct QuestionParts {
    pub step: String,
    pub more: String,
    pub front: String,
    pub yes: &'static str,
    pub no: &'static str,
}

/// `question`: the brain's (its first line is the step). `front`: the title
/// of the window in front, for the footer.
pub fn question_parts(question: &str, front: &str, arabic: bool) -> QuestionParts {
    let (step, more) = question.trim().split_once('\n').unwrap_or((question.trim(), ""));
    let mut name: String = front
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect::<String>()
        .trim()
        .to_string();
    if name.chars().count() > 60 {
        name = name.chars().take(59).collect::<String>() + "…";
    }
    QuestionParts {
        step: step.trim().to_string(),
        more: more.trim().to_string(),
        front: match (name.is_empty(), arabic) {
            (true, _) => String::new(),
            (_, true) => format!("النافذة اللي قدامك: {name}"),
            (_, false) => format!("In front now: {name}"),
        },
        yes: if arabic { "نعم" } else { "Yes" },
        no: if arabic { "لا" } else { "No" },
    }
}

/// The shortcut's two ways of talking, as Settings lists them.
pub const TALK_CHOICES: [(&str, &str); 2] = [("live", "Live conversation"), ("hold", "Push to talk")];

/// Settings' line under "How to talk".
pub const TALK_NOTE: &str = "Live conversation: press the shortcut once and just talk; Windolive answers out loud \
and you can cut in. Push to talk: hold the shortcut while you speak, or tap it, talk, and tap it again.";

/// Settings' line under the voice box, with a live model and without one.
pub const VOICE_NOTE: &str = "The voice Windolive answers with in a live conversation.";
pub const NO_VOICE_CHOICE: &str =
    "Windolive talks back in a live conversation, which needs a Gemini or OpenAI key (Gemini's is free).";

/// How the shortcut works now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Talk {
    /// A Live conversation with this live model (`None`: the brain's default).
    Live(Option<String>),
    Hold,
}

/// The live model a key allows: Gemini Live first, then OpenAI Realtime.
pub fn live_provider(env: &dyn Fn(&str) -> Option<String>) -> Option<Option<String>> {
    let set = |name: &str| env(name).is_some_and(|v| !v.trim().is_empty());
    if set("GEMINI_API_KEY") || set("GOOGLE_API_KEY") {
        return Some(None); // the brain's default: Gemini Live, with fallbacks
    }
    if set("OPENAI_API_KEY") {
        return Some(Some("openai-realtime".into()));
    }
    None
}

/// Live unless the person chose push to talk, or no key can run Live.
pub fn talk(settings: &Settings, env: &dyn Fn(&str) -> Option<String>) -> Talk {
    if settings.talk.as_deref() == Some("hold") {
        return Talk::Hold;
    }
    live_provider(env).map_or(Talk::Hold, Talk::Live)
}

/// Said when Live is chosen but no key can run it.
/// Windows' privacy switch keeps desktop apps off the microphone.
pub const MIC_BLOCKED: &str = "Windows is blocking the microphone. In the Settings page that just opened, \
turn on Microphone access and Let desktop apps access your microphone, then press the shortcut again. \
Or click the Windolive icon and type.";
/// The device opened but every sample is zero: privacy, a muted or wrong default device.
pub const MIC_SILENT: &str = "Windolive hears only silence from the microphone. In the Settings page that just opened, \
check that desktop apps may use the microphone, and that the right microphone is the default and not muted. \
Or click the Windolive icon and type.";

/// What to tell the person when waveInOpen fails with `code` (MMSYSERR_*).
pub fn mic_open_error(code: u32) -> String {
    match code {
        4 => "The microphone is busy in another app (a call or a recorder). Close it and try again, or click the Windolive icon and type.".into(),
        2 | 6 => "No microphone found. Plug one in (or turn it on in Windows sound settings), or click the Windolive icon and type.".into(),
        _ => format!("The microphone did not open (Windows code {code}). Check it in Windows sound settings, or click the Windolive icon and type."),
    }
}

/// Every sample exactly zero: not a quiet room (real mics always hiss) but
/// a microphone Windows mutes for this app.
pub fn digital_silence(pcm: &[u8]) -> bool {
    pcm.len() >= 2 && pcm.iter().all(|b| *b == 0)
}

/// Saved with a key that thinks and works but has no voice (Claude, OpenRouter).
pub const NO_VOICE_YET: &str = "Your key works: it does the thinking and the clicking. \
To talk out loud, also add a free Gemini key: in AI company pick Google Gemini, click Get a key, paste it, Save. \
Until then, click the Windolive icon next to the clock and type what you want.";
pub const SPEECH_DOWNLOADING: &str =
    "Getting voice ready on this PC. You can type meanwhile: click the icon by the clock.";
pub const SPEECH_READY: &str = "Voice is ready. Press the shortcut, talk, and press it again to send.";
pub const SPEECH_FAILED: &str = "The voice download did not finish (check the internet). It tries again the next time you press the shortcut. You can type meanwhile.";
pub const NO_LIVE: &str = "Voice runs on this PC. (A free Gemini key adds live two-way conversation.)";

/// The brain's setting for Enter or Space with an unknown target.
pub fn ask_unknown_focus(settings: &Settings) -> (&'static str, &'static str) {
    (
        "WINDOLIVE_ASK_UNKNOWN_FOCUS",
        if settings.careful { "true" } else { "false" },
    )
}

/// The bar while Live is on.
/// `drive`: real control is on. Off, every step is only shown, so the bar
/// says so from the start instead of the person waiting for clicks that
/// never come (0.9.4 test: "it does not respond at all").
pub fn live_bar(hotkey: &str, drive: bool) -> String {
    let listening = format!("Live: I'm listening. Talk to me. ({hotkey} or Esc twice to end)");
    if drive {
        listening
    } else {
        format!("{listening} {PREVIEW_ONLY}")
    }
}

/// Real control is off: what the bar adds, with how to turn it on.
pub const PREVIEW_ONLY: &str = "Preview only: real control is off, so I only show the steps. \
Right-click the icon by the clock and choose Real control to let me click and type.";

/// Keys the brain's planner can use. None set (and no planner named):
/// nothing can plan, so the app says how to add one before the first task.
pub const MODEL_KEYS: [&str; 9] = [
    "OPENROUTER_API_KEY",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "CLAUDE_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "DEEPSEEK_API_KEY",
    "AI_GATEWAY_API_KEY",
    "WINDOLIVE_PROVIDER",
];

pub fn model_ready(env: &dyn Fn(&str) -> Option<String>) -> bool {
    MODEL_KEYS
        .iter()
        .any(|name| env(name).is_some_and(|v| !v.trim().is_empty()))
}

/// The bar's line when push to talk has no speech service.
pub const NO_VOICE: &str = "To talk out loud, add a free Gemini key in Settings (Google Gemini, Get a key). For now, click the icon by the clock and type.";

/// Settings' check box: may Windolive use the mouse and keyboard. Off, it
/// only shows each step it would take.
pub const DRIVE_TITLE: &str = "Let Windolive click and type for me";
pub const DRIVE_NOTE: &str =
    "It asks before risky steps (sending, deleting, paying). Off: it only shows the steps it would take.";

/// `~/.windolive/app.json`: the app's own settings (never a key).
pub fn settings_path(home: &Path) -> PathBuf {
    home.join(".windolive").join("app.json")
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    /// None until the person saved Settings ([`DRIVE_TITLE`]).
    #[serde(default)]
    pub drive: Option<bool>,
    /// The talk shortcut's label (one of [`HOTKEYS`]); None: the first.
    #[serde(default)]
    pub hotkey: Option<String>,
    /// The planner model's spec chosen in Settings (see [`planner`]).
    #[serde(default)]
    pub model: Option<String>,
    /// Settings was saved once: it no longer opens by itself at start.
    #[serde(default)]
    pub welcomed: bool,
    /// How the shortcut talks ([`TALK_CHOICES`]); None: Live when a key
    /// for a live model is there.
    #[serde(default)]
    pub talk: Option<String>,
    /// Ask before every Enter or Space whose target is unknown (the old,
    /// slower behaviour). Off: only risky steps ask.
    #[serde(default)]
    pub careful: bool,
    /// 0.7.0's split brain was applied once (see [`upgrade`]).
    #[serde(default)]
    pub split_brain: bool,
    /// The app's language ([`crate::i18n::LANGUAGES`]); None: as Windows.
    #[serde(default)]
    pub lang: Option<String>,
    /// Windolive's voice in Live ([`voices`]); None or "": the model's own.
    #[serde(default)]
    pub voice: Option<String>,
    /// How fast it talks ([`SPEEDS`]); None: normal.
    #[serde(default)]
    pub speed: Option<String>,
    /// No colored ring around the pointer while Windolive works (on by default).
    #[serde(default)]
    pub plain_pointer: bool,
    /// Windolive works silently: its answers are text on the bar, its voice
    /// is not played (Settings, or the bar's speaker button).
    #[serde(default)]
    pub silent: bool,
    /// The welcome tour was seen (or skipped) once.
    #[serde(default)]
    pub toured: bool,
    /// Where the person dragged the control bar (screen pixels).
    #[serde(default)]
    pub bar_at: Option<(i32, i32)>,
    /// The anonymous version count ([`COUNT_CHECK`]): on only when ticked
    /// in Settings; None (never saved) is off.
    #[serde(default)]
    pub count: Option<bool>,
}

/// Settings' check box for the anonymous version count. Says exactly what
/// happens (src/windolive/count.py): one GitHub download a day, no id.
pub const COUNT_CHECK: &str = "Count me anonymously: once a day, download a tiny file from GitHub named after this \
version, so the project can count versions. Nothing about you or this PC is sent.";

/// Whether the count runs: only when the person ticked [`COUNT_CHECK`] in
/// Settings. Never asked in a dialog; unanswered is off.
pub fn count_on(settings: &Settings) -> bool {
    settings.count == Some(true)
}

/// Once, on the first start of 0.7.0: the old default planner (Gemini 3.8
/// Flash, picked by default in 0.5 and 0.6) becomes Gemini 4 Carbon, which
/// now plans only the big jobs while Live does the quick ones. A model the
/// person chose on purpose stays. True when `settings` changed.
pub fn upgrade(settings: &mut Settings) -> bool {
    // Google closed Gemini 4 Argon to new users (HTTP 404): Carbon replaces it.
    if settings.model.as_deref() == Some(RETIRED_ARGON) {
        settings.model = Some("gemini:gemini-4-carbon".into());
        settings.split_brain = true;
        return true;
    }
    if settings.split_brain {
        return false;
    }
    settings.split_brain = true;
    if settings.model.as_deref() == Some("gemini:gemini-3.8-flash") {
        settings.model = Some("gemini:gemini-4-carbon".into());
    }
    true
}

/// The fast checker for Live (did that step work? which of these buttons?):
/// a quick vision model of a company with a key. The safety gate keeps its
/// own checker. None: Live uses the safety checker for this too.
pub fn verifier(env: &dyn Fn(&str) -> Option<String>) -> Option<&'static str> {
    let set = |name: &str| env(name).is_some_and(|v| !v.trim().is_empty());
    if set("GEMINI_API_KEY") || set("GOOGLE_API_KEY") {
        return Some("gemini-decision");
    }
    if set("OPENAI_API_KEY") {
        return Some("openai:gpt-6-luna");
    }
    None
}

impl Settings {
    pub fn load(path: &Path) -> Settings {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("cannot keep the settings in {}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(self).expect("settings serialize");
        std::fs::write(path, text).map_err(|e| format!("cannot keep the settings in {}: {e}", path.display()))
    }
}

/// Whether a recording is long enough to send.
pub fn speech_long_enough(pcm: &[u8]) -> bool {
    let ms = (pcm.len() as u64 / 2) * 1000 / SAMPLE_RATE as u64;
    ms >= MIN_SPEECH_MS
}

/// The overlay's line for one progress line of the run (see
/// `runner::progress_lines`); None for lines it does not show.
pub fn overlay_line(progress: &str) -> Option<String> {
    let (kind, rest) = progress.split_once(": ")?;
    let rest = rest.trim();
    let text = match kind {
        "task" => format!("Working on: {}", rest.lines().next().unwrap_or_default()),
        // The brain's idle labels say nothing new here.
        "status" if matches!(rest, "Listening" | "Paused" | "Ready" | "") => return None,
        "status" => rest.to_string(),
        "error" if rest == "No speech heard" => {
            "No speech heard. Is the mic on? (Windows Settings > Privacy > Microphone)".to_string()
        }
        "error" => plain_problem(rest),
        "say" | "agent" => rest.to_string(),
        "you" => format!("You: {rest}"),
        "live" => return None,
        k if k.starts_with("step ") && rest.contains("(not done") && plain_problem(rest) == PROBLEM_ADMIN => {
            PROBLEM_ADMIN.to_string()
        }
        k if k.starts_with("step ") => {
            let mut s = rest.to_string();
            if let Some(first) = s.get(..1) {
                s.replace_range(..1, &first.to_uppercase());
            }
            s
        }
        _ => return None,
    };
    Some(fit(&text))
}

/// [`overlay_line`] for the bar. In Arabic a step reads as the list of what
/// was done has it, with why it failed, never as "something went wrong".
pub fn bar_line(progress: &str, arabic: bool) -> Option<String> {
    if arabic
        && let Some((kind, rest)) = progress.split_once(": ")
        && kind.starts_with("step ")
        && plain_problem(rest) != PROBLEM_ADMIN
    {
        return Some(fit(&crate::cmdlog::step(rest.trim(), true).1));
    }
    overlay_line(progress)
}

/// The overlay's last line for a finished run.
pub fn finished_line(result: &Result<(), String>, drive: bool) -> String {
    match result {
        Ok(()) if drive => "Done".into(),
        Ok(()) => "Done (preview: nothing was clicked or typed)".into(),
        Err(e) => fit(&plain_problem(e.lines().next().unwrap_or("Something went wrong"))),
    }
}

/// Proxy variables for the brain from Windows' manual proxy setting
/// ("host:port", or "http=host:port;https=host:port"). Loopback never goes
/// through it.
pub fn proxy_env(server: &str) -> Vec<(String, String)> {
    let url = |v: &str| {
        let v = v.trim();
        if v.contains("://") {
            v.to_string()
        } else {
            format!("http://{v}")
        }
    };
    let mut http = None;
    let mut https = None;
    for part in server.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once('=') {
            Some((k, v)) if k.eq_ignore_ascii_case("https") => https = Some(url(v)),
            Some((k, v)) if k.eq_ignore_ascii_case("http") => http = Some(url(v)),
            Some(_) => {}
            None => {
                http.get_or_insert_with(|| url(part));
                https.get_or_insert_with(|| url(part));
            }
        }
    }
    let https = https.or_else(|| http.clone());
    let mut out = Vec::new();
    if let Some(h) = http {
        out.push(("HTTP_PROXY".to_string(), h));
    }
    if let Some(h) = https {
        out.push(("HTTPS_PROXY".to_string(), h));
    }
    if !out.is_empty() {
        out.push(("NO_PROXY".to_string(), "localhost,127.0.0.1,::1".to_string()));
    }
    out
}

pub const PROBLEM_OFFLINE: &str =
    "No internet, or the AI company is not answering. Check the connection and try again.";
pub const PROBLEM_KEY: &str = "The AI company refused the key. Check it in Settings (the company and the key).";
pub const PROBLEM_CREDIT: &str =
    "The account behind this key has no credit left. Add credit or use another key in Settings.";
pub const PROBLEM_LIMIT: &str = "Too many requests, or the free daily limit is used up. Try again in a little while.";
pub const PROBLEM_BUSY: &str =
    "The AI service is busy right now. Windolive tried its other models; try again in a minute.";
pub const PROBLEM_MODEL: &str = "The model chosen in Settings is not available. Pick another one in Settings.";
pub const PROBLEM_PORT: &str =
    "Another program is using Windolive's port (8765). Close it or restart the PC, then try again.";
pub const PROBLEM_ADMIN: &str =
    "Windows blocks clicks there (admin app, UAC prompt or lock screen). Do that step yourself.";
pub const PROBLEM_ENGINE: &str = "Windolive's own engine did not answer. Close Windolive, open it and try again.";
pub const PROBLEM_SLOW_START: &str =
    "Windolive's brain was slow to start (slow PC or antivirus scan). Press the shortcut again.";
pub const PROBLEM_BLOCKED: &str =
    "Windows or an antivirus blocked part of Windolive. Allow it in the antivirus or reinstall.";

pub const PROBLEM_LIVE_ENDED: &str =
    "The voice conversation dropped and did not come back. Press the shortcut to talk again.";
pub const PROBLEM_TOO_LONG: &str = "The task took too long, so it was stopped.";
pub const PROBLEM_REPEATING: &str =
    "The same step kept repeating, so I stopped. Tell me what to change, or do it and say go on.";
pub const PROBLEM_NO_WAY: &str = "I did not find a right way to do that, so I did nothing. Say it in other words.";
pub const PROBLEM_NOT_SEEN: &str = "I could not see that it worked. Look at the screen, and tell me if it did not.";
pub const PROBLEM_UNFINISHED: &str = "I tried many steps and did not finish. Say it another way, or in smaller parts.";
pub const PROBLEM_WORKING: &str = "Still working on the last task. Say stop first, or wait a moment.";
pub const PROBLEM_NO_SCREEN: &str = "The screen did not reach me, so nothing was done. Try again.";
pub const PROBLEM_OTHER: &str =
    "Something went wrong. The details are in the fault log (right-click the icon by the clock).";

/// The client's own refusals, by the code they begin with.
pub const REFUSALS: [(&str, &str); 41] = [
    (
        "bad_command: interrupted by the user",
        "You moved the mouse or pressed a key, so I stopped.",
    ),
    ("bad_command: stopped by the user", "You stopped it."),
    ("open_not_found", "There is no app or folder with that name on this PC."),
    (
        "denied: windolive does not",
        "I do not open command windows such as CMD or PowerShell. That keeps your PC safe.",
    ),
    ("window_not_found", "No open window has that name."),
    (
        "window_unchanged",
        "The window did not change. It may be asking you something.",
    ),
    ("choose_", "There are several, so I am asking which one."),
    (
        "files_none",
        "No file is selected. Click the file once, then tell me again.",
    ),
    (
        "files_look",
        "I could not see which file is selected. Click it once, then tell me again.",
    ),
    ("files_same", "It is in that folder already."),
    (
        "files_kept",
        "That is one of your main folders, and I never delete those.",
    ),
    (
        "files_missing",
        "Nothing there has that name, and nothing else was touched.",
    ),
    (
        "files_choose",
        "Several things there have that name. Say the whole name.",
    ),
    (
        "files_failed",
        "Windows did not finish it. The file may be open, large or protected.",
    ),
    (
        "files_place",
        "I did not understand which folder. Say its name, like: the folder Trip on the desktop.",
    ),
    ("files_folder", "I found no folder with that name in your folders."),
    ("brightness", "The brightness did not change this time."),
    ("volume", "Windows found no sound output it can set."),
    ("radio_none", "This PC has no Bluetooth that Windows can switch."),
    ("radio", "Windows did not switch Bluetooth."),
    ("bin:", "Windows did not empty the Recycle Bin."),
    ("icons", "Windows did not change the desktop icons."),
    ("save_exists", "A file with that name is there already, so it was kept."),
    (
        "save_",
        "The document is not saved yet. Look whether the program is asking you something.",
    ),
    ("files_no_latest", "There is no file of that kind there."),
    (
        "app_refused",
        "The app is on this PC, but Windows could not open it. I opened nothing else instead.",
    ),
    (
        "onedrive_off",
        "OneDrive is not set up on this PC, so I opened nothing.",
    ),
    (
        "shot_none",
        "I pressed the screenshot keys, but Windows saved no new picture.",
    ),
    (
        "files_taken",
        "Something there has that name already, and I did not replace it.",
    ),
    ("files_named", "That is its name already."),
    ("recording_none", "Nothing is being recorded now."),
    (
        "recording_other",
        "Windows' own recorder is open. Stop it with its own Stop button.",
    ),
    ("recording_failed", "The recording did not work, and there is no video."),
    ("recording_", "Look for the recording box on the screen."),
    ("taskbar_click", "I do not click taskbar icons by guessing."),
    (
        "open_not_front",
        "The program I opened has not shown its window yet, so I typed nothing. Try again in a moment.",
    ),
    ("folder_exists", "Something with that name is there already."),
    ("stale_target", "The screen changed before I pressed, so I look again."),
    ("field_no_text", "That box did not take the text that way."),
    (
        "open: ",
        "Windows could not open it. The app may need a repair or an update.",
    ),
    ("teach", "Teach mode did not start. Try it from the icon by the clock."),
];

/// Windolive's own brain on this PC did not answer the app.
fn engine_silent(error: &str) -> bool {
    use windolive_client_core::{runner::BRAIN_SILENT, session::NO_SESSION};
    [BRAIN_SILENT, NO_SESSION].iter().any(|w| error.contains(w))
        || ["cannot reach the brain:", "handshake failed:"]
            .iter()
            .any(|w| error.starts_with(w))
}

/// A raw error in words the person can act on, or the error itself when
/// none fits. The full text stays in app.log.
pub fn plain_problem(error: &str) -> String {
    let e = error.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| e.contains(w));
    let code =
        |c: &str| e.contains(&format!("http {c}")) || e.contains(&format!("({c})")) || e.contains(&format!(" {c} "));
    if let Some((_, plain)) = REFUSALS.iter().find(|(code, _)| e.trim_start().starts_with(code)) {
        (*plain).into()
    } else if has(&["sendinput was blocked", "secure desktop", "uipi"]) {
        PROBLEM_ADMIN.into()
    } else if has(&["address already in use", "only one usage of each socket"]) {
        PROBLEM_PORT.into()
    } else if engine_silent(error) {
        // Before the words of the network below: this never left the PC.
        PROBLEM_ENGINE.into()
    } else if has(&["did not listen on"]) {
        PROBLEM_SLOW_START.into()
    } else if has(&[
        "cannot start the bundled brain",
        "access is denied",
        "os error 5)",
        "os error 225",
    ]) {
        PROBLEM_BLOCKED.into()
    } else if code("401") || code("403") || has(&["api key not valid", "invalid api key", "permission_denied"]) {
        PROBLEM_KEY.into()
    } else if code("402") || has(&["insufficient credit", "more credits"]) {
        PROBLEM_CREDIT.into()
    } else if code("404") || has(&["no longer available", "not found for api version"]) {
        PROBLEM_MODEL.into()
    } else if code("429") || has(&["resource_exhausted", "quota"]) {
        PROBLEM_LIMIT.into()
    } else if code("500") || code("502") || code("503") || code("504") || has(&["overloaded", "high demand"]) {
        PROBLEM_BUSY.into()
    } else if has(&[
        "timed out",
        "timeout",
        "dns",
        "getaddrinfo",
        "no such host",
        "connection refused",
        "connection reset",
        "network is unreachable",
        "failed to lookup",
        "could not connect",
        "connect error",
        "tls",
        "proxy",
    ]) {
        PROBLEM_OFFLINE.into()
    } else if has(&["live mode stopped", "live session closed", "live mode did not start"]) {
        PROBLEM_LIVE_ENDED.into()
    } else if has(&["exceeded its time limit"]) {
        PROBLEM_TOO_LONG.into()
    } else if has(&["kept repeating", "over and over"]) {
        PROBLEM_REPEATING.into()
    } else if has(&["planned line was refused", "nothing ran"]) {
        PROBLEM_NO_WAY.into()
    } else if has(&["without verification"]) {
        PROBLEM_NOT_SEEN.into()
    } else if has(&["without finishing"]) {
        PROBLEM_UNFINISHED.into()
    } else if has(&["stop the active task first", "busy session"]) {
        PROBLEM_WORKING.into()
    } else if has(&[
        "no screen frame",
        "stopped sending the screen",
        "waiting for a fresh frame",
    ]) {
        PROBLEM_NO_SCREEN.into()
    } else {
        error.to_string()
    }
}

/// `text` (already translated as far as the table goes) for an Arabic
/// reader: an English sentence nobody translated says only that it failed.
pub fn arabic_problem(text: String) -> String {
    let arabic = text.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c));
    if arabic || text.trim().is_empty() {
        text
    } else {
        crate::i18n::to_arabic(PROBLEM_OTHER)
    }
}

/// Cut `text` to [`OVERLAY_CHARS`] characters, on a character boundary.
pub fn fit(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= OVERLAY_CHARS {
        return text.to_string();
    }
    let cut: String = text.chars().take(OVERLAY_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

/// One image of an `.ico` file: the entry closest to `size` pixels (at
/// least that size when there is one). PNG or BMP data, as
/// CreateIconFromResourceEx takes it.
pub fn ico_image(ico: &[u8], size: u32) -> Option<&[u8]> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(ico.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(ico.get(i..i + 4)?.try_into().ok()?));
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    let count = u16_at(4)? as usize;
    let mut best: Option<(u32, usize, usize)> = None;
    for i in 0..count {
        let at = 6 + i * 16;
        let w = match *ico.get(at)? {
            0 => 256,
            w => w as u32,
        };
        let len = u32_at(at + 8)? as usize;
        let offset = u32_at(at + 12)? as usize;
        // Prefer the smallest image at least `size`; else the largest.
        let better = match best {
            None => true,
            Some((bw, _, _)) => {
                if bw >= size {
                    w >= size && w < bw
                } else {
                    w > bw
                }
            }
        };
        if better {
            best = Some((w, offset, len));
        }
    }
    let (_, offset, len) = best?;
    ico.get(offset..offset.checked_add(len)?)
}

/// The app's icon file (installed next to the Start menu entry too).
pub const ICON: &[u8] = include_bytes!("../packaging/windolive.ico");

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.9.11, his "آخر المشاكل" page: English and wrong reasons.
    #[test]
    fn a_refused_shell_and_a_job_with_no_way_are_said_plainly() {
        for raw in [
            "denied: Windolive does not open CMD (shells and script hosts)",
            "denied: Windolive does not bring shells and script hosts to the front",
        ] {
            assert!(plain_problem(raw).starts_with("I do not open command windows"), "{raw}");
        }
        let raw = "Stopped: every planned line was refused for several turns, so nothing ran (each was not what was asked, or not allowed)";
        assert_eq!(plain_problem(raw), PROBLEM_NO_WAY);
        for plain in [PROBLEM_NO_WAY, &plain_problem("denied: Windolive does not open CMD")] {
            assert_ne!(crate::i18n::to_arabic(plain), *plain, "no Arabic for {plain}");
        }
        assert!(crate::launch::is_start(" Start ") && crate::launch::is_start("start menu"));
        assert!(!crate::launch::is_start("Start11") && !crate::launch::is_start(""));
    }

    #[test]
    fn arabic_lines_read_right_to_left() {
        assert!(reads_right_to_left("مرحبا Windolive", false));
        assert!(!reads_right_to_left("Windolive هلا فيك", false));
        assert!(reads_right_to_left("Windolive هلا فيك", true));
        assert!(!reads_right_to_left("Ctrl+Space", true));
    }

    #[test]
    fn the_live_bar_says_when_real_control_is_off() {
        let on = live_bar("Ctrl+Space", true);
        assert!(!on.contains("Preview"), "{on}");
        let off = live_bar("Ctrl+Space", false);
        assert!(off.starts_with(&on) && off.contains("real control is off"), "{off}");
        assert!(off.contains("Real control"), "says how to turn it on: {off}");
    }
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn a_planner_falls_back_to_its_company_s_other_models() {
        assert_eq!(
            planner_fallbacks("gemini:gemini-4-carbon").as_deref(),
            Some("gemini:gemini-3.8-flash,gemini:gemini-3.5-flash-lite")
        );
        assert_eq!(
            planner_fallbacks("anthropic:claude-haiku-5-5").as_deref(),
            Some("anthropic:claude-sonnet-5-5")
        );
        assert_eq!(planner_fallbacks("openai:gpt-6-luna"), None);
        assert_eq!(
            planner_fallbacks("openrouter:anthropic/claude-sonnet-5.5").as_deref(),
            Some("openrouter:anthropic/claude-haiku-5.5")
        );
        assert_eq!(planner_fallbacks("openrouter:google/gemini-3.8-flash"), None);
    }

    #[test]
    fn the_windows_proxy_reaches_the_brain() {
        let v = proxy_env("10.0.0.1:8080");
        assert!(v.contains(&("HTTPS_PROXY".into(), "http://10.0.0.1:8080".into())));
        assert!(v.iter().any(|(k, val)| k == "NO_PROXY" && val.contains("127.0.0.1")));
        let v = proxy_env("http=p:80;https=s:443;ftp=f:21");
        assert!(v.contains(&("HTTP_PROXY".into(), "http://p:80".into())));
        assert!(v.contains(&("HTTPS_PROXY".into(), "http://s:443".into())));
        assert!(proxy_env("ftp=f:21").is_empty() && proxy_env("").is_empty());
    }

    #[test]
    fn raw_errors_become_plain_words() {
        assert_eq!(
            plain_problem("live: connect failed: dns error: no such host is known"),
            PROBLEM_OFFLINE
        );
        assert_eq!(
            plain_problem("Model call failed: ReadTimeout (generativelanguage.googleapis.com)"),
            PROBLEM_OFFLINE
        );
        assert_eq!(
            plain_problem("HTTP 503 from generativelanguage.googleapis.com: high demand"),
            PROBLEM_BUSY
        );
        assert_eq!(plain_problem("HTTP 401 from api.openai.com: bad key"), PROBLEM_KEY);
        assert_eq!(plain_problem("HTTP 402 from openrouter.ai"), PROBLEM_CREDIT);
        assert_eq!(plain_problem("HTTP 429 from x: RESOURCE_EXHAUSTED"), PROBLEM_LIMIT);
        assert_eq!(
            plain_problem("HTTP 404 from x: model no longer available"),
            PROBLEM_MODEL
        );
        assert_eq!(
            plain_problem("bind 127.0.0.1:8765: address already in use"),
            PROBLEM_PORT
        );
        assert_eq!(
            plain_problem("Live mode stopped: live session closed"),
            PROBLEM_LIVE_ENDED
        );
        assert_eq!(
            plain_problem("Live mode stopped: live session closed (HTTP 429 quota)"),
            PROBLEM_LIMIT
        );
        assert_eq!(plain_problem("Task exceeded its time limit"), PROBLEM_TOO_LONG);
        assert_eq!(plain_problem("something new"), "something new");
        assert_eq!(arabic_problem("ما تم فتح «X»".into()), "ما تم فتح «X»");
        assert!(arabic_problem("something new".into()).starts_with("صار"));
        assert_eq!(
            overlay_line(
                "step 2: click at 5, 5 (not done, ok=false: input: SendInput was blocked part way (UIPI or a secure desktop); held keys released)"
            ),
            Some(fit(PROBLEM_ADMIN))
        );
        assert_eq!(
            plain_problem("the brain did not listen on 127.0.0.1:8765 within 60 s, so it was stopped."),
            PROBLEM_SLOW_START
        );
        // 0.9.18 said "No internet" for these: the app's own brain, on this PC.
        for ours in [
            "the Windolive brain did not answer within 30 s",
            "handshake failed: IO error: timed out",
            "cannot reach the brain: connection refused (os error 10061)",
            "no session.created from the brain",
        ] {
            assert_eq!(plain_problem(ours), PROBLEM_ENGINE, "{ours}");
        }
        assert_eq!(
            plain_problem("cannot start the bundled brain (python.exe): Access is denied. (os error 5)"),
            PROBLEM_BLOCKED
        );
        for p in [
            PROBLEM_OFFLINE,
            PROBLEM_KEY,
            PROBLEM_CREDIT,
            PROBLEM_LIVE_ENDED,
            PROBLEM_TOO_LONG,
            PROBLEM_REPEATING,
            PROBLEM_NO_WAY,
            PROBLEM_NOT_SEEN,
            PROBLEM_UNFINISHED,
            PROBLEM_WORKING,
            PROBLEM_NO_SCREEN,
            PROBLEM_OTHER,
            PROBLEM_LIMIT,
            PROBLEM_BUSY,
            PROBLEM_MODEL,
            PROBLEM_PORT,
            PROBLEM_SLOW_START,
            PROBLEM_ENGINE,
            PROBLEM_BLOCKED,
            PROBLEM_ADMIN,
        ] {
            assert_ne!(crate::i18n::to_arabic(p), p, "{p}");
            // The bar cuts longer text, and a cut line is no longer translated.
            assert!(p.chars().count() <= OVERLAY_CHARS, "{p}");
        }
        assert_eq!(planner_fallbacks("ollama:x"), None);
    }

    #[test]
    fn a_pasted_key_of_another_company_is_pointed_out() {
        let gemini = &PROVIDERS[0];
        assert_eq!(key_mismatch(gemini, "AIzaSyD-abc"), None);
        assert!(
            key_mismatch(gemini, "sk-ant-api03-x")
                .unwrap()
                .contains("Google Gemini")
        );
        assert_eq!(key_mismatch(&PROVIDERS[1], "sk-proj-abc"), None);
    }

    #[test]
    fn speech_comes_from_a_key_the_person_set_unless_they_named_one() {
        assert_eq!(speech_service(&env(&[])), None);
        assert_eq!(
            speech_service(&env(&[("OPENAI_API_KEY", "sk-1"), ("GEMINI_API_KEY", "g")]))
                .unwrap()
                .1,
            "OpenAI"
        );
        assert_eq!(
            speech_service(&env(&[("DEEPSEEK_API_KEY", "x")])).unwrap().0,
            "deepseek:asr"
        );
        assert_eq!(speech_service(&env(&[("GOOGLE_API_KEY", "x")])).unwrap().1, "Gemini");
        // OpenRouter and Claude have no speech-to-text: Whisper on this PC.
        assert_eq!(
            speech_service(&env(&[("OPENROUTER_API_KEY", "x")])).unwrap().0,
            LOCAL_STT
        );
        assert!(voice_ready(&env(&[("ANTHROPIC_API_KEY", "x")])));
        assert!(local_speech(&env(&[("ANTHROPIC_API_KEY", "x")])));
        assert!(!local_speech(&env(&[
            ("ANTHROPIC_API_KEY", "x"),
            ("GEMINI_API_KEY", "g")
        ])));
        // The person's own choice wins and is left to the brain.
        let named = env(&[(STT_ENV, "whisper-local"), ("OPENAI_API_KEY", "sk")]);
        assert_eq!(speech_service(&named), None);
        assert!(voice_ready(&named));
        assert!(!voice_ready(&env(&[(STT_ENV, "off")])));
        assert_eq!(
            speech_service(&env(&[("OPENAI_API_KEY", "  ")])),
            None,
            "a blank key is no key"
        );
    }

    #[test]
    fn a_model_key_or_a_named_planner_is_needed() {
        assert!(!model_ready(&env(&[])));
        assert!(model_ready(&env(&[("OPENROUTER_API_KEY", "x")])));
        assert!(model_ready(&env(&[(
            "WINDOLIVE_PROVIDER",
            "ollama:qwen3-vl:4b-instruct"
        )])));
    }

    #[test]
    fn a_request_becomes_a_run() {
        let spoken = args("ws://x", Request::Speech(vec![0; 4]), true);
        assert_eq!(spoken.mode, Mode::Drive);
        assert!(spoken.drive_consent);
        assert_eq!(spoken.speech.as_deref(), Some(&[0u8; 4][..]));
        assert_eq!(spoken.text, None);
        assert!(!spoken.yes, "the app always asks before the first frame");
        let typed = args("ws://x", Request::Text("open notepad".into()), false);
        assert_eq!(typed.mode, Mode::DryRun);
        assert!(!typed.drive_consent);
        assert_eq!(typed.text.as_deref(), Some("open notepad"));
    }

    #[test]
    fn settings_round_trip_and_start_unanswered() {
        let dir = std::env::temp_dir().join(format!("windolive-app-{}", std::process::id()));
        let path = settings_path(&dir);
        let _ = std::fs::remove_file(&path);
        assert_eq!(Settings::load(&path).drive, None);
        Settings {
            drive: Some(true),
            hotkey: Some("F9".into()),
            model: Some("gemini:gemini-4-carbon".into()),
            welcomed: true,
            talk: Some("hold".into()),
            careful: true,
            split_brain: true,
            lang: Some("ar".into()),
            voice: Some("Kore".into()),
            speed: Some("fast".into()),
            plain_pointer: true,
            silent: true,
            toured: true,
            bar_at: Some((10, -20)),
            count: Some(true),
        }
        .save(&path)
        .unwrap();
        let back = Settings::load(&path);
        assert_eq!(back.drive, Some(true));
        assert_eq!(back.hotkey.as_deref(), Some("F9"));
        assert!(back.welcomed);
        assert_eq!(back.voice.as_deref(), Some("Kore"));
        assert_eq!(back.bar_at, Some((10, -20)));
        assert!(back.toured && back.plain_pointer && back.silent);
        assert_eq!(back.count, Some(true));
        // A file from 0.4.0 (drive only) still loads.
        std::fs::write(&path, r#"{"drive":false}"#).unwrap();
        assert_eq!(
            Settings::load(&path),
            Settings {
                drive: Some(false),
                ..Default::default()
            }
        );
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_count_is_on_only_when_ticked() {
        assert!(!count_on(&Settings::default()), "a first start: off");
        // A file from before the count: off, and nothing asks.
        let old: Settings = serde_json::from_str(r#"{"drive":true,"welcomed":true}"#).unwrap();
        assert_eq!(old.count, None);
        assert!(!count_on(&old));
        for (answer, on) in [(true, true), (false, false)] {
            let s = Settings {
                count: Some(answer),
                ..old.clone()
            };
            assert_eq!(count_on(&s), on);
        }
    }

    #[test]
    fn a_pasted_key_is_cleaned_up() {
        let k = "AIzaSyD-abcdefghijklmnop_1234";
        for pasted in [
            k.to_string(),
            format!("  {k}\r\n"),
            format!("\"{k}\""),
            format!("setx GEMINI_API_KEY \"{k}\""),
            format!("SETX GEMINI_API_KEY {k}"),
            format!("$env:GEMINI_API_KEY=\"{k}\""),
            format!("GEMINI_API_KEY={k}"),
        ] {
            assert_eq!(clean_key(&pasted, "GEMINI_API_KEY").as_deref(), Some(k), "{pasted:?}");
        }
        assert_eq!(clean_key("", "GEMINI_API_KEY"), None);
        assert_eq!(clean_key("short", "GEMINI_API_KEY"), None);
        assert_eq!(clean_key("has a space in the middle ok", "X"), None);
        assert_eq!(clean_key("مفتاحمفتاحمفتاحمفتاحمفتاح", "X"), None, "not a key");
    }

    #[test]
    fn saved_keys_win_over_setx_and_reach_the_brain() {
        let mut keys = Keys::default();
        assert!(keys.set("GEMINI_API_KEY", "  gemini-key-0123456789  "));
        assert!(!keys.set("OPENAI_API_KEY", "x"));
        let back = Keys::from_json(&keys.to_json());
        assert_eq!(back, keys);
        assert_eq!(Keys::from_json(b"garbage"), Keys::default());
        let process = env(&[("GEMINI_API_KEY", "old"), ("OPENROUTER_API_KEY", "or")]);
        let all = merged(&keys, &process);
        assert_eq!(all("GEMINI_API_KEY").as_deref(), Some("gemini-key-0123456789"));
        assert_eq!(all("OPENROUTER_API_KEY").as_deref(), Some("or"));
        assert!(voice_ready(&all) && model_ready(&all));
        drop(all);
        assert_eq!(
            keys.env_pairs(),
            vec![("GEMINI_API_KEY".to_string(), "gemini-key-0123456789".to_string())]
        );
        keys.0.insert("PATH".into(), "evil".into());
        assert_eq!(keys.env_pairs().len(), 1, "only provider keys reach the brain");
        keys.remove("GEMINI_API_KEY");
        assert_eq!(keys.get("GEMINI_API_KEY"), None);
    }

    #[test]
    fn settings_says_what_a_key_does() {
        let none = env(&[]);
        let gemini = &PROVIDERS[0];
        let openrouter = PROVIDERS.iter().find(|p| p.name == "OpenRouter").unwrap();
        assert!(key_status(gemini, &Keys::default(), &none).contains("No key yet"));
        assert!(key_status(gemini, &Keys::default(), &none).contains("also turns on voice"));
        assert!(key_status(openrouter, &Keys::default(), &none).contains("free Gemini key"));
        let mut keys = Keys::default();
        keys.set("GEMINI_API_KEY", "gemini-key-0123456789");
        assert!(key_status(gemini, &keys, &none).starts_with("A key is saved"));
        assert!(key_status(openrouter, &keys, &none).ends_with("Voice is ready."));
        let setx = env(&[("OPENROUTER_API_KEY", "sk-or-1")]);
        assert!(key_status(openrouter, &Keys::default(), &setx).contains("setx"));
        for p in PROVIDERS {
            assert!(p.url.starts_with("https://"), "{}", p.name);
            assert!(MODEL_KEYS.contains(&p.env), "{}", p.name);
        }
    }

    #[test]
    fn the_chosen_shortcut_is_tried_first_then_the_others() {
        let labels = |o: Vec<Hotkey>| o.iter().map(|h| h.label).collect::<Vec<_>>();
        assert_eq!(labels(hotkey_order(None)), ["Ctrl+Space", "Ctrl+Alt+Space", "F9"]);
        assert_eq!(labels(hotkey_order(Some("F9"))), ["F9", "Ctrl+Space", "Ctrl+Alt+Space"]);
        assert_eq!(labels(hotkey_order(Some("nope"))).len(), 3);
        assert!(welcome("F9", false).contains("Hold F9"));
        assert!(welcome("F9", true).contains("Press F9 once"));
        assert!(welcome("", true).contains("Click the Windolive icon"));
        assert!(welcome("Ctrl+Space", false).contains("^"));
    }

    #[test]
    fn the_planner_is_the_chosen_model_or_the_best_with_a_key() {
        let gemini = env(&[("GEMINI_API_KEY", "g")]);
        assert_eq!(planner(None, &gemini).as_deref(), Some("gemini:gemini-4-carbon"));
        assert_eq!(
            planner(Some("gemini:gemini-3.8-flash"), &gemini).as_deref(),
            Some("gemini:gemini-3.8-flash")
        );
        // A chosen model whose company has no key falls back to one that has.
        assert_eq!(
            planner(Some("openai:gpt-6-luna"), &gemini).as_deref(),
            Some("gemini:gemini-4-carbon")
        );
        let both = env(&[("GEMINI_API_KEY", "g"), ("OPENROUTER_API_KEY", "o")]);
        assert_eq!(
            planner(None, &both).as_deref(),
            Some("openrouter:anthropic/claude-sonnet-5.5")
        );
        // The person's own setx choice stands when nothing is chosen here.
        let named = env(&[("GEMINI_API_KEY", "g"), ("WINDOLIVE_PROVIDER", "ollama:x")]);
        assert_eq!(planner(None, &named), None);
        assert_eq!(
            planner(Some("gemini:gemini-3.8-flash"), &named).as_deref(),
            Some("gemini:gemini-3.8-flash")
        );
        assert_eq!(planner(None, &env(&[])), None);
        for p in PROVIDERS {
            assert!(
                !p.models.is_empty() && p.models[0].1.contains("recommended"),
                "{}",
                p.name
            );
        }
    }

    #[test]
    fn model_names_are_short_and_every_model_has_a_note() {
        for p in PROVIDERS {
            for (spec, name) in p.models {
                assert!(name.len() <= 34, "{name} is too long for the model box");
                assert!(!model_note(spec).is_empty(), "{spec} has no note");
            }
        }
    }

    #[test]
    fn voice_and_speed_go_to_the_brain() {
        let gemini = env(&[("GEMINI_API_KEY", "AIza-x")]);
        let openai = env(&[("OPENAI_API_KEY", "sk-x")]);
        let claude = env(&[("ANTHROPIC_API_KEY", "sk-ant-x")]);
        assert_eq!(voices(&gemini)[1].0, "Kore");
        assert_eq!(voices(&openai)[1].0, "marin");
        assert!(voices(&claude).is_empty(), "no live model, no voice to pick");
        let s = Settings {
            voice: Some("Kore".into()),
            speed: Some("fast".into()),
            ..Default::default()
        };
        assert_eq!(
            live_style(&s, &gemini),
            vec![
                ("WINDOLIVE_LIVE_VOICE".to_string(), "Kore".to_string()),
                ("WINDOLIVE_LIVE_SPEED".to_string(), "fast".to_string())
            ]
        );
        // A Gemini voice saved, then only an OpenAI key: the voice is left out.
        assert_eq!(live_style(&s, &openai).len(), 1);
        let normal = Settings {
            speed: Some("normal".into()),
            ..Default::default()
        };
        assert!(live_style(&normal, &gemini).is_empty());
    }

    #[test]
    fn arabic_reads_right_to_left() {
        assert!(right_to_left("افتح المفكرة"));
        assert!(!right_to_left("Working: «افتح»"));
        assert!(right_to_left("  123 שלום"));
        assert!(!right_to_left("open notepad"));
        assert!(!right_to_left(""));
    }

    #[test]
    fn a_tap_is_not_speech() {
        assert!(!speech_long_enough(&[0; 2 * 24_000 / 10])); // 100 ms
        assert!(speech_long_enough(&[0; 2 * 24_000 / 2])); // 500 ms
    }

    #[test]
    fn the_overlay_shows_what_happens_in_words() {
        assert_eq!(overlay_line("task: open notepad").unwrap(), "Working on: open notepad");
        assert_eq!(
            overlay_line("step 2: would click at 640, 360").unwrap(),
            "Would click at 640, 360"
        );
        assert_eq!(
            overlay_line("step 1: type \"hi\" (done)").unwrap(),
            "Type \"hi\" (done)"
        );
        assert_eq!(overlay_line("status: Listening"), None);
        assert_eq!(overlay_line("status: Thinking").unwrap(), "Thinking");
        assert!(overlay_line("error: No speech heard").unwrap().contains("Microphone"));
        assert_eq!(overlay_line("error: Still transcribing").unwrap(), "Still transcribing");
        assert_eq!(overlay_line("nothing"), None);
        let long = format!("task: {}", "a".repeat(300));
        assert_eq!(overlay_line(&long).unwrap().chars().count(), OVERLAY_CHARS);
        assert_eq!(fit("مرحبا"), "مرحبا", "Arabic is cut on characters, never bytes");
    }

    #[test]
    fn the_last_line_says_how_it_ended() {
        assert_eq!(finished_line(&Ok(()), true), "Done");
        assert!(finished_line(&Ok(()), false).contains("preview"));
        assert_eq!(
            finished_line(&Err("stopped by you\nmore".into()), true),
            "stopped by you"
        );
        assert_eq!(
            finished_line(&Err("timed out\nmore".into()), true),
            fit(PROBLEM_OFFLINE)
        );
    }

    #[test]
    fn the_icon_has_the_sizes_windows_asks_for() {
        for size in [16, 20, 24, 32, 48, 256] {
            let image = ico_image(ICON, size).unwrap();
            assert!(
                image.starts_with(b"\x89PNG") || image.starts_with(&[40, 0, 0, 0]),
                "size {size}"
            );
        }
        // Between sizes: the next larger one.
        let png = ico_image(ICON, 30).unwrap();
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 32);
        assert_eq!(ico_image(b"not an icon", 16), None);
    }
    #[test]
    fn live_is_the_default_when_a_key_can_run_it() {
        let none = |_: &str| None;
        let gemini = |n: &str| (n == "GEMINI_API_KEY").then(|| "AIza-test-key-1234567890".to_string());
        let openai = |n: &str| (n == "OPENAI_API_KEY").then(|| "sk-test-key-1234567890".to_string());
        let s = Settings::default();
        assert_eq!(talk(&s, &gemini), Talk::Live(None));
        assert_eq!(talk(&s, &openai), Talk::Live(Some("openai-realtime".into())));
        assert_eq!(talk(&s, &none), Talk::Hold, "no live key: push to talk");
        let hold = Settings {
            talk: Some("hold".into()),
            ..Settings::default()
        };
        assert_eq!(talk(&hold, &gemini), Talk::Hold, "the person's choice wins");
    }

    #[test]
    fn only_risky_steps_ask_unless_careful() {
        assert_eq!(ask_unknown_focus(&Settings::default()).1, "false");
        let careful = Settings {
            careful: true,
            ..Settings::default()
        };
        assert_eq!(ask_unknown_focus(&careful).1, "true");
    }

    #[test]
    fn the_conversation_shows_on_the_bar() {
        assert_eq!(overlay_line("you: open notepad").as_deref(), Some("You: open notepad"));
        assert_eq!(
            overlay_line("agent: Opening Notepad").as_deref(),
            Some("Opening Notepad")
        );
        assert_eq!(overlay_line("live: on"), None);
    }

    #[test]
    fn old_settings_files_still_load() {
        let dir = std::env::temp_dir().join(format!("wl-settings-{}", std::process::id()));
        let path = dir.join("app.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, r#"{"drive":true,"welcomed":true}"#).unwrap();
        let s = Settings::load(&path);
        assert_eq!((s.drive, s.talk, s.careful), (Some(true), None, false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_agents_own_voice_does_not_answer_itself() {
        let t0 = std::time::Instant::now();
        let quiet: Vec<u8> = std::iter::repeat_n(500i16.to_le_bytes(), 2400).flatten().collect();
        let loud: Vec<u8> = (0..2400)
            .flat_map(|i| (if i % 2 == 0 { 9000i16 } else { -9000 }).to_le_bytes())
            .collect();
        let ms = std::time::Duration::from_millis;
        let say = |g: &mut MicGate, pcm: &Vec<u8>, talking, deaf, at| {
            let h = g.chunk(pcm.clone(), talking, deaf, t0 + ms(at));
            (h.send.len(), h.barge_in)
        };
        let one = quiet.len();
        let mut g = MicGate::default();
        assert_eq!(
            say(&mut g, &quiet, false, false, 0),
            (one, false),
            "the agent is quiet: all of it"
        );
        assert_eq!(say(&mut g, &quiet, true, false, 0), (0, false), "its echo stays out");
        // One loud moment (a click, a ding) does not cut the agent off.
        assert_eq!(say(&mut g, &loud, true, false, 100), (0, false));
        assert_eq!(say(&mut g, &quiet, true, false, 200), (0, false));
        // A person who goes on does, and the first of it is not lost.
        assert_eq!(say(&mut g, &loud, true, false, 300), (0, false));
        assert_eq!(say(&mut g, &loud, true, false, 400), (2 * one, true));
        assert_eq!(
            say(&mut g, &quiet, true, false, 900),
            (one, false),
            "open for the rest of the sentence"
        );
        assert_eq!(say(&mut g, &quiet, true, false, 4000), (0, false));
        // A question just opened: whatever is loud now is Windows.
        for at in [5000, 5100, 5200] {
            assert_eq!(say(&mut g, &loud, true, true, at), (0, false));
        }
        // The agent stops while the person starts: nothing is lost.
        assert_eq!(say(&mut g, &loud, true, false, 6000), (0, false));
        assert_eq!(say(&mut g, &loud, false, false, 6100), (2 * one, false));
        // The log says how much was kept out (seven pieces of 100 ms), once.
        let line = g.unsent_line().unwrap();
        assert!(line.starts_with("microphone: 0.7 s not sent"), "{line}");
        assert_eq!(g.unsent_line(), None);
        assert_eq!(pcm_duration(48_000), std::time::Duration::from_secs(1));
    }
    #[test]
    fn a_voice_starts_with_a_little_in_hand_and_never_waits_long() {
        let t0 = std::time::Instant::now();
        let ms = std::time::Duration::from_millis;
        let piece = vec![0u8; 1920]; // 40 ms
        let mut c = Cushion::default();
        assert_eq!(c.ready(false, t0), None);
        for _ in 0..3 {
            assert_eq!(c.push(&piece, false, t0), None);
        }
        assert!(c.holds());
        assert_eq!(c.push(&piece, false, t0).map(|p| p.len()), Some(4 * 1920));
        assert!(!c.holds());
        assert_eq!(
            c.push(&piece, true, t0).map(|p| p.len()),
            Some(1920),
            "it plays: straight on"
        );
        // A short word alone.
        assert_eq!(c.push(&piece, false, t0), None);
        assert_eq!(c.ready(false, t0 + ms(100)), None);
        assert_eq!(c.ready(false, t0 + ms(170)).map(|p| p.len()), Some(1920));
        c.push(&piece, false, t0);
        c.clear();
        assert_eq!(c.ready(false, t0 + ms(500)), None);
    }

    #[test]
    fn the_question_is_shown_in_plain_words() {
        let p = question_parts(
            "أضغط زر «إرسال»؟\nهذا يرسل شي لغيرك.\nطلبك: «رد على أحمد»",
            "WhatsApp",
            true,
        );
        assert_eq!(p.step, "أضغط زر «إرسال»؟");
        assert_eq!(p.more, "هذا يرسل شي لغيرك.\nطلبك: «رد على أحمد»");
        assert_eq!(
            (p.front.as_str(), p.yes, p.no),
            ("النافذة اللي قدامك: WhatsApp", "نعم", "لا")
        );
        let p = question_parts("Click “Send”?", &format!("a\u{202e}{}", "x".repeat(200)), false);
        assert_eq!((p.more.as_str(), p.yes), ("", "Yes"));
        assert!(!p.front.contains('\u{202e}') && p.front.chars().count() < 90);
    }

    #[test]
    fn microphone_problems_are_said_plainly() {
        assert!(mic_open_error(4).contains("busy"));
        assert!(mic_open_error(2).contains("No microphone"));
        assert!(mic_open_error(11).contains("code 11"));
        assert!(digital_silence(&[0; 4800]));
        assert!(!digital_silence(&[0, 0, 1, 0]));
        assert!(!digital_silence(&[]));
    }
    #[test]
    fn a_long_note_breaks_between_words_and_can_be_broken_again() {
        let count = |t: &str| t.chars().count() as i32;
        let note = "ويكتب ردوده في الشريط";
        let once = break_lines(note, 15, count);
        assert_eq!(once, "ويكتب ردوده في \r\nالشريط");
        assert_eq!(break_lines(&once, 10, count), "ويكتب \r\nردوده في \r\nالشريط");
        assert_eq!(break_lines(&once, 99, count), note);
        assert_eq!(break_lines("a verylongword b", 4, count), "a \r\nverylongword \r\nb");
        assert_eq!(break_lines("", 4, count), "");
    }

    #[test]
    fn the_split_brain_upgrade_moves_only_the_old_default() {
        let mut old = Settings {
            model: Some("gemini:gemini-3.8-flash".into()),
            ..Settings::default()
        };
        assert!(upgrade(&mut old));
        assert_eq!(old.model.as_deref(), Some("gemini:gemini-4-carbon"));
        assert!(!upgrade(&mut old), "once");
        let mut argon = Settings {
            model: Some("gemini:gemini-4-argon".into()),
            split_brain: true,
            ..Settings::default()
        };
        assert!(
            upgrade(&mut argon),
            "a retired model moves even after the split-brain upgrade"
        );
        assert_eq!(argon.model.as_deref(), Some("gemini:gemini-4-carbon"));
        let mut chosen = Settings {
            model: Some("gemini:gemini-3.5-flash-lite".into()),
            ..Settings::default()
        };
        upgrade(&mut chosen);
        assert_eq!(chosen.model.as_deref(), Some("gemini:gemini-3.5-flash-lite"));
        let gemini = |n: &str| (n == "GEMINI_API_KEY").then(|| "AIza-test-key-1234567890".to_string());
        assert_eq!(verifier(&gemini), Some("gemini-decision"));
        assert_eq!(verifier(&|_: &str| None), None);
    }
}
