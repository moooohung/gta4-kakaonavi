//! Test runs only: a course driven through the game's own script commands (natives.rs), as the GTA IV port's
//! autotest drove its runs. The player is put beside the car it last drove (or at a given spot) and seated in it,
//! and the map waypoint is set; once the player is seen in the car, the car gets a drive-to-coordinate task to the
//! waypoint. A command that returns was only called: every step is checked by reading the game (the player's
//! position, GPS slot 0, the player's car, the car moving) and logged as a `COURSE` line. When the drive tasks do
//! not move the car, the virtual pad may take over as the fallback (autodrive.rs, [`pad_may_drive`]). Further
//! steps, such as spawning a car once its command is found, belong in [`Course`] and [`run`].

use crate::gps;
use crate::mem::Image;
use crate::natives::{self, DEFAULT_DRIVING_STYLE, SEAT_DRIVER, ScriptRef};
use crate::world::{self, Vehicle};
use pqpnavi_core::guide::{V3, dist2d};
use pqpnavi_core::log;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Teleport {
    /// Beside the driver's door of the car the player last drove.
    BesideLastCar,
    At {
        pos: V3,
        heading: f32,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Course {
    pub teleport: Option<Teleport>,
    pub waypoint: Option<V3>,
    /// Seat the player in the car it last drove and, once seated, drive it to the waypoint.
    pub drive: bool,
    /// The drive task's cruise speed, m/s.
    pub speed: f32,
}

const DEFAULT_SPEED: f32 = 15.0;
/// After the player appears, scripts settle this long before the course starts.
const START_AFTER: Duration = Duration::from_secs(10);
const JOB_TIMEOUT: Duration = Duration::from_secs(15);
const TELEPORT_WITHIN: Duration = Duration::from_secs(5);
const ROUTE_WITHIN: Duration = Duration::from_secs(15);
const SEATED_WITHIN: Duration = Duration::from_secs(20);
/// The player counts as moved there within this distance, and the waypoint as placed within this of the target.
const NEAR_M: f32 = 10.0;
/// Beside the driver's door, to the car's left.
const BESIDE_CAR_M: f32 = 2.5;
/// The drive task's arrival radius, and when the course counts the car as arrived.
const ARRIVE_M: f32 = 15.0;
/// A driving car that moves less than this over `STALL` is stalled.
const STALL_M: f32 = 5.0;
const STALL: Duration = Duration::from_secs(20);
const DRIVE_LIMIT: Duration = Duration::from_secs(600);
const REPORT_EVERY: Duration = Duration::from_secs(5);

static COURSE_DRIVES: AtomicBool = AtomicBool::new(false);
static PAD_FALLBACK: AtomicBool = AtomicBool::new(false);

/// Whether the virtual pad may take the car into the game's Auto Drive: always, unless a course drives it and
/// its drive tasks have not yet failed to move the car.
pub fn pad_may_drive() -> bool {
    !COURSE_DRIVES.load(Ordering::Relaxed) || PAD_FALLBACK.load(Ordering::Relaxed)
}

fn numbers<const N: usize>(text: &str) -> Option<[f32; N]> {
    let v: Vec<f32> = text.split(',').map(|s| s.trim().parse().ok()).collect::<Option<_>>()?;
    v.try_into().ok()
}

impl Course {
    /// The course in `PqpNavi.test.ini`, read through `get`: `teleport=car` or `teleport=x,y,z[,heading]`,
    /// `waypoint=x,y,z`, `drive=1` (with a waypoint), `drive_speed=m/s`. None when it has none of these.
    pub fn parse<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Result<Option<Course>, String> {
        let teleport = match get("teleport") {
            None => None,
            Some("car") => Some(Teleport::BesideLastCar),
            Some(v) => Some(match (numbers::<3>(v), numbers::<4>(v)) {
                (Some(pos), _) => Teleport::At { pos, heading: 0.0 },
                (_, Some([x, y, z, heading])) => Teleport::At { pos: [x, y, z], heading },
                _ => return Err(format!("teleport={v}: not car, x,y,z or x,y,z,heading")),
            }),
        };
        let waypoint = match get("waypoint") {
            None => None,
            Some(v) => Some(numbers::<3>(v).ok_or_else(|| format!("waypoint={v}: not x,y,z"))?),
        };
        let drive = get("drive") == Some("1");
        if drive && waypoint.is_none() {
            return Err("drive=1 needs a waypoint to drive to".to_owned());
        }
        let speed = match get("drive_speed") {
            None => DEFAULT_SPEED,
            Some(v) => v.parse().ok().filter(|s: &f32| *s > 0.0).ok_or_else(|| format!("drive_speed={v}"))?,
        };
        Ok((teleport.is_some() || waypoint.is_some() || drive).then_some(Course { teleport, waypoint, drive, speed }))
    }
}

/// Where `Teleport::BesideLastCar` puts the player: beside the driver's door, facing the car's way.
fn beside(car: &Vehicle) -> (V3, f32) {
    let right = car.axes[0];
    let pos = [car.pos[0] - right[0] * BESIDE_CAR_M, car.pos[1] - right[1] * BESIDE_CAR_M, car.pos[2] + 0.5];
    (pos, world::heading_deg(car.axes[1]))
}

struct Clock {
    start: Instant,
    stop: &'static AtomicBool,
}

impl Clock {
    fn at(&self) -> String {
        format!(
            "t=+{:.1}s hook_hits={}",
            self.start.elapsed().as_secs_f32(),
            natives::HOOK_HITS.load(Ordering::Relaxed)
        )
    }

    /// Sleeps `d`; false once the game is stopping.
    fn sleep(&self, d: Duration) -> bool {
        std::thread::sleep(d);
        !self.stop.load(Ordering::Relaxed)
    }

    /// Checks `f` every quarter second for `within`; its first answer and when it came.
    fn wait_for<T>(&self, within: Duration, mut f: impl FnMut() -> Option<T>) -> Option<(T, Duration)> {
        let from = Instant::now();
        loop {
            if let Some(v) = f() {
                return Some((v, from.elapsed()));
            }
            if from.elapsed() >= within || !self.sleep(Duration::from_millis(250)) {
                return None;
            }
        }
    }
}

fn v3(p: V3) -> String {
    format!("{:.1},{:.1},{:.1}", p[0], p[1], p[2])
}

/// Installs the script command hook now, before scripts run; the course needs it.
pub fn install(img: &Image) -> bool {
    let r = natives::install(img);
    log!("COURSE natives install: {}", r.as_ref().map_or_else(|e| format!("error: {e}"), |()| "ok".to_owned()));
    r.is_ok()
}

/// Runs `course` on a thread of its own, starting `START_AFTER` from now (the player has just appeared).
pub fn start(img: Image, course: Course, stop: &'static AtomicBool) {
    COURSE_DRIVES.store(course.drive, Ordering::Relaxed);
    std::thread::spawn(move || {
        let clock = Clock { start: Instant::now(), stop };
        if clock.sleep(START_AFTER) {
            run(&img, &course, &clock);
        }
    });
}

fn run(img: &Image, course: &Course, clock: &Clock) {
    let Some(player) = world::player(img) else { return log!("COURSE {} no player; course not run", clock.at()) };
    let last_car = world::last_vehicle(img, player.guid);
    log!(
        "COURSE {} start: {course:?}; player at {}; last car (memory) {}",
        clock.at(),
        v3(player.pos),
        last_car.as_ref().map_or("none".to_owned(), |c| format!("{:08X} at {}", c.guid, v3(c.pos)))
    );
    let teleport = match course.teleport {
        None => None,
        Some(Teleport::At { pos, heading }) => Some((pos, heading)),
        Some(Teleport::BesideLastCar) => match &last_car {
            Some(car) => Some(beside(car)),
            None => {
                log!("COURSE {} teleport=car: the player has no last car; not moved", clock.at());
                None
            }
        },
    };
    let (seat, waypoint) = (course.drive, course.waypoint);
    let called = natives::run(
        move |t| {
            let ped = t.local_player_ped();
            if ped == ScriptRef::default() {
                return Err("GET_PLAYER_PED(local) returned no reference".to_owned());
            }
            let car = t.players_last_vehicle();
            if let Some((pos, heading)) = teleport {
                t.set_entity_coords(ped, pos, heading);
            }
            if seat && car != ScriptRef::default() {
                t.set_ped_into_vehicle(ped, car, SEAT_DRIVER);
            }
            if let Some(w) = waypoint {
                t.set_waypoint(w);
            }
            Ok((ped, car))
        },
        JOB_TIMEOUT,
    )
    .map_err(String::from)
    .and_then(|r| r);
    let (ped, car) = match called {
        Ok(refs) => refs,
        Err(e) => return log!("COURSE {} first job failed: {e}; course ends", clock.at()),
    };
    log!(
        "COURSE {} called: ped={:X?} last car={:X?}{}{}{}",
        clock.at(),
        ped.0,
        car.0,
        teleport.map_or(String::new(), |(p, h)| format!(", SET_ENTITY_COORDS {} heading {h:.0}", v3(p))),
        if seat && car != ScriptRef::default() { ", SET_PED_INTO_VEHICLE driver" } else { "" },
        waypoint.map_or(String::new(), |w| format!(", SET_WAYPOINT {}", v3(w))),
    );

    if let Some((target, _)) = teleport {
        let moved = clock.wait_for(TELEPORT_WITHIN, || {
            world::player(img).map(|p| p.vehicle.map_or(p.pos, |v| v.pos)).filter(|p| dist2d(*p, target) <= NEAR_M)
        });
        match moved {
            Some((p, after)) => log!(
                "COURSE {} teleport verified: player at {} ({:.1} m from target) after {} ms",
                clock.at(),
                v3(p),
                dist2d(p, target),
                after.as_millis()
            ),
            None => log!(
                "COURSE {} teleport NOT verified: player at {} after {} s",
                clock.at(),
                world::player(img).map_or("?".to_owned(), |p| v3(p.pos)),
                TELEPORT_WITHIN.as_secs()
            ),
        }
    }

    if let Some(w) = waypoint {
        let route = clock
            .wait_for(ROUTE_WITHIN, || gps::read_slot(img, 0).filter(|s| s.ready() && dist2d(s.dest, w) <= NEAR_M));
        match route {
            Some((s, after)) => log!(
                "COURSE {} waypoint verified: slot0 state={} dest={} points={} rem={:.0} after {} ms",
                clock.at(),
                s.state,
                v3(s.dest),
                s.points.len(),
                s.remaining_m,
                after.as_millis()
            ),
            None => log!(
                "COURSE {} waypoint NOT verified in {} s: slot0 {}",
                clock.at(),
                ROUTE_WITHIN.as_secs(),
                gps::read_slot(img, 0).map_or("unreadable".to_owned(), |s| format!(
                    "state={} active={} calc={} dest={} points={}",
                    s.state,
                    s.active,
                    s.calc,
                    v3(s.dest),
                    s.points.len()
                ))
            ),
        }
    }

    if !seat {
        return log!("COURSE {} done (no drive)", clock.at());
    }
    if car == ScriptRef::default() {
        return log!("COURSE {} the player has no last car; no seat, no drive", clock.at());
    }
    let seated = clock.wait_for(SEATED_WITHIN, || world::player(img).and_then(|p| p.vehicle));
    let Some((in_car, after)) = seated else {
        return log!(
            "COURSE {} seat NOT verified: the player is not in a car after {} s",
            clock.at(),
            SEATED_WITHIN.as_secs()
        );
    };
    log!(
        "COURSE {} seat verified: in car {:08X} at {} after {} ms",
        clock.at(),
        in_car.guid,
        v3(in_car.pos),
        after.as_millis()
    );
    let Some(to) = waypoint else { return };
    drive(img, clock, ped, car, to, course.speed);
}

/// Gives the drive-to-coordinate task, then watches the car until it arrives, stalls twice or `DRIVE_LIMIT` passes.
fn drive(img: &Image, clock: &Clock, ped: ScriptRef, car: ScriptRef, to: V3, speed: f32) {
    let task = move |t: &natives::OnScriptThread| {
        t.task_vehicle_drive_to_coord(ped, car, to, speed, DEFAULT_DRIVING_STYLE, ARRIVE_M);
    };
    match natives::run(task, JOB_TIMEOUT) {
        Ok(()) => log!("COURSE {} called: TASK_VEHICLE_DRIVE_TO_COORD to {} at {speed} m/s", clock.at(), v3(to)),
        Err(e) => return log!("COURSE {} drive task failed: {e}; course ends", clock.at()),
    }
    let start = Instant::now();
    let mut wandered = false;
    let mut samples: Vec<(Instant, V3)> = Vec::new();
    let mut reported = Instant::now();
    while start.elapsed() < DRIVE_LIMIT && clock.sleep(Duration::from_secs(1)) {
        let Some(pos) = world::player(img).and_then(|p| p.vehicle).map(|v| v.pos) else {
            return log!("COURSE {} the player left the car; course ends", clock.at());
        };
        let now = Instant::now();
        samples.push((now, pos));
        let left = dist2d(pos, to);
        if left <= ARRIVE_M {
            return log!(
                "COURSE {} drive verified: arrived {:.1} m from the target after {} s",
                clock.at(),
                left,
                start.elapsed().as_secs()
            );
        }
        let speed_now =
            samples.iter().rev().nth(1).map_or(0.0, |(t, p)| dist2d(pos, *p) / now.duration_since(*t).as_secs_f32());
        if reported.elapsed() >= REPORT_EVERY {
            reported = now;
            log!(
                "COURSE {} driving: car at {} speed {:.1} m/s, {:.0} m to target",
                clock.at(),
                v3(pos),
                speed_now,
                left
            );
        }
        let Some(&(_, then)) = samples.iter().find(|(t, _)| now.duration_since(*t) <= STALL) else { continue };
        if now.duration_since(samples[0].0) < STALL || dist2d(pos, then) >= STALL_M {
            continue;
        }
        if wandered {
            PAD_FALLBACK.store(true, Ordering::Relaxed);
            return log!(
                "COURSE {} drive NOT verified: the car stood still under both drive tasks; the pad may take over",
                clock.at()
            );
        }
        wandered = true;
        samples.clear();
        let wander = move |t: &natives::OnScriptThread| {
            t.task_vehicle_drive_wander(ped, car, speed, DEFAULT_DRIVING_STYLE);
        };
        match natives::run(wander, JOB_TIMEOUT) {
            Ok(()) => log!(
                "COURSE {} the car moved under {STALL_M} m in {} s; called TASK_VEHICLE_DRIVE_WANDER",
                clock.at(),
                STALL.as_secs()
            ),
            Err(e) => return log!("COURSE {} wander task failed: {e}; course ends", clock.at()),
        }
    }
    log!("COURSE {} drive ended without arriving after {} s", clock.at(), start.elapsed().as_secs());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(ini: &str) -> Result<Option<Course>, String> {
        Course::parse(|key| {
            ini.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()))
        })
    }

    #[test]
    fn the_course_keys_give_teleport_waypoint_and_drive_and_bad_values_are_refused() {
        assert_eq!(parse("trace=1"), Ok(None));
        assert_eq!(
            parse("teleport=car\nwaypoint=-2410.9, -5637.8, 2.4\ndrive=1\ndrive_speed=12"),
            Ok(Some(Course {
                teleport: Some(Teleport::BesideLastCar),
                waypoint: Some([-2410.9, -5637.8, 2.4]),
                drive: true,
                speed: 12.0
            }))
        );
        assert_eq!(
            parse("teleport=1,2,3,90").map(|c| c.and_then(|c| c.teleport)),
            Ok(Some(Teleport::At { pos: [1.0, 2.0, 3.0], heading: 90.0 }))
        );
        assert_eq!(
            parse("teleport=1,2,3").map(|c| c.and_then(|c| c.teleport)),
            Ok(Some(Teleport::At { pos: [1.0, 2.0, 3.0], heading: 0.0 }))
        );
        assert_eq!(parse("waypoint=1,2,3").map(|c| c.map(|c| (c.drive, c.speed))), Ok(Some((false, DEFAULT_SPEED))));
        assert!(parse("teleport=1,2").is_err());
        assert!(parse("waypoint=a,b,c").is_err());
        assert!(parse("drive=1").is_err());
        assert!(parse("waypoint=1,2,3\ndrive_speed=-4").is_err());
    }

    #[test]
    fn beside_the_car_is_left_of_its_driver_door_facing_its_way() {
        // A car at the origin pointing north (+y): its right is +x, so the driver's side is -x.
        let car = Vehicle {
            ptr: 0,
            guid: 0,
            pos: [10.0, 20.0, 3.0],
            axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            personal: None,
        };
        let (pos, heading) = beside(&car);
        assert_eq!(pos, [10.0 - BESIDE_CAR_M, 20.0, 3.5]);
        assert_eq!(heading, 0.0);
    }
}
