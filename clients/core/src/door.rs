//! The app tells the brain's one door (`server/broker.py`) about what it
//! does by itself: settings changed, a lesson being shown or saved, a
//! request marked "it got me wrong". Only the kind is sent, never a value, a
//! key or the person's words. It goes through the brain's control endpoint
//! (`~/.windolive/control-<port>.json`: a loopback port and a token only
//! this user can read), so it needs no session.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the door may take: it answers from memory.
const WAIT: Duration = Duration::from_secs(2);

/// What the app does by itself. The names are the brain's (`ENTRIES`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Settings,
    TeachStart,
    TeachEnd,
    LessonSaved,
    Missed,
}

impl Entry {
    pub fn name(self) -> &'static str {
        match self {
            Entry::Settings => "settings",
            Entry::TeachStart => "teach_start",
            Entry::TeachEnd => "teach_end",
            Entry::LessonSaved => "lesson_saved",
            Entry::Missed => "missed",
        }
    }
}

/// The port of a brain URL (`ws://127.0.0.1:8765/v1/session`).
pub fn port_of(url: &str) -> Option<u16> {
    let host = url.split("://").nth(1)?.split('/').next()?;
    host.rsplit(':').next()?.parse().ok()
}

/// Where the brain on `port` writes its control endpoint.
pub fn control_file(home: &Path, port: u16) -> PathBuf {
    home.join(".windolive").join(format!("control-{port}.json"))
}

/// Tell the door that `entry` happened. Err: why it did not hear it.
pub fn tell(control: &Path, entry: Entry) -> Result<(), String> {
    let text = std::fs::read_to_string(control).map_err(|e| format!("no brain to tell: {}", e.kind()))?;
    let at: serde_json::Value = serde_json::from_str(&text).map_err(|_| "a control file nobody can read")?;
    let port = at["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .ok_or("no control port")?;
    let token = at["token"].as_str().ok_or("no control token")?;
    let ask = || -> std::io::Result<String> {
        let mut stream = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), WAIT)?;
        stream.set_read_timeout(Some(WAIT))?;
        stream.set_write_timeout(Some(WAIT))?;
        let line = serde_json::json!({"op": "entry", "kind": entry.name(), "token": token});
        stream.write_all(format!("{line}\n").as_bytes())?;
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer)?;
        Ok(answer)
    };
    let answer = ask().map_err(|e| format!("the brain did not answer: {}", e.kind()))?;
    let answer: serde_json::Value = serde_json::from_str(&answer).map_err(|_| "an answer nobody can read")?;
    if answer["value"] == true {
        Ok(())
    } else {
        Err(answer["error"]
            .as_str()
            .unwrap_or("refused")
            .chars()
            .take(120)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn the_port_comes_from_the_brains_address() {
        assert_eq!(port_of("ws://127.0.0.1:8765/v1/session"), Some(8765));
        assert_eq!(port_of("ws://127.0.0.1/v1/session"), None);
        assert_eq!(port_of("nonsense"), None);
    }

    fn told(answer: &'static str) -> (Result<(), String>, String) {
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        let dir = std::env::temp_dir().join(format!("windolive-door-{}-{port}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("control.json");
        std::fs::write(&file, format!("{{\"port\": {port}, \"token\": \"t0k\"}}")).unwrap();
        let brain = std::thread::spawn(move || {
            let (stream, _) = server.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            (&stream).write_all(answer.as_bytes()).unwrap();
            line
        });
        let result = tell(&file, Entry::Missed);
        let line = brain.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        (result, line)
    }

    #[test]
    fn only_the_kind_is_sent_and_a_refusal_is_said() {
        let (result, line) = told("{\"value\": true}\n");
        assert_eq!(result, Ok(()));
        let sent: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            sent,
            serde_json::json!({"op": "entry", "kind": "missed", "token": "t0k"})
        );
        assert_eq!(told("{\"error\": \"unauthorized\"}\n").0, Err("unauthorized".into()));
    }

    #[test]
    fn no_brain_is_an_answer_not_a_crash() {
        let missing = control_file(Path::new("/nowhere-at-all"), 8765);
        assert!(missing.ends_with("control-8765.json"));
        assert!(
            tell(&missing, Entry::Settings)
                .unwrap_err()
                .starts_with("no brain to tell")
        );
    }
}
