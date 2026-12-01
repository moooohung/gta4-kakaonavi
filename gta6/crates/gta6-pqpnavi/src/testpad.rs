//! The XInput pad a runner-launched test plays on (user 0), so a run gets where its probes need it without
//! anyone at the keyboard: A until the title's first screen ("계정 고르기 (Y)  PLAYER (A)") gives way to the
//! world, then, when the test asks for it, a pause, a short walk and a minute of roaming the probes are read
//! against. It exists only in a game the runner started.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pad {
    pub buttons: u16,
    /// Left stick, right and forward positive.
    pub lx: i16,
    pub ly: i16,
    /// Right trigger: the accelerator in a car.
    pub rt: u8,
}

impl Pad {
    /// The same intent in a car: forward on the stick becomes the accelerator, the stick only steers.
    pub fn driving(self) -> Pad {
        match self.ly > 0 {
            true => Pad { ly: 0, rt: u8::MAX, ..self },
            false => self,
        }
    }
}

pub const A: u16 = 0x1000;
pub const B: u16 = 0x2000;
pub const Y: u16 = 0x8000;
/// Menu on an Xbox pad.
pub const START: u16 = 0x0010;
pub const DPAD_DOWN: u16 = 0x0002;
pub const RELEASED: Pad = Pad { buttons: 0, lx: 0, ly: 0, rt: 0 };
const PRESS_A: Pad = Pad { buttons: A, ..RELEASED };
const PRESS_START: Pad = Pad { buttons: START, ..RELEASED };
const FORWARD: Pad = Pad { ly: i16::MAX, ..RELEASED };
const FORWARD_RIGHT: Pad = Pad { lx: i16::MAX, ly: i16::MAX, ..RELEASED };

/// A held this long every period; the title takes a press on its release.
const A_PERIOD_MS: u32 = 1_500;
const A_HOLD_MS: u32 = 300;

/// The probe moves, timed from their start: Start opens the pause menu and closes it again (the clocks that stop
/// in between are the game's), the stick walks the player forward (its heading row against its path), then four
/// 15 s legs with a turn between them move the player, or drive its car, well past one 32 m position cell.
const PROBE_MOVES: &[(u32, u32, &str, Pad)] = &[
    (0, 300, "pause", PRESS_START),
    (8_000, 8_300, "resume", PRESS_START),
    (12_000, 16_000, "walk", FORWARD),
    (18_000, 33_000, "roam", FORWARD),
    (33_000, 34_500, "turn", FORWARD_RIGHT),
    (34_500, 49_500, "roam", FORWARD),
    (49_500, 51_000, "turn", FORWARD_RIGHT),
    (51_000, 66_000, "roam", FORWARD),
    (66_000, 67_500, "turn", FORWARD_RIGHT),
    (67_500, 82_500, "roam", FORWARD),
];
const PROBE_END_MS: u32 = 84_000;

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
    let bits = pad.map_or(0, |p| {
        CONNECTED | (p.rt as u64) << 48 | (p.lx as u16 as u64) << 32 | (p.ly as u16 as u64) << 16 | p.buttons as u64
    });
    if STATE.swap(bits, Ordering::Relaxed) != bits {
        PACKET.fetch_add(1, Ordering::Relaxed);
    }
}

/// The pad as user `user` sees it, and its packet number; None when it is not connected.
pub fn read(user: u32) -> Option<(Pad, u32)> {
    let bits = STATE.load(Ordering::Relaxed);
    (user == 0 && bits & CONNECTED != 0).then(|| {
        let pad = Pad {
            buttons: bits as u16,
            ly: (bits >> 16) as u16 as i16,
            lx: (bits >> 32) as u16 as i16,
            rt: (bits >> 48) as u8,
        };
        (pad, PACKET.load(Ordering::Relaxed))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_moves_pause_resume_walk_then_roam_and_end() {
        assert_eq!(probe_moves(100), Some((Some("pause"), PRESS_START)));
        assert_eq!(probe_moves(4_000), Some((None, RELEASED)));
        assert_eq!(probe_moves(8_100).map(|m| m.0), Some(Some("resume")));
        assert_eq!(probe_moves(13_000).map(|m| m.1.ly), Some(i16::MAX));
        // A minute of moving with three turns, ending before the pad lets go.
        let moving = (18_000..82_500).step_by(100).filter(|&t| probe_moves(t).is_some_and(|m| m.1.ly > 0)).count();
        assert_eq!(moving, 645);
        let turns = (18_000..82_500).step_by(100).filter(|&t| probe_moves(t).is_some_and(|m| m.1.lx > 0)).count();
        assert_eq!(turns, 45);
        assert_eq!(probe_moves(83_000), Some((None, RELEASED)));
        assert_eq!(probe_moves(PROBE_END_MS), None);
    }

    #[test]
    fn in_a_car_forward_is_the_accelerator_and_the_stick_only_steers() {
        assert_eq!(FORWARD_RIGHT.driving(), Pad { lx: i16::MAX, ly: 0, rt: u8::MAX, buttons: 0 });
        assert_eq!(PRESS_START.driving(), PRESS_START);
    }

    #[test]
    fn the_pad_reads_back_what_was_set_for_user_0_only() {
        let pad = Pad { buttons: START, lx: -7, ly: -5, rt: 200 };
        set(Some(pad));
        assert_eq!(read(0).map(|r| r.0), Some(pad));
        assert_eq!(read(1), None);
        set(None);
        assert_eq!(read(0), None);
    }
}
