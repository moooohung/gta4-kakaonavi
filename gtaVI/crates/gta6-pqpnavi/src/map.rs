//! What the road graph shows of a GPS route beyond the road at each point (`roads::road_points`): the maneuvers the
//! map names (a fork before a tunnel, an overpass or an underpass; a junction where the route leaves one freeway for
//! another; a roundabout and the exit to take; a road that splits and joins again), the stretches it marks (fewer
//! lanes, a tunnel below the sea), the roads the route crosses over or under, its railway level crossings and the
//! toll booths it passes. Only
//! nodes and links are read, beside the map's toll structures, so a route reads the same against the game's memory
//! (`roads::Live`) and against a dump of its `nodes*.bin` (`Table`).

use crate::gps::segment_dist;
use crate::offsets::path as p;
use crate::roads::car_node;
use crate::world::{Link, Node};
use pqpnavi_core::guide::{
    Clock, Crossing, Fork, GivenLane, GivenManeuver, GivenZone, Landmark, Lane, Maneuver, Side, Structure, V3, Zone,
    cumulative, dist2d,
};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

/// Another road at least this far above or below the route where they cross: the guide's grade separation.
const GRADE_SEPARATION_M: f32 = 4.0;
/// A road that climbs or dips this much to where it crosses another road goes over or under it: the guide's test
/// of the route itself, which looks `RAMP_LOOK_M` either side.
const RAMP_RISE_M: f32 = 3.0;
const RAMP_LOOK_M: f32 = 120.0;
/// More than half the longest link in `nodes*.bin` (50.9 m), so a link crossing a stretch of road has an end
/// this near it.
const LINK_REACH_M: f32 = 30.0;
/// Every road node flagged a level crossing of a railway the road graph draws has a track node within 41.5 m (the
/// SR-120 junction `00C20B5E`); those of railways it does not draw have none within 142 m.
const RAIL_FLAG_REACH_M: f32 = 50.0;
/// How far along each road out of a fork its tunnel, overpass or underpass is looked for, up to its next junction.
const FORK_LOOK_M: f32 = 300.0;
/// Both roads out of a fork bend less than the guide's turn from the road in.
const FORK_MAX_DEG: f32 = 60.0;
/// The length of road whose direction is a road's direction at a junction: the guide's `DIRECTION_SPAN_M`.
const DIRECTION_SPAN_M: f32 = 15.0;
/// A freeway carriageway has two lanes or more (Leonida's are three, evidence 7.7); the connectors between two
/// freeways have one or two.
const CARRIAGEWAY_MIN_LANES: u8 = 2;
/// The longest roundabout looked for, around its ring of one-way links.
const RING_MAX_M: f32 = 400.0;
/// Roads meet a roundabout at three places or more. The game also flags turning circles at the ends of roads as
/// roundabouts, rings that a single road meets.
const RING_MIN_JUNCTIONS: usize = 3;
/// The other road out of a fork rejoins the route at most this far on, for the road to split and join again.
const REJOIN_MAX_M: f32 = 400.0;
/// A link this near a toll structure in plan view passes it: the lanes beside a booth run up to 2.6 m from it, and
/// Barentine Dr's westbound carriageway, which its booth does not span, 5.6 m from that booth's end.
const TOLL_LANE_M: f32 = 4.0;

/// A toll booth, plaza or gantry reader by a road: where the map places its model (`levels.rpf`, read with SixNG's
/// `placements`), its rotation about the vertical as stored (the quaternion's z and w), and the model's extent in
/// plan view about that place; and where only one way pays, that way in the model's frame.
struct TollStructure {
    at: V3,
    rot_zw: [f32; 2],
    min: [f32; 2],
    max: [f32; 2],
    paid_way: Option<[f32; 2]>,
}

/// Every toll structure the map places by a road cars drive. The port's booths and the pay machines of car parks
/// and of a boat ramp's gate are left out: their lanes are not car nodes (`roads::car_node`) or they have no booth.
const TOLLS: [TollStructure; 6] = [
    // ma_mar_01_toll: a plaza of six lanes under one roof.
    TollStructure {
        at: [-2483.75, -3961.38, 7.114],
        rot_zw: [0.0, 1.0],
        min: [-20.632, -9.977],
        max: [20.385, 9.593],
        paid_way: None,
    },
    // ds_18_tollbooth: across Barentine Dr's eastbound lanes.
    TollStructure {
        at: [-894.471, -1635.136, 10.672],
        rot_zw: [-0.986_441, -0.164_115],
        min: [-5.699, -21.091],
        max: [5.908, 21.147],
        paid_way: None,
    },
    // nb_road_tollbooth_01: between the lanes of Delamore Dr.
    TollStructure {
        at: [723.870, 2976.905, 8.019],
        rot_zw: [0.0, 1.0],
        min: [-1.948, -2.952],
        max: [1.948, 2.944],
        paid_way: None,
    },
    // vi_10_entry_toll_01: an entry booth between the two lanes of its road, a barrier across each. The southbound
    // one stays shut for a car until it is let in; the northbound one, the way out, opens by itself (evidence 7.15).
    TollStructure {
        at: [658.485, 360.647, 6.205],
        rot_zw: [0.0, 1.0],
        min: [-1.472, -3.105],
        max: [1.470, 3.105],
        paid_way: Some([0.0, -1.0]),
    },
    // prop_am_gantry_toll_led_01a: the readers of the I-404 toll gantry, one over each carriageway.
    TollStructure {
        at: [-1917.671, 243.514, 24.267],
        rot_zw: [-0.656, 0.754_761],
        min: [-8.047, -0.004],
        max: [8.047, 0.0],
        paid_way: None,
    },
    TollStructure {
        at: [-1919.458, 264.563, 24.267],
        rot_zw: [0.754_761, 0.656],
        min: [-8.047, -0.004],
        max: [8.047, 0.0],
        paid_way: None,
    },
];

impl TollStructure {
    /// Whether the link from `a` to `b` runs within `TOLL_LANE_M` of the structure in plan view, the way that pays.
    fn passed_by(&self, a: V3, b: V3) -> bool {
        let (s, c) = (2.0 * self.rot_zw[0].atan2(self.rot_zw[1])).sin_cos();
        let local = |q: V3| {
            let (dx, dy) = (q[0] - self.at[0], q[1] - self.at[1]);
            [dx * c + dy * s, dy * c - dx * s, 0.0]
        };
        let (a, b, lo, hi) = (local(a), local(b), self.min, self.max);
        if self.paid_way.is_some_and(|w| (b[0] - a[0]) * w[0] + (b[1] - a[1]) * w[1] <= 0.0) {
            return false;
        }
        let off = |q: V3| (lo[0] - q[0]).max(q[0] - hi[0]).max(0.0).hypot((lo[1] - q[1]).max(q[1] - hi[1]).max(0.0));
        let corners = [[lo[0], lo[1], 0.0], [hi[0], lo[1], 0.0], [hi[0], hi[1], 0.0], [lo[0], hi[1], 0.0]];
        enters(a, b, lo, hi)
            || off(a).min(off(b)) <= TOLL_LANE_M
            || corners.iter().any(|&k| segment_dist(a, b, k) <= TOLL_LANE_M)
    }
}

/// Whether the segment from `a` to `b` enters the box from `lo` to `hi` in plan view.
fn enters(a: V3, b: V3, lo: [f32; 2], hi: [f32; 2]) -> bool {
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for k in 0..2 {
        let d = b[k] - a[k];
        if d == 0.0 {
            if a[k] < lo[k] || a[k] > hi[k] {
                return false;
            }
        } else {
            let (u, v) = ((lo[k] - a[k]) / d, (hi[k] - a[k]) / d);
            (t0, t1) = (t0.max(u.min(v)), t1.min(u.max(v)));
        }
    }
    t0 <= t1
}

/// The road graph a route is read against.
pub trait Graph {
    /// The node at `addr` with its links; None when it is not loaded.
    fn node(&mut self, addr: u32) -> Option<Node>;
    /// The nodes within `r` of `at` in plan view, with their links.
    fn near(&mut self, at: V3, r: f32) -> Vec<Node>;
}

/// What the map shows of a route, by route point (`Route`'s fields of the same names).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RouteMap {
    pub given: Vec<GivenManeuver>,
    pub lanes: Vec<GivenLane>,
    pub zones: Vec<GivenZone>,
    pub crossings: Vec<Crossing>,
    /// The toll structures the route passes, each once, by where the map places them.
    pub tolls: Vec<Landmark>,
    /// Where the route crosses a railway at its level (`level_crossings`).
    pub rails: Vec<Landmark>,
    /// The route points around each roundabout's ring that the map names, the game listing its own turns there.
    pub rings: Vec<Ring>,
}

/// The route points from the first on a roundabout's entry node to the last before the road out of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ring {
    pub first: usize,
    pub last: usize,
}

impl RouteMap {
    /// The map as a `ROUTE` line ends: ` given=[point:maneuver ...] lanes=[point:lane ...] zones=[point:zone ...]
    /// cross=[segment:fraction:height ...] toll=[segment:x:y:z ...] rail=[segment:x:y:z ...] ring=[first:last ...]`.
    pub fn log(&self) -> String {
        let list = |v: Vec<String>| format!("[{}]", v.join(" "));
        let landmarks =
            |v: &[Landmark]| list(v.iter().map(|l| format!("{}:{}:{}:{}", l.seg, l.at[0], l.at[1], l.at[2])).collect());
        let given = self.given.iter().map(|g| format!("{}:{}", g.index, maneuver_word(g.maneuver))).collect();
        let lanes = self.lanes.iter().map(|l| format!("{}:{}", l.index, lane_word(l.lane))).collect();
        let zones = self.zones.iter().map(|z| format!("{}:{}", z.index, zone_word(z.zone))).collect();
        let cross = self.crossings.iter().map(|c| format!("{}:{}:{}", c.seg, c.t, c.z)).collect();
        let rings = self.rings.iter().map(|r| format!("{}:{}", r.first, r.last)).collect();
        format!(
            " given={} lanes={} zones={} cross={} toll={} rail={} ring={}",
            list(given),
            list(lanes),
            list(zones),
            list(cross),
            landmarks(&self.tolls),
            landmarks(&self.rails),
            list(rings)
        )
    }

    /// The map a `ROUTE` line logs; empty for a line written before the map was logged. A malformed entry is an
    /// error.
    pub fn parse_log(line: &str) -> Result<RouteMap, String> {
        fn entries<T>(line: &str, key: &str, parse: impl Fn(&[&str]) -> Option<T>) -> Result<Vec<T>, String> {
            let Some(start) = line.find(&format!(" {key}=[")) else { return Ok(Vec::new()) };
            let rest = &line[start + key.len() + 3..];
            let Some(end) = rest.find(']') else { return Err(format!("{key}=[...: no closing ]")) };
            rest[..end]
                .split_whitespace()
                .map(|w| parse(&w.split(':').collect::<Vec<_>>()).ok_or_else(|| format!("{key} entry {w:?}")))
                .collect()
        }
        let point = |s: &str| s.parse::<usize>().ok();
        let landmark = |e: &[&str]| match e {
            [seg, x, y, z] => {
                Some(Landmark { seg: point(seg)?, at: [x.parse().ok()?, y.parse().ok()?, z.parse().ok()?] })
            }
            _ => None,
        };
        Ok(RouteMap {
            given: entries(line, "given", |e| match e {
                [i, m] => Some(GivenManeuver { index: point(i)?, maneuver: maneuver_of(m)? }),
                _ => None,
            })?,
            lanes: entries(line, "lanes", |e| match e {
                [i, l] => Some(GivenLane { index: point(i)?, lane: lane_of(l)? }),
                _ => None,
            })?,
            zones: entries(line, "zones", |e| match e {
                [i, z] => Some(GivenZone { index: point(i)?, zone: zone_of(z)? }),
                _ => None,
            })?,
            crossings: entries(line, "cross", |e| match e {
                [seg, t, z] => Some(Crossing { seg: point(seg)?, t: t.parse().ok()?, z: z.parse().ok()? }),
                _ => None,
            })?,
            tolls: entries(line, "toll", landmark)?,
            rails: entries(line, "rail", landmark)?,
            rings: entries(line, "ring", |e| match e {
                [a, b] => Some(Ring { first: point(a)?, last: point(b)? }),
                _ => None,
            })?,
        })
    }

    /// The map of the route from point `first` on, counted from there; a ring the car is on starts at its point.
    pub fn from_point(&self, first: usize) -> RouteMap {
        let on = |i: usize| i.checked_sub(first);
        RouteMap {
            rings: self
                .rings
                .iter()
                .filter_map(|r| Some(Ring { first: r.first.saturating_sub(first), last: on(r.last)? }))
                .collect(),
            given: self.given.iter().filter_map(|g| Some(GivenManeuver { index: on(g.index)?, ..*g })).collect(),
            lanes: self.lanes.iter().filter_map(|l| Some(GivenLane { index: on(l.index)?, ..*l })).collect(),
            zones: self.zones.iter().filter_map(|z| Some(GivenZone { index: on(z.index)?, ..*z })).collect(),
            crossings: self.crossings.iter().filter_map(|c| Some(Crossing { seg: on(c.seg)?, ..*c })).collect(),
            tolls: self.tolls.iter().filter_map(|t| Some(Landmark { seg: on(t.seg)?, ..*t })).collect(),
            rails: self.rails.iter().filter_map(|r| Some(Landmark { seg: on(r.seg)?, ..*r })).collect(),
        }
    }
}

/// What the map shows of the route along `points`, each on the node of `nodes` it matched (`roads::match_route`).
pub fn read(points: &[V3], nodes: &[Option<Node>], g: &mut impl Graph) -> RouteMap {
    let cum = cumulative(points);
    let along = |c: &Crossing| cum[c.seg] + (cum[c.seg + 1] - cum[c.seg]) * c.t;
    let mut ramps: Vec<(Crossing, bool)> =
        crossings(points, g).into_iter().filter_map(|c| Some((c, ramp(points, &cum, &c)?))).collect();
    ramps.sort_by(|a, b| along(&a.0).total_cmp(&along(&b.0)));
    let mut map = RouteMap::default();
    // The guide reads crossings on the route from the car on, where the climb to the one the car nears may be
    // behind it: only those the whole route goes over or under are given, and of the roads one climb or dip passes,
    // the first, so the guide does not name the same one again from the car on the climb.
    for (i, &(c, over)) in ramps.iter().enumerate() {
        let same_climb = i > 0 && ramps[i - 1].1 == over && along(&c) - along(&ramps[i - 1].0) < RAMP_LOOK_M;
        if !same_climb {
            map.crossings.push(c);
        }
    }
    let runs = runs(nodes);
    map.rails = level_crossings(points, &runs, g);
    for run in runs {
        // A route that starts on a ring, the game having dropped the points behind the car, names no roundabout.
        if let Some((_, last)) = around(g, &run, 0) {
            map.rings.push(Ring { first: run[0].point, last: run[last + 1].point - 1 });
        }
        for w in run.windows(2) {
            for t in &TOLLS {
                if !map.tolls.iter().any(|l| l.at == t.at) && t.passed_by(w[0].node.pos, w[1].node.pos) {
                    map.tolls.push(Landmark { seg: w[0].point, at: t.at });
                }
            }
        }
        for k in 1..run.len().saturating_sub(1) {
            if let Some((maneuver, lane, out)) = given(g, &run, k) {
                let index = run[k].point;
                map.given.push(GivenManeuver { index, maneuver });
                map.lanes.extend(lane.map(|lane| GivenLane { index, lane }));
                map.rings.extend(out.map(|out| Ring { first: index, last: run[out].point - 1 }));
            }
            if narrows(&run, k) {
                map.zones.push(GivenZone { index: run[k].point, zone: Zone::Narrows });
            }
        }
        map.zones.extend(floods(points, &run, &ramps));
    }
    map.zones.sort_by_key(|z| z.index);
    map
}

/// Where the route along `runs` crosses a railway at its level. The game flags a node at each end of a link that
/// crosses a track (`NODE_RAIL_CROSSING`), up to 42 m from the track where the node is a junction: along the route
/// either side of each flagged node, the first place it crosses a track link at its height, or the flagged node
/// itself where no track node lies within `RAIL_FLAG_REACH_M` of it (a railway the road graph does not draw). A
/// route through a flagged
/// junction that crosses no track there gets none. A flagged junction whose corner the GPS cuts too far from it for
/// a point to match it lies between two runs, each end linked to it.
fn level_crossings(points: &[V3], runs: &[Vec<Step>], g: &mut impl Graph) -> Vec<Landmark> {
    let flagged = |n: &Node| n.flags & p::NODE_RAIL_CROSSING != 0;
    let mut ranges: Vec<(usize, usize, usize, V3)> = Vec::new();
    for run in runs {
        for (k, s) in run.iter().enumerate().filter(|(_, s)| flagged(&s.node)) {
            let (from, to) = (run[k.saturating_sub(1)].point, run.get(k + 1).map_or(s.point, |n| n.point));
            ranges.push((from, to, s.point, s.node.pos));
        }
    }
    for w in runs.windows(2) {
        let (a, b) = (&w[0][w[0].len() - 1], &w[1][0]);
        if let Some(j) = ways(g, &a.node).into_iter().find(|j| flagged(j) && way(j, b.node.addr).is_some()) {
            ranges.push((a.point, b.point, a.point, j.pos));
        }
    }
    ranges.sort_by_key(|r| r.0);
    // Point ranges around flagged nodes, joined where they overlap, with the first flagged node of each.
    let mut around: Vec<(usize, usize, usize, V3)> = Vec::new();
    for r in ranges {
        match around.last_mut() {
            Some(last) if r.0 <= last.1 => last.1 = last.1.max(r.1),
            _ => around.push(r),
        }
    }
    let mut out = Vec::new();
    for (from, to, point, node) in around {
        let mut first: Option<(usize, f32, V3)> = None;
        for (seg, w) in points[from..=to].windows(2).enumerate().map(|(i, w)| (from + i, w)) {
            let (a, b) = (w[0], w[1]);
            let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, 0.0];
            for n in g.near(mid, dist2d(a, b) / 2.0 + LINK_REACH_M).into_iter().filter(|n| n.class == p::RAIL_CLASS) {
                for l in &n.links {
                    let Some(m) = g.node(l.to).filter(|m| m.class == p::RAIL_CLASS) else { continue };
                    let Some((t, u)) = intersect(a, b, n.pos, m.pos) else { continue };
                    let z = n.pos[2] + (m.pos[2] - n.pos[2]) * u;
                    if (z - (a[2] + (b[2] - a[2]) * t)).abs() < GRADE_SEPARATION_M
                        && first.is_none_or(|f| (seg, t) < (f.0, f.1))
                    {
                        first = Some((seg, t, [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, z]));
                    }
                }
            }
            if first.is_some() {
                break;
            }
        }
        match first {
            Some((seg, _, at)) => out.push(Landmark { seg, at }),
            None if point + 1 < points.len()
                && !g.near(node, RAIL_FLAG_REACH_M).iter().any(|n| n.class == p::RAIL_CLASS) =>
            {
                out.push(Landmark { seg: point, at: node })
            }
            None => {}
        }
    }
    out
}

/// A node the route passes, from the first route point on it.
struct Step {
    point: usize,
    node: Node,
}

/// The nodes the route passes, in runs each linked to the one before; an unmatched point, or a node the one before
/// has no way to, ends a run.
fn runs(nodes: &[Option<Node>]) -> Vec<Vec<Step>> {
    let mut out: Vec<Vec<Step>> = vec![Vec::new()];
    for (point, n) in nodes.iter().enumerate() {
        let run = out.last_mut().unwrap();
        match (n, run.last()) {
            (None, _) => out.push(Vec::new()),
            (Some(n), Some(last)) if last.node.addr == n.addr => {}
            (Some(n), Some(last)) if way(&last.node, n.addr).is_none() => {
                out.push(vec![Step { point, node: n.clone() }]);
            }
            (Some(n), _) => run.push(Step { point, node: n.clone() }),
        }
    }
    out.retain(|r| !r.is_empty());
    out
}

/// The link a car drives from `n` to node `to`.
fn way(n: &Node, to: u32) -> Option<&Link> {
    n.links.iter().find(|l| l.to == to && l.lanes_forward > 0 && l.flags & p::LINK_BLOCKED == 0)
}

/// The car nodes a car can drive to from `n`.
fn ways(g: &mut impl Graph, n: &Node) -> Vec<Node> {
    let to: Vec<u32> = n.links.iter().filter(|l| way(n, l.to).is_some()).map(|l| l.to).collect();
    to.into_iter().filter_map(|a| g.node(a)).filter(car_node).collect()
}

fn junction(n: &Node) -> bool {
    n.link_count >= p::JUNCTION_MIN_LINKS
}

fn lanes(from: &Node, to: &Node) -> u8 {
    way(from, to.addr).map_or(0, |l| l.lanes_forward)
}

/// A link only the way from `a` to `b`.
fn one_way(a: &Node, b: &Node) -> bool {
    way(a, b.addr).is_some() && way(b, a.addr).is_none()
}

fn plan(a: V3, b: V3) -> [f32; 2] {
    [b[0] - a[0], b[1] - a[1]]
}

/// Signed angle from `a` to `b` in degrees, positive to the left.
fn turn_deg(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]).to_degrees()
}

/// The road from `from` through `first` while it has one way on, up to and including its next junction, until it is
/// `max_m` long.
fn follow(g: &mut impl Graph, from: &Node, first: Node, max_m: f32) -> Vec<Node> {
    let mut len = dist2d(from.pos, first.pos);
    let mut road = vec![first];
    loop {
        let last = &road[road.len() - 1];
        if junction(last) || len >= max_m {
            return road;
        }
        let back = road.len().checked_sub(2).map_or(from.addr, |i| road[i].addr);
        let mut on: Vec<Node> = ways(g, last).into_iter().filter(|n| n.addr != back).collect();
        if on.len() != 1 {
            return road;
        }
        let next = on.pop().unwrap();
        len += dist2d(last.pos, next.pos);
        road.push(next);
    }
}

/// The direction of `road` (from `from`) over its first `DIRECTION_SPAN_M`.
fn heading(from: V3, road: &[Node]) -> [f32; 2] {
    let end = road.iter().find(|n| dist2d(from, n.pos) >= DIRECTION_SPAN_M).or(road.last());
    plan(from, end.map_or(from, |n| n.pos))
}

/// The direction the route comes into the node of step `k`.
fn approach(run: &[Step], k: usize) -> [f32; 2] {
    let at = run[k].node.pos;
    let from = run[..k].iter().rev().find(|s| dist2d(s.node.pos, at) >= DIRECTION_SPAN_M).unwrap_or(&run[0]);
    plan(from.node.pos, at)
}

fn side(d: f32) -> Side {
    if d > 0.0 { Side::Left } else { Side::Right }
}

fn freeway_name(n: &Node) -> Option<&'static str> {
    if n.class != p::FREEWAY_CLASS {
        return None;
    }
    // Class-0 routes joined to common.rpf location keys and English GXT labels by `gta6-recon streets`.
    Some(match n.street {
        0x0b6f_297b => "US-10",
        0x2eee_1bcf => "SR-25",
        0x5ead_f836 => "I-97",
        0x7371_924e => "US-9",
        0x7558_1b26 => "I-297",
        0x7ab9_3050 => "Mariner's Hwy",
        0xab32_e576 => "Admiral Cswy",
        0xb07d_fa29 => "US-628",
        0xc10d_c0e0 => "I-404",
        0xc6bb_bb8c => "US-35",
        0xef83_8d1f => "SR-45",
        _ => return None,
    })
}

/// The maneuver the map names where the route leaves the junction of step `k`, the exit it names with it, and for a
/// roundabout the step of the road out of its ring.
fn given(g: &mut impl Graph, run: &[Step], k: usize) -> Option<(Maneuver, Option<Lane>, Option<usize>)> {
    let (p, j, q) = (&run[k - 1].node, &run[k].node, &run[k + 1].node);
    if !junction(j) {
        return None;
    }
    if let Some((maneuver, lane, out)) = roundabout(g, run, k) {
        return Some((maneuver, lane, Some(out)));
    }
    let named = |maneuver| Some((maneuver, None, None));
    let into = approach(run, k);
    let out: Vec<(Node, Vec<Node>)> = ways(g, j)
        .into_iter()
        .filter(|n| n.addr != p.addr)
        .map(|n| {
            let road = follow(g, j, n.clone(), FORK_LOOK_M.max(REJOIN_MAX_M));
            (n, road)
        })
        .collect();
    let [(a, road_a), (b, road_b)] = &out[..] else { return None };
    let ((_, mine), (other, theirs)) =
        if a.addr == q.addr { ((a, road_a), (b, road_b)) } else { ((b, road_b), (a, road_a)) };
    let (mine_dir, their_dir) = (heading(j.pos, mine), heading(j.pos, theirs));
    if [mine_dir, their_dir].iter().any(|&d| turn_deg(into, d).abs() >= FORK_MAX_DEG) {
        return None;
    }
    let to_side = side(turn_deg(their_dir, mine_dir));
    if let Some(name) = freeway_name(j)
        && freeway_name(p) == Some(name)
        && freeway_name(other) == Some(name)
        && lanes(j, other) >= CARRIAGEWAY_MIN_LANES
        && one_way(j, q)
        && lanes(j, q) < lanes(j, other)
        && run[k + 1..]
            .iter()
            .take_while(|s| s.node.class == p::FREEWAY_CLASS && (s.node.street == 0 || freeway_name(&s.node).is_some()))
            .any(|s| freeway_name(&s.node).is_some_and(|next| next != name))
    {
        return named(Maneuver::HighwayChange(to_side));
    }
    match (structure(g, j, mine), structure(g, j, theirs)) {
        (Some(s), _) => return named(Maneuver::Fork(s, Fork::Into(to_side))),
        (None, Some(s)) => return named(Maneuver::Fork(s, Fork::Beside(to_side))),
        (None, None) => {}
    }
    if rejoins(run, k, theirs) { named(Maneuver::JoinAfterBranch) } else { None }
}

/// The tunnel, overpass or underpass that `road` out of a fork at `j` reaches within `FORK_LOOK_M`, before its next
/// junction: the first of its nodes in a tunnel, or the first road it crosses having climbed over or dipped under it.
fn structure(g: &mut impl Graph, j: &Node, road: &[Node]) -> Option<Structure> {
    let mut len = 0.0;
    let mut line = vec![j.pos];
    for n in road {
        len += dist2d(line[line.len() - 1], n.pos);
        if len > FORK_LOOK_M {
            break;
        }
        if n.flags & p::NODE_TUNNEL != 0 && j.flags & p::NODE_TUNNEL == 0 {
            return Some(Structure::Tunnel);
        }
        line.push(n.pos);
    }
    crossings(&line, g).into_iter().find_map(|c| {
        let (a, b) = (line[c.seg], line[c.seg + 1]);
        let z = a[2] + (b[2] - a[2]) * c.t;
        if c.z < z && z - j.pos[2] >= RAMP_RISE_M {
            Some(Structure::Overpass)
        } else if c.z > z && j.pos[2] - z >= RAMP_RISE_M {
            Some(Structure::Underpass)
        } else {
            None
        }
    })
}

/// The road splits in two at step `k` and the other half, `theirs`, comes back to the route within `REJOIN_MAX_M`:
/// at the next junction of both, where no third road meets them, as none meets the road where it splits.
fn rejoins(run: &[Step], k: usize, theirs: &[Node]) -> bool {
    let (Some(end), j) = (theirs.last(), &run[k].node) else { return false };
    let plain = |n: &Node| n.link_count == p::JUNCTION_MIN_LINKS;
    let mut len = 0.0;
    for w in run[k..].windows(2) {
        len += dist2d(w[0].node.pos, w[1].node.pos);
        if len > REJOIN_MAX_M {
            return false;
        }
        if junction(&w[1].node) {
            return w[1].node.addr == end.addr && end.addr != j.addr && plain(j) && plain(end);
        }
    }
    false
}

/// A roundabout the route enters at step `k`: the hour of the road it leaves by, the exit that is when it is the
/// first or second, and the step on that road.
fn roundabout(g: &mut impl Graph, run: &[Step], k: usize) -> Option<(Maneuver, Option<Lane>, usize)> {
    let (ring, last) = around(g, run, k)?;
    let on: HashSet<u32> = ring.iter().map(|n| n.addr).collect();
    if on.contains(&run[k - 1].node.addr) {
        return None;
    }
    let (exit, after) = (&run[last].node, run[last + 1].node.clone());
    let leaving = heading(exit.pos, &follow(g, exit, after, DIRECTION_SPAN_M));
    let clock = Clock::from_turn_deg(turn_deg(approach(run, k), leaving));
    let at = ring.iter().position(|n| n.addr == exit.addr)?;
    let mut exits = 0;
    for n in &ring[1..=at] {
        exits += usize::from(ways(g, n).iter().any(|w| !on.contains(&w.addr)));
    }
    let lane = u8::try_from(exits).ok().filter(|e| (1..=2).contains(e)).map(Lane::Exit);
    Some((Maneuver::Roundabout(clock), lane, last + 1))
}

/// The roundabout's ring the route goes round from step `k` (from its node on), and the last step on it, when the
/// route leaves it.
fn around(g: &mut impl Graph, run: &[Step], k: usize) -> Option<(Vec<Node>, usize)> {
    let (j, q) = (&run[k].node, &run.get(k + 1)?.node);
    if !circles(j) || !circles(q) || !one_way(j, q) {
        return None;
    }
    let ring = ring(g, j, q)?;
    let last = k + run[k..].iter().take_while(|s| ring.iter().any(|n| n.addr == s.node.addr)).count() - 1;
    run.get(last + 1)?;
    Some((ring, last))
}

/// The shortest ring of one-way links between roundabout nodes from `j` through `q` back to `j`, from `j` on, when
/// `RING_MIN_JUNCTIONS` roads meet it.
fn ring(g: &mut impl Graph, j: &Node, q: &Node) -> Option<Vec<Node>> {
    let mut seen: HashMap<u32, (f32, u32, Node)> = HashMap::from([(q.addr, (dist2d(j.pos, q.pos), j.addr, q.clone()))]);
    let mut heap = BinaryHeap::from([Reverse((dist2d(j.pos, q.pos).to_bits(), q.addr))]);
    while let Some(Reverse((len, addr))) = heap.pop() {
        let len = f32::from_bits(len);
        if addr == j.addr {
            break;
        }
        if len > seen[&addr].0 {
            continue;
        }
        let n = seen[&addr].2.clone();
        for w in ways(g, &n).into_iter().filter(|w| circles(w) && one_way(&n, w)) {
            let to = len + dist2d(n.pos, w.pos);
            if to <= RING_MAX_M && seen.get(&w.addr).is_none_or(|s| to < s.0) {
                heap.push(Reverse((to.to_bits(), w.addr)));
                seen.insert(w.addr, (to, n.addr, w));
            }
        }
    }
    let mut ring = vec![seen.get(&j.addr)?.2.clone()];
    while ring[ring.len() - 1].addr != q.addr {
        let before = seen[&ring[ring.len() - 1].addr].1;
        ring.push(seen[&before].2.clone());
    }
    ring.reverse();
    ring.rotate_right(1);
    (ring.iter().filter(|r| junction(r)).count() >= RING_MIN_JUNCTIONS).then_some(ring)
}

/// A node of a roundabout's ring, which the game flags, whatever the ring's shape.
fn circles(n: &Node) -> bool {
    n.flags & p::NODE_ROUNDABOUT != 0
}

/// Step `k`, a node where no road meets the route, starts fewer lanes than lead to it.
fn narrows(run: &[Step], k: usize) -> bool {
    let (p, j, q) = (&run[k - 1].node, &run[k].node, &run[k + 1].node);
    let (into, out) = (lanes(p, j), lanes(j, q));
    !junction(j) && out > 0 && out < into
}

/// The height of the route `along` metres from its first point; `cum` is its `cumulative` length.
fn z_at(points: &[V3], cum: &[f32], along: f32) -> Option<f32> {
    let i = cum.partition_point(|&c| c <= along);
    (along >= 0.0 && i < cum.len()).then(|| {
        let (a, b) = (points[i - 1], points[i]);
        a[2] + (b[2] - a[2]) * (along - cum[i - 1]) / (cum[i] - cum[i - 1])
    })
}

/// Whether the route goes over (true) or under (false) the road it crosses at `c`, as the guide judges a crossing,
/// here on the whole route: it climbs to the crossing and comes down after, or dips under it and climbs back.
fn ramp(points: &[V3], cum: &[f32], c: &Crossing) -> Option<bool> {
    let (a, b) = (points[c.seg], points[c.seg + 1]);
    let z = a[2] + (b[2] - a[2]) * c.t;
    let along = cum[c.seg] + (cum[c.seg + 1] - cum[c.seg]) * c.t;
    let after = z_at(points, cum, along + RAMP_LOOK_M)?;
    let sides: Vec<f32> = [Some(after), z_at(points, cum, along - RAMP_LOOK_M)].into_iter().flatten().collect();
    if c.z < z && sides.iter().all(|&s| z - s >= RAMP_RISE_M) {
        Some(true)
    } else if c.z > z && sides.iter().all(|&s| s - z >= RAMP_RISE_M) {
        Some(false)
    } else {
        None
    }
}

/// The first point of each stretch of the run below the sea that runs through a tunnel or an underpass.
/// `ramps` are the roads the route crosses with whether it goes over them (`ramp`).
fn floods(points: &[V3], run: &[Step], ramps: &[(Crossing, bool)]) -> Vec<GivenZone> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < run.len() {
        let below = run[k..].iter().take_while(|s| s.node.pos[2] < p::SEA_LEVEL_Z).count();
        if below == 0 {
            k += 1;
            continue;
        }
        let stretch = run[k].point..run.get(k + below).map_or(points.len(), |s| s.point);
        let tunnel = run[k..k + below].iter().any(|s| s.node.flags & p::NODE_TUNNEL != 0);
        if tunnel || ramps.iter().any(|(c, over)| stretch.contains(&c.seg) && !over) {
            out.push(GivenZone { index: run[k].point, zone: Zone::FloodsInRain });
        }
        k += below;
    }
    out
}

/// The car roads crossing the line through `line` in plan view at least `GRADE_SEPARATION_M` above or below it.
fn crossings(line: &[V3], g: &mut impl Graph) -> Vec<Crossing> {
    let mut out = Vec::new();
    for (seg, w) in line.windows(2).enumerate() {
        let (a, b) = (w[0], w[1]);
        let len = dist2d(a, b);
        if len == 0.0 {
            continue;
        }
        let (low, high) = (a[2].min(b[2]), a[2].max(b[2]));
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, (a[2] + b[2]) / 2.0];
        let mut seen = HashSet::new();
        for n in g.near(mid, len / 2.0 + LINK_REACH_M) {
            // A crossing road separated from the line has an end at least as far above or below it.
            if !car_node(&n) || (n.pos[2] > high - GRADE_SEPARATION_M && n.pos[2] < low + GRADE_SEPARATION_M) {
                continue;
            }
            for l in &n.links {
                if !seen.insert((n.addr.min(l.to), n.addr.max(l.to))) {
                    continue;
                }
                let Some(m) = g.node(l.to).filter(car_node) else { continue };
                let Some((t, u)) = intersect(a, b, n.pos, m.pos) else { continue };
                let z = n.pos[2] + (m.pos[2] - n.pos[2]) * u;
                if (z - (a[2] + (b[2] - a[2]) * t)).abs() >= GRADE_SEPARATION_M {
                    out.push(Crossing { seg, t, z });
                }
            }
        }
    }
    out
}

/// Where segments `a`-`b` and `c`-`d` cross in plan view, as fractions along each; `a`-`b` without its end, so a
/// road crossing at a point between two segments crosses one.
fn intersect(a: V3, b: V3, c: V3, d: V3) -> Option<(f32, f32)> {
    let (r, s, ac) = (plan(a, b), plan(c, d), plan(a, c));
    let den = r[0] * s[1] - r[1] * s[0];
    if den == 0.0 {
        return None;
    }
    let t = (ac[0] * s[1] - ac[1] * s[0]) / den;
    let u = (ac[0] * r[1] - ac[1] * r[0]) / den;
    ((0.0..1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some((t, u))
}

fn side_word(s: Side) -> &'static str {
    if s == Side::Left { "l" } else { "r" }
}

fn side_of(w: &str) -> Option<Side> {
    match w {
        "l" => Some(Side::Left),
        "r" => Some(Side::Right),
        _ => None,
    }
}

const STRUCTURES: [(Structure, &str); 3] =
    [(Structure::Tunnel, "tunnel"), (Structure::Overpass, "overpass"), (Structure::Underpass, "underpass")];
const ZONES: [(Zone, &str); 3] =
    [(Zone::Narrows, "narrows"), (Zone::ClimbingLane, "climbing"), (Zone::FloodsInRain, "floods")];

fn maneuver_word(m: Maneuver) -> String {
    match m {
        Maneuver::Fork(s, fork) => {
            let (way, to) = match fork {
                Fork::Into(to) => ("into", to),
                Fork::Beside(to) => ("beside", to),
            };
            let structure = STRUCTURES.iter().find(|w| w.0 == s).unwrap().1;
            format!("fork-{structure}-{way}-{}", side_word(to))
        }
        Maneuver::HighwayChange(s) => format!("change-{}", side_word(s)),
        Maneuver::Rotary(c) => format!("rotary-{}", c.hour()),
        Maneuver::Roundabout(c) => format!("roundabout-{}", c.hour()),
        Maneuver::Direction(c) => format!("direction-{}", c.hour()),
        Maneuver::Straight(s) => format!("straight-{}", side_word(s)),
        Maneuver::JoinAfterBranch => "join".to_owned(),
        Maneuver::UnprotectedLeft => "unprotected".to_owned(),
    }
}

fn maneuver_of(w: &str) -> Option<Maneuver> {
    let clock = |h: &str| Clock::new(h.parse().ok()?);
    Some(match w.split('-').collect::<Vec<_>>()[..] {
        ["fork", structure, way, to] => {
            let s = STRUCTURES.iter().find(|w| w.1 == structure)?.0;
            let to = side_of(to)?;
            Maneuver::Fork(
                s,
                match way {
                    "into" => Fork::Into(to),
                    "beside" => Fork::Beside(to),
                    _ => return None,
                },
            )
        }
        ["change", to] => Maneuver::HighwayChange(side_of(to)?),
        ["rotary", h] => Maneuver::Rotary(clock(h)?),
        ["roundabout", h] => Maneuver::Roundabout(clock(h)?),
        ["direction", h] => Maneuver::Direction(clock(h)?),
        ["straight", to] => Maneuver::Straight(side_of(to)?),
        ["join"] => Maneuver::JoinAfterBranch,
        ["unprotected"] => Maneuver::UnprotectedLeft,
        _ => return None,
    })
}

fn lane_word(l: Lane) -> String {
    match l {
        Lane::Number(n) => format!("lane-{n}"),
        Lane::Exit(n) => format!("exit-{n}"),
        Lane::Road(s, n) => format!("road-{}-{n}", side_word(s)),
    }
}

fn lane_of(w: &str) -> Option<Lane> {
    Some(match w.split('-').collect::<Vec<_>>()[..] {
        ["lane", n] => Lane::Number(n.parse().ok()?),
        ["exit", n] => Lane::Exit(n.parse().ok()?),
        ["road", s, n] => Lane::Road(side_of(s)?, n.parse().ok()?),
        _ => return None,
    })
}

fn zone_word(z: Zone) -> &'static str {
    ZONES.iter().find(|w| w.0 == z).unwrap().1
}

fn zone_of(w: &str) -> Option<Zone> {
    ZONES.iter().find(|z| z.1 == w).map(|z| z.0)
}

/// Rows of `nodes.tsv` (`gta6-recon nodes-dump`, the game's `nodes*.bin`) as a road graph: address, x, y, z, flags,
/// class, street, link count, lanes, speed limit, then each link as `to/lanes back/lanes forward/flags`, in hex but
/// for the numbers.
pub struct Table {
    nodes: HashMap<u32, Node>,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

/// `Table`'s cells for `near`.
const CELL_M: f32 = 64.0;

impl Table {
    pub fn parse(text: &str) -> Result<Table, String> {
        let hex = |s: &str| u32::from_str_radix(s, 16).map_err(|e| format!("{s}: {e}"));
        let num = |s: &str| s.parse::<f32>().map_err(|e| format!("{s}: {e}"));
        let row = |line: &str| -> Result<Node, String> {
            let c: Vec<&str> = line.split('\t').collect();
            let [addr, x, y, z, flags, class, street, count, _, speed, out] = c[..] else {
                return Err(format!("{line:?}: not 11 columns"));
            };
            let links = out
                .split_whitespace()
                .map(|l| match l.split('/').collect::<Vec<_>>()[..] {
                    [to, _, forward, flags] => Ok(Link {
                        to: hex(to)?,
                        flags: hex(flags)?,
                        lanes_forward: forward.parse().map_err(|e| format!("{l}: {e}"))?,
                    }),
                    _ => Err(format!("{l:?}: not to/back/forward/flags")),
                })
                .collect::<Result<_, _>>()?;
            Ok(Node {
                addr: hex(addr)?,
                pos: [num(x)?, num(y)?, num(z)?],
                flags: u64::from_str_radix(flags, 16).map_err(|e| format!("{flags}: {e}"))?,
                class: class.parse().map_err(|e| format!("{class}: {e}"))?,
                street: hex(street)?,
                link_count: count.parse().map_err(|e| format!("{count}: {e}"))?,
                speed_limit: num(speed)?,
                links,
                ..Node::default()
            })
        };
        let mut table = Table { nodes: HashMap::new(), cells: HashMap::new() };
        for line in text.lines().skip(1).filter(|l| !l.is_empty()) {
            let n = row(line)?;
            table.cells.entry(Table::cell(n.pos)).or_default().push(n.addr);
            table.nodes.insert(n.addr, n);
        }
        Ok(table)
    }

    fn cell(at: V3) -> (i32, i32) {
        ((at[0] / CELL_M).floor() as i32, (at[1] / CELL_M).floor() as i32)
    }

    pub fn get(&self, addr: u32) -> Option<&Node> {
        self.nodes.get(&addr)
    }

    pub fn nodes(&self) -> impl Iterator<Item = &Node> {
        self.nodes.values()
    }
}

impl Graph for Table {
    fn node(&mut self, addr: u32) -> Option<Node> {
        self.nodes.get(&addr).cloned()
    }

    fn near(&mut self, at: V3, r: f32) -> Vec<Node> {
        let ((x0, y0), (x1, y1)) = (Table::cell([at[0] - r, at[1] - r, 0.0]), Table::cell([at[0] + r, at[1] + r, 0.0]));
        let mut out: Vec<Node> = (x0..=x1)
            .flat_map(|x| (y0..=y1).map(move |y| (x, y)))
            .filter_map(|c| self.cells.get(&c))
            .flatten()
            .map(|a| &self.nodes[a])
            .filter(|n| dist2d(n.pos, at) <= r)
            .cloned()
            .collect();
        out.sort_by_key(|n| n.addr);
        out
    }
}
