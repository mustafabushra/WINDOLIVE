//! The agent's voice in Live mode: PCM16 24 kHz mono played through the
//! wave mapper (Windows converts to the speaker's own format).

use std::collections::VecDeque;
use std::time::Instant;

use windows::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE, waveOutClose, waveOutOpen,
    waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader, waveOutWrite,
};
use windows::core::PSTR;

use crate::app;
use crate::echo::Feed;

/// Plays the agent's voice as it arrives; `flush` stops it at once (the
/// person talked over it, or Live ended). The speaker itself never stops
/// while it is open: it gets silence between replies (echo.rs says why).
pub struct Player {
    handle: HWAVEOUT,
    /// The voice that Windows was not given yet.
    feed: Feed,
    /// Buffers handed to Windows, oldest first, kept until played.
    queue: VecDeque<(Box<WAVEHDR>, Vec<u8>)>,
    /// When the last voice handed over should end (a little after, to be safe).
    until: Instant,
}

/// What the speaker was given just now. `afresh`: it had run out.
pub struct Given {
    pub pcm: Vec<u8>,
    pub afresh: bool,
}

impl Player {
    pub fn open() -> Result<Player, String> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: app::SAMPLE_RATE,
            nAvgBytesPerSec: app::SAMPLE_RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut handle = HWAVEOUT::default();
        // SAFETY: `format` and `handle` live for the call.
        let r = unsafe { waveOutOpen(Some(&mut handle), WAVE_MAPPER, &format, None, None, CALLBACK_NULL) };
        if r != 0 {
            return Err("No speaker found: Windolive will answer on the bar only.".into());
        }
        Ok(Player {
            handle,
            feed: Feed::default(),
            queue: VecDeque::new(),
            until: Instant::now(),
        })
    }

    /// Say `pcm` after what is already playing.
    pub fn say(&mut self, pcm: &[u8]) {
        self.feed.push(pcm);
    }

    /// Hands Windows the next pieces, voice or silence, so that it never runs
    /// out. Called about a hundred times a second.
    pub fn keep_on(&mut self) -> Vec<Given> {
        self.reap();
        let mut given = Vec::new();
        while self.queue.len() < Feed::AHEAD {
            let afresh = self.queue.is_empty();
            let (pcm, voice) = self.feed.piece();
            if !self.write(pcm.clone()) {
                break; // no speaker any more: the voice goes by unheard
            }
            if voice {
                self.until = Instant::now() + app::pcm_duration(self.queue.len() * Feed::PIECE);
            }
            given.push(Given { pcm, afresh });
        }
        given
    }

    fn write(&mut self, mut data: Vec<u8>) -> bool {
        let mut header = Box::new(WAVEHDR {
            lpData: PSTR(data.as_mut_ptr()),
            dwBufferLength: data.len() as u32,
            ..Default::default()
        });
        let size = size_of::<WAVEHDR>() as u32;
        // SAFETY: the header and its data stay in `queue` until Windows is
        // done with them (reap or drop unprepare them first).
        let ok = unsafe {
            waveOutPrepareHeader(self.handle, &mut *header, size) == 0
                && waveOutWrite(self.handle, &mut *header, size) == 0
        };
        if ok {
            self.queue.push_back((header, data));
        } else {
            // SAFETY: unprepare is harmless on a header that was not prepared.
            unsafe {
                waveOutUnprepareHeader(self.handle, &mut *header, size);
            }
        }
        ok
    }

    /// The agent is talking (voice waiting, or not over yet).
    pub fn playing(&self) -> bool {
        self.feed.holds() || Instant::now() < self.until
    }

    /// Stop and drop what is waiting. What Windows has in hand (100 ms at
    /// most) still plays: taking it back would break the stream.
    pub fn flush(&mut self) {
        self.feed.clear();
    }

    fn reap(&mut self) {
        while self.queue.front().is_some_and(|(h, _)| h.dwFlags & WHDR_DONE != 0) {
            let (mut header, _data) = self.queue.pop_front().expect("checked");
            // SAFETY: a played header of this device.
            unsafe {
                waveOutUnprepareHeader(self.handle, &mut *header, size_of::<WAVEHDR>() as u32);
            }
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: the reset returns every queued buffer as done.
        unsafe {
            waveOutReset(self.handle);
            for (header, _) in self.queue.iter_mut() {
                waveOutUnprepareHeader(self.handle, &mut **header, size_of::<WAVEHDR>() as u32);
            }
            waveOutClose(self.handle);
        }
    }
}
