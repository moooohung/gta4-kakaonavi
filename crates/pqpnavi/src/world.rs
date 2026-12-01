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
//!   0x1178584 (the closest-node search at 0x8EA958). A node is 0x20 bytes: link index (i16) at +0x12, position
//!   (i16 x/8, y/8, z/64) at +0x14, flags at +0x1C..+0x1F; +0x1E low nibble is its link count. The route builder
//!   (0x8EB874) marks a point 0x80 when +0x1F bits 0 and 1 are both set, which only boat nodes carry. A link is
//!   8 bytes: area (u16), node (u16).
//! - From a dump of all loaded nodes (examples/nodescan.rs): +0x1D bit 7 is set only on road nodes around the
//!   two river crossings at negative height (the tunnel), and +0x1E bits 4-5 are a 2-bit class whose values 2
//!   and 3 sit on long, junction-free, elevated links (expressways).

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
    /// Linked nodes as (area, id).
    pub links: Vec<(u16, u16)>,
}

impl Node {
    /// Boat nodes carry +0x1F bit 1 (with bit 0 they are what the route builder marks 0x80).
    pub fn road(&self) -> bool {
        self.flags[0] & 0xF0 == 0 && self.flags[3] & 0x02 == 0
    }
}

fn key(p: [f32; 3]) -> (i32, i32, i32) {
    ((p[0] * 8.0).round() as i32, (p[1] * 8.0).round() as i32, (p[2] * 64.0).round() as i32)
}

const CELL_M: f32 = 50.0;

fn cell(x: f32, y: f32) -> (i32, i32) {
    ((x / CELL_M).floor() as i32, (y / CELL_M).floor() as i32)
}

/// The road network of the loaded areas: node flags by position (GPS route points are node positions), and
/// road links on a grid for crossing tests.
pub struct Roads {
    flags: std::collections::HashMap<(i32, i32, i32), [u8; 4]>,
    links: Vec<([f32; 3], [f32; 3])>,
    grid: std::collections::HashMap<(i32, i32), Vec<usize>>,
}

impl Roads {
    pub fn read() -> Roads {
        let nodes = nodes();
        let by_id: std::collections::HashMap<(u16, u16), &Node> = nodes.iter().map(|n| ((n.area, n.id), n)).collect();
        let mut roads = Roads { flags: Default::default(), links: Vec::new(), grid: Default::default() };
        for n in nodes.iter().filter(|n| n.road()) {
            roads.flags.insert(key(n.pos), n.flags);
            for l in &n.links {
                let Some(m) = by_id.get(l).filter(|m| m.road() && (n.area, n.id) < (m.area, m.id)) else { continue };
                let i = roads.links.len();
                roads.links.push((n.pos, m.pos));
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
        self.flags.len()
    }

    pub fn flags_at(&self, p: [f32; 3]) -> Option<[u8; 4]> {
        self.flags.get(&key(p)).copied()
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
                    let (c, d) = self.links[i];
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
                    (mem::read_u32(l) as u16, (mem::read_u32(l) >> 16) as u16)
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
                links: node_links,
            });
        }
    }
    out
}
