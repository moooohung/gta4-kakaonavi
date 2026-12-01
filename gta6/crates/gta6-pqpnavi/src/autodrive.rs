//! Test drives by the game's own Auto Drive, in a game the runner started with `autodrive=1`. The user gets the
//! player into a car and sets a destination (or has a mission route). Once the player sits in a car that stands
//! still with a ready route, and the user has touched no key, mouse or pad for `IDLE_MS`, the test pad opens the
//! cinematic camera (D-pad down held, Menu pressed) and holds B on its "Enable Auto Drive" prompt. The game then
//! drives to the destination by its own vehicle AI, on its own thread, while PqpNavi only reads and logs. Any input
//! of the user's hands control back at once: the proxy cuts the armed pad on the very poll that sees it
//! (`testpad::poll`), this takeover lets go on its next tick, and the pad is armed again only after the next idle
//! spell.

use crate::testpad::{B, DPAD_DOWN, Pad, RELEASED, START};
use pqpnavi_core::guide::{V3, dist2d};
use std::collections::VecDeque;

/// No input from the user this long before the pad acts.
pub const IDLE_MS: u32 = 5_000;
/// The car stands still: under `STILL_M` over the last `STILL_MS`.
const STILL_MS: u32 = 3_000;
const STILL_M: f32 = 2.0;
/// The car drives itself: over `SELF_M` over the idle spell with nobody at the controls.
const SELF_M: f32 = 10.0;
/// The presses, from their start: D-pad down held brings up the camera options, Menu pressed while it is held
/// picks the cinematic camera, and B held answers its "Enable Auto Drive" prompt.
const CINEMATIC_THEN_B: (&[(u32, u32, u16)], u32) =
    (&[(0, 1_800, DPAD_DOWN), (1_500, 1_800, START), (3_300, 6_300, B)], 6_300);
/// B alone, for when the camera is cinematic already and only the prompt was missed.
const ONLY_B: (&[(u32, u32, u16)], u32) = (&[(0, 3_000, B)], 3_000);
/// Auto Drive counts as started when the car has moved this far this long after the presses.
const CHECK_MS: u32 = 20_000;
const STARTED_M: f32 = 20.0;
const ATTEMPTS: u32 = 4;
/// A driving car that moves less than `STALL_M` in `STALL_MS` is looked at again.
const STALL_MS: u32 = 30_000;
const STALL_M: f32 = 5.0;
/// Positions kept for the checks above.
const HISTORY_MS: u32 = 31_000;

/// What the takeover sees of the game and the user on one tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub in_car: bool,
    /// The car's world position, or the player's on foot.
    pub pos: V3,
    /// A GPS slot holds a ready route.
    pub route: bool,
    /// Milliseconds since the user's last key, mouse or pad input.
    pub idle_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// The pad is off. `armed` is false after Auto Drive would not start, until the user acts again.
    Watching {
        armed: bool,
    },
    Press {
        start: u32,
        attempt: u32,
    },
    Check {
        since: u32,
        from: V3,
        attempt: u32,
    },
    Driving,
}

/// What the pad holds this tick (None: disconnected), whether a takeover starts (the pad is armed first), what
/// happened, and, when it changed, what a player in a car keeps the takeover waiting for.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub pad: Option<Pad>,
    pub arm: bool,
    pub note: Option<String>,
    pub waiting: Option<&'static str>,
}

/// Why a player in a car is not taken over; None once nothing stands in the way.
fn waiting_for(s: &Seen, armed: bool, still: bool) -> Option<&'static str> {
    match () {
        _ if !s.route => Some("a ready route"),
        _ if !armed => Some("the user to act again after the failed attempts"),
        _ if s.idle_ms < IDLE_MS => Some("5 s without user input"),
        _ if !still => Some("the car to stand still for 3 s"),
        _ => None,
    }
}

pub struct AutoDrive {
    phase: Phase,
    /// The last reason logged for not taking over.
    waiting: Option<&'static str>,
    /// When the current takeover started: input since then is the user taking control back.
    took_at: u32,
    /// The car's recent positions.
    recent: VecDeque<(u32, V3)>,
}

fn held(presses: &[(u32, u32, u16)], t: u32) -> Pad {
    let buttons = presses.iter().filter(|(from, to, _)| (*from..*to).contains(&t)).fold(0, |b, p| b | p.2);
    Pad { buttons, ..RELEASED }
}

fn presses(attempt: u32) -> (&'static [(u32, u32, u16)], u32) {
    if attempt.is_multiple_of(2) { CINEMATIC_THEN_B } else { ONLY_B }
}

fn press_note(attempt: u32) -> String {
    match attempt.is_multiple_of(2) {
        true => format!("attempt {}: D-pad down + Menu for the cinematic camera, then B held", attempt + 1),
        false => format!("attempt {}: B held", attempt + 1),
    }
}

impl Default for AutoDrive {
    fn default() -> Self {
        AutoDrive { phase: Phase::Watching { armed: true }, waiting: None, took_at: 0, recent: VecDeque::new() }
    }
}

impl AutoDrive {
    /// How far the car has moved over the last `ms`, if the positions kept reach back that far.
    fn moved_over(&self, now: u32, ms: u32) -> Option<f32> {
        let &(_, last) = self.recent.back()?;
        let first = self.recent.iter().find(|(t, _)| now - t <= ms)?;
        (self.recent.front().is_some_and(|(t, _)| now - t >= ms)).then(|| dist2d(first.1, last))
    }

    pub fn tick(&mut self, now: u32, seen: Option<Seen>) -> Step {
        let Some(s) = seen.filter(|s| s.in_car) else {
            self.recent.clear();
            let note = match self.phase {
                Phase::Watching { .. } => None,
                _ => Some("the player is not in a car; the pad is off".to_owned()),
            };
            self.phase = Phase::Watching { armed: true };
            self.waiting = None;
            return Step { note, ..Step::default() };
        };
        self.recent.push_back((now, s.pos));
        while self.recent.front().is_some_and(|(t, _)| now - t > HISTORY_MS) {
            self.recent.pop_front();
        }
        let acting = s.idle_ms < now - self.took_at;
        let mut step = Step::default();
        match self.phase {
            Phase::Watching { armed } => {
                let armed = armed || s.idle_ms < IDLE_MS || !s.route;
                self.phase = Phase::Watching { armed };
                let still = self.moved_over(now, STILL_MS).is_some_and(|m| m < STILL_M);
                if armed && s.route && s.idle_ms >= IDLE_MS {
                    if self.moved_over(now, IDLE_MS).is_some_and(|m| m >= SELF_M) {
                        (self.phase, self.took_at) = (Phase::Driving, now);
                        step.note = Some("the car drives with nobody at the controls: Auto Drive is on".into());
                    } else if still {
                        (self.phase, self.took_at) = (Phase::Press { start: now, attempt: 0 }, now);
                        step.note = Some(format!("taking over after {} s idle; {}", IDLE_MS / 1000, press_note(0)));
                        step.pad = Some(held(presses(0).0, 0));
                        step.arm = true;
                    }
                }
                let why = match self.phase {
                    Phase::Watching { .. } => waiting_for(&s, armed, still),
                    _ => None,
                };
                if why != self.waiting {
                    (step.waiting, self.waiting) = (why, why);
                }
            }
            _ if acting => {
                self.phase = Phase::Watching { armed: true };
                step.note = Some("user input: control handed back, the pad is off".into());
            }
            _ if !s.route => {
                self.phase = Phase::Watching { armed: true };
                step.note = Some("the route ended".into());
            }
            Phase::Press { start, attempt } => {
                let (presses, len) = presses(attempt);
                match now - start >= len {
                    false => step.pad = Some(held(presses, now - start)),
                    true => self.phase = Phase::Check { since: now, from: s.pos, attempt },
                }
            }
            Phase::Check { since, from, attempt } if now - since >= CHECK_MS => {
                let moved = dist2d(s.pos, from);
                if moved >= STARTED_M {
                    self.phase = Phase::Driving;
                    step.note = Some(format!("Auto Drive started: the car moved {moved:.0} m in {CHECK_MS} ms"));
                } else if attempt + 1 < ATTEMPTS {
                    self.phase = Phase::Press { start: now, attempt: attempt + 1 };
                    step.note = Some(format!("the car moved {moved:.0} m; {}", press_note(attempt + 1)));
                    step.pad = Some(held(presses(attempt + 1).0, 0));
                } else {
                    self.phase = Phase::Watching { armed: false };
                    step.note = Some(format!(
                        "Auto Drive did not start in {ATTEMPTS} attempts; the pad waits until the user acts again"
                    ));
                }
            }
            Phase::Check { .. } => {}
            Phase::Driving => {
                if self.moved_over(now, STALL_MS).is_some_and(|m| m < STALL_M) {
                    self.phase = Phase::Watching { armed: true };
                    step.note = Some(format!("the car has stood {} s; looking again", STALL_MS / 1000));
                }
            }
        }
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a parked car with a route, at test time `t`, the user's last input a minute before the test began.
    fn parked(t: u32) -> Seen {
        Seen { in_car: true, pos: [0.0; 3], route: true, idle_ms: t + 60_000 }
    }

    /// Ticks every 100 ms over `[from, to)` with what `seen` returns at each time, collecting the steps.
    fn run(a: &mut AutoDrive, from: u32, to: u32, seen: impl Fn(u32) -> Option<Seen>) -> Vec<(u32, Step)> {
        (from..to).step_by(100).map(|t| (t, a.tick(t, seen(t)))).collect()
    }

    fn buttons_at(steps: &[(u32, Step)], t: u32) -> Option<u16> {
        steps.iter().find(|(at, _)| *at == t).and_then(|(_, s)| s.pad.map(|p| p.buttons))
    }

    fn notes(steps: &[(u32, Step)]) -> Vec<(u32, String)> {
        steps.iter().filter_map(|(t, s)| s.note.clone().map(|n| (*t, n))).collect()
    }

    /// Driving at 10 m/s from `from` on.
    fn driving(from: u32) -> impl Fn(u32) -> Option<Seen> {
        move |t| Some(Seen { pos: [0.0, (t - from) as f32 / 100.0, 0.0], ..parked(t) })
    }

    #[test]
    fn a_parked_car_with_a_route_and_an_idle_user_gets_the_cinematic_presses_then_drives_with_the_pad_off() {
        let mut a = AutoDrive::default();
        let steps = run(&mut a, 0, 10_000, |t| Some(parked(t)));
        let start = steps.iter().find(|(_, s)| s.pad.is_some()).map(|(t, _)| *t).unwrap();
        assert_eq!(start, 3_000, "once three seconds of standing still are known");
        assert_eq!(buttons_at(&steps, start), Some(DPAD_DOWN));
        assert_eq!(buttons_at(&steps, start + 1_600), Some(DPAD_DOWN | START));
        assert_eq!(buttons_at(&steps, start + 2_500), Some(0));
        assert_eq!(buttons_at(&steps, start + 4_000), Some(B));
        let rest = run(&mut a, 10_000, 120_000, driving(10_000));
        assert!(rest.iter().all(|(_, s)| s.pad.is_none()));
        let n = notes(&rest);
        assert_eq!(n.len(), 1);
        assert!(n[0].1.starts_with("Auto Drive started"));
    }

    #[test]
    fn the_pad_is_armed_once_per_takeover_and_input_any_time_after_it_counts_even_seen_late() {
        let mut a = AutoDrive::default();
        let steps = run(&mut a, 0, 120_000, |t| Some(parked(t)));
        let arms: Vec<u32> = steps.iter().filter(|(_, s)| s.arm).map(|(t, _)| *t).collect();
        assert_eq!(arms, [3_000], "the retries keep the first arm");
        let mut b = AutoDrive::default();
        run(&mut b, 0, 4_000, |t| Some(parked(t)));
        // A stalled worker tick 2 s after the takeover sees input made 1.5 s ago.
        let late = b.tick(5_000, Some(Seen { idle_ms: 1_500, ..parked(5_000) }));
        assert_eq!(late.note.as_deref(), Some("user input: control handed back, the pad is off"));
        assert_eq!(late.pad, None);
    }

    #[test]
    fn nothing_is_pressed_while_the_user_keeps_using_the_controls_or_has_no_route() {
        let mut a = AutoDrive::default();
        let busy = run(&mut a, 0, 60_000, |t| Some(Seen { idle_ms: t % 4_000, ..parked(t) }));
        assert!(busy.iter().all(|(_, s)| s.pad.is_none() && s.note.is_none()));
        let no_route = run(&mut a, 60_000, 120_000, |t| Some(Seen { route: false, ..parked(t) }));
        assert!(no_route.iter().all(|(_, s)| s.pad.is_none() && s.note.is_none()));
        let on_foot = run(&mut a, 120_000, 180_000, |t| Some(Seen { in_car: false, ..parked(t) }));
        assert!(on_foot.iter().all(|(_, s)| s.pad.is_none() && s.note.is_none()));
    }

    #[test]
    fn user_input_mid_press_disconnects_the_pad_at_once_and_it_waits_for_a_new_idle_spell() {
        let mut a = AutoDrive::default();
        run(&mut a, 0, 4_000, |t| Some(parked(t)));
        let touched_at = 4_000;
        let idle_since = |t: u32| if t >= touched_at { t - touched_at } else { 60_000 };
        let steps = run(&mut a, 4_000, 20_000, |t| Some(Seen { idle_ms: idle_since(t), ..parked(t) }));
        assert_eq!(steps[0].1.pad, None);
        assert_eq!(steps[0].1.note.as_deref(), Some("user input: control handed back, the pad is off"));
        let again = steps.iter().find(|(_, s)| s.pad.is_some()).map(|(t, _)| *t).unwrap();
        assert_eq!(again, touched_at + IDLE_MS);
    }

    #[test]
    fn input_while_auto_drive_drives_hands_back_and_a_car_driving_itself_after_is_left_alone() {
        let mut a = AutoDrive::default();
        run(&mut a, 0, 10_000, |t| Some(parked(t)));
        run(&mut a, 10_000, 40_000, driving(10_000));
        let touched_at = 40_000;
        let steps =
            run(&mut a, 40_000, 80_000, |t| Some(Seen { idle_ms: t - touched_at, ..driving(10_000)(t).unwrap() }));
        let n = notes(&steps);
        assert_eq!(n[0], (40_000, "user input: control handed back, the pad is off".into()));
        assert_eq!(n[1], (touched_at + IDLE_MS, "the car drives with nobody at the controls: Auto Drive is on".into()));
        assert!(steps.iter().all(|(_, s)| s.pad.is_none()));
    }

    #[test]
    fn when_the_car_never_moves_it_alternates_the_full_presses_and_b_alone_then_waits_for_the_user() {
        let mut a = AutoDrive::default();
        let steps = run(&mut a, 0, 300_000, |t| Some(parked(t)));
        let n: Vec<String> = notes(&steps).into_iter().map(|(_, n)| n).collect();
        assert_eq!(n.len(), 5);
        assert!(n[0].ends_with("attempt 1: D-pad down + Menu for the cinematic camera, then B held"));
        assert!(n[1].ends_with("attempt 2: B held"));
        assert!(n[2].ends_with("attempt 3: D-pad down + Menu for the cinematic camera, then B held"));
        assert!(n[3].ends_with("attempt 4: B held"));
        assert_eq!(n[4], "Auto Drive did not start in 4 attempts; the pad waits until the user acts again");
        let user_acts = run(&mut a, 300_000, 320_000, |t| Some(Seen { idle_ms: t - 300_000, ..parked(t) }));
        assert!(user_acts.iter().any(|(_, s)| s.pad.is_some()));
    }

    #[test]
    fn what_keeps_a_player_in_a_car_from_a_takeover_is_told_once_each_time_it_changes() {
        let mut a = AutoDrive::default();
        let waits = |steps: &[(u32, Step)]| -> Vec<(u32, &'static str)> {
            steps.iter().filter_map(|(t, s)| s.waiting.map(|w| (*t, w))).collect()
        };
        let no_route = run(&mut a, 0, 2_000, |t| Some(Seen { route: false, ..parked(t) }));
        assert_eq!(waits(&no_route), [(0, "a ready route")]);
        let busy = run(&mut a, 2_000, 10_000, |t| Some(Seen { idle_ms: t % 1_000, ..parked(t) }));
        assert_eq!(waits(&busy), [(2_000, "5 s without user input")]);
        // Creeping at 1 m/s, the user's hands off since 9 s.
        let creeping = run(&mut a, 10_000, 20_000, |t| {
            Some(Seen { pos: [0.0, (t - 10_000) as f32 / 1_000.0, 0.0], idle_ms: t - 9_000, ..parked(t) })
        });
        assert_eq!(waits(&creeping), [(14_000, "the car to stand still for 3 s")]);
        assert!(creeping.iter().all(|(_, s)| s.pad.is_none()));
    }

    #[test]
    fn arriving_ends_the_drive_and_the_pad_stays_off() {
        let mut a = AutoDrive::default();
        run(&mut a, 0, 10_000, |t| Some(parked(t)));
        run(&mut a, 10_000, 40_000, driving(10_000));
        let arrived = [0.0, 300.0, 0.0];
        let steps = run(&mut a, 40_000, 120_000, |t| Some(Seen { pos: arrived, route: t < 45_000, ..parked(t) }));
        assert_eq!(notes(&steps), [(45_000, "the route ended".to_owned())]);
        assert!(steps.iter().all(|(_, s)| s.pad.is_none()));
    }
}
