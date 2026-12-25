//! Windolive's own screen recorder: the whole screen, desktop and folders
//! included, as an MP4 in the user's Videos folder. Game Bar records one app
//! only, and Windows' Snipping Tool needs the person to mark an area first.
//! Frames come from Windows.Graphics.Capture (which draws its border around
//! a screen that is being captured) and go to Windows' own H.264 encoder.
//! There is no sound in it, and nothing leaves the PC.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSinkWriter, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_VERSION, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Video, MFSTARTUP_FULL, MFShutdown,
    MFStartup, MFVideoFormat_H264, MFVideoFormat_RGB32, MFVideoInterlace_Progressive,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::HSTRING;

use super::capture::{D3d, screen_in_front};
use crate::frame::Bgra;
use crate::launch::KnownFolder;

const FPS: u32 = 15;
/// The first frame and the encoder take this long at most.
const BEGINS: Duration = Duration::from_secs(8);
const ENDS: Duration = Duration::from_secs(20);
/// A recording nobody stopped ends by itself.
const LONGEST: Duration = Duration::from_secs(3 * 3600);

struct Film {
    path: PathBuf,
    stop: std::sync::Arc<AtomicBool>,
    done: Receiver<Result<(), String>>,
    thread: JoinHandle<()>,
}

static NOW: Mutex<Option<Film>> = Mutex::new(None);

/// Is the screen being recorded by Windolive now? Never waits: the bar asks
/// while it draws, and starting or taking the lock may take seconds.
pub fn on() -> bool {
    NOW.try_lock()
        .is_ok_and(|n| n.as_ref().is_some_and(|f| !f.thread.is_finished()))
}

fn named(dir: &Path) -> PathBuf {
    // SAFETY: a plain read of the clock.
    let t = unsafe { GetLocalTime() };
    dir.join(format!(
        "Windolive {:04}-{:02}-{:02} {:02}-{:02}-{:02}.mp4",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    ))
}

/// Start recording. Ok only once the first picture is in the file.
pub fn start() -> Result<&'static str, String> {
    let mut now = NOW.lock().map_err(|_| "recording_failed: the recorder is broken")?;
    if now.as_ref().is_some_and(|f| !f.thread.is_finished()) {
        return Ok("record-already");
    }
    let dir = PathBuf::from(super::launch::known_folder(KnownFolder::Videos)?.to_os_string());
    let path = named(&dir);
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let (begun_tx, begun) = channel();
    let (done_tx, done) = channel();
    let (to, halt) = (path.clone(), stop.clone());
    let thread = std::thread::spawn(move || {
        let r = film(&to, &halt, &begun_tx);
        if r.is_err() {
            let _ = std::fs::remove_file(&to); // our own half-made file
        }
        let _ = done_tx.send(r);
    });
    match begun.recv_timeout(BEGINS) {
        Ok(()) => {
            *now = Some(Film {
                path,
                stop,
                done,
                thread,
            });
            Ok("record-start")
        }
        Err(_) => {
            stop.store(true, Ordering::Relaxed);
            let why = done.recv_timeout(Duration::from_millis(200));
            let why = why.ok().and_then(Result::err);
            Err(why.unwrap_or_else(|| "recording_failed: the recorder did not start in time".into()))
        }
    }
}

/// Stop, and see the video in its folder. None: nothing was being recorded.
pub fn stop() -> Option<Result<&'static str, String>> {
    let film = NOW.lock().ok()?.take()?;
    film.stop.store(true, Ordering::Relaxed);
    let ended = film
        .done
        .recv_timeout(ENDS)
        .unwrap_or_else(|_| Err("recording_failed: the video was not finished in time".into()));
    Some(ended.and_then(|()| {
        if std::fs::metadata(&film.path).is_ok_and(|m| m.len() > 0) {
            super::files::remember(Some(film.path));
            Ok("record-stop")
        } else {
            Err("recording_failed: the video is not there".into())
        }
    }))
}

struct Media;

impl Media {
    fn new() -> windows::core::Result<Media> {
        // SAFETY: undone on the same thread when dropped.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            MFStartup(MF_VERSION, MFSTARTUP_FULL).inspect_err(|_| CoUninitialize())?;
        }
        Ok(Media)
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: pairs with `new`.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

fn pair(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

/// Enough for text to stay sharp, and small enough to send.
fn bitrate(w: u32, h: u32) -> u32 {
    (w * h * 3).clamp(2_000_000, 16_000_000)
}

fn video(format: windows::core::GUID, w: u32, h: u32) -> windows::core::Result<IMFMediaType> {
    // SAFETY: plain attributes of a media type of our own.
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &format)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(FPS, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(t)
    }
}

fn writer(path: &Path, w: u32, h: u32) -> windows::core::Result<(IMFSinkWriter, u32)> {
    // SAFETY: documented calls; the file name lives for the call.
    unsafe {
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, None)?;
        let out = video(MFVideoFormat_H264, w, h)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(w, h))?;
        let stream = writer.AddStream(&out)?;
        let from = video(MFVideoFormat_RGB32, w, h)?;
        // Positive: the first row is the top one.
        from.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
        writer.SetInputMediaType(stream, &from, None)?;
        writer.BeginWriting()?;
        Ok((writer, stream))
    }
}

/// `img` as a `w` by `h` picture: cut or left black at the edges when the
/// screen changed its size meanwhile.
pub fn fit(img: &Bgra, w: u32, h: u32, out: &mut [u8]) {
    let row = w as usize * 4;
    let have = img.width as usize * 4;
    let n = row.min(have);
    for y in 0..h as usize {
        let to = &mut out[y * row..(y + 1) * row];
        if y < img.height as usize {
            to[..n].copy_from_slice(&img.data[y * have..y * have + n]);
            to[n..].fill(0);
        } else {
            to.fill(0);
        }
    }
}

fn add(writer: &IMFSinkWriter, stream: u32, img: &Bgra, w: u32, h: u32, at: i64) -> windows::core::Result<()> {
    let size = w * h * 4;
    // SAFETY: the buffer is ours; it is written only while locked, and never
    // past the length asked for.
    unsafe {
        let buffer = MFCreateMemoryBuffer(size)?;
        let mut data = std::ptr::null_mut();
        buffer.Lock(&mut data, None, None)?;
        fit(img, w, h, std::slice::from_raw_parts_mut(data, size as usize));
        buffer.Unlock()?;
        buffer.SetCurrentLength(size)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(at)?;
        sample.SetSampleDuration(10_000_000 / FPS as i64)?;
        writer.WriteSample(stream, &sample)
    }
}

fn film(path: &Path, stop: &AtomicBool, begun: &Sender<()>) -> Result<(), String> {
    let err = |what: &'static str| move |e: windows::core::Error| format!("recording_failed: {what}: {e}");
    let _media = Media::new().map_err(err("Media Foundation"))?;
    let d3d = D3d::new()?;
    let mut screen = screen_in_front(&d3d)?;
    let first = screen.latest(&d3d)?;
    // The encoder takes even sizes only.
    let (w, h) = (first.width & !1, first.height & !1);
    if w < 64 || h < 64 {
        return Err("recording_failed: the screen has no picture".into());
    }
    let (writer, stream) = writer(path, w, h).map_err(err("the encoder"))?;
    let start = Instant::now();
    let every = Duration::from_secs(1) / FPS;
    let mut last = -1i64;
    loop {
        let begin = Instant::now();
        let at = ((start.elapsed().as_nanos() / 100) as i64).max(last + 1);
        let img = screen.latest(&d3d)?;
        add(&writer, stream, img, w, h, at).map_err(err("a picture"))?;
        if last < 0 {
            let _ = begun.send(());
        }
        last = at;
        if stop.load(Ordering::Relaxed) || start.elapsed() > LONGEST {
            break;
        }
        std::thread::sleep(every.saturating_sub(begin.elapsed()));
    }
    // SAFETY: nothing is written after this.
    unsafe { writer.Finalize() }.map_err(err("finishing the video"))
}
