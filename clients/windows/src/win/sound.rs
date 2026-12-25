//! The PC's sound, set to an exact level through Windows itself (the number
//! the volume slider shows) and read back. Volume keys only step it, and
//! nothing on the screen says where it is.

use std::sync::{Mutex, PoisonError};

use windolive_client_core::lines::Level;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::Result as Win;

/// A device may round to its own steps.
const CLOSE_ENOUGH: u8 = 2;

/// The level before the last change, for "back".
static BEFORE: Mutex<Option<u8>> = Mutex::new(None);

/// The speakers or headphones the PC plays through now.
fn output() -> Win<IAudioEndpointVolume> {
    // SAFETY: documented calls, on a thread with a COM apartment.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        all.GetDefaultAudioEndpoint(eRender, eConsole)?
            .Activate(CLSCTX_ALL, None)
    }
}

fn percent(out: &IAudioEndpointVolume) -> Win<u8> {
    // SAFETY: a live interface.
    let level = unsafe { out.GetMasterVolumeLevelScalar() }?;
    Ok((level.clamp(0.0, 1.0) * 100.0).round() as u8)
}

fn none() -> String {
    "volume: this PC has no sound output that Windows can set".into()
}

/// The level in percent, and whether it is muted. None without an output.
pub fn now() -> Option<(u8, bool)> {
    super::shell::with_shell(|| {
        let out = output()?;
        // SAFETY: a live interface.
        Ok((percent(&out)?, unsafe { out.GetMute() }?.as_bool()))
    })
}

/// Set the level, and turn the sound on when it was muted: "make it 50" is
/// about what is heard.
pub fn set(level: Level) -> Result<&'static str, String> {
    let before = *BEFORE.lock().unwrap_or_else(PoisonError::into_inner);
    let (was, aim, is, muted) = super::shell::with_shell(move || {
        let out = output()?;
        let was = percent(&out)?;
        let aim = level.aim(was, before).unwrap_or(was);
        // SAFETY: a live interface; no event context.
        unsafe {
            out.SetMasterVolumeLevelScalar(f32::from(aim) / 100.0, std::ptr::null())?;
            if aim > 0 && out.GetMute()?.as_bool() {
                out.SetMute(false, std::ptr::null())?;
            }
            Ok((was, aim, percent(&out)?, out.GetMute()?.as_bool()))
        }
    })
    .ok_or_else(none)?;
    if is.abs_diff(aim) > CLOSE_ENOUGH || (aim > 0 && muted) {
        return Err("volume: the sound did not change".into());
    }
    *BEFORE.lock().unwrap_or_else(PoisonError::into_inner) = Some(was);
    Ok("volume")
}

/// Muted or not, whatever it was: the mute key would turn it the other way.
pub fn mute(on: bool) -> Result<&'static str, String> {
    let is = super::shell::with_shell(move || {
        let out = output()?;
        // SAFETY: a live interface; no event context.
        unsafe {
            out.SetMute(on, std::ptr::null())?;
            Ok(out.GetMute()?.as_bool())
        }
    })
    .ok_or_else(none)?;
    if is != on {
        return Err("volume: the sound did not change".into());
    }
    Ok(if on { "mute" } else { "unmute" })
}
