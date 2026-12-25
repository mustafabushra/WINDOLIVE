//! The brightness of a laptop's own screen, through the display driver
//! (`\\.\LCD`), as the keyboard's brightness keys do. A screen on a cable has
//! none that Windows can set.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Devices::Display::{
    DISPLAY_BRIGHTNESS, IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS, IOCTL_VIDEO_QUERY_SUPPORTED_BRIGHTNESS,
    IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::w;

use crate::cue::{Landed, landed, nearest_level, next_level};
use windolive_client_core::lines::Level;

/// `DISPLAYPOLICY_BOTH`: the level for the charger and for the battery.
const ON_POWER_AND_BATTERY: u8 = 3;

/// How long a screen gets to reach the level it was given.
const SETTLE: Duration = Duration::from_millis(1200);

struct Screen(HANDLE);

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: a handle this value opened, closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

impl Screen {
    fn ask(&self, code: u32, give: Option<&DISPLAY_BRIGHTNESS>, take: &mut [u8]) -> windows::core::Result<usize> {
        let mut got = 0u32;
        // SAFETY: both buffers outlive this synchronous call, with their
        // exact sizes; the structure is three plain bytes.
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                give.map(|g| g as *const DISPLAY_BRIGHTNESS as *const c_void),
                give.map_or(0, |_| size_of::<DISPLAY_BRIGHTNESS>() as u32),
                (!take.is_empty()).then_some(take.as_mut_ptr() as *mut c_void),
                take.len() as u32,
                Some(&mut got),
                None,
            )?;
        }
        Ok(got as usize)
    }
}

fn on_battery() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: a valid out structure.
    unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.ACLineStatus == 0
}

/// The level before the last change, for "back".
static BEFORE: Mutex<Option<u8>> = Mutex::new(None);

/// One clear step up or down, then read back.
pub fn change(up: bool) -> Result<&'static str, String> {
    write(|levels, now| next_level(levels, now, up))
}

/// To a level in percent (the nearest one the screen has), then read back.
pub fn set(level: Level) -> Result<&'static str, String> {
    let before = *BEFORE.lock().unwrap_or_else(PoisonError::into_inner);
    write(|levels, now| nearest_level(levels, level.aim(now, before)?))
}

/// `pick` gets the screen's levels and the one it is at.
fn write(pick: impl FnOnce(&[u8], u8) -> Option<u8>) -> Result<&'static str, String> {
    let no = |_| "brightness: this screen's brightness cannot be set by Windows".to_string();
    // SAFETY: a constant device name; the handle is owned by `Screen`.
    let screen = Screen(
        unsafe {
            CreateFileW(
                w!(r"\\.\LCD"),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .map_err(no)?,
    );
    let mut levels = [0u8; 256];
    let n = screen
        .ask(IOCTL_VIDEO_QUERY_SUPPORTED_BRIGHTNESS, None, &mut levels)
        .map_err(no)?;
    let battery = on_battery();
    let level = || -> windows::core::Result<u8> {
        let mut now = [0u8; 3];
        screen.ask(IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS, None, &mut now)?;
        Ok(if battery { now[2] } else { now[1] })
    };
    let now = level().map_err(no)?;
    let to = match pick(&levels[..n.min(levels.len())], now) {
        Some(to) if to != now => to,
        _ => return Ok("brightness-end"), // there already: as asked, or as far as it goes
    };
    let set = DISPLAY_BRIGHTNESS {
        ucDisplayPolicy: ON_POWER_AND_BATTERY,
        ucACBrightness: to,
        ucDCBrightness: to,
    };
    screen
        .ask(IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS, Some(&set), &mut [])
        .map_err(no)?;
    // Windows took it. The screen may round it, or fade there in a moment.
    let until = Instant::now() + SETTLE;
    let mut read = level();
    while !matches!(read, Ok(l) if landed(now, to, l) == Landed::There) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
        read = level();
    }
    let said = read.as_ref().map_or("nothing".to_string(), u8::to_string);
    let seen = read.map_or(Landed::No, |l| landed(now, to, l));
    if seen != Landed::No {
        *BEFORE.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
    }
    match seen {
        Landed::There => Ok("brightness"),
        Landed::Short => Err(format!(
            "brightness_short: from {now}, asked for {to}, the screen says {said}"
        )),
        Landed::No => Err(format!(
            "brightness_same: from {now}, asked for {to}, the screen says {said}"
        )),
    }
}
