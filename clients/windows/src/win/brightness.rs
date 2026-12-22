//! The brightness of a laptop's own screen, through the display driver
//! (`\\.\LCD`), as the keyboard's brightness keys do. A screen on a cable has
//! none that Windows can set.

use std::ffi::c_void;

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

use crate::cue::next_level;

/// `DISPLAYPOLICY_BOTH`: the level for the charger and for the battery.
const ON_POWER_AND_BATTERY: u8 = 3;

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

/// One clear step up or down, then read back.
pub fn change(up: bool) -> Result<&'static str, String> {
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
    let Some(to) = next_level(&levels[..n.min(levels.len())], now, up) else {
        return Ok("brightness-end"); // as bright, or as dim, as it goes
    };
    let set = DISPLAY_BRIGHTNESS {
        ucDisplayPolicy: ON_POWER_AND_BATTERY,
        ucACBrightness: to,
        ucDCBrightness: to,
    };
    screen
        .ask(IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS, Some(&set), &mut [])
        .map_err(no)?;
    match level() {
        Ok(l) if l != now => Ok("brightness"),
        _ => Err("brightness: the screen did not change".into()),
    }
}
