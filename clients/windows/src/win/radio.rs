//! Bluetooth on or off, through Windows' own radio interface. Its state is
//! read first: a press on the switch in Settings turns it to the other side,
//! so pressing again to be sure undoes it.

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

/// Windows answers within a second; a driver that hangs must not hang the app.
const WAIT: Duration = Duration::from_secs(8);
/// The adapter takes a moment to say it changed.
const SEEN: Duration = Duration::from_secs(4);

fn switch(on: bool) -> windows::core::Result<Result<&'static str, String>> {
    if Radio::RequestAccessAsync()?.join()? != RadioAccessStatus::Allowed {
        return Ok(Err("radio: Windows does not let apps switch Bluetooth".into()));
    }
    let radio = Radio::GetRadiosAsync()?
        .join()?
        .into_iter()
        .find(|r| r.Kind().is_ok_and(|k| k == RadioKind::Bluetooth));
    let Some(radio) = radio else {
        return Ok(Err("radio_none: this PC has no Bluetooth".into()));
    };
    let want = if on { RadioState::On } else { RadioState::Off };
    if radio.State()? == want {
        return Ok(Ok("bluetooth-was-so"));
    }
    radio.SetStateAsync(want)?.join()?;
    let start = Instant::now();
    while radio.State()? != want {
        if start.elapsed() > SEEN {
            return Ok(Err("radio: Bluetooth did not change".into()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(Ok("bluetooth"))
}

/// `window bluetooth_on` and `window bluetooth_off`.
pub fn bluetooth(on: bool) -> Result<&'static str, String> {
    super::keep_windows_runtime();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        // SAFETY: joins the shared apartment for the life of this thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let _ = tx.send(switch(on).unwrap_or_else(|e| Err(format!("radio: {e}"))));
    });
    rx.recv_timeout(WAIT)
        .unwrap_or_else(|_| Err("radio: Windows did not answer in time".into()))
}
