//! Test runs only: a course driven through the game's own script commands (natives.rs), as the GTA IV port's
//! autotest drove its runs. The course starts only with autosave confirmed off (autosave.rs). The player gets a car:
//! one spawned at a given spot (the player is put beside it first) or on the road nearest it, or the car it last
//! drove, beside which it is put; before the car, the course waits for the game's own placement of the player after
//! the load and puts the player back ([`placement`]). It is seated at the
//! wheel; once the player is seen driving that car, the map waypoint is set and the car gets the road-following
//! drive task, aimed at a point a little way along GPS slot 0's route and aimed anew as the car goes, so that it
//! drives the route the game shows. A command that returns was only called: every step is checked by reading the game (the
//! player's position, GPS slot 0, the car, its model and driver seat, the car's way along the route) and logged as
//! a `COURSE` line, and the course ends with one `COURSE … verdict:` line. From the hook's install the test pad
//! holds nothing ([`active`]); only a course whose two drive tasks both leave the car standing hands the player to
//! the pad's Auto Drive (autodrive.rs). Any other end keeps the pad off for the run, since a job that did not
//! finish in time may still act on the player later.

use crate::autosave;
use crate::gps::{self, Slot};
use crate::guidance;
use crate::mem::Image;
use crate::natives::{self, DEFAULT_DRIVING_STYLE, OnScriptThread, RunError, SEAT_DRIVER, ScriptRef, Spawned};
use crate::offsets::path::ROAD_CLASSES;
use crate::probe;
use crate::roads;
use crate::world::{self, Node, Player, Vehicle};
use pqpnavi_core::guide::{RoadPoint, V3, Weather, cumulative, dist2d};
use pqpnavi_core::log;
use std::collections::VecDeque;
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
    /// The drive tasks' driving-style bit set.
    pub style: u32,
    /// The model name of the car to spawn for the drive, instead of the car the player last drove.
    pub spawn: Option<String>,
    /// Where the car is spawned and its heading in degrees; else on the road nearest the player.
    pub spawn_at: Option<(V3, f32)>,
    /// The weather type name kept for the course, before the car ([`force_weather`]).
    pub weather: Option<String>,
}

const DEFAULT_SPEED: f32 = 15.0;
/// After the player appears, scripts settle this long before the course starts.
const START_AFTER: Duration = Duration::from_secs(10);
const JOB_TIMEOUT: Duration = Duration::from_secs(15);
/// A job no script call started is submitted again until this long after the player appeared: the drive limit,
/// with room for the setup and the placement wait.
const COURSE_LIMIT: Duration = Duration::from_secs(1_080);
/// The game puts the player back where it loaded once per load, 3.9 to 4.8 s after its profile save (evidence 7.7):
/// 16 to 18 s after the player appeared on most runs, 35 s on one. A player seated before that is pulled out of the
/// car, so the course waits for it this long from the player appearing.
const PLACEMENT_WITHIN: Duration = Duration::from_secs(60);
const TELEPORT_WITHIN: Duration = Duration::from_secs(5);
/// After a teleport, the world around the new spot streams in this long before a car is spawned there.
const STREAM_AFTER_TELEPORT: Duration = Duration::from_secs(5);
const ROUTE_WITHIN: Duration = Duration::from_secs(15);
const SEATED_WITHIN: Duration = Duration::from_secs(20);
/// gta6master's bound for a whole spawn (docs/gta6-natives.md 5).
const SPAWN_WITHIN: Duration = Duration::from_secs(20);
/// AM_Rain's rain level first rose 16.3 s after the weather was set (c2b-amrain-w2).
const WEATHER_WITHIN: Duration = Duration::from_secs(30);
/// The player counts as moved there within this distance (3D), and the waypoint as placed within this of the target.
const NEAR_M: f32 = 10.0;
/// Beside the driver's door, to the car's left.
const BESIDE_CAR_M: f32 = 2.5;
/// Where the player waits for a car spawned at a given spot: this far to its left, clear of the placement.
const BESIDE_SPAWN_M: f32 = 4.0;
/// How far from the player a road node for the spawn may be.
const ROAD_WITHIN_M: f32 = 150.0;
/// The spawned car stands within this of the spawn point horizontally (the request lets the game place it within
/// 3 m) and within `SPAWN_NEAR_Z_M` vertically (the game puts it on the ground).
const SPAWN_NEAR_M: f32 = 5.0;
const SPAWN_NEAR_Z_M: f32 = 3.0;
/// The drive task's stop range, and when the course counts the car as arrived.
pub(crate) const ARRIVE_M: f32 = 15.0;
/// The drive counts as on the route when 90% of its measured samples are within this of the GPS route as it stood,
/// and at least `MEASURED_SHARE` of its readable samples were measured against a route.
const ON_ROUTE_M: f32 = 8.0;
const MEASURED_SHARE: f32 = 0.8;
/// A route to the same destination counts as computed anew when it gains points or its remaining length grows
/// by more than this (on the 03:02 drive it never grew by more than 5 m without a recalculation, evidence 7.6).
const REROUTE_M: f32 = 5.0;
/// A driving car that moves less than this over `STALL` is stalled. On the suite runs the car stood up to 44 s at
/// one red light and then drove on, and queues add more, so `STALL` is twice that.
const STALL_M: f32 = 5.0;
const STALL: Duration = Duration::from_secs(90);
/// Course 4 (1.6 km through lights) was still 250 m short after 545 s of driving.
const DRIVE_LIMIT: Duration = Duration::from_secs(900);
/// How far along GPS slot 0's route ahead of the car the drive task is aimed. Aimed at the destination itself, the
/// task takes its own way there: on the first suite run it left the route 50 s in, before the freeway ramp.
const AIM_AHEAD_M: f32 = 100.0;
/// The task is aimed anew once the aim point has moved this far, which keeps it well beyond the stop range.
const REAIM_M: f32 = 30.0;
/// The task is aimed at least this far past each freeway junction short of its aim point. A lane that leaves a
/// freeway runs beside it as its own road long past the junction: on course 1 every task given with the car at such
/// a junction, aimed about 100 m past it, took the branch (c1-highway-a-as1, -f1, -g1), while tasks given 13 m or
/// more before it or 18 m or more past it, aimed 74 to 127 m past it, kept to the route (-p1, -g2). Aimed so from
/// 100 m before the junction, the task is next given 60 m past it.
const PAST_FORK_M: f32 = 130.0;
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
    /// `waypoint=x,y,z`, `drive=0|1` (1 needs a waypoint), `drive_speed=m/s`, `drive_style=<bit set>` (decimal or
    /// `0x` hex; the title's own default without it), `spawn=<model name>` (needs
    /// `drive=1`; not with `teleport=car`), `spawn_at=x,y,z,heading` (needs `spawn`; not with `teleport`),
    /// `weather=<weather type name>`. None when it has none of these; an error for any value that is not one of
    /// these, numbers included that are not finite.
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
        let style = match get("drive_style") {
            None => DEFAULT_DRIVING_STYLE,
            Some(v) => match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => v.parse().ok(),
            }
            .ok_or_else(|| format!("drive_style={v}: not a 32-bit number, decimal or 0x hex"))?,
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
        let spawn_at = match get("spawn_at") {
            None => None,
            Some(v) => {
                let [x, y, z, heading] =
                    numbers::<4>(v).ok_or_else(|| format!("spawn_at={v}: not finite x,y,z,heading"))?;
                Some(([x, y, z], heading))
            }
        };
        if spawn_at.is_some() && spawn.is_none() {
            return Err("spawn_at needs spawn=<model name>".to_owned());
        }
        if spawn_at.is_some() && teleport.is_some() {
            return Err("spawn_at puts the player beside the spawn point; teleport would move it elsewhere".to_owned());
        }
        let weather = match get("weather") {
            None => None,
            Some(v) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => Some(v.to_owned()),
            Some(v) => return Err(format!("weather={v}: not a weather type name (letters, digits and _)")),
        };
        Ok((teleport.is_some() || waypoint.is_some() || drive || weather.is_some()).then_some(Course {
            teleport,
            waypoint,
            drive,
            speed,
            style,
            spawn,
            spawn_at,
            weather,
        }))
    }
}

/// The right-hand vector of a heading (degrees, 0 facing +y, counter-clockwise).
fn right_of(heading: f32) -> [f32; 2] {
    let h = heading.to_radians();
    [h.cos(), h.sin()]
}

/// Where `Teleport::BesideLastCar` puts the player: beside the driver's door, facing the car's way.
fn beside(car: &Vehicle) -> (V3, f32) {
    let right = car.axes[0];
    let pos = [car.pos[0] - right[0] * BESIDE_CAR_M, car.pos[1] - right[1] * BESIDE_CAR_M, car.pos[2] + 0.5];
    (pos, world::heading_deg(car.axes[1]))
}

/// Where the player waits for a car spawned at `at` facing `heading`: `BESIDE_SPAWN_M` to its left, 1 m up.
fn beside_spawn(at: V3, heading: f32) -> (V3, f32) {
    let r = right_of(heading);
    ([at[0] - r[0] * BESIDE_SPAWN_M, at[1] - r[1] * BESIDE_SPAWN_M, at[2] + 1.0], heading)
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

/// How far along the polyline through `points` (2D lengths, from its first point) `p` meets its nearest segment;
/// None without a segment.
fn progress(points: &[V3], p: V3) -> Option<f32> {
    let seg = (0..points.len().checked_sub(1)?).min_by(|&a, &b| {
        gps::segment_dist(points[a], points[a + 1], p).total_cmp(&gps::segment_dist(points[b], points[b + 1], p))
    })?;
    let (a, b) = (points[seg], points[seg + 1]);
    let len = dist2d(a, b);
    let t = if len > 0.0 {
        (((p[0] - a[0]) * (b[0] - a[0]) + (p[1] - a[1]) * (b[1] - a[1])) / (len * len)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some(cumulative(&points[..=seg])[seg] + t * len)
}

/// The point `m` metres along the polyline through `points` (2D lengths) from its first point; None when the
/// polyline ends sooner.
fn point_at(points: &[V3], m: f32) -> Option<V3> {
    let mut left = m;
    for w in points.windows(2) {
        let l = dist2d(w[0], w[1]);
        if left <= l {
            let f = if l > 0.0 { left / l } else { 0.0 };
            return Some(core::array::from_fn(|i| w[0][i] + (w[1][i] - w[0][i]) * f));
        }
        left -= l;
    }
    None
}

/// The road at each point of `route`, from the road graph the game has streamed in; empty without a route.
fn roads_of(img: &Image, route: Option<&Slot>) -> Vec<RoadPoint> {
    let mut graph = roads::Live::new(|r| world::region_whole(img, r));
    route.map_or_else(Vec::new, |s| roads::road_points(&roads::match_route(&mut graph, &s.points)))
}

/// Where the drive task is aimed: `AIM_AHEAD_M` along the route from the car, and at least `PAST_FORK_M` past
/// each freeway junction short of that (`roads` along the route's points); the destination when the route ends
/// sooner or there is none.
fn aim(route: Option<&Slot>, roads: &[RoadPoint], car: V3, to: V3) -> V3 {
    route
        .and_then(|s| {
            let ahead = progress(&s.points, car)? + AIM_AHEAD_M;
            let cum = cumulative(&s.points);
            let forks = roads.iter().zip(&cum).filter(|(r, m)| r.junction && r.fast && **m <= ahead);
            point_at(&s.points, forks.fold(ahead, |m, (_, j)| m.max(j + PAST_FORK_M)))
        })
        .unwrap_or(to)
}

/// Whether the task aimed at `aimed` is aimed anew at `target`: once that point has moved `REAIM_M`, and always
/// when it has become the destination. A task left aimed at the last point before the destination ends there,
/// and the player then leaves the car (city course, first run: 29.9 m short of the switch, 32.9 m from the target).
fn reaim(target: V3, aimed: V3, to: V3) -> bool {
    target != aimed && (target == to || dist2d(target, aimed) >= REAIM_M)
}

/// The median, 90th percentile and largest of `v`; None without samples.
fn spread(v: &[f32]) -> Option<[f32; 3]> {
    let mut s = v.to_vec();
    s.sort_by(f32::total_cmp);
    let max = *s.last()?;
    let q = |f: f32| s[((s.len() - 1) as f32 * f).round() as usize];
    Some([q(0.5), q(0.9), max])
}

fn spread_text(v: &[f32]) -> String {
    spread(v).map_or("no samples".to_owned(), |[median, p90, max]| {
        format!("median {median:.1} m, p90 {p90:.1} m, max {max:.1} m over {} samples", v.len())
    })
}

/// Whether the car kept to the GPS route: at least 90% of the measured samples `off` are within `ON_ROUTE_M`, and
/// they are at least `MEASURED_SHARE` of the readable samples (`no_route` had no route to measure against).
fn on_route(off: &[f32], no_route: u32) -> bool {
    let measured = off.len() as f32;
    let within = off.iter().filter(|&&d| d <= ON_ROUTE_M).count() as f32;
    measured > 0.0 && within >= 0.9 * measured && measured >= MEASURED_SHARE * (measured + no_route as f32)
}

/// A course passes only when the car arrived, kept to the route and was guided right (guidance.rs).
fn course_passes(arrived: bool, off: &[f32], no_route: u32, guided: bool) -> bool {
    arrived && on_route(off, no_route) && guided
}

fn pass(ok: bool) -> &'static str {
    if ok { "PASS" } else { "FAIL" }
}

/// Whether `player` drives the car with guid `car`: that car, what the player does instead, or None when this
/// sample's driver seat cannot be read.
fn driving(img: &Image, player: &Player, car: u32) -> Option<Result<Vehicle, String>> {
    let Some(v) = &player.vehicle else { return Some(Err("on foot".to_owned())) };
    if v.guid != car {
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

    /// Runs `job` on a script thread. One that no script call started within `JOB_TIMEOUT` is submitted again until
    /// `COURSE_LIMIT`, since the scripts' `GET_PLAYER_PED` calls pause for 10 s and more while the car stands
    /// (evidence 7.7); one that started but did not finish still fails.
    fn job<T: Send + 'static>(
        &self,
        what: &str,
        job: impl FnOnce(&OnScriptThread) -> T + Send + Clone + 'static,
    ) -> Result<T, RunError> {
        retried(
            || natives::run(job.clone(), JOB_TIMEOUT),
            |e| {
                let again = self.start.elapsed() < COURSE_LIMIT && !self.stop.load(Ordering::Relaxed);
                log!(
                    "COURSE {} {what} job: {e}; {}",
                    self.at(),
                    if again { "submitted again" } else { "not again: the course limit has passed" }
                );
                again
            },
        )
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

/// Calls `attempt` again while it gives a job no script call started and `again` agrees; any other result is final.
fn retried<T>(
    mut attempt: impl FnMut() -> Result<T, RunError>,
    mut again: impl FnMut(RunError) -> bool,
) -> Result<T, RunError> {
    loop {
        match attempt() {
            Err(e @ RunError::NotStarted { .. }) if again(e) => {}
            r => return r,
        }
    }
}

/// What the course's player is given, in the job that seats it and in the job before the course: no wanted level,
/// invincible, not to be dragged out of the car, ignored by everyone and the police, and blocking events that
/// would cut the drive task (gta6-natives 3.2).
fn protect(t: &OnScriptThread, ped: ScriptRef) {
    t.set_max_wanted_level(0);
    t.set_player_wanted_level(ped, 0);
    t.set_entity_invincible(ped, true);
    t.set_ped_can_be_dragged_out(ped, false);
    t.set_everyone_ignore_player(ped, true);
    t.set_police_ignore_player(ped, true);
    t.set_blocking_of_non_temporary_events(ped, true);
}

const PROTECTED: &str = "SET_MAX_WANTED_LEVEL 0, SET_PLAYER_WANTED_LEVEL 0, SET_ENTITY_INVINCIBLE player, \
SET_PED_CAN_BE_DRAGGED_OUT false, SET_EVERYONE_IGNORE_PLAYER, SET_POLICE_IGNORE_PLAYER, SET_BLOCKING_OF_NON_TEMPORARY_EVENTS";

/// The player's drag-out mark (`world::no_drag_out`). `SET_PED_CAN_BE_DRAGGED_OUT` sets it only for a ped that
/// passes 0x4BE1EB0's check, so a mark not set after `protect` means that call did nothing.
fn drag_out_mark(img: &Image, guid: u32) -> &'static str {
    match world::no_drag_out(img, guid) {
        Some(true) => "set",
        Some(false) => "not set",
        None => "unreadable",
    }
}

/// Whether the player, at `p` one sample after `prev`, was put back at `loaded`, where it stood when the course
/// began: it landed within `NEAR_M` of that spot in a jump of more than `NEAR_M`. The course moves the player only
/// before the wait, and a player on foot that walks or is pushed towards the spot does not jump, so the jump is
/// the game's. A course that leaves the player within `NEAR_M` of where it loaded cannot tell.
fn placed_back(prev: V3, p: V3, loaded: V3) -> bool {
    dist3d(p, loaded) <= NEAR_M && dist3d(prev, p) > NEAR_M
}

/// Waits for the game's placement of the player after the load (`placed_back`), from the course's verified move
/// to `moved_to`, until `PLACEMENT_WITHIN` after the player appeared. Where it put the player when seen; logs
/// either way.
fn placement(img: &Image, clock: &Clock, loaded: V3, moved_to: V3) -> Option<V3> {
    let within = PLACEMENT_WITHIN.saturating_sub(clock.start.elapsed());
    // Jumps are measured between observed samples only; the first sample just sets where the player stands.
    let mut prev: Option<V3> = None;
    let seen = clock.wait_for(within, || {
        let p = world::player(img)?.pos;
        let from = prev.replace(p)?;
        placed_back(from, p, loaded).then_some((from, p))
    });
    match seen {
        Some(((from, p), after)) => {
            log!(
                "COURSE {} placement seen: the game put the player back at {}, {:.1} m from where it loaded, in one jump of {:.1} m from {}, {} ms into the wait",
                clock.at(),
                v3(p),
                dist3d(p, loaded),
                dist3d(from, p),
                v3(from),
                after.as_millis()
            );
            Some(p)
        }
        None => {
            log!(
                "COURSE {} placement NOT seen within {} s of the player appearing{}; going on",
                clock.at(),
                PLACEMENT_WITHIN.as_secs(),
                if dist3d(loaded, moved_to) <= NEAR_M {
                    " (the player was not moved away, so it cannot be seen)"
                } else {
                    ""
                }
            );
            None
        }
    }
}

/// Makes the weather type `name` the game's weather and keeps it (`SET_WEATHER_TYPE`, gta6-natives 3.2); true once
/// the game reports it as its prev and next weather, the weather table's prev and next entries are it, and the
/// connector classes it as a weather the guide warns of (not clear) within `WEATHER_WITHIN`, since the rain level
/// follows the rain effect as it sets in.
fn force_weather(img: &Image, clock: &Clock, name: &str) -> bool {
    let hash = probe::joaat(name);
    let set = clock.job("weather", move |t| {
        t.set_weather_type_persist(hash);
        t.weather_type_hashes()
    });
    let hashes = match set {
        Ok(h) => h,
        Err(e) => {
            log!("COURSE {} weather job failed: {e}", clock.at());
            return false;
        }
    };
    log!(
        "COURSE {} called: SET_WEATHER_TYPE {name} ({hash:08X}) kept; weather_type_hashes [{:08X}, {:08X}]",
        clock.at(),
        hashes[0],
        hashes[1]
    );
    if hashes != [hash; 2] {
        log!("COURSE {} weather NOT set: the game's weather is not {name}", clock.at());
        return false;
    }
    let mut last = None;
    let read = clock.wait_for(WEATHER_WITHIN, || {
        let w = world::weather(img).filter(|w| w.prev == hash && w.next == hash)?;
        last = Some(w);
        (w.kind() != Weather::Clear).then_some(w)
    });
    let text = |w: &world::Weather| {
        let [fog, rain] = w.classed();
        format!("fog {fog:.3}, entry rain {rain:.3}, rain level {:.3}: {:?}", w.rain_level, w.kind())
    };
    match (read, last) {
        (Some((w, after)), _) => {
            log!(
                "COURSE {} weather verified: the table's prev and next entries are {name} after {} ms; {}",
                clock.at(),
                after.as_millis(),
                text(&w)
            );
            true
        }
        (None, Some(w)) => {
            log!(
                "COURSE {} weather NOT verified in {} s: the table's prev and next entries are {name} but it reads clear, nothing for the guide to warn of; {}",
                clock.at(),
                WEATHER_WITHIN.as_secs(),
                text(&w)
            );
            false
        }
        (None, None) => {
            log!(
                "COURSE {} weather NOT verified in {} s: the weather table's prev and next entries are not {name}",
                clock.at(),
                WEATHER_WITHIN.as_secs()
            );
            false
        }
    }
}

/// Releases the weather a course kept, and logs what the game reports after.
fn release_weather(clock: &Clock) {
    let cleared = clock.job("weather release", |t| {
        t.clear_weather_type_persist();
        t.weather_type_hashes()
    });
    match cleared {
        Ok([prev, next]) => log!(
            "COURSE {} called: CLEAR_WEATHER_TYPE_PERSIST; weather_type_hashes [{prev:08X}, {next:08X}]",
            clock.at()
        ),
        Err(e) => log!("COURSE {} weather release job failed: {e}", clock.at()),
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

/// Turns autosave off now (the player has just appeared, so the session is loaded), then runs `course` on a thread
/// of its own, starting `START_AFTER` from now, and logs its verdict; then releases the weather a course with
/// `weather` kept. A failed autosave job ends the course unrun, as a failed job does in the course.
pub fn start(img: Image, course: Course, stop: &'static AtomicBool) {
    std::thread::spawn(move || {
        let clock = Clock { start: Instant::now(), stop };
        let when = format!("{} session loaded", clock.at());
        let loaded = clock.job("autosave", autosave::turn_off(img.clone()));
        autosave::confirmed_off(&when, loaded);
        if let Err(e) = loaded {
            log!("COURSE {} autosave job at session load failed: {e}; course not run", clock.at());
            log!("COURSE {} verdict: course {}", clock.at(), pass(false));
            return;
        }
        if clock.sleep(START_AFTER.saturating_sub(clock.start.elapsed())) {
            let ok = run(&img, &course, &clock);
            log!("COURSE {} verdict: course {}", clock.at(), pass(ok));
            if course.weather.is_some() {
                release_weather(&clock);
            }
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

/// Logs whether the player got to `target` from `from`; true when it did, or, with `there_is_enough`, when it was
/// there already (a spawn spot only needs the player near it; a teleport under test must move it).
fn check_teleport(img: &Image, clock: &Clock, from: V3, target: V3, there_is_enough: bool) -> bool {
    let start = dist3d(from, target);
    let near =
        clock.wait_for(TELEPORT_WITHIN, || world::player(img).map(|p| p.pos).filter(|p| dist3d(*p, target) <= NEAR_M));
    match near {
        Some((p, after)) if start > NEAR_M => {
            log!(
                "COURSE {} teleport verified: player at {}, {:.1} m from the target, moved {:.1} m from {} after {} ms",
                clock.at(),
                v3(p),
                dist3d(p, target),
                dist3d(p, from),
                v3(from),
                after.as_millis()
            );
            true
        }
        Some((p, _)) if there_is_enough => {
            log!("COURSE {} player already at the spot: started {start:.1} m from it, now at {}", clock.at(), v3(p));
            true
        }
        Some((p, _)) => {
            log!(
                "COURSE {} teleport NOT shown: the player started {start:.1} m from the target; now at {}, moved {:.1} m",
                clock.at(),
                v3(p),
                dist3d(p, from)
            );
            false
        }
        None => {
            let now = world::player(img).map(|p| p.pos);
            log!(
                "COURSE {} teleport NOT verified after {} s: player at {}, {} m from the target, moved {} m",
                clock.at(),
                TELEPORT_WITHIN.as_secs(),
                now.map_or("?".to_owned(), v3),
                now.map_or("?".to_owned(), |p| format!("{:.1}", dist3d(p, target))),
                now.map_or("?".to_owned(), |p| format!("{:.1}", dist3d(p, from)))
            );
            false
        }
    }
}

/// A car the course spawned: the spawn result, the car's guid, the spot and heading asked for, the model key.
struct SpawnedCar {
    spawned: Spawned,
    guid: u32,
    at: V3,
    heading: f32,
    key: u64,
}

/// Spawns a car of model `name` at `spot` (position and heading), else on the road nearest the player. None,
/// logged, when no car was made or its entity cannot be read.
fn spawn(img: &Image, clock: &Clock, name: &str, spot: Option<(V3, f32)>) -> Option<SpawnedCar> {
    let Some(near) = world::player(img).map(|p| p.pos) else {
        log!("COURSE {} spawn: the player cannot be read", clock.at());
        return None;
    };
    let key = natives::model_key(name);
    let (at, heading) = match spot {
        Some(spot) => {
            log!(
                "COURSE {} spawn {name} (key {key:016X}) at the given spot {} heading {:.0}, {:.1} m from the player at {}",
                clock.at(),
                v3(spot.0),
                spot.1,
                dist2d(spot.0, near),
                v3(near)
            );
            spot
        }
        None => {
            let Some((at, heading, node)) = road_spot(img, near) else {
                log!(
                    "COURSE {} spawn: no road node (class {ROAD_CLASSES:?}) within {ROAD_WITHIN_M} m of the player at {}",
                    clock.at(),
                    v3(near)
                );
                return None;
            };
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
            (at, heading)
        }
    };
    match natives::spawn_vehicle(img, key, at, heading.to_radians(), SPAWN_WITHIN) {
        Ok(spawned) => {
            let Some(car) = world::vehicle(img, spawned.entity) else {
                log!("COURSE {} spawn_vehicle returned entity {:X} that cannot be read", clock.at(), spawned.entity);
                return None;
            };
            log!(
                "COURSE {} called: spawn_vehicle returned {:X?}, entity {:X} guid {:08X} at {}",
                clock.at(),
                spawned.vehicle.0,
                spawned.entity,
                car.guid,
                v3(car.pos)
            );
            Some(SpawnedCar { spawned, guid: car.guid, at, heading, key })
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
            log!("COURSE {} spawn failed: {e}; {nearest}", clock.at());
            None
        }
    }
}

/// Runs the course; true when every step it asks for is verified, and for a drive, when the car arrived on the
/// route.
fn run(img: &Image, course: &Course, clock: &Clock) -> bool {
    let Some(player) = world::player(img) else {
        log!("COURSE {} no player; course not run", clock.at());
        return false;
    };
    let last_car = world::last_vehicle(img, player.guid);
    log!(
        "COURSE {} start: {course:?}; player {:08X} at {}{}; last car (memory) {}",
        clock.at(),
        player.guid,
        v3(player.pos),
        player.vehicle.as_ref().map_or(String::new(), |v| format!(" in car {:08X}", v.guid)),
        last_car.as_ref().map_or("none".to_owned(), |c| format!("{:08X} at {}", c.guid, v3(c.pos)))
    );
    let when = format!("{} before the course", clock.at());
    if !autosave::confirmed_off(&when, clock.job("autosave", autosave::turn_off(img.clone()))) {
        log!("COURSE {} course not started: autosave is not confirmed off", clock.at());
        return false;
    }
    let mut ok = true;
    let teleport = match (course.teleport, course.spawn_at) {
        (_, Some((at, heading))) => Some(beside_spawn(at, heading)),
        (None, None) => None,
        (Some(Teleport::At { pos, heading }), None) => Some((pos, heading)),
        (Some(Teleport::BesideLastCar), None) => match &last_car {
            Some(car) => Some(beside(car)),
            None => {
                log!("COURSE {} teleport=car: the player has no last car; not moved", clock.at());
                ok = false;
                None
            }
        },
    };
    let waypoint_now = course.waypoint.filter(|_| !course.drive);
    let protected = course.spawn.is_some();
    let first = move |t: &OnScriptThread| {
        let ped = t.local_player_ped();
        if ped == ScriptRef::default() {
            return Err("GET_PLAYER_PED(local) returned no reference".to_owned());
        }
        if protected {
            protect(t, ped);
        }
        let car = t.players_last_vehicle();
        if let Some((pos, heading)) = teleport {
            t.set_entity_coords(ped, pos, heading);
        }
        if let Some(w) = waypoint_now {
            t.set_waypoint(w);
        }
        Ok((ped, car))
    };
    let called = clock.job("first", first).map_err(String::from).and_then(|r| r);
    let (ped, last_ref) = match called {
        Ok(refs) => refs,
        Err(e) => {
            log!("COURSE {} first job failed: {e}; course ends", clock.at());
            return false;
        }
    };
    log!(
        "COURSE {} called: ped={:X?} last car={:X?}{}{}{}",
        clock.at(),
        ped.0,
        last_ref.0,
        if protected {
            format!(", {PROTECTED}; drag-out mark {}", drag_out_mark(img, player.guid))
        } else {
            String::new()
        },
        teleport.map_or(String::new(), |(p, h)| format!(", SET_ENTITY_COORDS {} heading {h:.0}", v3(p))),
        waypoint_now.map_or(String::new(), |w| format!(", SET_WAYPOINT {}", v3(w))),
    );

    if let Some((target, _)) = teleport {
        ok &= check_teleport(img, clock, player.pos, target, course.spawn_at.is_some());
    }
    if ok {
        let moved_to = teleport.map_or(player.pos, |(p, _)| p);
        if let (Some(at), Some((pos, heading))) = (placement(img, clock, player.pos, moved_to), teleport) {
            match clock.job("teleport", move |t| t.set_entity_coords(ped, pos, heading)) {
                Ok(()) => {
                    log!("COURSE {} called: SET_ENTITY_COORDS {} heading {heading:.0} again", clock.at(), v3(pos))
                }
                Err(e) => {
                    log!("COURSE {} teleport job failed: {e}; course ends", clock.at());
                    return false;
                }
            }
            ok &= check_teleport(img, clock, at, pos, course.spawn_at.is_some());
        }
    }
    if let (true, Some(name)) = (ok, &course.weather) {
        ok &= force_weather(img, clock, name);
    }
    if let Some(w) = waypoint_now {
        ok &= check_waypoint(img, clock, w).is_some();
    }
    let (true, Some(to)) = (course.drive, course.waypoint) else {
        log!("COURSE {} done (no drive)", clock.at());
        return ok;
    };
    if !ok {
        log!("COURSE {} course ends before the drive: a step was not verified", clock.at());
        return false;
    }

    let (car, guid, spawned) = match &course.spawn {
        Some(name) => {
            if course.spawn_at.is_some() && !clock.sleep(STREAM_AFTER_TELEPORT) {
                return false;
            }
            let Some(s) = spawn(img, clock, name, course.spawn_at) else {
                log!("COURSE {} course ends: no car", clock.at());
                return false;
            };
            (s.spawned.vehicle, s.guid, Some(s))
        }
        None => match &last_car {
            Some(c) if last_ref != ScriptRef::default() => (last_ref, c.guid, None),
            Some(c) => {
                log!(
                    "COURSE {} GET_PLAYERS_LAST_VEHICLE returned none though memory holds car {:08X}; no seat, no drive",
                    clock.at(),
                    c.guid
                );
                return false;
            }
            None => {
                log!("COURSE {} drive=1: the player has no last car in memory; no seat, no drive", clock.at());
                return false;
            }
        },
    };
    let seat = clock.job("seat", move |t| {
        t.set_ped_into_vehicle(ped, car, SEAT_DRIVER);
        if protected {
            t.set_entity_invincible(car, true);
            protect(t, ped);
        }
    });
    match seat {
        Ok(()) => log!(
            "COURSE {} called: SET_PED_INTO_VEHICLE driver{}",
            clock.at(),
            if protected {
                format!(", SET_ENTITY_INVINCIBLE car, {PROTECTED}; drag-out mark {}", drag_out_mark(img, player.guid))
            } else {
                String::new()
            }
        ),
        Err(e) => {
            log!("COURSE {} seat job failed: {e}; course ends", clock.at());
            return false;
        }
    }

    let mut last = "not read".to_owned();
    let seated = clock.wait_for(SEATED_WITHIN, || {
        let p = world::player(img)?;
        match driving(img, &p, guid) {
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
        log!(
            "COURSE {} seat NOT verified: the player does not drive car {guid:08X} after {} s ({last})",
            clock.at(),
            SEATED_WITHIN.as_secs()
        );
        return false;
    };
    log!(
        "COURSE {} seat verified: the player drives car {guid:08X} at {} heading {:.0} after {} ms; slot0 {}",
        clock.at(),
        v3(in_car.pos),
        world::heading_deg(in_car.axes[1]),
        after.as_millis(),
        slot0(img)
    );
    if let Some(s) = spawned {
        let off = dist2d(in_car.pos, s.at);
        let up = (in_car.pos[2] - s.at[2]).abs();
        let model = world::model_key(in_car.ptr);
        let placed = off <= SPAWN_NEAR_M && up <= SPAWN_NEAR_Z_M && model == Some(s.key);
        log!(
            "COURSE {} spawn {}: car {guid:08X} (the spawned entity) is {off:.1} m from the spawn point and {up:.1} m off its height (z {:.1} for {:.1}), model key {} (asked {:016X}), heading {:.0} (asked {:.0})",
            clock.at(),
            if placed { "verified" } else { "NOT confirmed" },
            in_car.pos[2],
            s.at[2],
            model.map_or("unreadable".to_owned(), |m| format!("{m:016X}")),
            s.key,
            world::heading_deg(in_car.axes[1]),
            s.heading
        );
        if !placed {
            log!("COURSE {} course ends: the spawned car is not where or what was asked", clock.at());
            return false;
        }
    }

    guidance::begin();
    match clock.job("waypoint", move |t| t.set_waypoint(to)) {
        Ok(()) => log!("COURSE {} called: SET_WAYPOINT {}", clock.at(), v3(to)),
        Err(e) => {
            log!("COURSE {} waypoint job failed: {e}; course ends", clock.at());
            return false;
        }
    }
    let Some(route) = check_waypoint(img, clock, to) else {
        log!("COURSE {} course ends: no route to drive", clock.at());
        return false;
    };
    let car_now = world::player(img).and_then(|p| p.vehicle).map_or(in_car.pos, |v| v.pos);
    log!(
        "COURSE {} route start: first point {:.1} m from the car, the car {} m off the route",
        clock.at(),
        dist2d(route.points[0], car_now),
        off_route(&route.points, car_now).map_or("?".to_owned(), |d| format!("{d:.1}"))
    );
    drive(img, clock, (ped, car, guid), car_now, to, (course.speed, course.style))
}

/// GPS slot 0's route to `to` as it stands, in driving order.
fn route_to(img: &Image, to: V3) -> Option<Slot> {
    let mut s = gps::read_slot(img, 0).filter(|s| s.ready() && dist2d(s.dest, to) <= NEAR_M)?;
    s.orient();
    Some(s)
}

/// Gives the road-following drive task aimed along GPS slot 0's route (`aim`), then watches the car until it
/// arrives, stalls twice, the player stops driving it or `DRIVE_LIMIT` passes, aiming the task anew as the car
/// goes, measuring each second how far it keeps from that route as it stands then, and logging when the game
/// computes the route anew. Logs the arrival and on-route verdicts; true when both pass. `who` is the ped and car
/// references and the car's guid; `from` is where the car stands; `how` the cruise speed (m/s) and driving style.
fn drive(img: &Image, clock: &Clock, who: (ScriptRef, ScriptRef, u32), from: V3, to: V3, how: (f32, u32)) -> bool {
    let (ped, car, guid) = who;
    let (speed, style) = how;
    let drive_to = |target: V3| {
        let task = move |t: &OnScriptThread| {
            t.task_vehicle_drive_to_coord(ped, car, target, speed, style, ARRIVE_M);
        };
        clock.job("drive", task)
    };
    let first = route_to(img, to);
    let mut aimed = aim(first.as_ref(), &roads_of(img, first.as_ref()), from, to);
    let mut off: Vec<f32> = Vec::new();
    let (mut unread, mut no_route) = (0u32, 0u32);
    let start = Instant::now();
    let arrival: Result<f32, String> = match drive_to(aimed) {
        Err(e) => Err(format!("the drive task failed: {e}")),
        Ok(()) => {
            log!(
                "COURSE {} called: TASK_VEHICLE_DRIVE_TO_COORD to {} at {speed} m/s, style {style:#X}, {:.0} m from the car, along the route to {}",
                clock.at(),
                v3(aimed),
                dist2d(aimed, from),
                v3(to)
            );
            let mut wandered = false;
            let mut samples: Vec<(Instant, V3)> = Vec::new();
            let mut was: Option<(usize, f32)> = route_to(img, to).map(|s| (s.points.len(), s.remaining_m));
            let mut reported = Instant::now();
            loop {
                if start.elapsed() >= DRIVE_LIMIT {
                    break Err(format!("not there after {} s", start.elapsed().as_secs()));
                }
                if !clock.sleep(Duration::from_secs(1)) {
                    break Err("the game is stopping".to_owned());
                }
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
                        break Err(format!(
                            "the player stopped driving car {guid:08X} ({why}); drag-out mark {}",
                            drag_out_mark(img, p.guid)
                        ));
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
                let target = aim(route.as_ref(), &roads_of(img, route.as_ref()), pos, to);
                if reaim(target, aimed, to) {
                    if let Err(e) = drive_to(target) {
                        break Err(format!("the drive task failed: {e}"));
                    }
                    aimed = target;
                    log!(
                        "COURSE {} aimed: TASK_VEHICLE_DRIVE_TO_COORD to {}, {:.0} m from the car",
                        clock.at(),
                        v3(target),
                        dist2d(target, pos)
                    );
                }
                let away = route.and_then(|s| off_route(&s.points, pos));
                match away {
                    Some(d) => off.push(d),
                    None => no_route += 1,
                }
                let left = dist2d(pos, to);
                if left <= ARRIVE_M {
                    break Ok(left);
                }
                let speed_now = samples
                    .iter()
                    .rev()
                    .nth(1)
                    .map_or(0.0, |(t, p)| dist2d(pos, *p) / now.duration_since(*t).as_secs_f32());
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
                    break Err("the car stood still under both drive tasks; the test pad's Auto Drive may take over"
                        .to_owned());
                }
                wandered = true;
                samples.clear();
                let wander = move |t: &OnScriptThread| {
                    t.task_vehicle_drive_wander(ped, car, speed, style);
                };
                match clock.job("wander", wander) {
                    Ok(()) => log!(
                        "COURSE {} the car moved under {STALL_M} m in {} s; called TASK_VEHICLE_DRIVE_WANDER",
                        clock.at(),
                        STALL.as_secs()
                    ),
                    Err(e) => break Err(format!("the wander task failed: {e}")),
                }
            }
        }
    };
    let arrived = arrival.is_ok();
    let guidance = guidance::end().verdict();
    for line in guidance.lines() {
        log!("COURSE {} guidance: {line}", clock.at());
    }
    log!(
        "COURSE {} verdict: arrival {} ({}); on-route {} ({}; pass with 90% within {ON_ROUTE_M} m and {:.0}% measured; {no_route} samples without a route, {unread} unreadable); guidance {} ({} game maneuvers driven, {} without a final cue {} s or more ahead; {} wrong cues; {} cues unmeasured; slot 0 unreadable on {} ticks; GPS voice muted in {} of {} readings, {} unreadable)",
        clock.at(),
        pass(arrived),
        match &arrival {
            Ok(left) => format!("{left:.1} m from the target after {} s", start.elapsed().as_secs()),
            Err(why) => why.clone(),
        },
        pass(on_route(&off, no_route)),
        spread_text(&off),
        MEASURED_SHARE * 100.0,
        guidance.status(),
        guidance.driven.len(),
        guidance.driven.iter().filter(|d| !d.ok()).count(),
        guidance::LEAD_S,
        guidance.wrong.len(),
        guidance.unmeasured.len(),
        guidance.gaps.len(),
        guidance.muted,
        guidance.muted + guidance.unmuted + guidance.unread,
        guidance.unread
    );
    course_passes(arrived, &off, no_route, guidance.pass())
}

#[derive(Clone, Debug, PartialEq)]
pub struct PipelineStop {
    pub pos: V3,
    pub heading: f32,
    pub render_dwell: Duration,
    pub weather: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pipeline {
    pub stops: Vec<PipelineStop>,
    pub stream_dwell: Duration,
}

fn pipeline_seconds(text: &str, what: &str) -> Result<Duration, String> {
    let value =
        finite(text).filter(|v| *v >= 0.0).ok_or_else(|| format!("{what}={text}: not finite seconds at least 0"))?;
    Duration::try_from_secs_f32(value).map_err(|_| format!("{what}={text}: seconds are too large"))
}

fn pipeline_stop(text: &str) -> Result<PipelineStop, String> {
    let fields: Vec<&str> = text.split(',').map(str::trim).collect();
    if !(5..=6).contains(&fields.len()) {
        return Err(format!("pipeline_stop={text}: expected x,y,z,heading,seconds[,weather]"));
    }
    let [x, y, z, heading] = numbers::<4>(&fields[..4].join(","))
        .ok_or_else(|| format!("pipeline_stop={text}: not finite x,y,z,heading"))?;
    let render_dwell = pipeline_seconds(fields[4], "pipeline_stop seconds")?;
    let weather = match fields.get(5) {
        None => None,
        Some(v) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => Some((*v).to_owned()),
        Some(v) => return Err(format!("pipeline_stop={text}: weather {v} is not a weather type name")),
    };
    Ok(PipelineStop { pos: [x, y, z], heading, render_dwell, weather })
}

impl Pipeline {
    /// The repeated `pipeline_stop=x,y,z,heading,seconds[,weather]` playlist in `PqpNavi.test.ini`.
    /// `pipeline_stream_seconds` sets the dwell before each stop's render dwell and defaults to the course's
    /// verified five seconds. None when the ini has no pipeline keys.
    pub fn parse(text: &str) -> Result<Option<Pipeline>, String> {
        let mut stream_dwell = None;
        let mut stops = Vec::new();
        let mut requested = false;
        for (line, text) in text.lines().enumerate() {
            let Some((key, value)) = text.split_once('=') else { continue };
            let key = key.trim();
            if key.eq_ignore_ascii_case("pipeline_stream_seconds") {
                requested = true;
                if stream_dwell.is_some() {
                    return Err(format!("line {}: pipeline_stream_seconds is set more than once", line + 1));
                }
                stream_dwell = Some(pipeline_seconds(value.trim(), "pipeline_stream_seconds")?);
            } else if key.eq_ignore_ascii_case("pipeline_stop") {
                requested = true;
                stops.push(pipeline_stop(value.trim()).map_err(|e| format!("line {}: {e}", line + 1))?);
            }
        }
        if !requested {
            return Ok(None);
        }
        if stops.is_empty() {
            return Err("pipeline needs at least one pipeline_stop".to_owned());
        }
        Ok(Some(Pipeline { stops, stream_dwell: stream_dwell.unwrap_or(STREAM_AFTER_TELEPORT) }))
    }
}

#[derive(Clone, Debug, PartialEq)]
enum PipelineAction {
    Teleport { index: usize, pos: V3, heading: f32 },
    InitialPlacement { index: usize, pos: V3, heading: f32 },
    Weather { index: usize, name: String },
    StreamDwell { index: usize, pos: V3, duration: Duration },
    RenderDwell { index: usize, pos: V3, duration: Duration },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PipelineStage {
    Teleport,
    InitialPlacement,
    Weather,
    Stream,
    Render,
}

struct PipelineSequence {
    pending: VecDeque<PipelineStop>,
    index: usize,
    stage: PipelineStage,
    stream_dwell: Duration,
}

impl PipelineSequence {
    fn new(pipeline: Pipeline) -> Self {
        Self {
            pending: pipeline.stops.into(),
            index: 0,
            stage: PipelineStage::Teleport,
            stream_dwell: pipeline.stream_dwell,
        }
    }
}

impl Iterator for PipelineSequence {
    type Item = PipelineAction;

    fn next(&mut self) -> Option<PipelineAction> {
        loop {
            let stop = self.pending.front()?;
            let index = self.index;
            let action = match self.stage {
                PipelineStage::Teleport => {
                    self.stage = if index == 0 { PipelineStage::InitialPlacement } else { PipelineStage::Weather };
                    PipelineAction::Teleport { index, pos: stop.pos, heading: stop.heading }
                }
                PipelineStage::InitialPlacement => {
                    self.stage = PipelineStage::Weather;
                    PipelineAction::InitialPlacement { index, pos: stop.pos, heading: stop.heading }
                }
                PipelineStage::Weather => {
                    self.stage = PipelineStage::Stream;
                    match &stop.weather {
                        Some(name) => PipelineAction::Weather { index, name: name.clone() },
                        None => continue,
                    }
                }
                PipelineStage::Stream => {
                    self.stage = PipelineStage::Render;
                    PipelineAction::StreamDwell { index, pos: stop.pos, duration: self.stream_dwell }
                }
                PipelineStage::Render => {
                    let action = PipelineAction::RenderDwell { index, pos: stop.pos, duration: stop.render_dwell };
                    self.pending.pop_front();
                    self.index += 1;
                    self.stage = PipelineStage::Teleport;
                    action
                }
            };
            return Some(action);
        }
    }
}

const DWELL_TICK: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DwellTick {
    Active,
    Paused,
    Unreadable,
    Done,
}

#[derive(Clone, Debug)]
struct Dwell {
    active: Duration,
    paused: Duration,
    last: Instant,
    pause: Option<world::Pause>,
    requested: Duration,
}

impl Dwell {
    fn new(duration: Duration) -> Self {
        Self { active: Duration::ZERO, paused: Duration::ZERO, last: Instant::now(), pause: None, requested: duration }
    }

    fn tick(&mut self, pause: Option<world::Pause>, now: Instant) -> DwellTick {
        if self.requested.is_zero() {
            return DwellTick::Done;
        }
        let step = now.saturating_duration_since(self.last);
        self.last = now;
        let previous = std::mem::replace(&mut self.pause, pause);
        let Some(pause) = pause else { return DwellTick::Unreadable };
        match previous {
            None => {}
            Some(previous) if previous.paused() => self.paused = self.paused.saturating_add(step),
            Some(_) => self.active = self.active.saturating_add(step),
        }
        if self.active >= self.requested {
            DwellTick::Done
        } else if pause.paused() {
            DwellTick::Paused
        } else {
            DwellTick::Active
        }
    }
}

fn pipeline_dwell(
    img: &Image,
    clock: &Clock,
    index: usize,
    target: V3,
    duration: Duration,
) -> Result<Duration, String> {
    let mut dwell = Dwell::new(duration);
    let mut now = Instant::now();
    loop {
        if !pipeline_player_at_stop(img, index, target)? {
            return Err(format!("stop {}: the player left the intended stop during dwell", index + 1));
        }
        match dwell.tick(world::pause(img), now) {
            DwellTick::Done => return Ok(dwell.paused),
            DwellTick::Unreadable => return Err("the game's pause state cannot be read".to_owned()),
            DwellTick::Active | DwellTick::Paused => {}
        }
        if !clock.sleep(DWELL_TICK) {
            return Err("the game is stopping".to_owned());
        }
        now = Instant::now();
    }
}

fn pipeline_player_at_stop(img: &Image, index: usize, target: V3) -> Result<bool, String> {
    pipeline_stop_position(index, target, world::player(img).map(|player| (player.pos, player.vehicle.is_some())))
}

fn pipeline_stop_position(index: usize, target: V3, player: Option<(V3, bool)>) -> Result<bool, String> {
    match player {
        Some((_, true)) => Err(format!("stop {}: the player entered a vehicle during dwell", index + 1)),
        Some((pos, false)) => Ok(dist3d(pos, target) <= NEAR_M),
        None => Err(format!("stop {}: the player cannot be read during dwell", index + 1)),
    }
}

fn pipeline_weather_active(name: &str, weather: Option<world::Weather>) -> bool {
    let hash = probe::joaat(name);
    weather.is_some_and(|w| w.prev == hash && w.next == hash && w.lerp == 1.0)
}

fn pipeline_teleport(
    img: &Image,
    clock: &Clock,
    ped: ScriptRef,
    index: usize,
    pos: V3,
    heading: f32,
    from: V3,
) -> Result<(), String> {
    clock.job("teleport", move |t| t.set_entity_coords(ped, pos, heading)).map_err(|e| e.to_string())?;
    if !check_teleport(img, clock, from, pos, true) {
        return Err(format!("stop {}: teleport was not verified", index + 1));
    }
    match world::player(img) {
        Some(player) if player.vehicle.is_none() => Ok(()),
        Some(_) => Err(format!("stop {}: the player is still in a vehicle", index + 1)),
        None => Err(format!("stop {}: the player cannot be read after the teleport", index + 1)),
    }
}

fn pipeline_weather(img: &Image, clock: &Clock, name: &str) -> Result<(), String> {
    let hash = probe::joaat(name);
    if pipeline_weather_active(name, world::weather(img)) {
        log!("PIPELINE {} weather {name} already active", clock.at());
        return Ok(());
    }
    let hashes = clock
        .job("weather", move |t| {
            t.set_weather_type_persist(hash);
            t.weather_type_hashes()
        })
        .map_err(|e| e.to_string())?;
    if hashes != [hash; 2] {
        return Err(format!("weather {name} was not selected; hashes [{hashes:08X?}]"));
    }
    let Some((weather, after)) =
        clock.wait_for(WEATHER_WITHIN, || world::weather(img).filter(|w| w.prev == hash && w.next == hash))
    else {
        return Err(format!("weather {name} was not verified within {} s", WEATHER_WITHIN.as_secs()));
    };
    log!(
        "PIPELINE {} weather verified: {name} ({hash:08X}) after {} ms; lerp {:.3}, rain level {:.3}",
        clock.at(),
        after.as_millis(),
        weather.lerp,
        weather.rain_level
    );
    Ok(())
}

fn pipeline_release_weather(clock: &Clock) {
    match natives::run(|t| t.clear_weather_type_persist(), JOB_TIMEOUT) {
        Ok(()) => log!("PIPELINE {} called: CLEAR_WEATHER_TYPE_PERSIST", clock.at()),
        Err(e) => log!("PIPELINE {} weather release failed: {e}", clock.at()),
    }
}

fn run_pipeline(img: &Image, pipeline: Pipeline, clock: &Clock, completed: &mut usize) -> Result<(), String> {
    let total = pipeline.stops.len();
    let player = world::player(img).ok_or_else(|| "no player; pipeline not run".to_owned())?;
    if player.vehicle.is_some() {
        return Err("the player is in a vehicle; pipeline samples on foot".to_owned());
    }
    let loaded = player.pos;
    log!("PIPELINE {} start: stops={total}, stream dwell {:?}", clock.at(), pipeline.stream_dwell);
    let when = format!("{} before the pipeline", clock.at());
    if !autosave::confirmed_off(&when, clock.job("autosave", autosave::turn_off(img.clone()))) {
        return Err("autosave is not confirmed off".to_owned());
    }
    let ped = clock.job("player", |t| t.local_player_ped()).map_err(|e| e.to_string())?;
    if ped == ScriptRef::default() {
        return Err("GET_PLAYER_PED(local) returned no reference".to_owned());
    }

    let mut weather_used = false;
    let result = (|| {
        for action in PipelineSequence::new(pipeline) {
            match action {
                PipelineAction::Teleport { index, pos, heading } => {
                    let from = world::player(img).ok_or_else(|| "the player cannot be read".to_owned())?.pos;
                    log!(
                        "PIPELINE {} stop {}/{} teleport: {} heading {heading:.0}, from {}",
                        clock.at(),
                        index + 1,
                        total,
                        v3(pos),
                        v3(from)
                    );
                    pipeline_teleport(img, clock, ped, index, pos, heading, from)?;
                }
                PipelineAction::InitialPlacement { index, pos, heading } => {
                    if let Some(at) = placement(img, clock, loaded, pos) {
                        pipeline_teleport(img, clock, ped, index, pos, heading, at)?;
                    }
                }
                PipelineAction::Weather { index, name } => {
                    weather_used = true;
                    pipeline_weather(img, clock, &name).map_err(|e| format!("stop {}: {e}", index + 1))?;
                }
                PipelineAction::StreamDwell { index, pos, duration } => {
                    let paused = pipeline_dwell(img, clock, index, pos, duration)?;
                    let pos = world::player(img).ok_or_else(|| "the player cannot be read".to_owned())?.pos;
                    let nodes = world::region_at(pos)
                        .and_then(|region| world::region_nodes(img, region))
                        .map_or(0, |(_, count)| count);
                    log!(
                        "PIPELINE {} stop {}/{} stream dwell elapsed; paused {paused:?}; region_nodes={nodes}",
                        clock.at(),
                        index + 1,
                        total
                    );
                }
                PipelineAction::RenderDwell { index, pos, duration } => {
                    let paused = pipeline_dwell(img, clock, index, pos, duration)?;
                    *completed += 1;
                    log!(
                        "PIPELINE {} stop {}/{} complete: render dwell elapsed; paused {paused:?}; render=unobserved",
                        clock.at(),
                        index + 1,
                        total
                    );
                }
            }
        }
        Ok(())
    })();
    if weather_used {
        pipeline_release_weather(clock);
    }
    result
}

pub fn pipeline_config_failed(error: &str) {
    log!("PIPELINE SWEEP complete: FAIL stops=0/0 reason=config {error} render=unobserved");
}

pub fn pipeline_not_started(reason: &str) {
    log!("PIPELINE SWEEP complete: FAIL stops=0/0 reason={reason} render=unobserved");
}

/// Runs one teleport-first playlist in the loaded session. The course native hook, autosave checks and initial
/// placement guard are shared with normal course mode. No action in the sequence drives or spawns a vehicle.
pub fn start_pipeline(img: Image, pipeline: Pipeline, stop: &'static AtomicBool) {
    let total = pipeline.stops.len();
    let worker = std::thread::Builder::new().spawn(move || {
        let clock = Clock { start: Instant::now(), stop };
        let mut completed = 0;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let when = format!("{} session loaded", clock.at());
            if !autosave::confirmed_off(&when, clock.job("autosave", autosave::turn_off(img.clone()))) {
                return Err("autosave is not confirmed off at session load".to_owned());
            }
            if !clock.sleep(START_AFTER.saturating_sub(clock.start.elapsed())) {
                return Err("the game is stopping before the sweep".to_owned());
            }
            run_pipeline(&img, pipeline, &clock, &mut completed)
        }));
        match result {
            Ok(Ok(())) => log!("PIPELINE SWEEP complete: PASS stops={completed}/{total} render=unobserved"),
            Ok(Err(error)) => {
                log!("PIPELINE SWEEP complete: FAIL stops={completed}/{total} reason={error} render=unobserved")
            }
            Err(_) => {
                log!("PIPELINE SWEEP complete: FAIL stops={completed}/{total} reason=worker panicked render=unobserved")
            }
        }
    });
    if let Err(error) = worker {
        pipeline_not_started(&format!("could not start sweep worker: {error}"));
    }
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
                style: DEFAULT_DRIVING_STYLE,
                spawn: None,
                spawn_at: None,
                weather: None,
            }))
        );
        for (ini, style) in
            [("drive_style=0x100007", 0x10_0007), ("drive_style=0X104083", 0x10_4083), ("drive_style=786469", 786_469)]
        {
            assert_eq!(parse(&format!("waypoint=1,2,3\ndrive=1\n{ini}")).map(|c| c.map(|c| c.style)), Ok(Some(style)));
        }
        assert_eq!(
            parse("spawn=yosemite\nwaypoint=1,2,3\ndrive=1").map(|c| c.and_then(|c| c.spawn)),
            Ok(Some("yosemite".to_owned()))
        );
        assert_eq!(
            parse("waypoint=1,2,3\ndrive=1\nweather=RAIN").map(|c| c.and_then(|c| c.weather)),
            Ok(Some("RAIN".to_owned()))
        );
        assert_eq!(
            parse("spawn=yosemite\nspawn_at=4,5,6,90\nwaypoint=1,2,3\ndrive=1").map(|c| c.and_then(|c| c.spawn_at)),
            Ok(Some(([4.0, 5.0, 6.0], 90.0)))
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
            "waypoint=1,2,3\ndrive=1\ndrive_style=",
            "waypoint=1,2,3\ndrive=1\ndrive_style=0x",
            "waypoint=1,2,3\ndrive=1\ndrive_style=-1",
            "waypoint=1,2,3\ndrive=1\ndrive_style=0x100000000",
            "waypoint=1,2,3\ndrive=1\ndrive_style=fast",
            "waypoint=1,2,3\ndrive=1\nspawn=",
            "waypoint=1,2,3\ndrive=1\nspawn=yose mite",
            "waypoint=1,2,3\ndrive=1\nspawn=../x",
            "waypoint=1,2,3\nspawn=yosemite",
            "teleport=car\nwaypoint=1,2,3\ndrive=1\nspawn=yosemite",
            "waypoint=1,2,3\ndrive=1\nspawn_at=4,5,6,90",
            "waypoint=1,2,3\ndrive=1\nspawn=yosemite\nspawn_at=4,5,6",
            "waypoint=1,2,3\ndrive=1\nspawn=yosemite\nspawn_at=4,5,6,inf",
            "waypoint=1,2,3\ndrive=1\nspawn=yosemite\nspawn_at=4,5,6,90\nteleport=7,8,9",
            "waypoint=1,2,3\nweather=",
            "waypoint=1,2,3\nweather=heavy rain",
        ] {
            assert!(parse(ini).is_err(), "accepted: {ini:?}");
        }
    }

    #[test]
    fn the_drive_is_aimed_along_the_route_from_the_car_and_at_the_destination_near_its_end() {
        let route = [[0.0, 0.0, 0.0], [0.0, 100.0, 10.0], [100.0, 100.0, 10.0]];
        let along = |p: V3, ahead: f32| point_at(&route, progress(&route, p)? + ahead);
        assert_eq!(along([1.0, 50.0, 0.0], 100.0), Some([50.0, 100.0, 10.0]));
        // Round the corner: 10 m up to it, 20 m along the next leg.
        assert_eq!(along([0.0, 90.0, 0.0], 30.0), Some([20.0, 100.0, 10.0]));
        assert_eq!(along([1.0, 50.0, 0.0], 200.0), None);
        let to = [100.0, 110.0, 10.0];
        let slot = Slot { points: route.to_vec(), ..Slot::default() };
        assert_eq!(aim(Some(&slot), &[], [0.0, 0.0, 0.0], to), [0.0, 100.0, 10.0]);
        assert_eq!(aim(Some(&slot), &[], [60.0, 100.0, 0.0], to), to);
        assert_eq!(aim(None, &[], [0.0, 0.0, 0.0], to), to);
    }

    #[test]
    fn the_drive_is_aimed_well_past_a_freeway_fork_and_not_anew_until_the_car_is_clear_of_it() {
        // North along x = 0 for 500 m, a point every 10 m; the junction at 150 m.
        let slot = Slot { points: (0..=50).map(|i| [0.0, i as f32 * 10.0, 0.0]).collect(), ..Slot::default() };
        let to = [0.0, 510.0, 0.0];
        let road =
            |fast| (0..=50).map(|i| RoadPoint { junction: i == 15, fast, ..RoadPoint::default() }).collect::<Vec<_>>();
        let (freeway, city) = (road(true), road(false));
        let aim_at = |roads: &[RoadPoint], y: f32| aim(Some(&slot), roads, [0.0, y, 0.0], to)[1];
        assert_eq!(aim_at(&freeway, 40.0), 140.0);
        assert_eq!(aim_at(&freeway, 50.0), 280.0);
        assert_eq!(aim_at(&city, 50.0), 150.0);
        // From 100 m before the junction until 60 m past it the task is not given anew: course 1 gave it 5 to 6 m
        // past the junction and the car took the branch.
        for y in (50..210).step_by(5) {
            let target = aim(Some(&slot), &freeway, [0.0, y as f32, 0.0], to);
            assert!(!reaim(target, [0.0, 280.0, 0.0], to), "aimed anew with the car at {y} m");
        }
        assert!(reaim(aim(Some(&slot), &freeway, [0.0, 210.0, 0.0], to), [0.0, 280.0, 0.0], to));
    }

    #[test]
    fn the_drive_is_aimed_anew_after_30_m_and_at_once_at_the_destination() {
        let (aimed, to) = ([0.0, 0.0, 0.0], [20.0, 0.0, 0.0]);
        assert!(!reaim([29.0, 0.0, 0.0], aimed, to));
        assert!(reaim([30.0, 0.0, 0.0], aimed, to));
        assert!(reaim(to, aimed, to));
        assert!(!reaim(to, to, to));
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
    fn a_course_passes_only_when_the_car_arrived_kept_to_the_route_and_was_guided_right() {
        // The 04:17 spawn run as its course measured it: arrived, but a median 65.9 m off its first route.
        let far: Vec<f32> = (0..41).map(|i| if i < 4 { 5.0 } else { 65.9 }).collect();
        assert!(!course_passes(true, &far, 0, true));
        // On the route: 9 of 10 samples within 8 m.
        let near = [1.0, 1.5, 2.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.9, 30.0];
        assert!(course_passes(true, &near, 0, true));
        assert!(!course_passes(false, &near, 0, true));
        assert!(!course_passes(true, &near, 0, false));
        // No sample against a route is no evidence the car kept to it.
        assert!(!course_passes(true, &[], 0, true));
        let wide = [1.0, 1.5, 2.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.1, 30.0];
        assert!(!course_passes(true, &wide, 0, true));
        // 5 of 6 within is 83%, short of 90%.
        assert!(!course_passes(true, &[1.0, 1.0, 1.0, 1.0, 1.0, 30.0], 0, true));
        // A drive measured against a route for only a few of its samples is not shown to be on it.
        assert!(!course_passes(true, &[1.0, 1.0], 10, true));
        assert!(course_passes(true, &near, 2, true));
    }

    #[test]
    fn a_job_no_script_call_started_is_submitted_again_and_one_that_started_is_not() {
        let not_started = RunError::NotStarted { timeout: JOB_TIMEOUT, hook_hits: 12_164 };
        let unfinished = RunError::Unfinished { timeout: JOB_TIMEOUT };
        let mut tries = [Err(not_started), Err(not_started), Ok(7)].into_iter();
        assert_eq!(retried(|| tries.next().unwrap(), |_| true), Ok(7));
        let mut asked = 0;
        let mut tries = [Err(unfinished), Ok(7)].into_iter();
        let r = retried(
            || tries.next().unwrap(),
            |_| {
                asked += 1;
                true
            },
        );
        assert_eq!((r, asked), (Err(unfinished), 0));
        let mut tries = [Err(not_started), Ok(7)].into_iter();
        assert_eq!(retried(|| tries.next().unwrap(), |_| false), Err(not_started));
    }

    #[test]
    fn the_placement_is_a_jump_onto_where_the_player_loaded() {
        // c1-highway-a-s4: loaded floating at the save spot, teleported beside the spawn, put back at gt 67,731.
        let (loaded, moved_to) = ([-2353.3, -5535.0, 7.7], [-1064.9, -956.2, 3.9]);
        assert!(placed_back(moved_to, [-2352.7, -5535.0, 7.0], loaded));
        assert!(!placed_back(moved_to, [-1070.7, -961.1, 2.6], loaded));
        // A course that leaves the player where it loaded cannot see it.
        assert!(!placed_back(loaded, [-2352.7, -5535.0, 7.0], loaded));
    }

    #[test]
    fn a_player_walking_from_the_course_spot_to_a_load_spot_15_m_away_is_not_the_placement() {
        let (loaded, moved_to) = ([0.0, 0.0, 0.0], [15.0, 0.0, 0.0]);
        let mut prev = moved_to;
        for step in 1..=10 {
            let p = [15.0 - 1.5 * step as f32, 0.0, 0.0];
            assert!(!placed_back(prev, p, loaded), "walked to {p:?}");
            prev = p;
        }
        assert!(placed_back([14.6, 0.4, 0.0], [0.6, 0.0, 0.0], loaded));
    }

    #[test]
    fn the_player_waits_left_of_a_car_spawned_at_a_spot() {
        // Facing +y the car's left is -x; facing west (90) its left is -y.
        let (p, h) = beside_spawn([10.0, 20.0, 3.0], 0.0);
        assert_eq!((p, h), ([10.0 - BESIDE_SPAWN_M, 20.0, 4.0], 0.0));
        let (p, _) = beside_spawn([10.0, 20.0, 3.0], 90.0);
        assert!(dist2d(p, [10.0, 20.0 - BESIDE_SPAWN_M, 0.0]) < 1e-4, "{p:?}");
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

    #[test]
    fn the_pipeline_playlist_keeps_repeated_stops_in_ini_order() {
        assert_eq!(Pipeline::parse("teleport=1,2,3"), Ok(None));
        let pipeline =
            Pipeline::parse("pipeline_stream_seconds=1.5\npipeline_stop=1,2,3,90,4\npipeline_stop=5,6,7,180,0,RAIN")
                .unwrap()
                .unwrap();
        assert_eq!(pipeline.stream_dwell, Duration::from_millis(1_500));
        assert_eq!(
            pipeline.stops,
            vec![
                PipelineStop {
                    pos: [1.0, 2.0, 3.0],
                    heading: 90.0,
                    render_dwell: Duration::from_secs(4),
                    weather: None,
                },
                PipelineStop {
                    pos: [5.0, 6.0, 7.0],
                    heading: 180.0,
                    render_dwell: Duration::ZERO,
                    weather: Some("RAIN".to_owned()),
                },
            ]
        );
        assert_eq!(Pipeline::parse("pipeline_stop=1,2,3,4,5").unwrap().unwrap().stream_dwell, STREAM_AFTER_TELEPORT);
    }

    #[test]
    fn the_pipeline_rejects_an_empty_or_malformed_playlist() {
        for ini in [
            "pipeline_stream_seconds=1",
            "pipeline_stop=1,2,3,4",
            "pipeline_stop=1,2,3,4,5,RAIN,extra",
            "pipeline_stop=1,NaN,3,4,5",
            "pipeline_stop=1,2,inf,4,5",
            "pipeline_stop=1,2,3,NaN,5",
            "pipeline_stop=1,2,3,4,-1",
            "pipeline_stop=1,2,3,4,inf",
            "pipeline_stop=1,2,3,4,NaN",
            "pipeline_stop=1,2,3,4,5,",
            "pipeline_stop=1,2,3,4,5,heavy rain",
            "pipeline_stream_seconds=-1\npipeline_stop=1,2,3,4,5",
            "pipeline_stream_seconds=1\npipeline_stream_seconds=2\npipeline_stop=1,2,3,4,5",
        ] {
            assert!(Pipeline::parse(ini).is_err(), "accepted: {ini:?}");
        }
    }

    #[test]
    fn the_pipeline_sequence_teleports_settles_weather_then_dwells_without_driving() {
        let pipeline = Pipeline {
            stops: vec![
                PipelineStop {
                    pos: [1.0, 2.0, 3.0],
                    heading: 90.0,
                    render_dwell: Duration::from_secs(4),
                    weather: Some("RAIN".to_owned()),
                },
                PipelineStop {
                    pos: [5.0, 6.0, 7.0],
                    heading: 180.0,
                    render_dwell: Duration::from_secs(6),
                    weather: None,
                },
            ],
            stream_dwell: Duration::from_secs(2),
        };
        assert_eq!(
            PipelineSequence::new(pipeline).collect::<Vec<_>>(),
            vec![
                PipelineAction::Teleport { index: 0, pos: [1.0, 2.0, 3.0], heading: 90.0 },
                PipelineAction::InitialPlacement { index: 0, pos: [1.0, 2.0, 3.0], heading: 90.0 },
                PipelineAction::Weather { index: 0, name: "RAIN".to_owned() },
                PipelineAction::StreamDwell { index: 0, pos: [1.0, 2.0, 3.0], duration: Duration::from_secs(2) },
                PipelineAction::RenderDwell { index: 0, pos: [1.0, 2.0, 3.0], duration: Duration::from_secs(4) },
                PipelineAction::Teleport { index: 1, pos: [5.0, 6.0, 7.0], heading: 180.0 },
                PipelineAction::StreamDwell { index: 1, pos: [5.0, 6.0, 7.0], duration: Duration::from_secs(2) },
                PipelineAction::RenderDwell { index: 1, pos: [5.0, 6.0, 7.0], duration: Duration::from_secs(6) },
            ]
        );
    }

    #[test]
    fn the_pipeline_accepts_the_collectors_case_insensitive_keys_and_repeated_profiles() {
        let pipeline =
            Pipeline::parse("PiPeLiNe_StReAm_SeCoNdS=0\nPIPELINE_STOP=1,2,3,90,4,RAIN\npipeline_stop=1,2,3,90,4,RAIN")
                .unwrap()
                .unwrap();
        assert_eq!(pipeline.stream_dwell, Duration::ZERO);
        assert_eq!(pipeline.stops.len(), 2);
        assert_eq!(pipeline.stops[0], pipeline.stops[1]);
        assert!(
            Pipeline::parse("PIPELINE_STREAM_SECONDS=1\npipeline_stream_seconds=2\npipeline_stop=1,2,3,4,5").is_err()
        );
    }

    #[test]
    fn the_pipeline_accepts_an_already_active_weather_profile() {
        let name = "RAIN";
        let hash = probe::joaat(name);
        let weather = world::Weather { prev: hash, next: hash, lerp: 1.0, entries: [[0.0; 2]; 2], rain_level: 0.5 };
        assert!(pipeline_weather_active(name, Some(weather)));
        assert!(!pipeline_weather_active(name, Some(world::Weather { lerp: 0.5, ..weather })));
        assert!(!pipeline_weather_active(name, Some(world::Weather { next: 0, ..weather })));
        assert!(!pipeline_weather_active(name, None));
    }

    #[test]
    fn pipeline_dwell_counts_elapsed_active_time_without_crediting_its_first_sample() {
        let active = world::Pause { timer: [0, 0], requests: 0 };
        let paused = world::Pause { timer: [1, 0], requests: 0 };
        let start = Instant::now();
        let mut dwell = Dwell::new(Duration::from_millis(250));
        assert_eq!(dwell.tick(Some(active), start), DwellTick::Active);
        assert_eq!(dwell.active, Duration::ZERO);
        assert_eq!(dwell.tick(Some(active), start + Duration::from_millis(100)), DwellTick::Active);
        assert_eq!(dwell.active, Duration::from_millis(100));
        assert_eq!(dwell.tick(Some(paused), start + Duration::from_millis(200)), DwellTick::Paused);
        assert_eq!(dwell.tick(Some(active), start + Duration::from_millis(300)), DwellTick::Active);
        assert_eq!(dwell.active, Duration::from_millis(200));
        assert_eq!(dwell.paused, Duration::from_millis(100));
        assert_eq!(dwell.tick(None, start + Duration::from_millis(400)), DwellTick::Unreadable);
        assert_eq!(dwell.tick(Some(active), start + Duration::from_millis(450)), DwellTick::Active);
        assert_eq!(dwell.tick(Some(active), start + Duration::from_millis(499)), DwellTick::Active);
        assert_eq!(dwell.tick(Some(active), start + Duration::from_millis(500)), DwellTick::Done);
        assert_eq!(Dwell::new(Duration::ZERO).tick(None, start), DwellTick::Done);
    }

    #[test]
    fn pipeline_dwell_fails_when_the_player_leaves_or_cannot_be_read() {
        let target = [1.0, 2.0, 3.0];
        assert!(pipeline_stop_position(0, target, Some(([1.0, 2.0, 3.0], false))).unwrap());
        assert!(pipeline_stop_position(0, target, Some(([1.0 + NEAR_M, 2.0, 3.0], false))).unwrap());
        assert!(!pipeline_stop_position(0, target, Some(([1.0 + NEAR_M + 0.1, 2.0, 3.0], false))).unwrap());
        assert!(pipeline_stop_position(0, target, Some((target, true))).is_err());
        assert!(pipeline_stop_position(0, target, None).is_err());
    }

    #[test]
    fn pipeline_dwell_does_not_complete_on_an_unreadable_final_sample() {
        let active = world::Pause { timer: [0, 0], requests: 0 };
        let start = Instant::now();
        let duration = Duration::from_millis(100);
        let mut dwell = Dwell::new(duration);
        assert_eq!(dwell.tick(Some(active), start), DwellTick::Active);
        assert_eq!(dwell.tick(None, start + duration), DwellTick::Unreadable);
    }
}
