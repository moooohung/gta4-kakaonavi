//! Test runs only: a course driven through the game's own script commands (natives.rs), as the GTA IV port's
//! autotest drove its runs. The player is put beside the car it last drove (or at a given spot) and seated at its
//! wheel, and the map waypoint is set; once the player is seen driving that car, it gets a drive-to-coordinate task
//! to the waypoint. A command that returns was only called: every step is checked by reading the game (the
//! player's position, GPS slot 0, the car and its driver seat, the car moving) and logged as a `COURSE` line. From
//! the hook's install the test pad holds nothing ([`active`]); only a course whose two drive tasks both leave the
//! car standing hands the player to the pad's Auto Drive (autodrive.rs). Any other end keeps the pad off for the
//! run, since a job that did not finish in time may still act on the player later. Further steps, such as
//! spawning a car once its command is found, belong in [`Course`] and [`run`].

use crate::gps;
use crate::mem::Image;
use crate::natives::{self, DEFAULT_DRIVING_STYLE, SEAT_DRIVER, ScriptRef};
use crate::offsets::vehicle::SEAT_EMPTY;
use crate::world::{self, Player, Vehicle};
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
    /// Seat the player at the wheel of the car it last drove and, once it drives it, drive to the waypoint.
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
/// The player counts as moved there within this distance (3D), and the waypoint as placed within this of the target.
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

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether a course owns the player: from its hook's install, before the test pad's first phase, until it hands
/// the player to the pad after both drive tasks stalled.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

fn finite(text: &str) -> Option<f32> {
    text.trim().parse::<f32>().ok().filter(|v| v.is_finite())
}

fn numbers<const N: usize>(text: &str) -> Option<[f32; N]> {
    let v: Vec<f32> = text.split(',').map(finite).collect::<Option<_>>()?;
    v.try_into().ok()
}

impl Course {
    /// The course in `PqpNavi.test.ini`, read through `get`: `teleport=car` or `teleport=x,y,z[,heading]`,
    /// `waypoint=x,y,z`, `drive=0|1` (1 needs a waypoint), `drive_speed=m/s`. None when it has none of these; an
    /// error for any value that is not one of these, numbers included that are not finite.
    pub fn parse<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Result<Option<Course>, String> {
        let teleport = match get("teleport") {
            None => None,
            Some("car") => Some(Teleport::BesideLastCar),
            Some(v) => Some(match (numbers::<3>(v), numbers::<4>(v)) {
                (Some(pos), _) => Teleport::At { pos, heading: 0.0 },
                (_, Some([x, y, z, heading])) => Teleport::At { pos: [x, y, z], heading },
                _ => return Err(format!("teleport={v}: not car, finite x,y,z or finite x,y,z,heading")),
            }),
        };
        let waypoint = match get("waypoint") {
            None => None,
            Some(v) => Some(numbers::<3>(v).ok_or_else(|| format!("waypoint={v}: not finite x,y,z"))?),
        };
        let drive = match get("drive") {
            None | Some("0") => false,
            Some("1") => true,
            Some(v) => return Err(format!("drive={v}: not 0 or 1")),
        };
        if drive && waypoint.is_none() {
            return Err("drive=1 needs a waypoint to drive to".to_owned());
        }
        let speed = match get("drive_speed") {
            None => DEFAULT_SPEED,
            Some(v) => {
                finite(v).filter(|s| *s > 0.0).ok_or_else(|| format!("drive_speed={v}: not a finite speed above 0"))?
            }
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

fn dist3d(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Whether `player` drives the car `car` (a guid): the car's position, what the player does instead, or None when
/// this sample's driver seat cannot be read.
fn driving(img: &Image, player: &Player, car: u32) -> Option<Result<V3, String>> {
    let Some(v) = &player.vehicle else { return Some(Err("on foot".to_owned())) };
    if v.guid != car {
        return Some(Err(format!("in car {:08X}, not {car:08X}", v.guid)));
    }
    Some(match world::driver_handle(img, car)? {
        d if d == player.guid => Ok(v.pos),
        SEAT_EMPTY => Err("in the car with the driver seat empty".to_owned()),
        d => Err(format!("in the car; the driver seat holds {d:08X}, not the player {:08X}", player.guid)),
    })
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

fn slot0(img: &Image) -> String {
    gps::read_slot(img, 0).map_or("unreadable".to_owned(), |s| {
        format!(
            "state={} active={} calc={} dirty={} dest={} points={}",
            s.state,
            s.active,
            s.calc,
            s.dirty,
            v3(s.dest),
            s.points.len()
        )
    })
}

/// Installs the script command hook the course needs, now: before scripts run and before the test pad's first
/// phase. From then the course owns the player until it hands it over ([`active`]).
pub fn install(img: &Image) -> bool {
    let r = natives::install(img);
    log!("COURSE natives install: {}", r.as_ref().map_or_else(|e| format!("error: {e}"), |()| "ok".to_owned()));
    ACTIVE.store(r.is_ok(), Ordering::Release);
    r.is_ok()
}

/// Runs `course` on a thread of its own, starting `START_AFTER` from now (the player has just appeared).
pub fn start(img: Image, course: Course, stop: &'static AtomicBool) {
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
        "COURSE {} start: {course:?}; player {:08X} at {}{}; last car (memory) {}",
        clock.at(),
        player.guid,
        v3(player.pos),
        player.vehicle.as_ref().map_or(String::new(), |v| format!(" in car {:08X}", v.guid)),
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
    let target_car = match (course.drive, &last_car) {
        (true, Some(car)) => Some(car.guid),
        (true, None) => {
            log!("COURSE {} drive=1: the player has no last car in memory; no seat, no drive", clock.at());
            None
        }
        (false, _) => None,
    };
    let (seat, waypoint) = (target_car.is_some(), course.waypoint);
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
        let from = dist3d(player.pos, target);
        let near = clock
            .wait_for(TELEPORT_WITHIN, || world::player(img).map(|p| p.pos).filter(|p| dist3d(*p, target) <= NEAR_M));
        match near {
            Some((p, after)) if from > NEAR_M => log!(
                "COURSE {} teleport verified: player at {}, {:.1} m from the target, moved {:.1} m from {} after {} ms",
                clock.at(),
                v3(p),
                dist3d(p, target),
                dist3d(p, player.pos),
                v3(player.pos),
                after.as_millis()
            ),
            Some((p, _)) => log!(
                "COURSE {} teleport NOT shown: the player started {from:.1} m from the target; now at {}, moved {:.1} m",
                clock.at(),
                v3(p),
                dist3d(p, player.pos)
            ),
            None => {
                let now = world::player(img).map(|p| p.pos);
                log!(
                    "COURSE {} teleport NOT verified after {} s: player at {}, {} m from the target, moved {} m",
                    clock.at(),
                    TELEPORT_WITHIN.as_secs(),
                    now.map_or("?".to_owned(), v3),
                    now.map_or("?".to_owned(), |p| format!("{:.1}", dist3d(p, target))),
                    now.map_or("?".to_owned(), |p| format!("{:.1}", dist3d(p, player.pos)))
                )
            }
        }
    }

    if let Some(w) = waypoint {
        let at_w = |img: &Image| gps::read_slot(img, 0).filter(|s| s.has_dest() && dist2d(s.dest, w) <= NEAR_M);
        match clock.wait_for(ROUTE_WITHIN, || at_w(img)) {
            Some((s, after)) => {
                log!(
                    "COURSE {} waypoint verified: slot0 state={} active={} dest={} after {} ms",
                    clock.at(),
                    s.state,
                    s.active,
                    v3(s.dest),
                    after.as_millis()
                );
                match clock.wait_for(ROUTE_WITHIN, || at_w(img).filter(|s| s.ready())) {
                    Some((s, after)) => log!(
                        "COURSE {} route computed: slot0 points={} rem={:.0} after {} ms",
                        clock.at(),
                        s.points.len(),
                        s.remaining_m,
                        after.as_millis()
                    ),
                    None => log!(
                        "COURSE {} no route points in {} s: slot0 {}",
                        clock.at(),
                        ROUTE_WITHIN.as_secs(),
                        slot0(img)
                    ),
                }
            }
            None => log!(
                "COURSE {} waypoint NOT verified in {} s: slot0 {}",
                clock.at(),
                ROUTE_WITHIN.as_secs(),
                slot0(img)
            ),
        }
    }

    let Some(target_car) = target_car else { return log!("COURSE {} done (no drive)", clock.at()) };
    if car == ScriptRef::default() {
        return log!(
            "COURSE {} GET_PLAYERS_LAST_VEHICLE returned none though memory holds car {target_car:08X}; no seat, no drive",
            clock.at()
        );
    }
    let mut last = "not read".to_owned();
    let seated = clock.wait_for(SEATED_WITHIN, || {
        let p = world::player(img)?;
        match driving(img, &p, target_car) {
            Some(Ok(pos)) => Some(pos),
            Some(Err(why)) => {
                last = why;
                None
            }
            None => {
                last = "in the car; its driver seat unreadable".to_owned();
                None
            }
        }
    });
    let Some((pos, after)) = seated else {
        return log!(
            "COURSE {} seat NOT verified: the player does not drive car {target_car:08X} after {} s ({last})",
            clock.at(),
            SEATED_WITHIN.as_secs()
        );
    };
    log!(
        "COURSE {} seat verified: the player drives car {target_car:08X} at {} after {} ms; slot0 {}",
        clock.at(),
        v3(pos),
        after.as_millis(),
        slot0(img)
    );
    let Some(to) = waypoint else { return };
    drive(img, clock, (ped, car, target_car), to, course.speed);
}

/// Gives the drive-to-coordinate task, then watches the car until it arrives, stalls twice, the player stops
/// driving it or `DRIVE_LIMIT` passes. `who` is the ped and car references and the car's guid.
fn drive(img: &Image, clock: &Clock, who: (ScriptRef, ScriptRef, u32), to: V3, speed: f32) {
    let (ped, car, guid) = who;
    let task = move |t: &natives::OnScriptThread| {
        t.task_vehicle_drive_to_coord(ped, car, to, speed, DEFAULT_DRIVING_STYLE, ARRIVE_M);
    };
    match natives::run(task, JOB_TIMEOUT) {
        Ok(()) => log!("COURSE {} called: TASK_VEHICLE_DRIVE_TO_COORD to {} at {speed} m/s", clock.at(), v3(to)),
        Err(e) => return log!("COURSE {} drive task failed: {e}; course ends", clock.at()),
    }
    let start = Instant::now();
    let mut wandered = false;
    let mut unread = 0u32;
    let mut samples: Vec<(Instant, V3)> = Vec::new();
    let mut reported = Instant::now();
    while start.elapsed() < DRIVE_LIMIT && clock.sleep(Duration::from_secs(1)) {
        // A sample that cannot be read whole is not the player leaving the car.
        let Some(p) = world::player(img) else {
            unread += 1;
            continue;
        };
        let pos = match driving(img, &p, guid) {
            None => {
                unread += 1;
                continue;
            }
            Some(Err(why)) => {
                return log!("COURSE {} the player stopped driving car {guid:08X} ({why}); course ends", clock.at());
            }
            Some(Ok(pos)) => pos,
        };
        let now = Instant::now();
        samples.push((now, pos));
        let left = dist2d(pos, to);
        if left <= ARRIVE_M {
            return log!(
                "COURSE {} drive verified: arrived {:.1} m from the target after {} s ({unread} unreadable samples)",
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
            ACTIVE.store(false, Ordering::Release);
            return log!(
                "COURSE {} drive NOT verified: the car stood still under both drive tasks; course ends, the test pad's Auto Drive may take over",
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
    log!(
        "COURSE {} drive ended without arriving after {} s ({unread} unreadable samples)",
        clock.at(),
        start.elapsed().as_secs()
    );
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
    fn the_course_keys_give_teleport_waypoint_and_drive() {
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
        assert_eq!(parse("waypoint=1,2,3\ndrive=0").map(|c| c.map(|c| c.drive)), Ok(Some(false)));
    }

    #[test]
    fn a_course_value_that_is_not_a_finite_number_or_a_known_word_skips_the_course() {
        for ini in [
            "teleport=1,2",
            "teleport=inf,2,3",
            "teleport=1,2,3,NaN",
            "waypoint=a,b,c",
            "waypoint=1,NaN,3",
            "waypoint=1,2,inf",
            "drive=1",
            "waypoint=1,2,3\ndrive=yes",
            "waypoint=1,2,3\ndrive=true",
            "waypoint=1,2,3\ndrive_speed=-4",
            "waypoint=1,2,3\ndrive_speed=0",
            "waypoint=1,2,3\ndrive_speed=inf",
            "waypoint=1,2,3\ndrive_speed=NaN",
        ] {
            assert!(parse(ini).is_err(), "accepted: {ini:?}");
        }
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
