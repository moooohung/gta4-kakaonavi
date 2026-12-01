//! Test runs only: a course driven through the game's own script commands (natives.rs), as the GTA IV port's
//! autotest drove its runs. The player gets a car: one spawned on the road nearest it, or the car it last drove,
//! beside which it is put. It is seated at the wheel; once the player is seen driving that car, the map waypoint
//! is set and the car gets the road-following drive task to it. A command that returns was only called: every
//! step is checked by reading the game (the player's position, GPS slot 0, the car, its model and driver seat, the
//! car's way along the route) and logged as a `COURSE` line. From the hook's install the test pad holds nothing
//! ([`active`]); only a course whose two drive tasks both leave the car standing hands the player to the pad's
//! Auto Drive (autodrive.rs). Any other end keeps the pad off for the run, since a job that did not finish in time
//! may still act on the player later.

use crate::gps::{self, Slot};
use crate::mem::Image;
use crate::natives::{self, DEFAULT_DRIVING_STYLE, SEAT_DRIVER, ScriptRef};
use crate::offsets::path::ROAD_CLASSES;
use crate::world::{self, Node, Player, Vehicle};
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
    /// Seat the player at the wheel of its car and, once it drives it, drive to the waypoint.
    pub drive: bool,
    /// The drive task's cruise speed, m/s.
    pub speed: f32,
    /// The model name of the car to spawn for the drive, instead of the car the player last drove.
    pub spawn: Option<String>,
}

const DEFAULT_SPEED: f32 = 15.0;
/// After the player appears, scripts settle this long before the course starts.
const START_AFTER: Duration = Duration::from_secs(10);
const JOB_TIMEOUT: Duration = Duration::from_secs(15);
const TELEPORT_WITHIN: Duration = Duration::from_secs(5);
const ROUTE_WITHIN: Duration = Duration::from_secs(15);
const SEATED_WITHIN: Duration = Duration::from_secs(20);
/// gta6master's bound for a whole spawn (docs/gta6-natives.md 5).
const SPAWN_WITHIN: Duration = Duration::from_secs(20);
/// The player counts as moved there within this distance (3D), and the waypoint as placed within this of the target.
const NEAR_M: f32 = 10.0;
/// Beside the driver's door, to the car's left.
const BESIDE_CAR_M: f32 = 2.5;
/// How far from the player a road node for the spawn may be.
const ROAD_WITHIN_M: f32 = 150.0;
/// The car the player drives is the spawned one only within this of the spawn point (the request lets the game
/// place it within 3 m).
const SPAWN_NEAR_M: f32 = 5.0;
/// The drive task's stop range, and when the course counts the car as arrived.
const ARRIVE_M: f32 = 15.0;
/// A route to the same destination counts as computed anew when it gains points or its remaining length grows
/// by more than this (on the 03:02 drive it never grew by more than 5 m without a recalculation, evidence 7.6).
const REROUTE_M: f32 = 5.0;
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
    /// `waypoint=x,y,z`, `drive=0|1` (1 needs a waypoint), `drive_speed=m/s`, `spawn=<model name>` (needs
    /// `drive=1`; not with `teleport=car`). None when it has none of these; an error for any value that is not one
    /// of these, numbers included that are not finite.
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
        let spawn = match get("spawn") {
            None => None,
            Some(v) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => Some(v.to_owned()),
            Some(v) => return Err(format!("spawn={v}: not a model name (letters, digits and _)")),
        };
        if spawn.is_some() && !drive {
            return Err("spawn needs drive=1: the spawned car is checked once the player drives it".to_owned());
        }
        if spawn.is_some() && teleport == Some(Teleport::BesideLastCar) {
            return Err("teleport=car and spawn both choose the car".to_owned());
        }
        Ok((teleport.is_some() || waypoint.is_some() || drive).then_some(Course {
            teleport,
            waypoint,
            drive,
            speed,
            spawn,
        }))
    }
}

/// Where `Teleport::BesideLastCar` puts the player: beside the driver's door, facing the car's way.
fn beside(car: &Vehicle) -> (V3, f32) {
    let right = car.axes[0];
    let pos = [car.pos[0] - right[0] * BESIDE_CAR_M, car.pos[1] - right[1] * BESIDE_CAR_M, car.pos[2] + 0.5];
    (pos, world::heading_deg(car.axes[1]))
}

/// Where a spawned car goes: the road node nearest `near` in its region (one of `ROAD_CLASSES`, within
/// `ROAD_WITHIN_M`), 1 m up, facing along a link that has lanes leaving it, else along any link. Also the node.
fn road_spot(img: &Image, near: V3) -> Option<(V3, f32, Node)> {
    let node = world::nodes_near(img, near)
        .into_iter()
        .filter(|n| ROAD_CLASSES.contains(&n.class) && dist2d(n.pos, near) <= ROAD_WITHIN_M)
        .min_by(|a, b| dist2d(a.pos, near).total_cmp(&dist2d(b.pos, near)))?;
    let forward = node.links.iter().filter(|l| l.lanes_forward > 0);
    let ahead =
        forward.chain(node.links.iter().filter(|l| l.lanes_forward == 0)).find_map(|l| world::node(img, l.to))?;
    let heading = world::heading_deg([ahead.pos[0] - node.pos[0], ahead.pos[1] - node.pos[1], 0.0]);
    Some(([node.pos[0], node.pos[1], node.pos[2] + 1.0], heading, node))
}

fn dist3d(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The 2D distance from `p` to the polyline through `points`; None without a segment.
fn off_route(points: &[V3], p: V3) -> Option<f32> {
    points.windows(2).map(|w| gps::segment_dist(w[0], w[1], p)).min_by(f32::total_cmp)
}

/// The median, 90th percentile and largest of `v`, for the log.
fn spread(v: &[f32]) -> String {
    let mut s = v.to_vec();
    s.sort_by(f32::total_cmp);
    let Some(&max) = s.last() else { return "no samples".to_owned() };
    let q = |f: f32| s[((s.len() - 1) as f32 * f).round() as usize];
    format!("median {:.1} m, p90 {:.1} m, max {max:.1} m over {} samples", q(0.5), q(0.9), s.len())
}

/// Whether `player` drives a car, the one with guid `car` or any when None: that car, what the player does
/// instead, or None when this sample's driver seat cannot be read.
fn driving(img: &Image, player: &Player, car: Option<u32>) -> Option<Result<Vehicle, String>> {
    let Some(v) = &player.vehicle else { return Some(Err("on foot".to_owned())) };
    if let Some(car) = car
        && v.guid != car
    {
        return Some(Err(format!("in car {:08X}, not {car:08X}", v.guid)));
    }
    Some(match world::driver(img, v.guid)? {
        Some(d) if d == player.ped => Ok(v.clone()),
        None => Err(format!("in car {:08X} with the driver seat empty", v.guid)),
        Some(d) => {
            Err(format!("in car {:08X}; the driver seat holds ped {d:X}, not the player {:X}", v.guid, player.ped))
        }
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

/// Logs whether GPS slot 0 took the waypoint `w`, then whether it computed a route to it; that route, in driving
/// order, when it did.
fn check_waypoint(img: &Image, clock: &Clock, w: V3) -> Option<Slot> {
    let at_w = |img: &Image| gps::read_slot(img, 0).filter(|s| s.has_dest() && dist2d(s.dest, w) <= NEAR_M);
    let Some((s, after)) = clock.wait_for(ROUTE_WITHIN, || at_w(img)) else {
        log!("COURSE {} waypoint NOT verified in {} s: slot0 {}", clock.at(), ROUTE_WITHIN.as_secs(), slot0(img));
        return None;
    };
    log!(
        "COURSE {} waypoint verified: slot0 state={} active={} dest={} after {} ms",
        clock.at(),
        s.state,
        s.active,
        v3(s.dest),
        after.as_millis()
    );
    let Some((mut s, after)) = clock.wait_for(ROUTE_WITHIN, || at_w(img).filter(Slot::ready)) else {
        log!("COURSE {} no route points in {} s: slot0 {}", clock.at(), ROUTE_WITHIN.as_secs(), slot0(img));
        return None;
    };
    s.orient();
    log!(
        "COURSE {} route computed: slot0 points={} rem={:.0} first {} last {} after {} ms",
        clock.at(),
        s.points.len(),
        s.remaining_m,
        v3(s.points[0]),
        v3(s.points[s.points.len() - 1]),
        after.as_millis()
    );
    Some(s)
}

/// Spawns a car of model `name` on the road nearest the player: its reference, the spawn point and heading asked
/// for, and the model key. None, logged, when no car was made.
fn spawn(img: &Image, clock: &Clock, name: &str) -> Option<(ScriptRef, V3, f32, u64)> {
    let Some(near) = world::player(img).map(|p| p.pos) else {
        log!("COURSE {} spawn: the player cannot be read; course ends", clock.at());
        return None;
    };
    let Some((at, heading, node)) = road_spot(img, near) else {
        log!(
            "COURSE {} spawn: no road node (class {ROAD_CLASSES:?}) within {ROAD_WITHIN_M} m of the player at {}; course ends",
            clock.at(),
            v3(near)
        );
        return None;
    };
    let key = natives::model_key(name);
    log!(
        "COURSE {} spawn {name} (key {key:016X}) on road node {:08X} class {} flags {:08X}, {:.1} m from the player at {}: at {} heading {heading:.0}",
        clock.at(),
        node.addr,
        node.class,
        node.flags,
        dist2d(node.pos, near),
        v3(near),
        v3(at)
    );
    match natives::spawn_vehicle(img, key, at, heading.to_radians(), SPAWN_WITHIN) {
        Ok(car) => {
            log!("COURSE {} called: spawn_vehicle returned {:X?}", clock.at(), car.0);
            Some((car, at, heading, key))
        }
        Err(e) => {
            let nearest =
                natives::vehicles_of_model(img, key).map_or("the vehicle pool is unreadable".to_owned(), |cars| {
                    let mut cars: Vec<(f32, V3)> = cars.into_iter().map(|p| (dist2d(p, at), p)).collect();
                    cars.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let shown: Vec<String> =
                        cars.iter().take(5).map(|(d, p)| format!("{d:.1} m at {}", v3(*p))).collect();
                    format!(
                        "{} vehicles of the model in the pool; nearest the spawn point: [{}]",
                        cars.len(),
                        shown.join("; ")
                    )
                });
            log!("COURSE {} spawn failed: {e}; {nearest}; course ends", clock.at());
            None
        }
    }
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
    let waypoint_now = course.waypoint.filter(|_| !course.drive);
    let protect = course.spawn.is_some();
    let called = natives::run(
        move |t| {
            let ped = t.local_player_ped();
            if ped == ScriptRef::default() {
                return Err("GET_PLAYER_PED(local) returned no reference".to_owned());
            }
            if protect {
                t.set_max_wanted_level(0);
                t.set_player_wanted_level(ped, 0);
                t.set_entity_invincible(ped, true);
            }
            let car = t.players_last_vehicle();
            if let Some((pos, heading)) = teleport {
                t.set_entity_coords(ped, pos, heading);
            }
            if let Some(w) = waypoint_now {
                t.set_waypoint(w);
            }
            Ok((ped, car))
        },
        JOB_TIMEOUT,
    )
    .map_err(String::from)
    .and_then(|r| r);
    let (ped, last_ref) = match called {
        Ok(refs) => refs,
        Err(e) => return log!("COURSE {} first job failed: {e}; course ends", clock.at()),
    };
    log!(
        "COURSE {} called: ped={:X?} last car={:X?}{}{}{}",
        clock.at(),
        ped.0,
        last_ref.0,
        if protect { ", SET_MAX_WANTED_LEVEL 0, SET_PLAYER_WANTED_LEVEL 0, SET_ENTITY_INVINCIBLE player" } else { "" },
        teleport.map_or(String::new(), |(p, h)| format!(", SET_ENTITY_COORDS {} heading {h:.0}", v3(p))),
        waypoint_now.map_or(String::new(), |w| format!(", SET_WAYPOINT {}", v3(w))),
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

    if let Some(w) = waypoint_now {
        check_waypoint(img, clock, w);
    }
    let (true, Some(to)) = (course.drive, course.waypoint) else {
        return log!("COURSE {} done (no drive)", clock.at());
    };

    let (car, want, spawned) = match &course.spawn {
        Some(name) => match spawn(img, clock, name) {
            Some((car, at, heading, key)) => (car, None, Some((at, heading, key))),
            None => return,
        },
        None => match &last_car {
            Some(c) if last_ref != ScriptRef::default() => (last_ref, Some(c.guid), None),
            Some(c) => {
                return log!(
                    "COURSE {} GET_PLAYERS_LAST_VEHICLE returned none though memory holds car {:08X}; no seat, no drive",
                    clock.at(),
                    c.guid
                );
            }
            None => {
                return log!("COURSE {} drive=1: the player has no last car in memory; no seat, no drive", clock.at());
            }
        },
    };
    let seat = natives::run(
        move |t| {
            t.set_ped_into_vehicle(ped, car, SEAT_DRIVER);
            if protect {
                t.set_entity_invincible(car, true);
            }
        },
        JOB_TIMEOUT,
    );
    match seat {
        Ok(()) => log!(
            "COURSE {} called: SET_PED_INTO_VEHICLE driver{}",
            clock.at(),
            if protect { ", SET_ENTITY_INVINCIBLE car" } else { "" }
        ),
        Err(e) => return log!("COURSE {} seat job failed: {e}; course ends", clock.at()),
    }

    let mut last = "not read".to_owned();
    let seated = clock.wait_for(SEATED_WITHIN, || {
        let p = world::player(img)?;
        match driving(img, &p, want) {
            Some(Ok(v)) => Some(v),
            Some(Err(why)) => {
                last = why;
                None
            }
            None => {
                let car = p.vehicle.map_or(0, |v| v.guid);
                let handle = world::driver_handle(img, car);
                last = format!("in car {car:08X}; driver seat handle {handle:08X?} does not resolve to a ped");
                None
            }
        }
    });
    let Some((in_car, after)) = seated else {
        return log!(
            "COURSE {} seat NOT verified: the player drives no {} after {} s ({last})",
            clock.at(),
            want.map_or("car".to_owned(), |g| format!("car {g:08X}")),
            SEATED_WITHIN.as_secs()
        );
    };
    log!(
        "COURSE {} seat verified: the player drives car {:08X} at {} heading {:.0} after {} ms; slot0 {}",
        clock.at(),
        in_car.guid,
        v3(in_car.pos),
        world::heading_deg(in_car.axes[1]),
        after.as_millis(),
        slot0(img)
    );
    if let Some((at, heading, key)) = spawned {
        let off = dist2d(in_car.pos, at);
        let model = world::model_key(in_car.ptr);
        let was_last = last_car.as_ref().is_some_and(|c| c.guid == in_car.guid);
        let ok = off <= SPAWN_NEAR_M && model == Some(key) && !was_last;
        log!(
            "COURSE {} spawn {}: car {:08X} is {off:.1} m from the spawn point (z {:.1} for {:.1}), model key {} (asked {key:016X}){}, heading {:.0} (asked {heading:.0})",
            clock.at(),
            if ok { "verified" } else { "NOT confirmed" },
            in_car.guid,
            in_car.pos[2],
            at[2],
            model.map_or("unreadable".to_owned(), |m| format!("{m:016X}")),
            if was_last { ", the player's last car before the spawn" } else { "" },
            world::heading_deg(in_car.axes[1])
        );
        if !ok {
            return log!("COURSE {} course ends: the car driven is not shown to be the spawned one", clock.at());
        }
    }

    match natives::run(move |t| t.set_waypoint(to), JOB_TIMEOUT) {
        Ok(()) => log!("COURSE {} called: SET_WAYPOINT {}", clock.at(), v3(to)),
        Err(e) => return log!("COURSE {} waypoint job failed: {e}; course ends", clock.at()),
    }
    if let Some(s) = check_waypoint(img, clock, to) {
        let car_now = world::player(img).and_then(|p| p.vehicle).map_or(in_car.pos, |v| v.pos);
        log!(
            "COURSE {} route start: first point {:.1} m from the car, the car {} m off the route",
            clock.at(),
            dist2d(s.points[0], car_now),
            off_route(&s.points, car_now).map_or("?".to_owned(), |d| format!("{d:.1}"))
        );
    }
    drive(img, clock, (ped, car, in_car.guid), to, course.speed);
}

/// GPS slot 0's route to `to` as it stands, in driving order.
fn route_to(img: &Image, to: V3) -> Option<Slot> {
    let mut s = gps::read_slot(img, 0).filter(|s| s.ready() && dist2d(s.dest, to) <= NEAR_M)?;
    s.orient();
    Some(s)
}

/// Gives the road-following drive task, then watches the car until it arrives, stalls twice, the player stops
/// driving it or `DRIVE_LIMIT` passes, measuring each second how far it keeps from GPS slot 0's route to `to` as
/// it stands then, and logging when the game computes that route anew. `who` is the ped and car references and
/// the car's guid.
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
    let mut off: Vec<f32> = Vec::new();
    let mut no_route = 0u32;
    let mut was: Option<(usize, f32)> = route_to(img, to).map(|s| (s.points.len(), s.remaining_m));
    let mut reported = Instant::now();
    let summary = |off: &[f32], unread: u32, no_route: u32| {
        format!("off the route: {}; {no_route} samples without a route; {unread} unreadable samples", spread(off))
    };
    while start.elapsed() < DRIVE_LIMIT && clock.sleep(Duration::from_secs(1)) {
        // A sample that cannot be read whole is not the player leaving the car.
        let Some(p) = world::player(img) else {
            unread += 1;
            continue;
        };
        let pos = match driving(img, &p, Some(guid)) {
            None => {
                unread += 1;
                continue;
            }
            Some(Err(why)) => {
                return log!(
                    "COURSE {} the player stopped driving car {guid:08X} ({why}); course ends; {}",
                    clock.at(),
                    summary(&off, unread, no_route)
                );
            }
            Some(Ok(v)) => v.pos,
        };
        let now = Instant::now();
        samples.push((now, pos));
        let route = route_to(img, to);
        if let (Some(s), Some((n, rem))) = (&route, was)
            && (s.points.len() > n || s.remaining_m > rem + REROUTE_M)
        {
            log!(
                "COURSE {} GPS rerouted: points {n} -> {}, remaining {rem:.0} -> {:.0} m, first {}",
                clock.at(),
                s.points.len(),
                s.remaining_m,
                v3(s.points[0])
            );
        }
        if let Some(s) = &route {
            was = Some((s.points.len(), s.remaining_m));
        }
        let away = route.and_then(|s| off_route(&s.points, pos));
        match away {
            Some(d) => off.push(d),
            None => no_route += 1,
        }
        let left = dist2d(pos, to);
        if left <= ARRIVE_M {
            return log!(
                "COURSE {} drive verified: arrived {left:.1} m from the target after {} s; {}",
                clock.at(),
                start.elapsed().as_secs(),
                summary(&off, unread, no_route)
            );
        }
        let speed_now =
            samples.iter().rev().nth(1).map_or(0.0, |(t, p)| dist2d(pos, *p) / now.duration_since(*t).as_secs_f32());
        if reported.elapsed() >= REPORT_EVERY {
            reported = now;
            log!(
                "COURSE {} driving: car at {} speed {speed_now:.1} m/s, {left:.0} m to target, {} m off the route",
                clock.at(),
                v3(pos),
                away.map_or("?".to_owned(), |d| format!("{d:.1}"))
            );
        }
        let Some(&(_, then)) = samples.iter().find(|(t, _)| now.duration_since(*t) <= STALL) else { continue };
        if now.duration_since(samples[0].0) < STALL || dist2d(pos, then) >= STALL_M {
            continue;
        }
        if wandered {
            ACTIVE.store(false, Ordering::Release);
            return log!(
                "COURSE {} drive NOT verified: the car stood still under both drive tasks; course ends, the test pad's Auto Drive may take over; {}",
                clock.at(),
                summary(&off, unread, no_route)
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
        "COURSE {} drive ended without arriving after {} s; {}",
        clock.at(),
        start.elapsed().as_secs(),
        summary(&off, unread, no_route)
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
    fn the_course_keys_give_teleport_waypoint_drive_and_spawn() {
        assert_eq!(parse("trace=1"), Ok(None));
        assert_eq!(
            parse("teleport=car\nwaypoint=-2410.9, -5637.8, 2.4\ndrive=1\ndrive_speed=12"),
            Ok(Some(Course {
                teleport: Some(Teleport::BesideLastCar),
                waypoint: Some([-2410.9, -5637.8, 2.4]),
                drive: true,
                speed: 12.0,
                spawn: None,
            }))
        );
        assert_eq!(
            parse("spawn=yosemite\nwaypoint=1,2,3\ndrive=1").map(|c| c.and_then(|c| c.spawn)),
            Ok(Some("yosemite".to_owned()))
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
            "waypoint=1,2,3\ndrive=1\nspawn=",
            "waypoint=1,2,3\ndrive=1\nspawn=yose mite",
            "waypoint=1,2,3\ndrive=1\nspawn=../x",
            "waypoint=1,2,3\nspawn=yosemite",
            "teleport=car\nwaypoint=1,2,3\ndrive=1\nspawn=yosemite",
        ] {
            assert!(parse(ini).is_err(), "accepted: {ini:?}");
        }
    }

    #[test]
    fn off_route_is_the_distance_to_the_nearest_segment() {
        let route = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]];
        assert_eq!(off_route(&route, [5.0, 3.0, 9.0]), Some(3.0));
        assert_eq!(off_route(&route, [12.0, 5.0, 0.0]), Some(2.0));
        assert_eq!(off_route(&route, [-4.0, 3.0, 0.0]), Some(5.0));
        assert_eq!(off_route(&route[..1], [0.0, 0.0, 0.0]), None);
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
