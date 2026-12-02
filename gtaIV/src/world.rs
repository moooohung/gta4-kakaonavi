//! Game memory PqpNavi reads besides the GPS slots, located by static analysis of GTAIV.exe 1.2.0.59
//! (image base 0x400000):
//! - Vehicle pool pointer at 0x12E22A4; GetAt(handle) at 0x499D20 checks the handle's low byte against the
//!   slot's generation byte, then returns `base + (handle >> 8) * size`.
//! - CVehicle+0xF16 bit 0x02 is "has been owned by player": SET_HAS_BEEN_OWNED_BY_PLAYER (handler 0xBCE2A0)
//!   writes it, a car generator copies its own owned bit into it when it spawns a car (0xB74E33), and so do
//!   script car creation (0xD8DD60) and the player's use of a car (0xB72423, 0xAF9E6E). It marks a car the
//!   player has had, not one the player owns.
//! - Car generators: 1100 entries of 0x2C bytes at 0x1670D00 (loop bound 0x167CA10 at 0xB75E50); position
//!   floats at +0x00, the handle of the car it spawned at +0x1E, flags at +0x29: 0x10 in use, 0x04 owned
//!   (SET_HAS_BEEN_OWNED_FOR_CAR_GENERATOR, 0xBCE2D0).
//! - Path nodes: 64 areas; node array pointers at 0x1178284, link array pointers at 0x1178384, node counts at
//!   0x1178584 (the closest-node search at 0x8EA958). A node is 0x20 bytes: street name key at +0x0C (`STREET`),
//!   link index (i16) at +0x12, position
//!   (i16 x/8, y/8, z/64) at +0x14, flags at +0x1C..+0x1F; +0x1E low nibble is its link count. The route builder
//!   (0x8EB874) marks a point 0x80 when +0x1F bits 0 and 1 are both set, which only boat nodes carry. A link is
//!   8 bytes: area (u16), node (u16), then its length in metres (u8) and the byte `LANES_SIGNAL` decodes.
//! - From a dump of all loaded nodes (examples/nodescan.rs): +0x1D bit 7 is set only on road nodes around the
//!   two river crossings at negative height (the tunnel), and +0x1E bits 4-5 are a 2-bit class whose values 2
//!   and 3 sit on long, junction-free, elevated links (expressways).
//! - From a dump of the link bytes of 28360 nodes in 35 areas: link +5 bits 0-2 and 3-5 are two lane counts the
//!   reverse link holds swapped (in all 44904 road links), and along GPS routes bits 0-2 are the ones that are
//!   never 0, so they count the lanes towards the linked node. Bits 6-7 (1 or 2 on 1690 links) are a traffic
//!   light group; 1508 of those links lead towards the nearer junction, ending a few metres before it.

use crate::mem;
use pqpnavi_core::guide::{CONTEXT_MERGE_M, JunctionGeometry, Junctions, Route, junction_groups};
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

const IMAGE_BASE: usize = 0x400000;
const VEHICLE_POOL: usize = 0x12E22A4;
const OWNED_FLAGS: usize = 0xF16;
const OWNED_BIT: u8 = 0x02;
const GENERATORS: usize = 0x1670D00;
const GENERATOR_SIZE: usize = 0x2C;
const GENERATOR_COUNT: usize = 1100;
const NODE_AREAS: usize = 0x1178284;
const LINK_AREAS: usize = 0x1178384;
const NODE_COUNTS: usize = 0x1178584;
const AREAS: usize = 64;
/// The link byte with the lanes towards the linked node (bits 0-2) and the traffic-light group (bits 6-7).
const LANES_SIGNAL: usize = 1;
/// The node's u32 street name key (a GXT key), the same name paths.ipl gives the node.
const STREET: usize = 0x0C;
/// The lanes towards the linked node, 0 on a one-way link driven the other way.
const LANES_TOWARDS: u8 = 0x07;
/// Nodes a search between two route points settles at most. Along 320 logged GPS gaps the shortest path
/// settled at most 597.
const PATH_MAX_NODES: usize = 2_048;
/// A road leaving a crossing is walked this far, or to the next node without two links, for its direction: the
/// guide's span along the route.
const BRANCH_M: f32 = 15.0;
/// Junction nodes this close along the route's path are one crossing, as in the guide (logged GPS routes put a
/// crossing's nodes 7 to 12 m apart).
const CROSSING_M: f32 = 20.0;

static BASE: AtomicUsize = AtomicUsize::new(0);

pub fn init(base: usize) {
    BASE.store(base, Ordering::Relaxed);
}

fn va(addr: usize) -> usize {
    BASE.load(Ordering::Relaxed) + addr - IMAGE_BASE
}

fn read_u8(addr: usize) -> u8 {
    unsafe { (addr as *const u8).read() }
}

fn read_i16(addr: usize) -> i16 {
    unsafe { (addr as *const i16).read_unaligned() }
}

fn vehicle(handle: u32) -> Option<usize> {
    let pool = mem::read_u32(va(VEHICLE_POOL)) as usize;
    if pool == 0 {
        return None;
    }
    let index = (handle as i32 >> 8) as usize;
    let generations = mem::read_u32(pool + 4) as usize;
    if read_u8(generations + index) != handle as u8 {
        return None;
    }
    Some(mem::read_u32(pool) as usize + index * mem::read_u32(pool + 0xC) as usize)
}

/// The vehicle's "has been owned by player" flag; None for a stale handle.
pub fn owned_by_player(handle: u32) -> Option<bool> {
    vehicle(handle).map(|v| read_u8(v + OWNED_FLAGS) & OWNED_BIT != 0)
}

/// The cars owned car generators (the saved safehouse cars) hold right now. A generator keeps the handle of the
/// car it spawned (u16 at +0x1E, written from the pool's GetIndex 0x4B7020 at 0xB752EE; 0xFFFF for none) until
/// its process (0xB75C70) sees the car gone or under the player's control (status, CEntity+0x28 bits 10-14,
/// 0), so a car is listed from its spawn until the player gets in.
pub fn owned_generator_cars() -> Vec<u32> {
    (0..GENERATOR_COUNT)
        .filter_map(|index| {
            let at = va(GENERATORS) + index * GENERATOR_SIZE;
            let flags = read_u8(at + GENERATOR_FLAGS);
            let car = read_i16(at + GENERATOR_CAR) as u16;
            (flags & GENERATOR_IN_USE != 0 && flags & GENERATOR_OWNED != 0 && car != 0xFFFF).then_some(car as u32)
        })
        .collect()
}

pub const GENERATOR_OWNED: u8 = 0x04;
const GENERATOR_IN_USE: u8 = 0x10;
const GENERATOR_FLAGS: usize = 0x29;
const GENERATOR_CAR: usize = 0x1E;

pub struct Generator {
    pub index: usize,
    pub pos: [f32; 3],
    pub flags: u8,
    pub raw: [u8; GENERATOR_SIZE],
}

/// Car generators in use.
pub fn generators() -> Vec<Generator> {
    (0..GENERATOR_COUNT)
        .filter_map(|index| {
            let at = va(GENERATORS) + index * GENERATOR_SIZE;
            let flags = read_u8(at + GENERATOR_FLAGS);
            if flags & GENERATOR_IN_USE == 0 {
                return None;
            }
            let mut raw = [0u8; GENERATOR_SIZE];
            raw.iter_mut().enumerate().for_each(|(i, b)| *b = read_u8(at + i));
            let f = |o: usize| f32::from_bits(mem::read_u32(at + o));
            Some(Generator { index, pos: [f(0), f(4), f(8)], flags, raw })
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct Node {
    pub area: u16,
    pub id: u16,
    pub pos: [f32; 3],
    pub flags: [u8; 4],
    /// The text key of its street's name.
    pub street: u32,
    pub links: Vec<Link>,
}

#[derive(Clone, Copy, Debug)]
pub struct Link {
    /// The linked node as (area, id).
    pub to: (u16, u16),
    /// Link bytes +4..+7.
    pub data: [u8; 4],
}

impl Node {
    /// Boat nodes carry +0x1F bit 1 (with bit 0 they are what the route builder marks 0x80).
    pub fn road(&self) -> bool {
        road(self.flags)
    }
}

fn road(flags: [u8; 4]) -> bool {
    flags[0] & 0xF0 == 0 && flags[3] & BOAT == 0
}

/// +0x1F bit 1, which only boat nodes carry.
const BOAT: u8 = 0x02;

type PosKey = (i32, i32, i32);

fn key(p: [f32; 3]) -> PosKey {
    ((p[0] * 8.0).round() as i32, (p[1] * 8.0).round() as i32, (p[2] * 64.0).round() as i32)
}

fn position(k: PosKey) -> [f32; 3] {
    [k.0 as f32 / 8.0, k.1 as f32 / 8.0, k.2 as f32 / 64.0]
}

/// Plan-view distance in metres.
fn plan_m(a: PosKey, b: PosKey) -> f32 {
    ((a.0 - b.0) as f32).hypot((a.1 - b.1) as f32) / 8.0
}

/// Where the segments `a`-`b` and `c`-`d` cross in plan view: the fraction along each.
pub fn plan_cross(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> Option<(f32, f32)> {
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let den = r[0] * s[1] - r[1] * s[0];
    if den.abs() < 1e-6 {
        return None;
    }
    let q = [c[0] - a[0], c[1] - a[1]];
    let t = (q[0] * s[1] - q[1] * s[0]) / den;
    let u = (q[0] * r[1] - q[1] * r[0]) / den;
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some((t, u))
}

/// The links of a path in travel order, as their `LANES_SIGNAL` byte and the position they lead to.
pub type PathLinks = [(u8, [f32; 3])];

/// Some node a crossing's roads reach links into an area that is not loaded.
struct Unloaded;

/// A road leaving a crossing: the nodes walked along it, and its plan direction.
struct Branch {
    nodes: HashSet<PosKey>,
    dir: [f32; 2],
}

/// A road out of a crossing other than the route's is followed this far, or to the next junction, so the structure
/// it leads into shows: as far as the guide drops a structure's own cue after a fork cue into it.
const OTHER_ROAD_M: f32 = CONTEXT_MERGE_M;

/// A road out of one of the route's junction groups other than the one the route takes, followed from the
/// crossing to the next junction or `OTHER_ROAD_M`.
#[derive(Clone, Debug, PartialEq)]
pub struct OtherRoad {
    /// The first point index of the junction group.
    pub first: usize,
    /// Its nodes from the crossing's node it leaves, each with whether it is a tunnel node.
    pub nodes: Vec<([f32; 3], bool)>,
    /// The road links crossing it in plan view without sharing a node with it: the link from `nodes[link]` to
    /// `nodes[link + 1]`, the fraction along that link, and the height of the other road there.
    pub crossings: Vec<(usize, f32, f32)>,
}

const CELL_M: f32 = 50.0;

fn cell(x: f32, y: f32) -> (i32, i32) {
    ((x / CELL_M).floor() as i32, (y / CELL_M).floor() as i32)
}

/// The road network of the loaded areas: node flags by position (GPS route points are node positions), every
/// node's links for paths between route points, and road links on a grid for crossing tests.
pub struct Roads {
    /// Flags and street name key of each road node.
    nodes: std::collections::HashMap<PosKey, ([u8; 4], u32)>,
    /// The nodes each node links to, with the link's `LANES_SIGNAL` byte; toll lane nodes are not `road` ones.
    links: std::collections::HashMap<PosKey, Vec<(PosKey, u8)>>,
    /// The nodes with links into areas that are not loaded, which `links` lacks.
    unknown: HashSet<PosKey>,
    segments: Vec<([f32; 3], [f32; 3])>,
    grid: std::collections::HashMap<(i32, i32), Vec<usize>>,
}

impl Roads {
    pub fn read() -> Roads {
        Roads::from_nodes(&nodes())
    }

    pub fn from_nodes(nodes: &[Node]) -> Roads {
        let by_id: std::collections::HashMap<(u16, u16), &Node> = nodes.iter().map(|n| ((n.area, n.id), n)).collect();
        let mut roads = Roads {
            nodes: Default::default(),
            links: Default::default(),
            unknown: HashSet::new(),
            segments: Vec::new(),
            grid: Default::default(),
        };
        for n in nodes.iter().filter(|n| n.flags[3] & BOAT == 0) {
            let mut linked = Vec::new();
            for l in &n.links {
                match by_id.get(&l.to) {
                    Some(m) => linked.push((key(m.pos), l.data[LANES_SIGNAL])),
                    None => _ = roads.unknown.insert(key(n.pos)),
                }
            }
            roads.links.insert(key(n.pos), linked);
        }
        for n in nodes.iter().filter(|n| n.road()) {
            roads.nodes.insert(key(n.pos), (n.flags, n.street));
            for l in &n.links {
                let Some(m) = by_id.get(&l.to).filter(|m| m.road() && (n.area, n.id) < (m.area, m.id)) else {
                    continue;
                };
                let i = roads.segments.len();
                roads.segments.push((n.pos, m.pos));
                let (a, b) = (cell(n.pos[0], n.pos[1]), cell(m.pos[0], m.pos[1]));
                for gx in a.0.min(b.0)..=a.0.max(b.0) {
                    for gy in a.1.min(b.1)..=a.1.max(b.1) {
                        roads.grid.entry((gx, gy)).or_default().push(i);
                    }
                }
            }
        }
        roads
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// The flags and street name key of the road node at `p`.
    pub fn node_at(&self, p: [f32; 3]) -> Option<([u8; 4], u32)> {
        self.nodes.get(&key(p)).copied()
    }

    /// Road links crossing the segment `a`-`b` in plan view without sharing a node with it: (fraction along
    /// the segment, height of the other road there).
    pub fn crossings(&self, a: [f32; 3], b: [f32; 3]) -> Vec<(f32, f32)> {
        let same = |p: [f32; 3], q: [f32; 3]| (p[0] - q[0]).abs() < 0.1 && (p[1] - q[1]).abs() < 0.1;
        let (ca, cb) = (cell(a[0], a[1]), cell(b[0], b[1]));
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for gx in ca.0.min(cb.0)..=ca.0.max(cb.0) {
            for gy in ca.1.min(cb.1)..=ca.1.max(cb.1) {
                for &i in self.grid.get(&(gx, gy)).into_iter().flatten() {
                    let (c, d) = self.segments[i];
                    if !seen.insert(i) || same(a, c) || same(a, d) || same(b, c) || same(b, d) {
                        continue;
                    }
                    if let Some((t, u)) = plan_cross(a, b, c, d) {
                        out.push((t, c[2] + (d[2] - c[2]) * u));
                    }
                }
            }
        }
        out
    }

    /// The links of the shortest drive from the node at `a` to the node at `b` (the GPS drops the nodes between
    /// its points), in travel order, as their `LANES_SIGNAL` byte and the position they lead to. Links go the way
    /// their lanes do; the GPS also routes against a few one-way ramps, so where no drive with the lanes
    /// exists, the shortest one either way. None when `b` is not reached within `PATH_MAX_NODES`.
    pub fn path(&self, a: [f32; 3], b: [f32; 3]) -> Option<Vec<(u8, [f32; 3])>> {
        self.shortest(key(a), key(b), true).or_else(|| self.shortest(key(a), key(b), false))
    }

    fn shortest(&self, from: PosKey, to: PosKey, with_lanes: bool) -> Option<Vec<(u8, [f32; 3])>> {
        use std::cmp::Reverse;
        // Centimetres, so the heap orders whole numbers.
        let length = |a: PosKey, b: PosKey| (plan_m(a, b) * 100.0) as u32;
        let mut best = std::collections::HashMap::from([(from, 0u32)]);
        let mut came: std::collections::HashMap<PosKey, (PosKey, u8)> = std::collections::HashMap::new();
        let mut settled = std::collections::HashSet::new();
        let mut open = std::collections::BinaryHeap::from([Reverse((0u32, from))]);
        while let Some(Reverse((dist, k))) = open.pop() {
            if !settled.insert(k) {
                continue;
            }
            if k == to {
                let mut links = Vec::new();
                let mut at = to;
                while at != from {
                    let (prev, byte) = came[&at];
                    links.push((byte, position(at)));
                    at = prev;
                }
                links.reverse();
                return Some(links);
            }
            if settled.len() > PATH_MAX_NODES {
                return None;
            }
            for &(next, byte) in self.links.get(&k).into_iter().flatten() {
                let d = dist + length(k, next);
                if (!with_lanes || byte & LANES_TOWARDS != 0) && best.get(&next).is_none_or(|&b| d < b) {
                    best.insert(next, d);
                    came.insert(next, (k, byte));
                    open.push(Reverse((d, next)));
                }
            }
        }
        None
    }

    /// The roads at each junction group of `route`, from the paths rebuilt between its points (`paths[i]` from
    /// point `i` to `i + 1`), the other roads out of those groups, and whether a group touched an area that is
    /// not loaded, so reading the network again may tell it. A group is unknown when that happened, when a path
    /// through it is missing or drives against the lanes, or when a road of it has no direction.
    pub fn junction_geometry(&self, route: &Route, paths: &[Option<&PathLinks>]) -> (Junctions, Vec<OtherRoad>, bool) {
        let mut retry = false;
        let (mut entries, mut others) = (Vec::new(), Vec::new());
        for group in junction_groups(route) {
            match self.crossing(route, paths, group[0], group[group.len() - 1]) {
                Ok(Some((roads, starts))) => {
                    entries.push((group[0], roads));
                    for (from, to) in starts {
                        let road = self.follow(group[0], from, to);
                        retry |= road.is_err();
                        others.extend(road.ok());
                    }
                }
                Ok(None) => {}
                Err(Unloaded) => retry = true,
            }
        }
        let junctions = Junctions::for_route(route, entries).expect("one entry per junction group, at its first point");
        (junctions, others, retry)
    }

    /// The other road out of the crossing at route point `first` that leaves node `from` by its link to `to`,
    /// followed while a car can drive it to the next node without two links, or `OTHER_ROAD_M`.
    fn follow(&self, first: usize, from: PosKey, to: PosKey) -> Result<OtherRoad, Unloaded> {
        let tunnel = |k: PosKey| self.nodes.get(&k).is_some_and(|n| n.0[1] & 0x80 != 0);
        let mut keys = vec![from, to];
        let mut len = plan_m(from, to);
        loop {
            let (prev, at) = (keys[keys.len() - 2], keys[keys.len() - 1]);
            if self.unknown.contains(&at) {
                return Err(Unloaded);
            }
            let links = self.links.get(&at).map_or(&[][..], Vec::as_slice);
            if len >= OTHER_ROAD_M || links.len() != 2 {
                break;
            }
            let Some(&(next, _)) = links.iter().find(|l| l.0 != prev) else { break };
            if !self.drivable(at, next) || keys.contains(&next) {
                break;
            }
            len += plan_m(at, next);
            keys.push(next);
        }
        let nodes: Vec<([f32; 3], bool)> = keys.iter().map(|&k| (position(k), tunnel(k))).collect();
        let crossings = nodes
            .windows(2)
            .enumerate()
            .flat_map(|(i, w)| self.crossings(w[0].0, w[1].0).into_iter().map(move |(t, z)| (i, t, z)))
            .collect();
        Ok(OtherRoad { first, nodes, crossings })
    }

    /// The roads at the crossing of the route from point `first` to point `last`: the route's own nodes from one
    /// to the other, with the junction nodes the GPS left out just before or after them, are the crossing, the
    /// route's links into and out of it are the approach and the selected road, and every other link a car can
    /// drive out of it is another road. Roads that meet again within `BRANCH_M` are one road. With the roads, the
    /// link each other road leaves the crossing by.
    #[allow(clippy::type_complexity)]
    fn crossing(
        &self,
        route: &Route,
        paths: &[Option<&PathLinks>],
        first: usize,
        last: usize,
    ) -> Result<Option<(JunctionGeometry, Vec<(PosKey, PosKey)>)>, Unloaded> {
        let with_lanes = |seg: usize| paths[seg].filter(|p| p.iter().all(|l| l.0 & LANES_TOWARDS != 0));
        let (Some(into), Some(out)) = (with_lanes(first - 1), with_lanes(last)) else { return Ok(None) };
        if into.is_empty() || out.is_empty() {
            return Ok(None);
        }
        // From the crossing's first route point back to the point before it, and from its last on to the next.
        let back: Vec<PosKey> = [key(route.points[first])]
            .into_iter()
            .chain(into.iter().rev().skip(1).map(|l| key(l.1)))
            .chain([key(route.points[first - 1])])
            .collect();
        let on: Vec<PosKey> = [key(route.points[last])].into_iter().chain(out.iter().map(|l| key(l.1))).collect();
        let (before, after) = (self.omitted_junctions(&back)?, self.omitted_junctions(&on)?);
        let mut inside: Vec<PosKey> = back[..=before].iter().rev().copied().collect();
        for seg in first..last {
            let Some(path) = with_lanes(seg) else { return Ok(None) };
            inside.extend(path.iter().map(|l| key(l.1)));
        }
        inside.extend(&on[1..=after]);
        if inside.iter().any(|c| self.unknown.contains(c)) {
            return Err(Unloaded);
        }
        let approach = self.walk(inside[0], back[before + 1], false)?;
        let selected = self.walk(inside[inside.len() - 1], on[after + 1], true)?;
        let mut taken: HashSet<PosKey> = inside.iter().copied().collect();
        taken.extend(approach.nodes.iter().chain(&selected.nodes));
        let (mut others, mut starts) = (Vec::new(), Vec::new());
        for &c in &inside {
            for &(n, byte) in self.links.get(&c).into_iter().flatten() {
                if byte & LANES_TOWARDS == 0 || taken.contains(&n) {
                    continue;
                }
                let road = self.walk(c, n, true)?;
                if road.nodes.is_disjoint(&taken) {
                    taken.extend(&road.nodes);
                    others.push(road.dir);
                    starts.push((c, n));
                }
            }
        }
        Ok(JunctionGeometry::new([-approach.dir[0], -approach.dir[1]], selected.dir, others).map(|g| (g, starts)))
    }

    /// How many nodes of `path` past its first, an end of a crossing's route points, are junction nodes of the
    /// crossing the GPS left out, or lie before one: up to the last node with three links or more within
    /// `CROSSING_M` along `path`. Its last node is the next route point, which is no part of the crossing.
    fn omitted_junctions(&self, path: &[PosKey]) -> Result<usize, Unloaded> {
        let (mut len, mut joined) = (0.0, 0);
        for i in 1..path.len() - 1 {
            len += plan_m(path[i - 1], path[i]);
            if len > CROSSING_M {
                break;
            }
            if self.unknown.contains(&path[i]) {
                return Err(Unloaded);
            }
            if self.links.get(&path[i]).map_or(0, Vec::len) >= 3 {
                joined = i;
            }
        }
        Ok(joined)
    }

    /// Whether a car can drive the link from node `a` to node `b`.
    fn drivable(&self, a: PosKey, b: PosKey) -> bool {
        self.links.get(&a).is_some_and(|ls| ls.iter().any(|&(n, byte)| n == b && byte & LANES_TOWARDS != 0))
    }

    /// The road that leaves node `from` by its link to `to`, walked through nodes with two links until `BRANCH_M`
    /// as long as a car can drive it: away from `from` when `outward`, else towards it (the road into a crossing).
    fn walk(&self, from: PosKey, to: PosKey, outward: bool) -> Result<Branch, Unloaded> {
        let (mut prev, mut at) = (from, to);
        let mut len = plan_m(from, to);
        let mut nodes = HashSet::from([to]);
        loop {
            if self.unknown.contains(&at) {
                return Err(Unloaded);
            }
            let links = self.links.get(&at).map_or(&[][..], Vec::as_slice);
            if len >= BRANCH_M || links.len() != 2 {
                break;
            }
            let Some(&(next, _)) = links.iter().find(|l| l.0 != prev) else { break };
            let drivable = if outward { self.drivable(at, next) } else { self.drivable(next, at) };
            if !drivable || !nodes.insert(next) {
                break;
            }
            len += plan_m(at, next);
            (prev, at) = (at, next);
        }
        let (a, b) = (position(from), position(at));
        Ok(Branch { nodes, dir: [b[0] - a[0], b[1] - a[1]] })
    }
}

/// Every path node of the loaded areas.
pub fn nodes() -> Vec<Node> {
    let mut out = Vec::new();
    for area in 0..AREAS {
        let base = mem::read_u32(va(NODE_AREAS) + area * 4) as usize;
        let links = mem::read_u32(va(LINK_AREAS) + area * 4) as usize;
        let count = mem::read_u32(va(NODE_COUNTS) + area * 4) as usize;
        if base == 0 || links == 0 {
            continue;
        }
        for id in 0..count {
            let n = base + id * 0x20;
            let flags = [read_u8(n + 0x1C), read_u8(n + 0x1D), read_u8(n + 0x1E), read_u8(n + 0x1F)];
            let first = read_i16(n + 0x12) as usize;
            let link_count = (flags[2] & 0x0F) as usize;
            let node_links = (0..link_count)
                .map(|k| {
                    let l = links + (first + k) * 8;
                    let to = (mem::read_u32(l) as u16, (mem::read_u32(l) >> 16) as u16);
                    Link { to, data: mem::read_u32(l + 4).to_le_bytes() }
                })
                .collect();
            out.push(Node {
                area: area as u16,
                id: id as u16,
                pos: [
                    read_i16(n + 0x14) as f32 / 8.0,
                    read_i16(n + 0x16) as f32 / 8.0,
                    read_i16(n + 0x18) as f32 / 64.0,
                ],
                flags,
                street: mem::read_u32(n + STREET),
                links: node_links,
            });
        }
    }
    out
}

/// How far from the car a road node's street can name the car's street. Some road nodes carry no name (key 0),
/// so the nearest named one can lie past an unnamed one; past this it is likely on another road.
pub const STREET_RANGE_M: f32 = 40.0;

/// The street name key of the road node of the loaded areas nearest to `pos` in plan view, among those whose key
/// is `named`, if one lies within `STREET_RANGE_M`.
pub fn nearest_road_street(pos: [f32; 3], named: impl Fn(u32) -> bool) -> Option<u32> {
    let nodes = (0..AREAS).flat_map(|area| {
        let base = mem::read_u32(va(NODE_AREAS) + area * 4) as usize;
        let count = if base == 0 { 0 } else { mem::read_u32(va(NODE_COUNTS) + area * 4) as usize };
        (0..count).map(move |id| base + id * 0x20)
    });
    let roads = nodes
        .filter(|&n| road([read_u8(n + 0x1C), read_u8(n + 0x1D), read_u8(n + 0x1E), read_u8(n + 0x1F)]))
        .map(|n| ([read_i16(n + 0x14) as f32 / 8.0, read_i16(n + 0x16) as f32 / 8.0], mem::read_u32(n + STREET)));
    nearest_street(roads, pos, named)
}

/// The street key of the road node of `nodes` (plan position, street key) nearest to `pos`, among those whose
/// key is `named`, if one lies within `STREET_RANGE_M`.
fn nearest_street(
    nodes: impl Iterator<Item = ([f32; 2], u32)>,
    pos: [f32; 3],
    named: impl Fn(u32) -> bool,
) -> Option<u32> {
    nodes
        .filter(|&(_, street)| named(street))
        .map(|(p, street)| ((p[0] - pos[0]).hypot(p[1] - pos[1]), street))
        .filter(|&(d, _)| d <= STREET_RANGE_M)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, street)| street)
}

/// Road nodes of area 0 at `points` (id = index), joined by `links` of (node, node, link byte +5 each way).
#[cfg(test)]
pub(crate) fn network(points: &[[f32; 2]], links: &[(u16, u16, u8, u8)]) -> Vec<Node> {
    let mut nodes: Vec<Node> = (0..points.len())
        .map(|i| Node {
            area: 0,
            id: i as u16,
            pos: [points[i][0], points[i][1], 0.0],
            flags: [0; 4],
            street: 0,
            links: Vec::new(),
        })
        .collect();
    for &(a, b, ab, ba) in links {
        nodes[a as usize].links.push(Link { to: (0, b), data: [0, ab, 0, 0] });
        nodes[b as usize].links.push(Link { to: (0, a), data: [0, ba, 0, 0] });
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;
    use navpack::Event;
    use pqpnavi_core::guide::{RoadPoint, maneuvers};

    const TWO_LANES: u8 = 0x12;
    const SIGNAL: u8 = 0x40;

    /// From node 0 at 0,0 to node 1 at 100,0: two links over 50,80 (188 m, lights before node 1), or four
    /// links along y = 0 (100 m).
    fn parallel(straight_road: u8, straight_back: u8) -> Roads {
        let points = [[0.0, 0.0], [100.0, 0.0], [50.0, 80.0], [25.0, 0.0], [50.0, 0.0], [75.0, 0.0]];
        let links = [
            (0, 2, TWO_LANES, TWO_LANES),
            (2, 1, TWO_LANES | SIGNAL, TWO_LANES),
            (0, 3, straight_road, straight_back),
            (3, 4, straight_road, straight_back),
            (4, 5, straight_road, straight_back),
            (5, 1, straight_road, straight_back),
        ];
        Roads::from_nodes(&network(&points, &links))
    }

    fn passes(path: &[(u8, [f32; 3])]) -> Vec<[f32; 2]> {
        path.iter().map(|&(_, p)| [p[0], p[1]]).collect()
    }

    #[test]
    fn street_is_the_nearest_named_node_within_range() {
        let named = |street: u32| street != 0;
        let nodes = [([0.0, 0.0], 0), ([0.0, 10.0], 7), ([0.0, -20.0], 8)];
        assert_eq!(nearest_street(nodes.into_iter(), [0.0, 1.0, 0.0], named), Some(7));
        assert_eq!(nearest_street(nodes.into_iter(), [0.0, -9.0, 0.0], named), Some(8));
        let far = [([0.0, 0.0], 0), ([STREET_RANGE_M + 1.0, 0.0], 7)];
        assert_eq!(nearest_street(far.into_iter(), [0.0, 0.0, 0.0], named), None);
    }

    #[test]
    fn gap_is_filled_with_the_shorter_road_not_the_one_with_fewer_links() {
        let path = parallel(TWO_LANES, TWO_LANES).path([0.0, 0.0, 0.0], [100.0, 0.0, 0.0]).unwrap();
        assert_eq!(passes(&path), [[25.0, 0.0], [50.0, 0.0], [75.0, 0.0], [100.0, 0.0]]);
        assert!(path.iter().all(|&(byte, _)| byte & SIGNAL == 0));
    }

    #[test]
    fn gap_follows_the_lanes_of_one_way_roads() {
        // The straight road is one way towards node 0.
        let path = parallel(0x08, 0x01).path([0.0, 0.0, 0.0], [100.0, 0.0, 0.0]).unwrap();
        assert_eq!(passes(&path), [[50.0, 80.0], [100.0, 0.0]]);
        assert_eq!(path[1].0 & SIGNAL, SIGNAL);
        // Against the one-way road when it is the only way.
        let roads = Roads::from_nodes(&network(&[[0.0, 0.0], [0.0, 50.0]], &[(0, 1, 0x08, 0x01)]));
        assert_eq!(passes(&roads.path([0.0, 0.0, 0.0], [0.0, 50.0, 0.0]).unwrap()), [[0.0, 50.0]]);
    }

    /// The route through `nodes[route]`, with junctions at its points `junctions`, the roads the network gives at
    /// those, and whether the network should be read again.
    fn observed(nodes: &[Node], route: &[usize], junctions: &[usize]) -> (Route, bool) {
        let roads = Roads::from_nodes(nodes);
        let mut r = Route {
            points: route.iter().map(|&i| nodes[i].pos).collect(),
            roads: (0..route.len())
                .map(|i| RoadPoint { junction: junctions.contains(&i), ..RoadPoint::default() })
                .collect(),
            ..Route::default()
        };
        let paths: Vec<_> = r.points.windows(2).map(|w| roads.path(w[0], w[1])).collect();
        let paths: Vec<_> = paths.iter().map(|p| p.as_deref()).collect();
        let retry;
        (r.junctions, _, retry) = roads.junction_geometry(&r, &paths);
        (r, retry)
    }

    fn events(route: &Route) -> Vec<Event> {
        maneuvers(route, |_| true).iter().map(|m| m.event).collect()
    }

    /// North to a junction at 0,100 (node 1), then the route's road 10 degrees right (node 2) and another road 40
    /// degrees right (node 3), 50 m each; `route_road` is the link byte from the junction onto the route's road.
    fn fork(route_road: u8) -> Vec<Node> {
        let points = [[0.0, 0.0], [0.0, 100.0], [8.682, 149.240], [32.139, 138.302]];
        let links = [(0, 1, TWO_LANES, TWO_LANES), (1, 2, route_road, TWO_LANES), (1, 3, TWO_LANES, TWO_LANES)];
        network(&points, &links)
    }

    #[test]
    fn a_fork_s_roads_put_the_route_on_the_left_road_though_it_bends_right() {
        let (route, retry) = observed(&fork(TWO_LANES), &[0, 1, 2], &[1]);
        assert_eq!(events(&route), [Event::KeepLeft]);
        assert!(!retry);
    }

    #[test]
    fn links_inside_a_crossing_of_two_nodes_are_not_roads_out_of_it() {
        // Junctions at 0,100 and 0,110; the route leaves the second 30 degrees right, and a road leaves the first
        // to the west: a lone bend, where the route alone would keep right.
        let points = [[0.0, 0.0], [0.0, 100.0], [0.0, 110.0], [50.0, 196.603], [-50.0, 100.0]];
        let links = [1, 2, 3].map(|i| (i - 1, i, TWO_LANES, TWO_LANES));
        let nodes = network(&points, &[links[0], links[1], links[2], (1, 4, TWO_LANES, TWO_LANES)]);
        let (route, _) = observed(&nodes, &[0, 1, 2, 3], &[1, 2]);
        assert_eq!(events(&route), []);
        let mut legacy = route.clone();
        legacy.junctions = Junctions::default();
        assert_eq!(events(&legacy), [Event::KeepRight]);
    }

    #[test]
    fn a_crossing_with_a_link_into_an_unloaded_area_is_unknown_until_it_loads() {
        let mut nodes = fork(TWO_LANES);
        nodes[1].links.push(Link { to: (5, 0), data: [0, TWO_LANES, 0, 0] });
        let (route, retry) = observed(&nodes, &[0, 1, 2], &[1]);
        assert_eq!((route.junctions.get(0), retry), (None, true));
    }

    /// North through a GPS junction at 0,100 (node 1) to 0,200 (node 2), with a road west from the junction
    /// (node 3), past a junction node the GPS left out at 0,`omitted_y` (node 4) where a road leaves 35 degrees
    /// right (node 5).
    fn omitted_junction(omitted_y: f32) -> Vec<Node> {
        let (sin, cos) = 35f32.to_radians().sin_cos();
        let points = [
            [0.0, 0.0],
            [0.0, 100.0],
            [0.0, 200.0],
            [-50.0, 100.0],
            [0.0, omitted_y],
            [20.0 * sin, omitted_y + 20.0 * cos],
        ];
        let route = if omitted_y < 100.0 { [(0, 4), (4, 1), (1, 2)] } else { [(0, 1), (1, 4), (4, 2)] };
        let links: Vec<_> =
            route.into_iter().chain([(1, 3), (4, 5)]).map(|(a, b)| (a, b, TWO_LANES, TWO_LANES)).collect();
        network(&points, &links)
    }

    #[test]
    fn a_junction_node_the_gps_left_out_of_a_crossing_adds_its_roads_to_it() {
        for omitted_y in [90.0, 110.0] {
            let (route, _) = observed(&omitted_junction(omitted_y), &[0, 1, 2], &[1]);
            assert_eq!(events(&route), [Event::KeepLeft], "junction node left out at 0,{omitted_y}");
        }
    }

    #[test]
    fn a_road_out_of_a_crossing_is_walked_only_the_way_cars_drive_it() {
        // A road leaves the junction at 0,100 40 degrees right; 5 m on, it meets a one-way road coming the other
        // way, which bends it back to nearly north.
        let points = [[0.0, 0.0], [0.0, 100.0], [0.0, 150.0], [3.214, 103.830], [3.214, 133.830]];
        let links = [(0, 1, TWO_LANES, TWO_LANES), (1, 2, TWO_LANES, TWO_LANES), (1, 3, TWO_LANES, TWO_LANES)];
        let nodes = network(&points, &[links[0], links[1], links[2], (3, 4, 0x08, 0x01)]);
        let (route, _) = observed(&nodes, &[0, 1, 2], &[1]);
        assert_eq!(events(&route), [Event::KeepLeft]);
    }

    #[test]
    fn a_path_against_the_lanes_is_no_evidence_of_a_crossing() {
        let (route, retry) = observed(&fork(0x08), &[0, 1, 2], &[1]);
        assert_eq!((route.junctions.get(0), retry), (None, false));
    }

    #[test]
    fn unlinked_points_have_no_path() {
        let roads = Roads::from_nodes(&network(&[[0.0, 0.0], [0.0, 50.0]], &[]));
        assert_eq!(roads.path([0.0, 0.0, 0.0], [0.0, 50.0, 0.0]), None);
    }
}
