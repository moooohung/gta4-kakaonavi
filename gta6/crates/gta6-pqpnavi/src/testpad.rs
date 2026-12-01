//! The XInput pad a runner-launched test plays on (user 0), so a run gets where its probes need it without
//! anyone at the keyboard: A until the title's first screen ("계정 고르기 (Y)  PLAYER (A)") gives way to the
//! world, then, when the test asks for it, a pause, a short walk and a minute of roaming the probes are read
//! against, or the presses that switch on the game's Auto Drive (autodrive.rs). It exists only in a game the runner
//! started, and it also tells when the user last touched a key, the mouse or a real pad.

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

/// `GetTickCount` when a real pad last showed input, as the proxy saw it.
static REAL_PAD_AT: AtomicU32 = AtomicU32::new(0);

/// XInput's own dead zones and trigger threshold: a real pad resting in them is untouched.
const LEFT_DEAD_ZONE: i32 = 7_849;
const RIGHT_DEAD_ZONE: i32 = 8_689;
const TRIGGER_THRESHOLD: u8 = 30;

/// Whether a real pad's state is someone using it: a button held, a trigger pressed or a stick out of its dead
/// zone.
pub fn touched(buttons: u16, triggers: [u8; 2], left: [i16; 2], right: [i16; 2]) -> bool {
    let out = |s: [i16; 2], dead: i32| (s[0] as i32).abs() > dead || (s[1] as i32).abs() > dead;
    buttons != 0
        || triggers.iter().any(|&t| t > TRIGGER_THRESHOLD)
        || out(left, LEFT_DEAD_ZONE)
        || out(right, RIGHT_DEAD_ZONE)
}

/// Called by the proxy when a real pad shows input.
pub fn real_pad_used() {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    REAL_PAD_AT.store(unsafe { GetTickCount() }.max(1), Ordering::Relaxed);
}

/// Milliseconds since the last input of the user's own: keyboard and mouse anywhere in the session, or a real
/// pad. The test pad's input is neither.
pub fn user_idle_ms() -> u32 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    let keyboard_mouse = (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime);
    let pad = Some(REAL_PAD_AT.load(Ordering::Relaxed)).filter(|&t| t != 0);
    idle_ms(unsafe { GetTickCount() }, keyboard_mouse, pad)
}

/// Milliseconds at tick `now` since the later of two input ticks (either may be missing); `u32::MAX` with none.
fn idle_ms(now: u32, keyboard_mouse: Option<u32>, pad: Option<u32>) -> u32 {
    [keyboard_mouse, pad].into_iter().flatten().map(|t| now.wrapping_sub(t)).min().unwrap_or(u32::MAX)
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
    fn a_real_pad_counts_as_touched_only_outside_its_dead_zones() {
        assert!(!touched(0, [0, 0], [0, 0], [0, 0]));
        // Stick drift and a resting trigger, as worn pads report them.
        assert!(!touched(0, [12, 0], [7_000, -7_849], [-8_689, 300]));
        assert!(touched(B, [0, 0], [0, 0], [0, 0]));
        assert!(touched(0, [0, 31], [0, 0], [0, 0]));
        assert!(touched(0, [0, 0], [0, 7_850], [0, 0]));
        assert!(touched(0, [0, 0], [0, 0], [-8_690, 0]));
    }

    #[test]
    fn idle_time_runs_from_the_later_input_across_the_tick_counter_wrapping() {
        assert_eq!(idle_ms(10_000, Some(4_000), Some(9_000)), 1_000);
        assert_eq!(idle_ms(10_000, Some(9_500), None), 500);
        assert_eq!(idle_ms(500, Some(u32::MAX - 499), None), 1_000);
        assert_eq!(idle_ms(10_000, None, None), u32::MAX);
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
