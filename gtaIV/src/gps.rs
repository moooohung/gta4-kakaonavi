//! The game's GPS route slots, and its GPS voice (logged, and muted while PqpNavi speaks), located by static
//! analysis of GTAIV.exe 1.2.0.59 (addresses below are that build's, image base 0x400000).
//!
//! - Two route slots at 0x11A32C0, 0xDB0 bytes apart, updated by 0x937610 (`this` = slot): route points
//!   as 16-byte vectors from +0x000, a flag byte per point at +0xC80 (written with the points by the route
//!   builder 0x8EB600), point count at +0xD60, state at +0xD64, destination at +0xD50, off-route distance at +0xD9C.
//! - 0x936CD0 walks those points each frame and calls the voice decision 0x935D10(code, distance, point,
//!   eta, alignment, then) from six sites; it decides what to say.
//! - 0x8E57C0 queues a phrase (14 entries of token, delay, flag) on the GPS speech entity; tokens index the
//!   name table at 0x1032FE8. It only copies the phrase into the entity, and both callers ignore its result.

use crate::world::OtherRoad;
use crate::{marks, mem};
use pqpnavi_core::guide::{
    Crossing, Junctions, Landmark, RoadPoint, Route, RouteState, SpeedLimit, Toll, V3, dist2d, is_highway,
};
use pqpnavi_core::log;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// One of the game's two GPS route slots, as read from memory or a log.
#[derive(Clone, Debug, Default)]
pub struct Slot {
    /// 3 while the car follows a ready route; 1 or 2 while one is calculated or the car is off it.
    pub state: i32,
    pub dest: V3,
    pub off_route: f32,
    pub points: Vec<V3>,
    pub flags: Vec<u8>,
}

const READY: i32 = 3;
/// Per-point flag byte from the route builder: the low nibble counts the node's car links, so 3 or more marks
/// a junction (the nodes the game's own voice considers).
const JUNCTION_MIN: u8 = 3;
/// Path node flag +0x1D bit 7 marks tunnel nodes; +0x1E bits 4-5 hold the road's speed class, 2 or 3 on
/// expressways (see world.rs).
const TUNNEL_BIT: u8 = 0x80;
const FAST_CLASS: u8 = 2;
/// Path link byte +5 (see world.rs): the lanes towards the linked node, and the traffic-light group.
pub const LINK_LANES: u8 = 0x07;
const LINK_SIGNAL: u8 = 0xC0;
/// The toll booths of Liberty City by site, from the positions of the booth objects.
const TOLL_SITES: &[&[V3]] = &[
    // East Borough Bridge.
    &[[540.6, 755.0, 0.0], [548.6, 754.1, 0.0], [551.6, 763.2, 0.0], [559.4, 763.2, 0.0]],
    // Dukes Bay Bridge.
    &[[1364.8, 1005.9, 0.0], [1360.1, 1000.8, 0.0]],
    // Francis International Airport.
    &[[2302.2, 337.4, 0.0], [2309.4, 337.4, 0.0]],
];
/// A path node this close to a booth is a toll lane: those lie 3 to 7 m from the booths, and the road under
/// the East Borough plaza passes 9 m from one.
const TOLL_LANE_M: f32 = 8.0;

/// The centre of the toll booth site whose lanes include the path node at `node`.
pub fn toll_site(node: V3) -> Option<V3> {
    let site = TOLL_SITES.iter().find(|site| site.iter().any(|&b| dist2d(b, node) < TOLL_LANE_M))?;
    let n = site.len() as f32;
    Some(site.iter().fold([0.0; 3], |c, b| [c[0] + b[0] / n, c[1] + b[1] / n, c[2] + b[2] / n]))
}

/// The slot to follow: the first with a ready route, else the first with a destination.
pub fn pick_slot(slots: &[Slot]) -> Option<&Slot> {
    slots
        .iter()
        .find(|s| s.state == READY && s.points.len() >= 2)
        .or_else(|| slots.iter().find(|s| matches!(s.state, 1 | 2)))
}

/// The path network along a slot's points, each list empty when not known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlotRoads {
    /// The path node flag bytes +0x1C..+0x1F of each point.
    pub node_flags: Vec<[u8; 4]>,
    /// The English name of each point's street.
    pub streets: Vec<String>,
    /// Link byte +5 of the last link into each point (0 for the first).
    pub links: Vec<u8>,
    pub crossings: Vec<Crossing>,
    pub signals: Vec<Landmark>,
    pub tolls: Vec<Landmark>,
    /// Where its road links cross a train track at their level.
    pub rails: Vec<Landmark>,
    /// The roads at the route's junction groups.
    pub junctions: Junctions,
    /// The roads out of those groups the route does not take.
    pub other_roads: Vec<OtherRoad>,
    /// Where the lanes in the route's direction change along the paths between its points.
    pub lane_changes: Vec<LaneChange>,
}

/// The lanes in the route's direction change from `from` to `to` at node `at`, on the path of route segment `seg`
/// (`at` is its first point when the change is there).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaneChange {
    pub seg: usize,
    pub at: V3,
    pub from: u8,
    pub to: u8,
}

/// Whether a path link with byte +5 `link` leads to traffic lights.
pub fn signalled(link: u8) -> bool {
    link & LINK_SIGNAL != 0
}

/// The route state of `slot` (from `pick_slot`) on the path network `roads` along it.
pub fn route_state(slot: Option<&Slot>, roads: &SlotRoads) -> RouteState {
    match slot {
        Some(s) if s.state == READY => {
            let points = s
                .flags
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let nf = roads.node_flags.get(i).copied().unwrap_or_default();
                    RoadPoint {
                        junction: f & 0x0F >= JUNCTION_MIN,
                        fast: (nf[2] >> 4) & 3 >= FAST_CLASS,
                        tunnel: nf[1] & TUNNEL_BIT != 0,
                        lanes: roads.links.get(i).map_or(0, |l| l & LINK_LANES),
                        limit: roads
                            .streets
                            .get(i)
                            .filter(|s| !s.is_empty())
                            .map(|s| SpeedLimit::setting(is_highway(s))),
                        ..RoadPoint::default()
                    }
                })
                .collect();
            let route = Route {
                dest: s.dest,
                points: s.points.clone(),
                roads: points,
                crossings: roads.crossings.clone(),
                signals: roads.signals.clone(),
                // The game states its toll in dollars ("The toll is $5."), which no voice can say in won.
                tolls: roads.tolls.iter().map(|&site| Toll { site, fare_won: None }).collect(),
                rail_crossings: roads.rails.clone(),
                junctions: roads.junctions.clone(),
                ..Route::default()
            };
            RouteState::Ready(Route { given: marks::given(&route, &roads.other_roads), ..route })
        }
        Some(s) => RouteState::Calculating { dest: s.dest },
        None => RouteState::None,
    }
}

const IMAGE_BASE: usize = 0x400000;
const SLOTS: usize = 0x11A32C0;
const SLOT_SIZE: usize = 0xDB0;
const GAME_TIME_MS: usize = 0x11735B4;
const DECIDE: usize = 0x935D10;
const DECIDE_SITES: [usize; 6] = [0x936DAA, 0x936DF0, 0x936E3E, 0x936F05, 0x9372A1, 0x937486];
const QUEUE_PHRASE: usize = 0x8E57C0;
const QUEUE_PHRASE_SITES: [usize; 2] = [0x936815, 0x9369FE];
/// `lea ecx,[eax+slots]` in the slot loop that calls the slot update, used to check the build.
const SLOT_LOOP_LEA: usize = 0x9375F0;
const MAX_POINTS: usize = 200;

/// Spoken token names, in the order of the table at 0x1032FE8.
const TOKENS: [&str; 26] = [
    "10",
    "20",
    "50",
    "100",
    "200",
    "300",
    "400",
    "500",
    "800",
    "1MILE",
    "2MILES",
    "CALCULATINROUTE",
    "HIGHLIGHTEDROUTE",
    "EXITFREEWAY",
    "IN",
    "JOINFREEWAY",
    "KEEP",
    "LEFT",
    "RIGHT",
    "STRAIGHTAHEAD",
    "THENIMMEDIATLY",
    "TURN",
    "UHAVEARRIVED",
    "UTURN",
    "YARDS",
    "BONG",
];

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIG_DECIDE: AtomicUsize = AtomicUsize::new(0);
static ORIG_QUEUE: AtomicUsize = AtomicUsize::new(0);

fn va(addr: usize) -> usize {
    BASE.load(Ordering::Relaxed) + addr - IMAGE_BASE
}

fn game_time() -> u32 {
    mem::read_u32(va(GAME_TIME_MS))
}

fn slot_index(this: usize) -> isize {
    (this as isize - va(SLOTS) as isize) / SLOT_SIZE as isize
}

/// While set, the game's own GPS phrases are dropped instead of queued for its speech entity.
static MUTED: AtomicBool = AtomicBool::new(false);

pub fn set_muted(on: bool) {
    MUTED.store(on, Ordering::Relaxed);
}

pub fn slot(i: usize) -> Slot {
    let s = va(SLOTS) + i * SLOT_SIZE;
    let f = |off: usize| f32::from_bits(mem::read_u32(s + off));
    let count = (mem::read_u32(s + 0xD60) as usize).min(MAX_POINTS);
    Slot {
        state: mem::read_u32(s + 0xD64) as i32,
        dest: [f(0xD50), f(0xD54), f(0xD58)],
        off_route: f(0xD9C),
        points: (0..count).map(|k| [f(k * 16), f(k * 16 + 4), f(k * 16 + 8)]).collect(),
        flags: (0..count).map(|k| unsafe { ((s + 0xC80 + k) as *const u8).read() }).collect(),
    }
}

type Decide = unsafe extern "thiscall" fn(usize, i32, f32, i32, i32, f32, i32) -> u8;
type QueuePhrase = unsafe extern "thiscall" fn(usize, *const [u32; 3], u32) -> u32;

unsafe extern "thiscall" fn decide_hook(
    this: usize,
    code: i32,
    dist: f32,
    point: i32,
    eta: i32,
    align: f32,
    then: i32,
) -> u8 {
    let orig: Decide = unsafe { core::mem::transmute(ORIG_DECIDE.load(Ordering::Relaxed)) };
    let said = unsafe { orig(this, code, dist, point, eta, align, then) };
    if said == 0 {
        return said;
    }
    let at = if point >= 0 && (point as usize) < MAX_POINTS {
        let p = this + point as usize * 16;
        format!(" at={:.1},{:.1}", f32::from_bits(mem::read_u32(p)), f32::from_bits(mem::read_u32(p + 4)))
    } else {
        String::new()
    };
    log!(
        "V gt={} slot={} code={code} dist={dist:.1} point={point}{at} eta={eta} align={align:.3} then={then} said={said}",
        game_time(),
        slot_index(this)
    );
    said
}

unsafe extern "thiscall" fn queue_phrase_hook(this: usize, phrase: *const [u32; 3], voice: u32) -> u32 {
    let entries = unsafe { core::slice::from_raw_parts(phrase, 14) };
    let words: Vec<String> = entries
        .iter()
        .take_while(|e| e[0] as i32 != -1)
        .map(|e| {
            let name = TOKENS.get(e[0] as usize).copied().unwrap_or("?");
            format!("{name}({},{:#x})", e[1] as i32, e[2] & 0xFFFF)
        })
        .collect();
    let muted = MUTED.load(Ordering::Relaxed);
    log!("SAY gt={} voice={} muted={} tokens=[{}]", game_time(), voice & 0xFF, muted as u8, words.join(" "));
    if muted {
        // The game ignores the result; the phrase is simply never handed to its speech entity.
        return 0;
    }
    let orig: QueuePhrase = unsafe { core::mem::transmute(ORIG_QUEUE.load(Ordering::Relaxed)) };
    unsafe { orig(this, phrase, voice) }
}

/// Redirects `sites` (each an `E8` call to `target`) to `hook`; a site that does not call `target` is left alone.
fn hook_sites(name: &str, sites: &[usize], target: usize, hook: usize, orig: &AtomicUsize) {
    orig.store(va(target), Ordering::Relaxed);
    for &site in sites {
        let at = va(site);
        let is_call = unsafe { (at as *const u8).read() } == 0xE8;
        if is_call && mem::call_target(at) == va(target) {
            unsafe { mem::redirect_call(at, hook) };
            log!("gps: hooked {name} call at {at:08X}");
        } else {
            log!("gps: {name} site {at:08X} does not call {:08X}; left alone", va(target));
        }
    }
}

/// Checks the build, then hooks the voice decision and phrase queue call sites.
pub fn init(base: usize) -> bool {
    BASE.store(base, Ordering::Relaxed);
    let lea = va(SLOT_LOOP_LEA);
    let ok = unsafe { (lea as *const u16).read_unaligned() } == 0x888D && mem::read_u32(lea + 2) as usize == va(SLOTS);
    if !ok {
        log!("gps: slot table check failed at {lea:08X} (not GTAIV.exe 1.2.0.59); plugin inactive");
        return false;
    }
    hook_sites("voice decision", &DECIDE_SITES, DECIDE, decide_hook as *const () as usize, &ORIG_DECIDE);
    hook_sites("phrase queue", &QUEUE_PHRASE_SITES, QUEUE_PHRASE, queue_phrase_hook as *const () as usize, &ORIG_QUEUE);
    log!("gps: slots at {:08X}", va(SLOTS));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toll_lane_nodes_find_their_site_and_nearby_roads_do_not() {
        // Path nodes from a node dump: toll lanes at each site, and the road under the East Borough plaza.
        let east = toll_site([545.0, 756.375, 19.906]).unwrap();
        assert!((east[0] - 550.05).abs() < 0.01 && (east[1] - 758.875).abs() < 0.01, "{east:?}");
        assert!(toll_site([1363.5, 1009.625, 12.594]).is_some());
        assert!(toll_site([2312.5, 337.125, 4.891]).is_some());
        assert_eq!(toll_site([565.375, 770.125, 12.0]), None);
        assert_eq!(toll_site([2325.1, 337.4, 4.9]), None);
    }
}
