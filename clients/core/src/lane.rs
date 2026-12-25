//! The voice lane: the brain's socket and the sound of a Live conversation,
//! on a thread of their own.
//!
//! The session runs commands, grabs the screen and shows dialogs in one
//! loop, one thing at a time. The agent's voice used to pass through that
//! loop too, so it stopped whenever a command took a moment and for as long
//! as a question was on screen. Here the voice goes from the socket straight
//! to the speaker, and the microphone straight to the socket, whatever the
//! session is doing; everything else is handed to the session in order.
//!
//! The microphone opens when the person starts the conversation, while the
//! brain and the live model are still being connected ([`Voice`]). What is
//! said meanwhile stays here, in memory, and goes out first once Live is on.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::media::{self, MediaKind};
use crate::protocol::BrainEvent;
use crate::session::AUDIO_CHUNK_BYTES;
use crate::transport::{Incoming, Transport};

/// The microphone and the speaker. Made and used on the lane's thread only.
pub trait LiveAudio {
    /// What the microphone heard since the last call (PCM16 24 kHz mono),
    /// ready to send. Called about a hundred times a second.
    fn mic(&mut self) -> Vec<u8>;
    /// The agent's voice (PCM16 24 kHz mono), after what already plays.
    fn play(&mut self, pcm: &[u8]);
    /// Stop now and drop what is queued.
    fn flush(&mut self);
    /// A question was put to the person (true), or the brain is not waiting
    /// for its answer any more (false): the user said "stop", or its time
    /// ran out. The session is busy showing that very question, so only the
    /// lane hears this in time to take it off the screen.
    fn question(&mut self, _waiting: bool) {}
}

/// Opens the sound devices, on the lane's thread.
pub type OpenAudio = Box<dyn FnOnce() -> Result<Box<dyn LiveAudio>, String> + Send>;

/// The longest the socket is waited on before the microphone gets a turn.
const TICK: Duration = Duration::from_millis(10);
/// What is kept of the speech before Live is on: the last 30 s (PCM16 24 kHz mono).
const EARLY_BYTES: usize = 30 * 24_000 * 2;
/// How long the end of a lane waits for its thread.
const END_WAIT: Duration = Duration::from_secs(2);

/// The brain's status while a question waits for the person.
const ASKING_LABEL: &str = "Waiting for you";

enum Out {
    Text(String),
    Binary(Vec<u8>),
    Hush,
    Stop,
}

/// The session's end of the lane: a transport like the socket itself.
pub struct Lane {
    out: Sender<Out>,
    inbox: Receiver<Result<Incoming, String>>,
    reason: Arc<Mutex<Option<String>>>,
    ended: Receiver<()>,
}

/// Silences the agent for good, from the session's side (Esc twice, the end
/// of the conversation).
#[derive(Clone)]
pub struct Hush(Sender<Out>);

impl Hush {
    pub fn now(&self) {
        let _ = self.0.send(Out::Hush);
    }
}

/// The socket, and the session's clock for the time stamps.
type Link = (Box<dyn Transport + Send>, Instant);

/// A voice lane that has no socket yet: the devices open and the microphone
/// is heard while the rest connects. Dropped before [`Voice::join`], or no
/// longer wanted: the devices close and what was heard is gone.
pub struct Voice {
    /// Before `lane`, so it drops first: that ends the wait of the thread,
    /// whose end the drop of `lane` waits for.
    link: Sender<Link>,
    lane: Lane,
    opened: Receiver<Result<(), String>>,
    ready: Option<Result<(), String>>,
}

impl Voice {
    /// Open the devices on the lane's own thread; returns at once. `wanted`:
    /// false once the person ended the conversation, asked until the socket
    /// is there (from then on the session ends the lane).
    pub fn open(open: OpenAudio, wanted: Box<dyn Fn() -> bool + Send>) -> Result<Voice, String> {
        let (out, from_session) = channel();
        let (to_session, inbox) = channel();
        let (opened, open_result) = channel();
        let (link, socket) = channel();
        let (end, ended) = channel();
        let reason = Arc::new(Mutex::new(None));
        let why = reason.clone();
        std::thread::Builder::new()
            .name("windolive-voice".into())
            .spawn(move || {
                match open() {
                    Ok(mut audio) => {
                        let _ = opened.send(Ok(()));
                        let mut early = Early::default();
                        if let Some((t, started)) = wait_for_link(&mut *audio, &mut early, &socket, &*wanted) {
                            run(t, audio, early, started, &from_session, &to_session, &why);
                        }
                    }
                    Err(e) => {
                        let _ = opened.send(Err(e));
                    }
                }
                let _ = end.send(());
            })
            .map_err(|e| format!("voice: {e}"))?;
        Ok(Voice {
            lane: Lane {
                out,
                inbox,
                reason,
                ended,
            },
            link,
            opened: open_result,
            ready: None,
        })
    }

    /// Waits until the devices are open; the error of an `open` that failed.
    pub fn ready(&mut self) -> Result<(), String> {
        let opened = &self.opened;
        self.ready
            .get_or_insert_with(|| {
                opened
                    .recv()
                    .unwrap_or_else(|_| Err("voice: its thread ended at once".into()))
            })
            .clone()
    }

    /// Take over `t`. `started`: the session's clock, for the time stamps.
    /// An `open` that failed is this function's error, and `t` is closed.
    pub fn join(mut self, t: Box<dyn Transport + Send>, started: Instant) -> Result<Lane, String> {
        self.ready()?;
        // Not wanted any more: `t` closes here, and the lane reads as closed.
        let _ = self.link.send((t, started));
        Ok(self.lane)
    }
}

/// What was heard before Live is on.
#[derive(Default)]
struct Early(Vec<u8>);

impl Early {
    fn keep(&mut self, pcm: &[u8]) {
        self.0.extend_from_slice(&pcm[..pcm.len() & !1]);
        let over = self.0.len().saturating_sub(EARLY_BYTES);
        self.0.drain(..over);
    }
}

/// Listens until the socket is there. `None`: it will not come.
fn wait_for_link(
    audio: &mut dyn LiveAudio,
    early: &mut Early,
    socket: &Receiver<Link>,
    wanted: &dyn Fn() -> bool,
) -> Option<Link> {
    while wanted() {
        early.keep(&audio.mic());
        match socket.recv_timeout(TICK) {
            Ok(link) => return Some(link),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

impl Lane {
    pub fn hush(&self) -> Hush {
        Hush(self.out.clone())
    }
}

fn run(
    mut t: Box<dyn Transport + Send>,
    mut audio: Box<dyn LiveAudio>,
    early: Early,
    started: Instant,
    from_session: &Receiver<Out>,
    to_session: &Sender<Result<Incoming, String>>,
    reason: &Mutex<Option<String>>,
) {
    let mut on = false; // Live is on: only then does the microphone go out
    let mut early = Some(early); // until Live is on for the first time
    let mut hushed = false;
    let mut seq = 0u32;
    let mut asking = false;
    loop {
        // What the session sends, in its order, before anything else.
        loop {
            let sent = match from_session.try_recv() {
                Ok(Out::Text(s)) => t.send_text(s),
                Ok(Out::Binary(b)) => t.send_binary(b),
                Ok(Out::Hush) => {
                    hushed = true;
                    early = None;
                    audio.flush();
                    Ok(())
                }
                Ok(Out::Stop) | Err(TryRecvError::Disconnected) => {
                    audio.flush();
                    return;
                }
                Err(TryRecvError::Empty) => break,
            };
            if let Err(e) = sent {
                let _ = to_session.send(Err(e));
                return;
            }
        }
        // Heard before Live is on: kept, and sent first once it is. Heard
        // after it ended: dropped, never sent.
        let mut pcm = audio.mic();
        if let Some(mut before) = early.take() {
            before.keep(&pcm);
            if on {
                pcm = before.0;
            } else {
                early = Some(before);
            }
        }
        if on && !hushed {
            for chunk in pcm[..pcm.len() & !1].chunks(AUDIO_CHUNK_BYTES) {
                seq = seq.wrapping_add(1);
                let frame = media::encode(MediaKind::AudioIn, started.elapsed().as_secs_f64(), seq, chunk);
                if let Err(e) = t.send_binary(frame) {
                    let _ = to_session.send(Err(e));
                    return;
                }
            }
        }
        let got = match t.recv(TICK) {
            Ok(None) => continue,
            Ok(Some(m)) => m,
            Err(e) => {
                let _ = to_session.send(Err(e));
                return;
            }
        };
        match &got {
            Incoming::Binary(b) => {
                if let Ok((MediaKind::VoiceOut, _, _, pcm)) = media::decode(b)
                    && !hushed
                {
                    audio.play(pcm);
                }
                continue; // the brain sends no other binary
            }
            Incoming::Text(s) if s.contains("\"live.") => match BrainEvent::parse(s) {
                Ok(BrainEvent::LiveState(l)) => {
                    on = l.on;
                    if !on {
                        audio.flush();
                    }
                }
                // The person talked over the agent: its voice stops now.
                Ok(BrainEvent::LiveActivity(a)) if a.interrupted => audio.flush(),
                _ => {}
            },
            Incoming::Text(s) if s.contains("\"confirm.request\"") => {
                asking = true;
                audio.question(true);
            }
            Incoming::Text(s) if asking && s.contains("\"computer.label.updated\"") => {
                if let Ok(BrainEvent::Label(l)) = BrainEvent::parse(s)
                    && l.label != ASKING_LABEL
                {
                    asking = false;
                    audio.question(false);
                }
            }
            Incoming::Text(_) => {}
            Incoming::Closed => {
                audio.question(false);
                if let Ok(mut r) = reason.lock() {
                    *r = t.close_reason();
                }
                let _ = to_session.send(Ok(got));
                return;
            }
        }
        if to_session.send(Ok(got)).is_err() {
            return;
        }
    }
}

impl Transport for Lane {
    fn send_text(&mut self, text: String) -> Result<(), String> {
        self.out.send(Out::Text(text)).map_err(|_| self.gone())
    }
    fn send_binary(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.out.send(Out::Binary(bytes)).map_err(|_| self.gone())
    }
    fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, String> {
        match self.inbox.recv_timeout(timeout) {
            Ok(m) => m.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Ok(Some(Incoming::Closed)),
        }
    }
    fn close_reason(&self) -> Option<String> {
        self.reason.lock().ok().and_then(|r| r.clone())
    }
}

impl Lane {
    /// Why nothing can be sent any more: the socket's own error if the
    /// session has not read it yet.
    fn gone(&self) -> String {
        self.inbox
            .try_iter()
            .find_map(Result::err)
            .unwrap_or_else(|| "the brain closed the connection".into())
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        // What was sent before goes out first; the devices are closed when
        // this returns, so the next conversation can open them.
        let _ = self.out.send(Out::Stop);
        let _ = self.ended.recv_timeout(END_WAIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{MemTransport, mem_pair};
    use serde_json::json;

    #[derive(Default)]
    struct Heard {
        played: Vec<u8>,
        flushes: usize,
        mic: Vec<Vec<u8>>,
        questions: Vec<bool>,
        dropped: bool,
    }
    struct Fake(Arc<Mutex<Heard>>);
    impl LiveAudio for Fake {
        fn mic(&mut self) -> Vec<u8> {
            self.0.lock().unwrap().mic.pop().unwrap_or_default()
        }
        fn play(&mut self, pcm: &[u8]) {
            self.0.lock().unwrap().played.extend_from_slice(pcm);
        }
        fn flush(&mut self) {
            self.0.lock().unwrap().flushes += 1;
        }
        fn question(&mut self, waiting: bool) {
            self.0.lock().unwrap().questions.push(waiting);
        }
    }
    impl Drop for Fake {
        fn drop(&mut self) {
            self.0.lock().unwrap().dropped = true;
        }
    }

    fn lane() -> (Lane, MemTransport, Arc<Mutex<Heard>>) {
        let (client, brain) = mem_pair();
        let heard: Arc<Mutex<Heard>> = Arc::default();
        let h = heard.clone();
        let voice = Voice::open(Box::new(move || Ok(Box::new(Fake(h)) as _)), Box::new(|| true)).unwrap();
        (voice.join(Box::new(client), Instant::now()).unwrap(), brain, heard)
    }

    /// The person speaks, and it is read off the microphone.
    fn speak(heard: &Mutex<Heard>, pcm: Vec<u8>) {
        heard.lock().unwrap().mic.push(pcm);
        until("heard", || heard.lock().unwrap().mic.is_empty());
    }

    fn sent(brain: &mut MemTransport, bytes: usize) -> Vec<u8> {
        let mut got = Vec::new();
        let end = Instant::now() + Duration::from_secs(3);
        while got.len() < bytes && Instant::now() < end {
            if let Some(Incoming::Binary(b)) = brain.recv(Duration::from_millis(50)).unwrap() {
                let (kind, _, _, pcm) = media::decode(&b).unwrap();
                assert_eq!(kind, MediaKind::AudioIn);
                assert!(pcm.len() <= AUDIO_CHUNK_BYTES);
                got.extend_from_slice(pcm);
            }
        }
        got
    }

    fn live(on: bool) -> String {
        event("live.state", json!({"on": on, "provider": "fake"}))
    }

    #[test]
    fn what_is_said_while_it_connects_goes_out_first_once_live_is_on() {
        let (client, mut brain) = mem_pair();
        let heard: Arc<Mutex<Heard>> = Arc::default();
        let h = heard.clone();
        let mut voice = Voice::open(Box::new(move || Ok(Box::new(Fake(h)) as _)), Box::new(|| true)).unwrap();
        voice.ready().unwrap();
        speak(&heard, vec![1; 6000]); // no socket yet
        speak(&heard, vec![2; 2]);
        let _lane = voice.join(Box::new(client), Instant::now()).unwrap();
        speak(&heard, vec![3; 2]); // connected, the live model not yet
        assert_eq!(
            brain.recv(Duration::from_millis(50)).unwrap(),
            None,
            "nothing before Live is on"
        );
        brain.send_text(live(true)).unwrap();
        let mut want = vec![1; 6000];
        want.extend([2, 2, 3, 3]);
        assert_eq!(sent(&mut brain, want.len()), want);
        speak(&heard, vec![4; 2]);
        assert_eq!(sent(&mut brain, 2), [4, 4], "and then as it is said");
        // Live ended: what is heard now is never sent, not even when it is on again.
        brain.send_text(live(false)).unwrap();
        until("off", || heard.lock().unwrap().flushes == 1);
        speak(&heard, vec![5; 2]);
        std::thread::sleep(Duration::from_millis(30));
        brain.send_text(live(true)).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        speak(&heard, vec![6; 2]);
        assert_eq!(sent(&mut brain, 2), [6, 6]);
    }

    #[test]
    fn only_the_last_half_minute_is_kept() {
        let mut early = Early::default();
        early.keep(&vec![1; EARLY_BYTES]);
        early.keep(&[2, 2, 2, 2, 9]); // half a sample is no sound
        assert_eq!(early.0.len(), EARLY_BYTES);
        assert_eq!(early.0[EARLY_BYTES - 5..], [1, 2, 2, 2, 2]);
    }

    #[test]
    fn a_conversation_that_never_connects_closes_the_microphone_and_sends_nothing() {
        // The brain could not be reached: the voice is dropped.
        let heard: Arc<Mutex<Heard>> = Arc::default();
        let h = heard.clone();
        let voice = Voice::open(Box::new(move || Ok(Box::new(Fake(h)) as _)), Box::new(|| true)).unwrap();
        drop(voice);
        assert!(heard.lock().unwrap().dropped);
        // The person ended it while it was still connecting: at once.
        let (client, mut brain) = mem_pair();
        let heard: Arc<Mutex<Heard>> = Arc::default();
        let (h, wanted) = (heard.clone(), Arc::new(Mutex::new(true)));
        let w = wanted.clone();
        let mut voice = Voice::open(
            Box::new(move || Ok(Box::new(Fake(h)) as _)),
            Box::new(move || *w.lock().unwrap()),
        )
        .unwrap();
        voice.ready().unwrap();
        speak(&heard, vec![1; 4]);
        *wanted.lock().unwrap() = false;
        until("closed", || heard.lock().unwrap().dropped);
        let mut lane = voice.join(Box::new(client), Instant::now()).unwrap();
        assert_eq!(lane.recv(Duration::from_secs(1)).unwrap(), Some(Incoming::Closed));
        assert!(!matches!(
            brain.recv(Duration::from_millis(20)),
            Ok(Some(Incoming::Binary(_)))
        ));
    }

    #[test]
    fn a_stop_before_live_is_on_forgets_what_was_said() {
        let (lane, mut brain, heard) = lane();
        speak(&heard, vec![1; 4]);
        lane.hush().now();
        until("hushed", || heard.lock().unwrap().flushes == 1);
        brain.send_text(live(true)).unwrap();
        assert_eq!(brain.recv(Duration::from_millis(80)).unwrap(), None);
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(3);
        while !f() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn event(kind: &str, data: serde_json::Value) -> String {
        json!({"v": 1, "type": kind, "id": "b1", "session": "s", "ts": 0.0, "data": data}).to_string()
    }

    fn voice(n: u8) -> Vec<u8> {
        media::encode(MediaKind::VoiceOut, 1.0, u32::from(n), &[n, n])
    }

    #[test]
    fn the_voice_plays_while_the_session_is_busy() {
        let (mut lane, mut brain, heard) = lane();
        // The session runs a command or shows a question: it reads nothing.
        for n in 1..=5 {
            brain.send_binary(voice(n)).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        until("played", || {
            heard.lock().unwrap().played == [1, 1, 2, 2, 3, 3, 4, 4, 5, 5]
        });
        // The voice never reaches the session; its messages do, in order.
        brain.send_text("one".into()).unwrap();
        brain.send_text("two".into()).unwrap();
        for want in ["one", "two"] {
            assert_eq!(
                lane.recv(Duration::from_secs(1)).unwrap(),
                Some(Incoming::Text(want.into()))
            );
        }
    }

    #[test]
    fn the_microphone_goes_out_only_while_live_is_on() {
        let (_lane, mut brain, heard) = lane();
        heard.lock().unwrap().mic.push(vec![7; 4]);
        until("read", || heard.lock().unwrap().mic.is_empty());
        assert_eq!(brain.recv(Duration::from_millis(50)).unwrap(), None);
        brain
            .send_text(event("live.state", json!({"on": true, "provider": "fake"})))
            .unwrap();
        until("on", || {
            heard.lock().unwrap().mic.push(vec![9; 4]);
            true
        });
        std::thread::sleep(Duration::from_millis(60));
        heard.lock().unwrap().mic.push(vec![8; 4]);
        let end = Instant::now() + Duration::from_secs(2);
        let mut sent = Vec::new();
        while sent != [8; 4] && Instant::now() < end {
            if let Some(Incoming::Binary(b)) = brain.recv(Duration::from_millis(50)).unwrap() {
                let (kind, _, _, pcm) = media::decode(&b).unwrap();
                assert_eq!(kind, MediaKind::AudioIn);
                sent = pcm.to_vec();
            }
        }
        assert_eq!(sent, [8; 4]);
    }

    #[test]
    fn a_question_is_taken_back_while_the_session_is_still_showing_it() {
        let (_lane, mut brain, heard) = lane(); // the session reads nothing: it is in the dialog
        let mut say = |kind: &str, data| brain.send_text(event(kind, data)).unwrap();
        let label = |l: &str| json!({"label": l});
        say("computer.label.updated", label("Working"));
        say("computer.label.updated", label("Waiting for you"));
        say(
            "confirm.request",
            json!({"confirm_id": "k", "summary": "x", "countdown_s": 60}),
        );
        say("computer.label.updated", label("Waiting for you"));
        say("computer.label.updated", label("Paused")); // "stop", said out loud
        say("computer.label.updated", label("Listening"));
        until("taken back", || heard.lock().unwrap().questions == [true, false]);
    }

    #[test]
    fn talking_over_the_agent_and_the_end_stop_its_voice() {
        let (lane, mut brain, heard) = lane();
        let talked_over = json!({"who": "agent", "active": false, "interrupted": true});
        brain.send_text(event("live.activity", talked_over)).unwrap();
        until("flushed", || heard.lock().unwrap().flushes == 1);
        brain.send_binary(voice(1)).unwrap();
        until("the next answer plays", || heard.lock().unwrap().played.len() == 2);
        // Esc twice: nothing more is played, even what arrives later.
        lane.hush().now();
        until("hushed", || heard.lock().unwrap().flushes == 2);
        brain.send_binary(voice(2)).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(heard.lock().unwrap().played.len(), 2);
    }

    #[test]
    fn the_end_sends_what_was_asked_and_closes_the_devices() {
        let (mut lane, mut brain, heard) = lane();
        let hush = lane.hush();
        lane.send_text("bye".into()).unwrap();
        drop(lane);
        assert!(heard.lock().unwrap().dropped, "the microphone is free again");
        assert_eq!(
            brain.recv(Duration::from_secs(1)).unwrap(),
            Some(Incoming::Text("bye".into()))
        );
        hush.now(); // harmless after the end
    }

    #[test]
    fn a_closed_brain_and_a_missing_microphone_are_said() {
        let (mut lane, brain, _heard) = lane();
        drop(brain);
        assert_eq!(lane.recv(Duration::from_secs(1)).unwrap(), Some(Incoming::Closed));
        let (client, _brain) = mem_pair();
        let voice = Voice::open(Box::new(|| Err("No microphone".into())), Box::new(|| true)).unwrap();
        let e = voice.join(Box::new(client), Instant::now()).err();
        assert_eq!(e.as_deref(), Some("No microphone"));
    }
}
