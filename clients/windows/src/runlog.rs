//! `app.log` across runs. The file is the technical record of one run of the
//! app; opening it afresh at every start lost the record of the run that
//! failed as soon as the app was started again to try once more. The file of
//! the run before is now kept beside it as `app.1.log`, the one before that
//! as `app.2.log`, up to [`KEPT`] earlier runs; the oldest is dropped.
//! `app.log` itself stays the current run, so everything that reads it
//! (the "technical file" menu entry, the packaging checks) is unchanged.

use std::path::{Path, PathBuf};

/// Earlier runs kept beside the current one.
pub const KEPT: usize = 4;

/// The file that holds run `n` before the current one (1 is the last run).
pub fn earlier(log: &Path, n: usize) -> PathBuf {
    let stem = log.file_stem().unwrap_or_default().to_string_lossy();
    let name = match log.extension() {
        Some(ext) => format!("{stem}.{n}.{}", ext.to_string_lossy()),
        None => format!("{stem}.{n}"),
    };
    log.with_file_name(name)
}

/// Move each kept run one place back, so `log` is free for a new run.
/// Nothing here can stop the app from starting: a file that cannot be moved
/// (open in an editor, say) stays where it is, and the caller then opens
/// `log` as it always did. An empty or missing `log` moves nothing, so a
/// start that wrote no line does not push a real run out.
pub fn make_room(log: &Path) {
    if !std::fs::metadata(log).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return;
    }
    let _ = std::fs::remove_file(earlier(log, KEPT));
    for n in (1..KEPT).rev() {
        let from = earlier(log, n);
        if from.is_file() {
            let _ = std::fs::rename(&from, earlier(log, n + 1));
        }
    }
    let _ = std::fs::rename(log, earlier(log, 1));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("windolive-runlog-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn read(p: &Path) -> Option<String> {
        std::fs::read_to_string(p).ok()
    }

    #[test]
    fn the_run_before_is_kept_when_a_new_one_starts() {
        let d = dir("one");
        let log = d.join("app.log");
        std::fs::write(&log, "run 1").unwrap();
        make_room(&log);
        assert!(!log.exists());
        assert_eq!(read(&earlier(&log, 1)).as_deref(), Some("run 1"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn only_the_last_runs_are_kept_in_order() {
        let d = dir("many");
        let log = d.join("app.log");
        for run in 1..=KEPT + 3 {
            make_room(&log);
            std::fs::write(&log, format!("run {run}")).unwrap();
        }
        let last = KEPT + 3;
        assert_eq!(read(&log), Some(format!("run {last}")));
        for n in 1..=KEPT {
            assert_eq!(read(&earlier(&log, n)), Some(format!("run {}", last - n)));
        }
        assert!(!earlier(&log, KEPT + 1).exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_first_start_and_an_empty_file_move_nothing() {
        let d = dir("empty");
        let log = d.join("app.log");
        make_room(&log);
        assert!(!earlier(&log, 1).exists());
        std::fs::write(earlier(&log, 1), "a real run").unwrap();
        std::fs::write(&log, "").unwrap();
        make_room(&log);
        assert_eq!(read(&earlier(&log, 1)).as_deref(), Some("a real run"));
        assert!(!earlier(&log, 2).exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_missing_run_in_the_middle_does_not_lose_the_others() {
        let d = dir("gap");
        let log = d.join("app.log");
        std::fs::write(&log, "now").unwrap();
        std::fs::write(earlier(&log, 2), "two back").unwrap();
        make_room(&log);
        assert_eq!(read(&earlier(&log, 1)).as_deref(), Some("now"));
        assert_eq!(read(&earlier(&log, 3)).as_deref(), Some("two back"));
        assert!(!earlier(&log, 2).exists());
        let _ = std::fs::remove_dir_all(d);
    }
}
