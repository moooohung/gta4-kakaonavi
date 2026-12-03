//! Test-run dumps of the memory the connector reads, for settling the `[추정]` items of docs/gta6-evidence.md
//! section 7: each `PROBE` line is logged when its content changes, at most every `probe_every_ms`.

use crate::gps;
use crate::mem::{self, Image};
use crate::offsets::{gps as g, path as p, ped};
use crate::world::{self, Node};
use pqpnavi_core::guide::{V3, dist2d};
use pqpnavi_core::log;
use std::collections::HashMap;

/// Weather type names the probe recognises by their hash.
const WEATHERS: &[&str] = &[
    "EXTRASUNNY",
    "CLEAR",
    "CLOUDS",
    "SMOG",
    "FOGGY",
    "OVERCAST",
    "RAIN",
    "THUNDER",
    "CLEARING",
    "NEUTRAL",
    "SNOW",
    "BLIZZARD",
    "SNOWLIGHT",
    "XMAS",
    "HALLOWEEN",
    "STORM",
    "HURRICANE",
    "MIST",
    "HAZE",
    "DRIZZLE",
    "SUNNY",
];

/// RAGE's `atStringHash`, seed 0, lowercasing (0x4FC2180).
pub fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for b in s.bytes() {
        h = h.wrapping_add(b.to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

fn weather_name(hash: u32) -> String {
    WEATHERS.iter().find(|n| joaat(n) == hash).map_or(format!("{hash:08X}"), |n| (*n).to_owned())
}

fn len(v: V3) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Whether the rows are a right-handed orthonormal basis, and how far each is from unit length.
fn basis(axes: &[V3; 3]) -> String {
    format!(
        "|r|={:.3} |f|={:.3} |u|={:.3} r.f={:.3} (rxf).u={:.3} up_z={:.3} hdg={:.1}",
        len(axes[0]),
        len(axes[1]),
        len(axes[2]),
        dot(axes[0], axes[1]),
        dot(cross(axes[0], axes[1]), axes[2]),
        axes[2][2],
        world::heading_deg(axes[1])
    )
}

fn node_text(n: &Node, from: V3) -> String {
    let links: Vec<String> =
        n.links.iter().map(|l| format!("{:08X}/{:X}/{}", l.to, l.flags, l.lanes_forward)).collect();
    format!(
        "addr={:08X} pos={:.1},{:.1},{:.1} d={:.1} flags={:08X} class={} area={:08X} street={:08X} links={} [{}]",
        n.addr,
        n.pos[0],
        n.pos[1],
        n.pos[2],
        dist2d(n.pos, from),
        n.flags,
        n.class,
        n.area,
        n.street,
        n.link_count,
        links.join(" ")
    )
}

/// The image's `.data` section as RVA and size, from the PE headers mapped at the image base.
fn data_section(img: &Image) -> Option<(usize, usize)> {
    let mut h = [0u8; 0x1000];
    if !mem::read_bytes(img.base, &mut h) {
        return None;
    }
    let u16_at = |o: usize| u16::from_le_bytes([h[o], h[o + 1]]) as usize;
    let u32_at = |o: usize| u32::from_le_bytes(h[o..o + 4].try_into().unwrap()) as usize;
    let pe = u32_at(0x3C);
    let first = pe + 24 + u16_at(pe + 20);
    (0..u16_at(pe + 6))
        .map(|i| first + i * 40)
        .find(|&s| &h[s..s + 8] == b".data\0\0\0")
        .map(|s| (u32_at(s + 12), u32_at(s + 8)))
}

/// A u32 that advanced like a millisecond clock over every interval seen so far.
const CLOCK_RATIO: std::ops::RangeInclusive<f32> = 0.8..=1.25;
const CLOCK_INTERVALS: u32 = 3;
const CLOCKS_LOGGED: usize = 48;

/// Finds the game's millisecond clocks in `.data`: the ones that stop while the game is paused are its game
/// timer, which tells pause apart without a pause flag.
struct ClockScan {
    rva: usize,
    prev: Vec<u32>,
    prev_ms: u32,
    candidates: Option<Vec<u32>>,
    intervals: u32,
}

impl ClockScan {
    fn snapshot(img: &Image, rva: usize, size: usize) -> Vec<u32> {
        const CHUNK: usize = 1 << 20;
        let mut words = vec![0u32; size / 4];
        for chunk in gps::bytes_of_mut(&mut words).chunks_mut(CHUNK).enumerate() {
            let (i, buf) = chunk;
            if !mem::read_bytes(img.at(rva) + i * CHUNK, buf) {
                buf.fill(0);
            }
        }
        words
    }

    fn tick(&mut self, img: &Image, now: u32) -> Option<String> {
        let words = ClockScan::snapshot(img, self.rva, self.prev.len() * 4);
        let dt = now.wrapping_sub(self.prev_ms).max(1) as f32;
        let ratio = |i: usize| words[i].wrapping_sub(self.prev[i]) as f32 / dt;
        let line = match &mut self.candidates {
            None => {
                self.candidates =
                    Some((0..words.len()).filter(|&i| CLOCK_RATIO.contains(&ratio(i))).map(|i| i as u32).collect());
                None
            }
            Some(c) if self.intervals < CLOCK_INTERVALS => {
                c.retain(|&i| CLOCK_RATIO.contains(&ratio(i as usize)));
                let line = format!("candidates={}", c.len());
                self.intervals += 1;
                // Nothing ticked yet (the title was still loading): start over from this snapshot.
                if c.is_empty() {
                    (self.candidates, self.intervals) = (None, 0);
                }
                Some(line)
            }
            Some(c) => {
                let shown: Vec<String> = c
                    .iter()
                    .take(CLOCKS_LOGGED)
                    .map(|&i| format!("{:X}:{:.2}", self.rva + i as usize * 4, ratio(i as usize)))
                    .collect();
                Some(format!("dt={dt} n={} [{}]", c.len(), shown.join(" ")))
            }
        };
        (self.prev, self.prev_ms) = (words, now);
        line
    }
}

pub struct Probe {
    every_ms: u32,
    next_at: u32,
    last: HashMap<&'static str, String>,
    clocks: Option<ClockScan>,
}

impl Probe {
    pub fn new(every_ms: u32, clock_scan: bool, img: &Image, now: u32) -> Probe {
        let clocks = clock_scan.then(|| data_section(img)).flatten().map(|(rva, size)| {
            log!("PROBE clocks .data rva={rva:X} size={size:X}");
            ClockScan { rva, prev: ClockScan::snapshot(img, rva, size), prev_ms: now, candidates: None, intervals: 0 }
        });
        Probe { every_ms, next_at: 0, last: HashMap::new(), clocks }
    }

    fn emit(&mut self, key: &'static str, line: String) {
        if self.last.get(key) != Some(&line) {
            log!("PROBE {key} {line}");
            self.last.insert(key, line);
        }
    }

    pub fn tick(&mut self, img: &Image, now: u32) {
        if now < self.next_at {
            return;
        }
        self.next_at = now + self.every_ms;
        if let Some(line) = self.clocks.as_mut().and_then(|c| c.tick(img, now)) {
            log!("PROBE clocks gt={now} {line}");
        }
        self.gps(img);
        self.player(img);
        self.weather(img);
        self.path(img);
    }

    fn gps(&mut self, img: &Image) {
        let Some(m) = gps::manager(img) else { return self.emit("gps", "manager=null".into()) };
        let mute = (mem::read::<u8>(m + g::MUTE_OVERRIDE), mem::read::<u32>(m + g::MUTE_SETTING));
        self.emit("gps", format!("manager={m:X} slots={:X?} mute={mute:?}", mem::ptr(m + g::SLOTS)));
        const KEYS: [&str; 4] = ["slot0", "slot1", "slot2", "slot3"];
        for (i, key) in KEYS.into_iter().enumerate() {
            let (Some(base), Some(s)) = (gps::slot_base(img, i), gps::read_slot(img, i)) else { continue };
            let next = mem::read::<f32>(base + g::NEXT_TURN_M);
            let mut line = format!(
                "state={} active={} calc={} dirty={} n={} dest={:.1},{:.1},{:.1} rem={:.1} next={next:?}",
                s.state,
                s.active,
                s.calc,
                s.dirty,
                s.points.len(),
                s.dest[0],
                s.dest[1],
                s.dest[2],
                s.remaining_m
            );
            if s.points.len() >= 2 {
                let length: f32 = s.points.windows(2).map(|w| dist2d(w[0], w[1])).sum();
                line += &format!(
                    " first={:.1},{:.1} last={:.1},{:.1} length2d={length:.1}",
                    s.points[0][0],
                    s.points[0][1],
                    s.points[s.points.len() - 1][0],
                    s.points[s.points.len() - 1][1]
                );
                for off in g::CUMULATIVE {
                    let mut cum = vec![0f32; s.points.len()];
                    if mem::read_bytes(base + off, gps::bytes_of_mut(&mut cum)) {
                        let monotonic = cum.windows(2).all(|w| w[1] >= w[0]);
                        let steps =
                            cum.windows(2).zip(s.points.windows(2)).map(|(c, p)| (c[1] - c[0]) - dist2d(p[0], p[1]));
                        let worst = steps.map(f32::abs).fold(0.0, f32::max);
                        line += &format!(
                            " cum@{off:X}=[{:.1}..{:.1} mono={monotonic} worst_step_err={worst:.2}]",
                            cum[0],
                            cum[cum.len() - 1]
                        );
                    }
                }
            }
            self.emit(key, line);
        }
    }

    fn player(&mut self, img: &Image) {
        let Some(player) = world::player(img) else { return self.emit("ped", "player=null".into()) };
        let comp = world::vehicle_component(img, player.guid);
        let flag = comp.and_then(|c| mem::read::<u8>(c + ped::IN_VEHICLE));
        let ownership = player.vehicle.as_ref().map(|v| (v.guid, v.personal));
        log!("PROBE ownership car={ownership:?}");
        let axes = [0, 0x10, 0x20].map(|o| mem::v3(player.ped + ped::MATRIX + o).unwrap_or_default());
        self.emit(
            "ped",
            format!(
                "ptr={:X} guid={:08X} pos={:.1},{:.1},{:.1} cell={:?} comp={comp:X?} comp_flags={flag:X?} {}",
                player.ped,
                player.guid,
                player.pos[0],
                player.pos[1],
                player.pos[2],
                world::cell(player.ped),
                basis(&axes)
            ),
        );
        let line = match &player.vehicle {
            None => "none".to_owned(),
            Some(v) => format!(
                "ptr={:X} guid={:08X} owned={:?} pos={:.1},{:.1},{:.1} cell={:?} {}",
                v.ptr,
                v.guid,
                v.personal,
                v.pos[0],
                v.pos[1],
                v.pos[2],
                world::cell(v.ptr),
                basis(&v.axes)
            ),
        };
        self.emit("vehicle", line);
    }

    fn weather(&mut self, img: &Image) {
        let line = match world::weather(img) {
            None => "unreadable".to_owned(),
            Some(w) => {
                let ([fog, rain], [classed_fog, classed_rain]) = (w.blended(), w.classed());
                format!(
                    "prev={} next={} lerp={:.3} fog={fog:.3} rain={rain:.3} classed fog={classed_fog:.3} rain={classed_rain:.3} rain_level={:.3} weather={:?}",
                    weather_name(w.prev),
                    weather_name(w.next),
                    w.lerp,
                    w.rain_level,
                    w.kind()
                )
            }
        };
        self.emit("weather", line);
    }

    fn path(&mut self, img: &Image) {
        let Some(find) = mem::ptr(img.at(p::FIND)) else { return self.emit("path", "pathfind=null".into()) };
        let mut table = vec![0usize; p::REGION_COUNT as usize];
        let loaded = match mem::read_bytes(find + p::REGIONS, gps::bytes_of_mut(&mut table)) {
            true => table.iter().filter(|&&r| r != 0).count(),
            false => 0,
        };
        let Some(player) = world::player(img) else { return };
        let region = world::region_at(player.pos);
        let nodes = world::nodes_near(img, player.pos);
        self.emit(
            "path",
            format!("pathfind={find:X} regions_loaded={loaded} player_region={region:?} region_nodes={}", nodes.len()),
        );
        let nearest = nodes.iter().min_by(|a, b| dist2d(a.pos, player.pos).total_cmp(&dist2d(b.pos, player.pos)));
        if let Some(n) = nearest {
            let resolved = world::node(img, n.addr).is_some_and(|m| m.pos == n.pos);
            self.emit("node", format!("{} self_lookup={resolved}", node_text(n, player.pos)));
        }
    }
}

/// The arrays behind each slot's point count that hold the game's own turn-by-turn data, as (name, count offset,
/// pointer offset, entry size, entries shown): 0x2A777E0 reads 16-byte turns from the slot's point block
/// (`slot+0x10`), count at +0x74 and pointer at +0x78 of it, and the slot copy 0x2A79990 copies those and a list
/// of 0x50-byte entries at +0x84/+0x88. Both bases are logged until the runs settle which is meant.
const TURN_ARRAYS: [(&str, usize, usize, usize, usize); 4] = [
    ("s74", 0x74, 0x78, 0x10, 48),
    ("s84", 0x84, 0x88, 0x10, 48),
    ("s94", 0x94, 0x98, 0x50, 16),
    ("s64", 0x64, 0x68, 0x10, 16),
];
/// Counts above this are not arrays.
const TURN_COUNT_MAX: u32 = 4_096;
const TURNS_EVERY_MS: u32 = 500;

/// Logs each slot's turn arrays and the distances at `NEXT_TURN_M` raw (`TURNS` lines, words in hex), when
/// they change and at most every `TURNS_EVERY_MS`, to be read against the `ROUTE` points and the car.
#[derive(Default)]
pub struct TurnLog {
    last: [String; g::SLOT_COUNT],
    at: [u32; g::SLOT_COUNT],
}

impl TurnLog {
    pub fn tick(&mut self, img: &Image, now: u32) {
        for i in 0..g::SLOT_COUNT {
            if now.wrapping_sub(self.at[i]) < TURNS_EVERY_MS {
                continue;
            }
            let Some(line) = gps::slot_base(img, i).map(turns_line) else { continue };
            if line != self.last[i] {
                log!("TURNS gt={now} slot={i} {line}");
                (self.last[i], self.at[i]) = (line, now);
            }
        }
    }
}

fn turns_line(base: usize) -> String {
    let points = mem::read::<i32>(base + g::COUNT).unwrap_or(0);
    let next = [0, 4, 8].map(|o| mem::read::<f32>(base + g::NEXT_TURN_M + o).unwrap_or(f32::NAN));
    let mut line = format!("n={points} next=[{:.1},{:.1},{:.1}]", next[0], next[1], next[2]);
    for (name, count_at, ptr_at, size, shown) in TURN_ARRAYS {
        let count = mem::read::<u32>(base + count_at).unwrap_or(0);
        line += &format!(" {name}={count}");
        if count == 0 || count > TURN_COUNT_MAX {
            continue;
        }
        let Some(ptr) = mem::ptr(base + ptr_at) else {
            line += "@null";
            continue;
        };
        let mut words = vec![0u32; (count as usize).min(shown) * size / 4];
        if !mem::read_bytes(ptr, gps::bytes_of_mut(&mut words)) {
            line += "@unreadable";
            continue;
        }
        let entries: Vec<String> = words
            .chunks(size / 4)
            .map(|e| e.iter().map(|w| format!("{w:08x}")).collect::<Vec<_>>().join(" "))
            .collect();
        line += &format!(":[{}]", entries.join("|"));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joaat_matches_the_vehicle_type_hash_the_game_compares() {
        // 0x24DE530 compares the type hash with joaat("cvehicle").
        assert_eq!(joaat("CVehicle"), 0xF820_AAA9);
    }
}
