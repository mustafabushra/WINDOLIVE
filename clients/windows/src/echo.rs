//! The app's own voice taken out of what the microphone hears.
//!
//! Without it the app could tell the person from its own voice only by
//! loudness, so while it talked everything said at an ordinary level was
//! thrown away, and with it the start of many sentences. Here the canceller
//! gets the very sound the speaker was given, next to the microphone's, and
//! removes the one from the other; all of the rest is sent.
//!
//! The canceller is WebRTC's (AEC3), as browsers use it for calls, in Rust
//! (`sonora`). It finds the delay between speaker and microphone itself, but
//! has to begin again when that delay jumps, and a delay that differs by 10
//! or 20 ms from reply to reply was enough for the voice to come through in
//! the simulation. So the speaker never stops during a conversation
//! ([`Feed`] gives it silence between replies): one steady stream each way.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};

use crate::app::{SAMPLE_RATE, pcm_duration, rms};

/// The canceller works on pieces of 10 ms.
const FRAME: usize = SAMPLE_RATE as usize / 100;
/// The longest the microphone's last piece can be behind: later than this it
/// has stopped, and time alone says nothing about it.
const MOST_AHEAD: Duration = Duration::from_millis(500);
/// The speaker and the microphone can run on clocks of their own (a USB
/// microphone, a wireless headset). How far apart they are is the mean of this
/// many looks, one for each time the microphone hands over (30 s in all).
const DRIFT_LOOKS: u32 = 300;
/// Less than this is no drift: the looks themselves are not exact (4 ms).
const NO_DRIFT: f64 = SAMPLE_RATE as f64 / 250.0;

/// Keeps the two streams together over a long conversation, sample by sample:
/// a jump of 20 ms would make the canceller begin again.
#[derive(Default)]
struct Drift {
    looks: u32,
    sum: f64,
    /// The mean at first, and the last one's distance from it.
    first: Option<f64>,
    off: f64,
    /// Samples to take out of the speaker's stream per look (put in, below
    /// 0): what keeps the distance, and what brings it back to 0.
    steady: f64,
    back: f64,
    owed: f64,
}

impl Drift {
    /// `left`: the speaker's sound left over now. How many samples to take
    /// out of it, or to put in (below 0).
    fn look(&mut self, left: usize) -> i64 {
        self.looks += 1;
        self.sum += left as f64;
        if self.looks == DRIFT_LOOKS {
            let mean = self.sum / f64::from(self.looks);
            let off = mean - *self.first.get_or_insert(mean);
            let looks = f64::from(DRIFT_LOOKS);
            if off.abs() > NO_DRIFT || self.steady != 0.0 {
                self.steady += (off - self.off) / looks;
                self.back = off / looks / 2.0;
            }
            (self.off, self.looks, self.sum) = (off, 0, 0.0);
        }
        self.owed += self.steady + self.back;
        let whole = self.owed.trunc();
        self.owed -= whole;
        whole as i64
    }
}

/// The app's own voice on its way to the speaker, as one stream that never
/// stops: pieces of [`Feed::PIECE`], silent when there is nothing to say.
#[derive(Default)]
pub struct Feed {
    voice: VecDeque<u8>,
}

impl Feed {
    /// 20 ms of PCM16.
    pub const PIECE: usize = SAMPLE_RATE as usize / 50 * 2;
    /// How many pieces the speaker has in hand: it plays on through a busy
    /// moment of this app, and stops this late when it is told to.
    pub const AHEAD: usize = 5;

    pub fn push(&mut self, pcm: &[u8]) {
        self.voice.extend(&pcm[..pcm.len() & !1]);
    }

    /// The next piece, and whether any of it is voice.
    pub fn piece(&mut self) -> (Vec<u8>, bool) {
        let n = self.voice.len().min(Self::PIECE);
        let mut piece: Vec<u8> = self.voice.drain(..n).collect();
        piece.resize(Self::PIECE, 0);
        (piece, n > 0)
    }

    pub fn holds(&self) -> bool {
        !self.voice.is_empty()
    }

    pub fn clear(&mut self) {
        self.voice.clear();
    }
}

pub struct Echo {
    canceller: AudioProcessing,
    /// What the speaker was given, from the microphone's next sample on.
    speaker: VecDeque<i16>,
    /// Microphone sound short of a whole piece.
    rest: Vec<i16>,
    /// When the microphone last handed something over.
    heard_at: Instant,
    drift: Drift,
}

impl Echo {
    pub fn new(now: Instant) -> Echo {
        let one = StreamConfig::new(SAMPLE_RATE, 1);
        let canceller = AudioProcessing::builder()
            .config(Config {
                echo_canceller: Some(EchoCanceller::default()),
                ..Default::default()
            })
            .capture_config(one)
            .render_config(one)
            .build();
        Echo {
            canceller,
            speaker: VecDeque::new(),
            rest: Vec::new(),
            heard_at: now,
            drift: Drift::default(),
        }
    }

    /// The speaker was given `pcm`. `afresh`: it had run out (or just
    /// began), so this plays now and not after what came before.
    pub fn plays(&mut self, pcm: &[u8], afresh: bool, now: Instant) {
        if afresh {
            // What the microphone has recorded and not handed over is older.
            let late = now.saturating_duration_since(self.heard_at).min(MOST_AHEAD);
            let older = self.rest.len() + (late.as_secs_f64() * f64::from(SAMPLE_RATE)) as usize;
            self.speaker.resize(older, 0);
            self.drift = Drift::default();
        }
        self.speaker.extend(samples(pcm));
    }

    /// What the microphone heard, without the app's own voice.
    pub fn hears(&mut self, pcm: &[u8], now: Instant) -> Result<Vec<u8>, String> {
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        self.heard_at = now;
        self.rest.extend(samples(pcm));
        let whole = self.rest.len() / FRAME * FRAME;
        let mut out = Vec::with_capacity(whole * 2);
        let (mut played, mut clean) = ([0i16; FRAME], [0i16; FRAME]);
        for heard in self.rest.as_chunks::<FRAME>().0 {
            for p in &mut played {
                *p = self.speaker.pop_front().unwrap_or(0);
            }
            let failed = |e| format!("echo canceller: {e:?}");
            self.canceller.process_render_i16(&played, &mut clean).map_err(failed)?;
            self.canceller.process_capture_i16(heard, &mut clean).map_err(failed)?;
            out.extend(clean.iter().flat_map(|s| s.to_le_bytes()));
        }
        self.rest.drain(..whole);
        let out_of_step = self.drift.look(self.speaker.len());
        for _ in 0..out_of_step {
            self.speaker.pop_front();
        }
        for _ in out_of_step..0 {
            let next = self.speaker.front().copied().unwrap_or(0);
            self.speaker.push_front(next);
        }
        Ok(out)
    }
}

/// For the log, once the app is quiet: how loud the microphone was while it
/// talked, and how loud what was sent of it.
#[derive(Default)]
pub struct Levels {
    bytes: usize,
    heard: f64,
    sent: f64,
}

impl Levels {
    pub fn add(&mut self, heard: &[u8], sent: &[u8]) {
        self.bytes += heard.len();
        self.heard = self.heard.max(rms(heard));
        self.sent = self.sent.max(rms(sent));
    }

    pub fn line(&mut self) -> Option<String> {
        let l = std::mem::take(self);
        (l.bytes > 0).then(|| {
            format!(
                "microphone: {:.1} s while the agent talked, loudest {:.0}, without the agent's voice {:.0}",
                pcm_duration(l.bytes).as_secs_f64(),
                l.heard,
                l.sent
            )
        })
    }
}

fn samples(pcm: &[u8]) -> impl Iterator<Item = i16> + '_ {
    pcm.as_chunks().0.iter().map(|b| i16::from_le_bytes(*b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = SAMPLE_RATE as usize;
    /// What the microphone hands over at a time (win/app.rs BUFFER_BYTES).
    const HANDED: usize = RATE / 10;

    fn bytes(x: &[f64]) -> Vec<u8> {
        x.iter().flat_map(|v| (*v as i16).to_le_bytes()).collect()
    }

    /// Something like speech, `level` loud: syllables of a fifth of a second,
    /// each a tone of `pitch` that rises or falls, with its overtones.
    fn voice(n: usize, level: f64, pitch: f64) -> Vec<f64> {
        use std::f64::consts::TAU;
        let syllable = RATE / 5;
        let mut phase = 0.0;
        (0..n)
            .map(|i| {
                let (k, at) = ((i / syllable) as f64, (i % syllable) as f64 / syllable as f64);
                phase += pitch * (1.0 + 0.25 * (k * 2.4).sin() + 0.1 * at) / RATE as f64;
                // The overtones round a peak that moves, as vowels do.
                let peak = 900.0 + 600.0 * (k * 1.7).sin();
                let tone: f64 = (1..20)
                    .map(|h| {
                        let far = (f64::from(h) * pitch - peak) / 500.0;
                        (phase * f64::from(h) * TAU).sin() * (0.15 / f64::from(h) + (-far * far).exp())
                    })
                    .sum();
                tone * (at * TAU / 2.0).sin() * level * 0.7
            })
            .collect()
    }

    /// One conversation of `total` samples: the app says `says` from the
    /// start of each of `at`, and the speaker reaches the microphone 80 ms
    /// later, `echo` as loud. What is left of the microphone's sound, with
    /// what it heard.
    fn talk(total: usize, at: &[usize], says: &[f64], echo: f64, person: &[f64]) -> (Vec<f64>, Vec<f64>) {
        let t0 = Instant::now();
        let time = |n: usize| t0 + Duration::from_secs_f64(n as f64 / RATE as f64);
        let piece = Feed::PIECE / 2;
        let (mut feed, mut ear) = (Feed::default(), Echo::new(t0));
        let (mut speaker, mut mic, mut out) = (vec![0.0; total + RATE], Vec::new(), Vec::new());
        let (mut end, mut next, mut handed) = (0, 0, 0);
        // Looked at every 10 to 16 ms, as the lane does.
        for (turn, now) in (1000..total).step_by(300).enumerate() {
            let now = now + turn * 7 % 130;
            if next < at.len() && now >= at[next] {
                feed.push(&bytes(says));
                next += 1;
            }
            let mut afresh = end <= now;
            if afresh {
                end = now + 200;
            }
            while end < now + Feed::AHEAD * piece {
                let (pcm, _) = feed.piece();
                for (i, s) in samples(&pcm).enumerate() {
                    speaker[end + i] = f64::from(s);
                }
                ear.plays(&pcm, afresh, time(now));
                afresh = false;
                end += piece;
            }
            while handed + HANDED <= now {
                let heard: Vec<f64> = (handed..handed + HANDED)
                    .map(|i| {
                        let echoed = i.checked_sub(RATE * 80 / 1000).map_or(0.0, |j| speaker[j] * echo);
                        echoed + person.get(i).copied().unwrap_or(0.0)
                    })
                    .collect();
                let clean = ear.hears(&bytes(&heard), time(now)).unwrap();
                out.extend(samples(&clean).map(f64::from));
                mic.extend(heard);
                handed += HANDED;
            }
        }
        (mic, out)
    }

    fn level(x: &[f64]) -> f64 {
        rms(&bytes(x))
    }

    #[test]
    fn the_agents_voice_is_taken_out_and_the_persons_is_kept() {
        let says = voice(3 * RATE, 3000.0, 210.0);
        let at: Vec<usize> = (0..4).map(|k| RATE / 2 + k * 5 * RATE + k * 777).collect();
        let (mic, out) = talk(20 * RATE, &at, &says, 0.4, &[]);
        for &a in &at[1..] {
            let (heard, left) = (level(&mic[a..a + 3 * RATE]), level(&out[a..a + 3 * RATE]));
            assert!(left < heard / 20.0, "echo {heard:.0}, left {left:.0}");
        }

        // The person says something at an ordinary level over the third
        // reply. 0.9.18 sent nothing of it: below its limit.
        let mut person = vec![0.0; 20 * RATE];
        let from = at[2] + RATE;
        let words = voice(2 * RATE, 1100.0, 120.0);
        assert!(level(&words) < crate::app::BARGE_IN_RMS / 2.0);
        person[from..from + words.len()].copy_from_slice(&words);
        let (_, out) = talk(20 * RATE, &at, &says, 0.4, &person);
        let kept = level(&out[from..from + words.len()]) / level(&words);
        assert!(kept > 0.5, "{kept:.2} of the person's voice is left");
        // And after it the agent's own voice is still not heard.
        let left = level(&out[at[3]..at[3] + 3 * RATE]);
        assert!(left < 100.0, "{left:.0}");
    }

    #[test]
    fn a_quiet_agent_leaves_the_person_as_they_are() {
        let person = voice(4 * RATE, 1500.0, 120.0);
        let (mic, out) = talk(4 * RATE, &[], &[], 0.4, &person);
        let (heard, sent) = (level(&mic[RATE..3 * RATE]), level(&out[RATE..3 * RATE]));
        assert!((0.8..1.2).contains(&(sent / heard)), "{heard:.0} heard, {sent:.0} sent");
        assert!(mic.len() - out.len() < FRAME, "nothing is held back");
    }

    #[test]
    fn the_speaker_gets_one_stream_that_never_stops() {
        let mut f = Feed::default();
        assert_eq!(f.piece(), (vec![0; Feed::PIECE], false), "silence between replies");
        f.push(&vec![1; Feed::PIECE + 11]);
        assert!(f.holds());
        assert_eq!(f.piece(), (vec![1; Feed::PIECE], true));
        let (last, voiced) = f.piece();
        assert_eq!((last.len(), voiced, f.holds()), (Feed::PIECE, true, false));
        assert_eq!(last.iter().filter(|b| **b == 1).count(), 10, "whole samples only");
        f.push(&[1; 100]);
        f.clear();
        assert!(!f.piece().1);
    }

    #[test]
    fn clocks_that_differ_are_followed_and_equal_ones_left_alone() {
        // `ppm`: how much faster the speaker's sound comes than it is taken.
        let run = |ppm: f64| {
            let (mut d, mut left, mut moved) = (Drift::default(), 5000.0, 0i64);
            for i in 0..12_000 {
                left += 2400.0 * ppm * 1e-6;
                let out = d.look((left + f64::from(i * 37 % 480) - 240.0) as usize);
                left -= out as f64;
                moved += out.abs();
            }
            (left - 5000.0, moved)
        };
        assert_eq!(run(0.0).1, 0, "nothing to follow");
        for ppm in [150.0, -150.0] {
            let (off, moved) = run(ppm);
            assert!(off.abs() < 2.0 * NO_DRIFT, "{off:.0} samples apart after 20 minutes");
            assert!(moved > 3000, "{moved}");
        }
    }

    #[test]
    fn the_log_gets_both_levels_once() {
        let mut l = Levels::default();
        assert_eq!(l.line(), None);
        l.add(&bytes(&[1000.0; 2400]), &bytes(&[20.0; 2400]));
        let line = l.line().unwrap();
        assert_eq!(
            line,
            "microphone: 0.1 s while the agent talked, loudest 1000, without the agent's voice 20"
        );
        assert_eq!(l.line(), None);
    }
}
