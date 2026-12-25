//! Where the person is shown what is about to happen. Windows are opened and
//! changed through Windows itself, which moves no pointer; so the pointer
//! glides to where a person would have clicked, and a ring marks the spot.
//! OS-neutral and tested on any OS; `win/cue.rs` moves and draws.

use crate::launch::WindowAction;
use crate::names::normalize;

/// How long the ring stays.
pub const RING_MS: u32 = 900;
/// The glide: short enough that a command still feels immediate.
pub const STEPS: u32 = 8;
pub const STEP_MS: u64 = 10;

/// `[x, y, width, height]` in screen pixels.
pub type Area = [i32; 4];

/// The part of a window's frame that matters here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub window: Area,
    /// Its title bar buttons together, when Windows says where they are.
    pub buttons: Option<Area>,
    /// It can be minimized or maximized: three buttons, not one.
    pub three: bool,
    /// Mirrored for a right-to-left language: Close is on the left.
    pub mirrored: bool,
    /// 1.0 at 96 dots per inch.
    pub scale: f64,
}

/// Where a person would point for `action` on this window. The maximize
/// button is never rested on: Windows 11 opens its layout menu there.
pub fn spot(action: WindowAction, f: &Frame) -> Option<(i32, i32)> {
    let [x, y, w, h] = f.window;
    if w <= 0 || h <= 0 {
        return None;
    }
    let buttons = f.buttons.filter(|b| b[2] > 0 && b[3] > 0);
    let line = buttons.map_or(y + (16.0 * f.scale) as i32, |b| b[1] + b[3] / 2);
    let button = |from_edge: i32| {
        buttons.map(|b| {
            let one = b[2] / if f.three { 3 } else { 1 };
            let off = one * from_edge + one / 2;
            (if f.mirrored { b[0] + off } else { b[0] + b[2] - off }, line)
        })
    };
    let title = (x + w / 2, line.min(y + h - 1));
    match action {
        WindowAction::Close => button(0).or(Some(title)),
        WindowAction::Minimize if f.three => button(2).or(Some(title)),
        WindowAction::Desktop
        | WindowAction::RestoreAll
        | WindowAction::UndoFiles
        | WindowAction::Brighter
        | WindowAction::Dimmer
        | WindowAction::Brightness
        | WindowAction::Volume
        | WindowAction::Mute
        | WindowAction::Unmute
        | WindowAction::MoveFiles
        | WindowAction::CopyFiles
        | WindowAction::RenameFile
        | WindowAction::LatestFile
        | WindowAction::SelectFile
        | WindowAction::RenameBack
        | WindowAction::DeleteFiles
        | WindowAction::EmptyBin
        | WindowAction::RecordStart
        | WindowAction::RecordStop
        | WindowAction::HideIcons
        | WindowAction::ShowIcons
        | WindowAction::ShowMoved
        | WindowAction::Teach
        | WindowAction::Lessons
        | WindowAction::OwnSettings
        | WindowAction::Memory
        | WindowAction::Problems
        | WindowAction::BluetoothOn
        | WindowAction::BluetoothOff
        | WindowAction::SaveAs => None,
        _ => Some(title),
    }
}

/// The taskbar button of the app `name`. Windows adds to its name ("Claude
/// - 1 running window"), so it has to begin with the app's, word by word.
pub fn taskbar_button(name: &str, buttons: &[(String, Area)]) -> Option<Area> {
    let want = normalize(name);
    if want.is_empty() {
        return None;
    }
    let mut found = buttons.iter().filter(|(n, _)| {
        let n = normalize(n);
        n.strip_prefix(&want)
            .is_some_and(|r| r.is_empty() || r.starts_with(' '))
    });
    let first = found.next()?;
    // "Claude" with "Claude Code" beside it: only the one that is certain.
    if found.next().is_none() {
        return Some(first.1);
    }
    let mut same = buttons.iter().filter(|(n, _)| normalize(n) == want);
    let one = same.next()?;
    same.next().is_none().then_some(one.1)
}

/// The points of the glide, slowing down at the end.
pub fn path(from: (f64, f64), to: (f64, f64)) -> Vec<(f64, f64)> {
    if (to.0 - from.0).hypot(to.1 - from.1) <= 8.0 {
        return vec![to];
    }
    (1..=STEPS)
        .map(|i| {
            let ease = 1.0 - (1.0 - i as f64 / STEPS as f64).powi(3);
            (
                (from.0 + (to.0 - from.0) * ease).round(),
                (from.1 + (to.1 - from.1) * ease).round(),
            )
        })
        .collect()
}

/// The next brightness: about a fifth of the way up or down among the
/// levels the screen has. None at the end.
pub fn next_level(levels: &[u8], now: u8, up: bool) -> Option<u8> {
    let (least, most) = (*levels.iter().min()?, *levels.iter().max()?);
    let step = ((most - least) / 5).max(1);
    if up {
        let aim = now.saturating_add(step).min(most);
        levels.iter().copied().filter(|l| *l > now && *l >= aim).min()
    } else {
        let aim = now.saturating_sub(step).max(least);
        levels.iter().copied().filter(|l| *l < now && *l <= aim).max()
    }
}

/// The level nearest to `percent` of what the screen can do.
pub fn nearest_level(levels: &[u8], percent: u8) -> Option<u8> {
    levels.iter().copied().min_by_key(|l| l.abs_diff(percent))
}

/// What the screen says after it was told to go from `now` to `to`. Some
/// drivers round to their own steps, and some fade there over a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landed {
    /// Where it was asked to be, or as near as makes no difference.
    There,
    /// It moved the right way and stopped short.
    Short,
    /// It did not move, or moved the other way.
    No,
}

pub fn landed(now: u8, to: u8, read: u8) -> Landed {
    let right_way = read != now && (read > now) == (to > now);
    if read == to || (right_way && read.abs_diff(to) <= 5) {
        Landed::There
    } else if right_way {
        Landed::Short
    } else {
        Landed::No
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brightness_moves_a_clear_step_among_the_levels_there_are() {
        let all: Vec<u8> = (0..=100).collect();
        assert_eq!(next_level(&all, 40, true), Some(60));
        assert_eq!(next_level(&all, 40, false), Some(20));
        assert_eq!(next_level(&all, 95, true), Some(100));
        assert_eq!(next_level(&all, 100, true), None);
        assert_eq!(next_level(&all, 0, false), None);
        let few = [0, 30, 60, 100];
        assert_eq!(next_level(&few, 30, true), Some(60));
        assert_eq!(next_level(&few, 60, false), Some(30));
        assert_eq!(next_level(&[], 50, true), None);
        assert_eq!(nearest_level(&all, 50), Some(50));
        assert_eq!(nearest_level(&few, 50), Some(60));
        assert_eq!(nearest_level(&[], 50), None);
    }

    #[test]
    fn a_driver_that_rounds_or_fades_still_set_the_brightness() {
        assert_eq!(landed(60, 10, 10), Landed::There);
        assert_eq!(landed(60, 10, 11), Landed::There, "rounded to its own steps");
        assert_eq!(landed(60, 80, 78), Landed::There);
        assert_eq!(landed(60, 10, 40), Landed::Short, "still on its way");
        assert_eq!(landed(60, 10, 60), Landed::No);
        assert_eq!(landed(60, 10, 70), Landed::No, "the wrong way");
        assert_eq!(landed(12, 10, 12), Landed::No, "near, but nothing moved");
    }

    const FRAME: Frame = Frame {
        window: [100, 50, 800, 600],
        buttons: Some([762, 50, 138, 30]),
        three: true,
        mirrored: false,
        scale: 1.0,
    };

    #[test]
    fn it_points_at_the_button_a_person_would_click() {
        assert_eq!(spot(WindowAction::Close, &FRAME), Some((877, 65)));
        assert_eq!(spot(WindowAction::Minimize, &FRAME), Some((785, 65)));
        let title = Some((500, 65));
        for a in [
            WindowAction::Maximize,
            WindowAction::Front,
            WindowAction::Left,
            WindowAction::SortDate,
        ] {
            assert_eq!(spot(a, &FRAME), title, "{a:?}");
        }
        assert_eq!(spot(WindowAction::Desktop, &FRAME), None);
        let mirrored = Frame {
            buttons: Some([100, 50, 138, 30]),
            mirrored: true,
            ..FRAME
        };
        assert_eq!(spot(WindowAction::Close, &mirrored), Some((123, 65)));
        let only_close = Frame {
            buttons: Some([854, 50, 46, 30]),
            three: false,
            ..FRAME
        };
        assert_eq!(spot(WindowAction::Close, &only_close), Some((877, 65)));
        let unknown = Frame { buttons: None, ..FRAME };
        assert_eq!(spot(WindowAction::Close, &unknown), Some((500, 66)));
        let empty = Frame {
            window: [0; 4],
            ..FRAME
        };
        assert_eq!(spot(WindowAction::Close, &empty), None);
    }

    #[test]
    fn a_taskbar_button_is_ringed_only_when_it_is_certain() {
        let at = |x| [x, 1040, 44, 40];
        let bar = [
            ("Google Chrome - 2 running windows".to_string(), at(0)),
            ("Claude Code".to_string(), at(50)),
            ("Claude".to_string(), at(100)),
            ("Notepad++ pinned".to_string(), at(150)),
        ];
        assert_eq!(taskbar_button("Google Chrome", &bar), Some(at(0)));
        assert_eq!(taskbar_button("Claude Code", &bar), Some(at(50)));
        assert_eq!(taskbar_button("Claude", &bar), Some(at(100)));
        assert_eq!(taskbar_button("Clau", &bar), None);
        assert_eq!(taskbar_button("", &bar), None);
    }

    #[test]
    fn the_glide_ends_on_the_spot_and_is_short() {
        let p = path((0.0, 0.0), (300.0, 40.0));
        assert_eq!(p.len(), STEPS as usize);
        assert_eq!(p.last(), Some(&(300.0, 40.0)));
        assert!(p.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(path((1.0, 1.0), (4.0, 1.0)), vec![(4.0, 1.0)]);
        assert!(STEPS as u64 * STEP_MS <= 100);
    }
}
