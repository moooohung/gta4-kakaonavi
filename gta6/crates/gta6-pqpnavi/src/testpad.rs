//! The XInput pad a runner-launched test plays on (user 0), so a run gets where its probes need it without
//! anyone at the keyboard: A until the title's first screen ("계정 고르기 (Y)  PLAYER (A)") gives way to the
//! world, then, when the test asks for it, a pause, a short walk and a minute of roaming the probes are read
//! against, or the presses that switch on the game's Auto Drive (autodrive.rs). It exists only in a game the runner
//! started, and it also tells when the user last touched a key, the mouse or a real pad.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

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

/// `GetTickCount` when the worker last armed a takeover (`arm`); 0 while the pad is not guarded (the first screen,
/// the probe moves).
static ARMED_AT: AtomicU32 = AtomicU32::new(0);
/// The user acted while the pad was armed: it stays disconnected until the next `arm`.
static CUT: AtomicBool = AtomicBool::new(false);

/// Holds `pad`, or disconnects with None; while cut, the pad stays disconnected.
pub fn set(pad: Option<Pad>) {
    let pad = pad.filter(|_| !CUT.load(Ordering::Acquire));
    let bits = pad.map_or(0, |p| {
        CONNECTED | (p.rt as u64) << 48 | (p.lx as u16 as u64) << 32 | (p.ly as u16 as u64) << 16 | p.buttons as u64
    });
    if STATE.swap(bits, Ordering::AcqRel) != bits {
        PACKET.fetch_add(1, Ordering::Relaxed);
    }
}

/// Starts a takeover: from now on the first key, mouse or real pad input the proxy sees on a poll disconnects the
/// pad there and then, and it stays disconnected until the worker arms it again.
pub fn arm() {
    ARMED_AT.store(tick().max(1), Ordering::Release);
    CUT.store(false, Ordering::Release);
}

fn cut() {
    CUT.store(true, Ordering::Release);
    if STATE.swap(0, Ordering::AcqRel) != 0 {
        PACKET.fetch_add(1, Ordering::Relaxed);
    }
}

fn tick() -> u32 {
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() }
}

/// The tick of the session's last key or mouse input.
fn last_key_or_mouse() -> Option<u32> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime)
}

/// `GetTickCount` when a real pad last showed input, as the proxy saw it.
static REAL_PAD_AT: AtomicU32 = AtomicU32::new(0);

/// XInput's stick dead zones: a resting stick drifts inside them.
const LEFT_DEAD_ZONE: i32 = 7_849;
const RIGHT_DEAD_ZONE: i32 = 8_689;

/// Whether a real pad's state is someone using it: any button, any trigger travel, or a stick out of its dead
/// zone.
pub fn active(buttons: u16, triggers: [u8; 2], left: [i16; 2], right: [i16; 2]) -> bool {
    let out = |s: [i16; 2], dead: i32| (s[0] as i32).abs() > dead || (s[1] as i32).abs() > dead;
    buttons != 0 || triggers != [0, 0] || out(left, LEFT_DEAD_ZONE) || out(right, RIGHT_DEAD_ZONE)
}

/// Whether tick `t` comes after tick `since`, across the counter wrapping.
fn after(t: u32, since: u32) -> bool {
    (t.wrapping_sub(since) as i32) > 0
}

/// What a poll that saw the real pad (`real_active`) and the last key or mouse input (`key_or_mouse`) does to a
/// pad armed at `armed_at` (0: not armed): cut it, and whether the poll returns the virtual pad.
fn poll_rule(real_active: bool, armed_at: u32, key_or_mouse: impl FnOnce() -> Option<u32>) -> (bool, bool) {
    let armed = armed_at != 0;
    let cut = armed && (real_active || key_or_mouse().is_some_and(|t| after(t, armed_at)));
    (cut, !real_active && !cut)
}

/// One XInput poll of user `user`, `real_active` telling whether a real pad there is in use: the virtual pad to
/// return instead of the real state, whole, with its packet number; None to return the real state untouched. A real
/// pad in use is never mixed with the virtual one, and on an armed pad it, or any key or mouse input since the arm,
/// cuts the virtual pad on this very poll.
pub fn poll(user: u32, real_active: bool) -> Option<(Pad, u32)> {
    if real_active {
        REAL_PAD_AT.store(tick().max(1), Ordering::Relaxed);
    }
    let connected = STATE.load(Ordering::Acquire) & CONNECTED != 0;
    let armed_at = if connected { ARMED_AT.load(Ordering::Acquire) } else { 0 };
    let (cut_now, virtual_pad) = poll_rule(real_active, armed_at, last_key_or_mouse);
    if cut_now {
        cut();
    }
    read(user).filter(|_| virtual_pad)
}

/// Milliseconds since the last input of the user's own: keyboard and mouse anywhere in the session, or a real
/// pad. The test pad's input is neither.
pub fn user_idle_ms() -> u32 {
    let pad = Some(REAL_PAD_AT.load(Ordering::Relaxed)).filter(|&t| t != 0);
    idle_ms(tick(), last_key_or_mouse(), pad)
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
    fn any_button_or_trigger_travel_is_real_pad_use_but_stick_drift_inside_the_dead_zones_is_not() {
        assert!(!active(0, [0, 0], [0, 0], [0, 0]));
        assert!(!active(0, [0, 0], [7_000, -7_849], [-8_689, 300]));
        assert!(active(B, [0, 0], [0, 0], [0, 0]));
        assert!(active(0, [1, 0], [0, 0], [0, 0]));
        assert!(active(0, [0, 12], [0, 0], [0, 0]));
        assert!(active(0, [0, 0], [0, 7_850], [0, 0]));
        assert!(active(0, [0, 0], [0, 0], [-8_690, 0]));
    }

    #[test]
    fn on_an_armed_pad_real_pad_use_or_key_or_mouse_input_after_the_arm_cuts_it_on_the_poll() {
        let armed_at = 50_000;
        // (cut, virtual returned)
        assert_eq!(poll_rule(false, armed_at, || Some(armed_at - 6_000)), (false, true));
        assert_eq!(poll_rule(true, armed_at, || Some(armed_at - 6_000)), (true, false));
        assert_eq!(poll_rule(false, armed_at, || Some(armed_at + 1)), (true, false));
        assert_eq!(poll_rule(false, armed_at, || None), (false, true));
        // The tick counter wrapping between the arm and the input.
        assert_eq!(poll_rule(false, u32::MAX - 10, || Some(5)), (true, false));
        // Not armed (the first screen): a real pad in use gets its own state, nothing is cut.
        assert_eq!(poll_rule(true, 0, || Some(armed_at + 1)), (false, false));
        assert_eq!(poll_rule(false, 0, || Some(armed_at + 1)), (false, true));
    }

    #[test]
    fn idle_time_runs_from_the_later_input_across_the_tick_counter_wrapping() {
        assert_eq!(idle_ms(10_000, Some(4_000), Some(9_000)), 1_000);
        assert_eq!(idle_ms(10_000, Some(9_500), None), 500);
        assert_eq!(idle_ms(500, Some(u32::MAX - 499), None), 1_000);
        assert_eq!(idle_ms(10_000, None, None), u32::MAX);
    }

    /// The one test of the shared pad state, so no other test races it.
    #[test]
    fn the_pad_reads_back_for_user_0_only_and_once_cut_stays_off_until_armed_again() {
        let pad = Pad { buttons: START, lx: -7, ly: -5, rt: 200 };
        set(Some(pad));
        assert_eq!(read(0).map(|r| r.0), Some(pad));
        assert_eq!(read(1), None);
        set(None);
        assert_eq!(read(0), None);

        arm();
        set(Some(pad));
        assert_eq!(poll(0, false).map(|r| r.0), Some(pad));
        // The user takes the real pad: this poll gets the real state, and the pad is cut.
        assert_eq!(poll(0, true), None);
        assert_eq!(read(0), None);
        // The worker, a tick behind, still holds the button; the user let go of the real pad.
        set(Some(pad));
        assert_eq!(poll(0, false), None);
        arm();
        set(Some(pad));
        assert_eq!(poll(0, false).map(|r| r.0), Some(pad));
        set(None);
        ARMED_AT.store(0, Ordering::Release);
    }
}
