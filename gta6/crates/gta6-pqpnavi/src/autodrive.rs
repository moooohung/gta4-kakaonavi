//! Test drives by the game's own Auto Drive, in a game the runner started with `autodrive_s` set. The test pad gets
//! the player into a car, waits for a GPS route, opens the cinematic camera (D-pad down held, Menu pressed) and
//! holds B on its "Enable Auto Drive" prompt; the game then drives the car to the route's destination by its own
//! vehicle AI, on its own thread, and PqpNavi only reads and logs. The drive ends the run after `autodrive_s`, when
//! the route ends, or when Auto Drive never moves the car.

use crate::testpad::{B, DPAD_DOWN, Pad, RELEASED, START, Y};
use pqpnavi_core::guide::{V3, dist2d};

/// After the player first appears: the save's loading screen and opening camera.
const SETTLE_MS: u32 = 15_000;
/// Y, held this long every period, gets the player into the nearest car.
const ENTER_PERIOD_MS: u32 = 4_000;
const ENTER_HOLD_MS: u32 = 300;
const ENTER_GIVE_UP_MS: u32 = 60_000;
const ROUTE_GIVE_UP_MS: u32 = 90_000;
/// The presses, from their start: D-pad down held brings up the camera options, Menu pressed while it is held
/// picks the cinematic camera, and B held answers its "Enable Auto Drive" prompt.
const CINEMATIC_THEN_B: (&[(u32, u32, u16)], u32) =
    (&[(0, 1_800, DPAD_DOWN), (1_500, 1_800, START), (3_300, 6_300, B)], 6_300);
/// B alone, for when the camera is cinematic already and only the prompt was missed.
const ONLY_B: (&[(u32, u32, u16)], u32) = (&[(0, 3_000, B)], 3_000);
/// Auto Drive counts as started when the car has moved this far this long after the presses.
const CHECK_MS: u32 = 15_000;
const STARTED_M: f32 = 30.0;
const ATTEMPTS: u32 = 4;
/// The route gone, or the player out of the car, this long ends the drive.
const ROUTE_GONE_MS: u32 = 15_000;
const OUT_OF_CAR_MS: u32 = 10_000;

/// What the drive sees of the game on one tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub in_car: bool,
    /// The car's world position, or the player's on foot.
    pub pos: V3,
    /// A GPS slot holds a ready route.
    pub route: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Settle { until: u32 },
    EnterCar { since: u32 },
    WaitRoute { since: u32 },
    Press { start: u32, attempt: u32 },
    Check { since: u32, from: V3, attempt: u32 },
    Driving { since: u32, route_gone: Option<u32>, out_of_car: Option<u32> },
    Done,
}

/// The pad to hold this tick, what happened, and why the run ends, if it does.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub pad: Pad,
    pub note: Option<String>,
    pub end: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoDrive {
    phase: Phase,
    drive_ms: u32,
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

impl AutoDrive {
    /// From the moment the player first appears; Auto Drive drives for `drive_ms` once it has started.
    pub fn new(now: u32, drive_ms: u32) -> AutoDrive {
        AutoDrive { phase: Phase::Settle { until: now + SETTLE_MS }, drive_ms }
    }

    pub fn tick(&mut self, now: u32, seen: Option<Seen>) -> Step {
        let mut step = Step { pad: RELEASED, ..Step::default() };
        match self.phase {
            Phase::Settle { until } if now >= until => self.phase = Phase::EnterCar { since: now },
            Phase::Settle { .. } | Phase::Done => {}
            Phase::EnterCar { since } => match seen {
                Some(s) if s.in_car => {
                    self.phase = Phase::WaitRoute { since: now };
                    step.note = Some("the player is in a car".into());
                }
                _ if now - since >= ENTER_GIVE_UP_MS => step.end = Some("the player did not get into a car".into()),
                _ if (now - since) % ENTER_PERIOD_MS < ENTER_HOLD_MS => step.pad = Pad { buttons: Y, ..RELEASED },
                _ => {}
            },
            Phase::WaitRoute { since } => match seen {
                Some(s) if !s.in_car => {
                    self.phase = Phase::EnterCar { since: now };
                    step.note = Some("the player is out of the car".into());
                }
                Some(s) if s.route => {
                    self.phase = Phase::Press { start: now, attempt: 0 };
                    step.note = Some(press_note(0));
                    step.pad = held(presses(0).0, 0);
                }
                _ if now - since >= ROUTE_GIVE_UP_MS => step.end = Some("no GPS route".into()),
                _ => {}
            },
            Phase::Press { start, attempt } => {
                let (presses, len) = presses(attempt);
                match (now - start >= len, seen) {
                    (false, _) => step.pad = held(presses, now - start),
                    (true, Some(s)) => self.phase = Phase::Check { since: now, from: s.pos, attempt },
                    (true, None) => {}
                }
            }
            Phase::Check { since, from, attempt } => {
                if let Some(s) = seen.filter(|_| now - since >= CHECK_MS) {
                    let moved = dist2d(s.pos, from);
                    if moved >= STARTED_M {
                        self.phase = Phase::Driving { since: now, route_gone: None, out_of_car: None };
                        step.note = Some(format!("Auto Drive started: the car moved {moved:.0} m in {CHECK_MS} ms"));
                    } else if attempt + 1 < ATTEMPTS {
                        self.phase = Phase::Press { start: now, attempt: attempt + 1 };
                        step.note = Some(format!("the car moved {moved:.0} m; {}", press_note(attempt + 1)));
                        step.pad = held(presses(attempt + 1).0, 0);
                    } else {
                        step.end = Some(format!("Auto Drive did not move the car in {ATTEMPTS} attempts"));
                    }
                }
            }
            Phase::Driving { since, route_gone, out_of_car } => {
                let lasting = |cond: bool, from: Option<u32>| cond.then(|| from.unwrap_or(now));
                let (route_gone, out_of_car) = match seen {
                    Some(s) => (lasting(!s.route, route_gone), lasting(!s.in_car, out_of_car)),
                    None => (route_gone, out_of_car),
                };
                self.phase = Phase::Driving { since, route_gone, out_of_car };
                step.end = if now - since >= self.drive_ms {
                    Some(format!("drove {} s", self.drive_ms / 1000))
                } else if route_gone.is_some_and(|t| now - t >= ROUTE_GONE_MS) {
                    Some("the route ended".into())
                } else if out_of_car.is_some_and(|t| now - t >= OUT_OF_CAR_MS) {
                    Some("the player is out of the car".into())
                } else {
                    None
                };
            }
        }
        if step.end.is_some() {
            self.phase = Phase::Done;
        }
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON_FOOT: Seen = Seen { in_car: false, pos: [0.0; 3], route: false };
    const IN_CAR: Seen = Seen { in_car: true, pos: [0.0; 3], route: true };

    /// Ticks every 100 ms over `[from, to)` seeing what `seen` returns, and collects the ticks' steps.
    fn run(a: &mut AutoDrive, from: u32, to: u32, seen: impl Fn(u32) -> Option<Seen>) -> Vec<(u32, Step)> {
        (from..to).step_by(100).map(|t| (t, a.tick(t, seen(t)))).collect()
    }

    fn buttons_at(steps: &[(u32, Step)], t: u32) -> u16 {
        steps.iter().find(|(at, _)| *at == t).map_or(0, |(_, s)| s.pad.buttons)
    }

    #[test]
    fn in_a_car_with_a_route_it_opens_the_cinematic_camera_holds_b_and_drives_until_its_time_is_up() {
        let mut a = AutoDrive::new(0, 60_000);
        let settle = run(&mut a, 0, 15_000, |_| Some(IN_CAR));
        assert!(settle.iter().all(|(_, s)| s.pad == RELEASED && s.end.is_none()));
        let steps = run(&mut a, 15_000, 22_000, |_| Some(IN_CAR));
        let pressing_from = steps.iter().find(|(_, s)| s.pad.buttons != 0).map(|(t, _)| *t).unwrap();
        assert_eq!(buttons_at(&steps, pressing_from), DPAD_DOWN);
        assert_eq!(buttons_at(&steps, pressing_from + 1_600), DPAD_DOWN | START);
        assert_eq!(buttons_at(&steps, pressing_from + 2_500), 0);
        assert_eq!(buttons_at(&steps, pressing_from + 4_000), B);
        // The game drives from here: 100 m within the check.
        let driving =
            run(&mut a, 22_000, 40_000, |t| Some(Seen { pos: [0.0, (t - 22_000) as f32 / 100.0, 0.0], ..IN_CAR }));
        assert!(driving.iter().any(|(_, s)| s.note.as_deref().is_some_and(|n| n.starts_with("Auto Drive started"))));
        assert!(driving.iter().all(|(_, s)| s.pad == RELEASED));
        let rest = run(&mut a, 40_000, 120_000, |_| Some(IN_CAR));
        let ended: Vec<_> = rest.iter().filter_map(|(t, s)| s.end.as_ref().map(|e| (*t, e.clone()))).collect();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].1, "drove 60 s");
        assert!(rest.iter().all(|(_, s)| s.pad == RELEASED));
    }

    #[test]
    fn on_foot_it_presses_y_to_get_in_and_gives_up_after_a_minute() {
        let mut a = AutoDrive::new(0, 60_000);
        let steps = run(&mut a, 0, 80_000, |_| Some(ON_FOOT));
        let y_presses = steps.windows(2).filter(|w| w[0].1.pad.buttons == 0 && w[1].1.pad.buttons == Y).count();
        assert_eq!(y_presses, 15);
        let ended: Vec<_> = steps.iter().filter_map(|(t, s)| s.end.as_ref().map(|e| (*t, e.as_str()))).collect();
        assert_eq!(ended, [(75_000, "the player did not get into a car")]);
    }

    #[test]
    fn when_the_car_never_moves_it_alternates_the_full_presses_and_b_alone_then_ends_the_run() {
        let mut a = AutoDrive::new(0, 60_000);
        let steps = run(&mut a, 0, 200_000, |_| Some(IN_CAR));
        let notes: Vec<&str> = steps.iter().filter_map(|(_, s)| s.note.as_deref()).collect();
        assert_eq!(notes.len(), 5);
        assert!(notes[1].ends_with("attempt 1: D-pad down + Menu for the cinematic camera, then B held"));
        assert!(notes[2].ends_with("attempt 2: B held"));
        assert!(notes[3].ends_with("attempt 3: D-pad down + Menu for the cinematic camera, then B held"));
        assert!(notes[4].ends_with("attempt 4: B held"));
        let ended: Vec<&str> = steps.iter().filter_map(|(_, s)| s.end.as_deref()).collect();
        assert_eq!(ended, ["Auto Drive did not move the car in 4 attempts"]);
    }

    #[test]
    fn a_route_gone_for_15_s_while_driving_ends_the_run() {
        let mut a = AutoDrive::new(0, 600_000);
        run(&mut a, 0, 22_000, |_| Some(IN_CAR));
        run(&mut a, 22_000, 40_000, |t| Some(Seen { pos: [0.0, (t - 22_000) as f32 / 100.0, 0.0], ..IN_CAR }));
        let steps = run(&mut a, 40_000, 70_000, |t| Some(Seen { route: t < 45_000, ..IN_CAR }));
        let ended: Vec<_> = steps.iter().filter_map(|(t, s)| s.end.as_ref().map(|e| (*t, e.as_str()))).collect();
        assert_eq!(ended, [(60_000, "the route ended")]);
    }
}
