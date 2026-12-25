//! What the app keeps for the person on this PC: the keys pasted in Settings
//! (encrypted with DPAPI for this Windows user, so another account or a copy
//! of the file on another PC cannot read them) and the "start with Windows"
//! entry (HKCU Run, no admin rights). The Microsoft Store copy asks Windows
//! instead for what a package may not write itself (`super::package`).

use std::path::PathBuf;

use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::core::{PCWSTR, w};

use crate::app::Keys;

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Windolive");

/// `%APPDATA%\Windolive\keys.bin`.
pub fn keys_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Windolive").join("keys.bin"))
}

/// The saved keys; none when there is no file or it cannot be read (another
/// Windows user's file, a damaged one).
pub fn load_keys() -> Keys {
    let Some(bytes) = keys_path().and_then(|p| std::fs::read(p).ok()) else {
        return Keys::default();
    };
    match unprotect(&bytes) {
        Ok(plain) => Keys::from_json(&plain),
        Err(_) => Keys::default(),
    }
}

pub fn save_keys(keys: &Keys) -> Result<(), String> {
    let path = keys_path().ok_or("no APPDATA folder")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot keep the key in {}: {e}", dir.display()))?;
    }
    let sealed = protect(&keys.to_json())?;
    std::fs::write(&path, sealed).map_err(|e| format!("cannot keep the key in {}: {e}", path.display()))
}

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    }
}

/// Copies DPAPI's output and frees it.
fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    if out.pbData.is_null() {
        return Vec::new();
    }
    // SAFETY: DPAPI returned `cbData` bytes at `pbData`, freed with LocalFree.
    unsafe {
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        v
    }
}

fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    let input = blob(plain);
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points into `plain`, alive for the call; DPAPI fills `out`.
    unsafe {
        CryptProtectData(
            &input,
            w!("Windolive keys"),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .map_err(|e| format!("cannot encrypt the key: {e}"))?;
    Ok(take(out))
}

fn unprotect(sealed: &[u8]) -> Result<Vec<u8>, String> {
    let input = blob(sealed);
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `protect`.
    unsafe { CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }
        .map_err(|e| format!("cannot read the saved key: {e}"))?;
    Ok(take(out))
}

/// Whether Windolive starts when the person signs in to Windows.
pub fn starts_with_windows() -> bool {
    if super::package::packaged() {
        return super::package::starts_with_windows();
    }
    // SAFETY: a size query of a value under HKCU; no buffer is written.
    let mut size = 0u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    r == ERROR_SUCCESS
}

/// Start (or stop starting) `exe` when the person signs in.
pub fn set_starts_with_windows(on: bool, exe: &std::path::Path) -> Result<(), String> {
    if super::package::packaged() {
        return super::package::set_starts_with_windows(on);
    }
    // SAFETY: HKCU values; `data` lives for the call.
    let r = unsafe {
        if on {
            let data: Vec<u16> = format!("\"{}\"", exe.display())
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                RUN_VALUE,
                REG_SZ.0,
                Some(data.as_ptr() as *const _),
                (data.len() * 2) as u32,
            )
        } else {
            let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, RUN_VALUE);
            if r.0 == 2 { ERROR_SUCCESS } else { r } // not there: already off
        }
    };
    if r == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("cannot change start with Windows (error {})", r.0))
    }
}

const MIC_STORE: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone");
const MIC_DESKTOP: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone\\NonPackaged");

fn reg_text(root: HKEY, key: PCWSTR, value: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: `buf` and `size` live for the call; size is in bytes.
    let r = unsafe {
        RegGetValueW(
            root,
            key,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let n = (size as usize / 2).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]).trim_end_matches('\0').to_string())
}

/// Windows' microphone privacy switches say no: for the whole PC (admin),
/// for this user, or for desktop apps (Windolive is one). A missing value
/// means allowed. The Store copy has a switch of its own in Windows, which
/// Windows answers for; the "desktop apps" switch is not about it.
pub fn mic_blocked() -> bool {
    let deny = |root, key| reg_text(root, key, w!("Value")).is_some_and(|v| v.eq_ignore_ascii_case("Deny"));
    let everyone = deny(HKEY_LOCAL_MACHINE, MIC_STORE) || deny(HKEY_CURRENT_USER, MIC_STORE);
    if super::package::packaged() {
        return super::package::mic_denied().unwrap_or(everyone);
    }
    everyone || deny(HKEY_CURRENT_USER, MIC_DESKTOP)
}

/// The person ticked "allow the microphone": turn on this user's two
/// switches (microphone access, and desktop apps). Windows reads them on the
/// next open of the mic, no restart. A whole-PC "Deny" set by an admin is
/// left alone: `Err` says the person must change it in Windows Settings.
/// So does the Store copy, always: Windows keeps a package's registry writes
/// in a private copy, so its switch can only be turned by the person.
pub fn allow_mic() -> Result<(), String> {
    if super::package::packaged() {
        return Err("the microphone switch of a Microsoft Store app is turned in Windows Settings".into());
    }
    let data: Vec<u16> = "Allow".encode_utf16().chain(std::iter::once(0)).collect();
    for key in [MIC_STORE, MIC_DESKTOP] {
        // SAFETY: HKCU values; `data` lives for the call.
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key,
                w!("Value"),
                REG_SZ.0,
                Some(data.as_ptr() as *const _),
                (data.len() * 2) as u32,
            )
        };
        if r != ERROR_SUCCESS {
            return Err(format!("cannot turn the microphone on (error {})", r.0));
        }
    }
    if mic_blocked() {
        return Err("the microphone is turned off for the whole PC".into());
    }
    Ok(())
}

const INTERNET_SETTINGS: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");

/// The proxy set in Windows Settings > Network > Proxy (manual setup), as
/// its raw ProxyServer text, when it is turned on. Python's HTTP client only
/// reads proxy variables, so the app hands this to the brain.
pub fn system_proxy() -> Option<String> {
    let mut on = 0u32;
    let mut size = 4u32;
    // SAFETY: `on` and `size` live for the call; size is in bytes.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            INTERNET_SETTINGS,
            w!("ProxyEnable"),
            windows::Win32::System::Registry::RRF_RT_REG_DWORD,
            None,
            Some((&mut on as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if r != ERROR_SUCCESS || on == 0 {
        return None;
    }
    reg_text(HKEY_CURRENT_USER, INTERNET_SETTINGS, w!("ProxyServer")).filter(|s| !s.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_encrypted_on_disk_and_read_back() {
        let mut keys = Keys::default();
        assert!(keys.set("GEMINI_API_KEY", "gemini-key-0123456789"));
        let sealed = protect(&keys.to_json()).unwrap();
        assert!(
            !sealed.windows(10).any(|w| w == b"gemini-key"),
            "the key is never on disk in clear"
        );
        assert_eq!(Keys::from_json(&unprotect(&sealed).unwrap()), keys);
        assert!(unprotect(b"not dpapi").is_err());
    }
}
