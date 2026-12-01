//! The XInput pad a runner-launched test plays on (user 0), so a run gets where its probes need it without
//! anyone at the keyboard: A until the title's first screen ("계정 고르기 (Y)  PLAYER (A)") gives way to the
//! world, then, when the test asks for it, a pause and a short walk the probes are read against. It exists only
//! in this process while `PqpNavi.test.ini` is present.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pad {
    pub buttons: u16,
    /// Left stick, forward positive.
    pub ly: i16,
}

const A: u16 = 0x1000;
const START: u16 = 0x0010;
const RELEASED: Pad = Pad { buttons: 0, ly: 0 };
const PRESS_A: Pad = Pad { buttons: A, ly: 0 };

/// A held this long every period; the title takes a press on its release.
const A_PERIOD_MS: u32 = 1_500;
const A_HOLD_MS: u32 = 300;

/// The probe moves, timed from their start: Start opens the pause menu and closes it again (the clocks that stop
/// in between are the game's), then the stick walks the player forward (its heading row against its path).
const PROBE_MOVES: &[(u32, u32, &str, Pad)] = &[
    (0, 300, "pause", Pad { buttons: START, ly: 0 }),
    (8_000, 8_300, "resume", Pad { buttons: START, ly: 0 }),
    (12_000, 16_000, "walk", Pad { buttons: 0, ly: i16::MAX }),
];
const PROBE_END_MS: u32 = 18_000;

/// What the pad holds while the first screen waits, `now` ms into the run.
pub fn first_screen(now: u32) -> Pad {
    if now % A_PERIOD_MS < A_HOLD_MS { PRESS_A } else { RELEASED }
}

/// The probe move under way `t` ms after the probe moves began, and what the pad holds; None once they are done.
pub fn probe_moves(t: u32) -> Option<(Option<&'static str>, Pad)> {
    if t >= PROBE_END_MS {
        return None;
    }
    let step = PROBE_MOVES.iter().find(|(from, to, _, _)| (*from..*to).contains(&t));
    Some(step.map_or((None, RELEASED), |&(_, _, name, pad)| (Some(name), pad)))
}

const CONNECTED: u64 = 1 << 63;
static STATE: AtomicU64 = AtomicU64::new(0);
/// Changes whenever the pad does, as XInput's packet number must.
static PACKET: AtomicU32 = AtomicU32::new(0);

pub fn set(pad: Option<Pad>) {
    let bits = pad.map_or(0, |p| CONNECTED | (p.ly as u16 as u64) << 16 | p.buttons as u64);
    if STATE.swap(bits, Ordering::Relaxed) != bits {
        PACKET.fetch_add(1, Ordering::Relaxed);
    }
}

/// The pad as user `user` sees it, and its packet number; None when it is not connected.
pub fn read(user: u32) -> Option<(Pad, u32)> {
    let bits = STATE.load(Ordering::Relaxed);
    (user == 0 && bits & CONNECTED != 0)
        .then(|| (Pad { buttons: bits as u16, ly: (bits >> 16) as u16 as i16 }, PACKET.load(Ordering::Relaxed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_moves_pause_resume_then_walk_and_end() {
        assert_eq!(probe_moves(100), Some((Some("pause"), Pad { buttons: START, ly: 0 })));
        assert_eq!(probe_moves(4_000), Some((None, RELEASED)));
        assert_eq!(probe_moves(8_100).map(|m| m.0), Some(Some("resume")));
        assert_eq!(probe_moves(13_000).map(|m| m.1.ly), Some(i16::MAX));
        assert_eq!(probe_moves(PROBE_END_MS), None);
    }

    #[test]
    fn the_pad_reads_back_what_was_set_for_user_0_only() {
        let pad = Pad { buttons: START, ly: -5 };
        set(Some(pad));
        assert_eq!(read(0).map(|r| r.0), Some(pad));
        assert_eq!(read(1), None);
        set(None);
        assert_eq!(read(0), None);
    }
}
