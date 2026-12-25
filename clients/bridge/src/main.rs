//! The bridge between the Windolive browser extension and the Windolive app.
//!
//! The browser starts this program when the extension asks (native
//! messaging: the installer registered it for that one extension), and talks
//! to it over stdin and stdout. The app, when it runs, listens on the
//! loopback and writes where, with a token, to a file in the user's own data
//! folder. This program reads that file, connects, says the token, and from
//! then on copies bytes both ways without looking at them. When the app is
//! not running it ends at once, and the extension asks again later.
//!
//! It opens no window, reads no other file, and never connects to anything
//! but the loopback address in that file.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

/// The extensions this program answers: the one in this repository (its id
/// comes from the key in its manifest). A browser passes the caller's origin
/// as the first argument.
const ORIGINS: [&str; 1] = ["chrome-extension://haafabecnnkbecdkjgloddhlodjhjadi/"];

fn allowed(origin: Option<&str>) -> bool {
    origin.is_some_and(|o| ORIGINS.contains(&o))
}

/// Where the app says how to reach it.
fn endpoint_file() -> Option<PathBuf> {
    // Tests point a debug build at their own file.
    if cfg!(debug_assertions)
        && let Some(p) = std::env::var_os("WINDOLIVE_PAGE_BRIDGE")
    {
        return Some(PathBuf::from(p));
    }
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Windolive").join("page-bridge.txt"))
    } else {
        std::env::var_os("HOME").map(|d| PathBuf::from(d).join(".local/share/windolive/page-bridge.txt"))
    }
}

/// The address and the token from the file's two lines. Only a loopback
/// address is ever taken.
fn endpoint(text: &str) -> Option<(SocketAddr, &str)> {
    let mut lines = text.lines();
    let addr: SocketAddr = lines.next()?.trim().parse().ok()?;
    let token = lines.next()?.trim();
    (addr.ip().is_loopback() && token.len() >= 32 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some((addr, token))
}

/// The largest message a browser takes from a native messaging host: one
/// byte more and it ends the connection.
const MAX_TO_BROWSER: usize = 1024 * 1024;

/// The next message from the app, with its four length bytes in front, as
/// the browser reads it. None at the end of the stream, and for a message
/// that is cut short or longer than a browser takes: nothing of it is
/// passed on, and the bridge ends.
fn next_frame(from: &mut impl Read) -> Option<Vec<u8>> {
    let mut len = [0u8; 4];
    from.read_exact(&mut len).ok()?;
    let n = u32::from_le_bytes(len) as usize;
    if n == 0 || n > MAX_TO_BROWSER {
        return None;
    }
    let mut frame = vec![0u8; 4 + n];
    frame[..4].copy_from_slice(&len);
    from.read_exact(&mut frame[4..]).ok()?;
    Some(frame)
}

fn main() {
    let origin = std::env::args().nth(1);
    if !allowed(origin.as_deref()) {
        return;
    }
    let Some(text) = endpoint_file().and_then(|f| std::fs::read_to_string(f).ok()) else {
        return; // the app is not running
    };
    let Some((addr, token)) = endpoint(&text) else {
        return;
    };
    let Ok(mut app) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
        return; // a file left by an app that is gone
    };
    let _ = app.set_nodelay(true);
    if app.write_all(format!("{token}\n").as_bytes()).is_err() {
        return;
    }
    let Ok(mut to_app) = app.try_clone() else {
        return;
    };
    // Browser to app. When the browser closes its end, the app's is closed
    // too, which ends the loop below.
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let _ = std::io::copy(&mut stdin, &mut to_app);
        let _ = to_app.shutdown(Shutdown::Both);
    });
    // App to browser, one whole message at a time.
    let mut stdout = std::io::stdout().lock();
    while let Some(frame) = next_frame(&mut app) {
        if stdout.write_all(&frame).and_then(|()| stdout.flush()).is_err() {
            break;
        }
    }
    // Ends the process, and with it the thread that waits on stdin.
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_windolive_extension_is_answered() {
        assert!(allowed(Some("chrome-extension://haafabecnnkbecdkjgloddhlodjhjadi/")));
        assert!(!allowed(Some("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/")));
        assert!(!allowed(None));
    }

    #[test]
    fn only_whole_messages_a_browser_takes_are_passed_on() {
        let mut two = Vec::new();
        for body in [&b"{\"id\":1}"[..], &b"{}"[..]] {
            two.extend((body.len() as u32).to_le_bytes());
            two.extend(body);
        }
        let mut from = &two[..];
        assert_eq!(next_frame(&mut from).unwrap()[4..], *b"{\"id\":1}");
        assert_eq!(
            next_frame(&mut from).unwrap(),
            [&2u32.to_le_bytes()[..], b"{}"].concat()
        );
        assert!(next_frame(&mut from).is_none());
        // Cut short, empty, or longer than a browser takes: nothing.
        assert!(next_frame(&mut &[5u8, 0, 0, 0, b'a'][..]).is_none());
        assert!(next_frame(&mut &[0u8, 0, 0, 0][..]).is_none());
        let long = ((MAX_TO_BROWSER + 1) as u32).to_le_bytes();
        assert!(next_frame(&mut &long[..]).is_none());
    }

    #[test]
    fn only_a_loopback_address_with_a_token_is_taken() {
        let token = "ab".repeat(32);
        assert!(endpoint(&format!("127.0.0.1:5000\n{token}\n")).is_some());
        assert!(endpoint(&format!("[::1]:5000\n{token}\n")).is_some());
        assert!(endpoint(&format!("192.168.1.9:5000\n{token}\n")).is_none());
        assert!(endpoint(&format!("example.com:5000\n{token}\n")).is_none());
        assert!(endpoint("127.0.0.1:5000\nshort\n").is_none());
        assert!(endpoint("127.0.0.1:5000\n").is_none());
    }
}
