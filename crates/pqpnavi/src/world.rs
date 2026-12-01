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
            segments: Vec::new(),
            grid: Default::default(),
        };
        for n in nodes.iter().filter(|n| n.flags[3] & BOAT == 0) {
            let linked = n.links.iter().filter_map(|l| by_id.get(&l.to).map(|m| (key(m.pos), l.data[LANES_SIGNAL])));
            roads.links.insert(key(n.pos), linked.collect());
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
                    let r = [b[0] - a[0], b[1] - a[1]];
                    let s = [d[0] - c[0], d[1] - c[1]];
                    let den = r[0] * s[1] - r[1] * s[0];
                    if den.abs() < 1e-6 {
                        continue;
                    }
                    let q = [c[0] - a[0], c[1] - a[1]];
                    let t = (q[0] * s[1] - q[1] * s[0]) / den;
                    let u = (q[0] * r[1] - q[1] * r[0]) / den;
                    if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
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
        let pos = |k: PosKey| [k.0 as f32 / 8.0, k.1 as f32 / 8.0, k.2 as f32 / 64.0];
        // Centimetres, so the heap orders whole numbers.
        let length = |a: PosKey, b: PosKey| (((a.0 - b.0) as f32).hypot((a.1 - b.1) as f32) / 8.0 * 100.0) as u32;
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
                    links.push((byte, pos(at)));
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

    #[test]
    fn unlinked_points_have_no_path() {
        let roads = Roads::from_nodes(&network(&[[0.0, 0.0], [0.0, 50.0]], &[]));
        assert_eq!(roads.path([0.0, 0.0, 0.0], [0.0, 50.0, 0.0]), None);
    }
}
