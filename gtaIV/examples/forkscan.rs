//! Finds forks in a path node dump (PqpNavi.nodes.txt, written by the test driver's diag step) where one branch
//! enters a tunnel or dips under or climbs over another road soon after the fork and another branch stays level:
//! the places a route on the level branch takes the road beside a tunnel, underpass or overpass, and one on the
//! other branch goes into it.
//! Usage: cargo run --example forkscan -- <PqpNavi.nodes.txt>

use std::collections::HashMap;

type Key = (u16, u16);

struct Node {
    pos: [f32; 3],
    road: bool,
    tunnel: bool,
    /// Linked node and the lanes towards it.
    links: Vec<(Key, u8)>,
}

/// As far as the guide drops a structure's own cue after a fork cue into it, and the rise that makes a ramp.
const BRANCH_M: f32 = 150.0;
const SEPARATION_M: f32 = 4.0;
const RAMP_M: f32 = 3.0;
const SPLIT_DEG: f32 = 45.0;

fn cross(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> Option<(f32, f32)> {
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

fn main() {
    let path = std::env::args().nth(1).expect("nodes file");
    let mut nodes: HashMap<Key, Node> = HashMap::new();
    for line in std::fs::read_to_string(path).expect("nodes file").lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        if w.len() < 10 {
            continue;
        }
        let f = |i: usize| w[i].parse::<f32>().unwrap();
        let h = |i: usize| u8::from_str_radix(w[i], 16).unwrap();
        let links = w.get(10).map_or(Vec::new(), |l| {
            l.split(',')
                .filter_map(|p| {
                    let mut it = p.split(':');
                    let key = (it.next()?.parse().ok()?, it.next()?.parse().ok()?);
                    let data = u32::from_str_radix(it.next()?, 16).ok()?.to_be_bytes();
                    Some((key, data[1] & 0x07))
                })
                .collect()
        });
        let road = h(5) & 0xF0 == 0 && h(8) & 0x02 == 0;
        let node = Node { pos: [f(2), f(3), f(4)], road, tunnel: h(6) & 0x80 != 0, links };
        nodes.insert((w[0].parse().unwrap(), w[1].parse().unwrap()), node);
    }
    let mut segments = Vec::new();
    for (k, n) in nodes.iter().filter(|(_, n)| n.road) {
        for (m, _) in &n.links {
            if let Some(o) = nodes.get(m).filter(|o| o.road && k < m) {
                segments.push((*k, *m, n.pos, o.pos));
            }
        }
    }
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    let cell = |p: [f32; 3]| ((p[0] / 50.0).floor() as i32, (p[1] / 50.0).floor() as i32);
    for (i, s) in segments.iter().enumerate() {
        let (a, b) = (cell(s.2), cell(s.3));
        for gx in a.0.min(b.0)..=a.0.max(b.0) {
            for gy in a.1.min(b.1)..=a.1.max(b.1) {
                grid.entry((gx, gy)).or_default().push(i);
            }
        }
    }
    // The branch from `from` by `to`, through nodes with two links: the structure it goes into, if any, and its
    // last node.
    let branch = |from: Key, to: Key| -> (Option<&str>, [f32; 3]) {
        let fork_z = nodes[&from].pos[2];
        let (mut prev, mut at, mut len) = (from, to, 0.0f32);
        if nodes[&from].tunnel {
            return (None, nodes[&to].pos);
        }
        loop {
            let (a, b) = (nodes[&prev].pos, nodes[&at].pos);
            if nodes[&at].tunnel {
                return (Some("tunnel"), b);
            }
            len += (b[0] - a[0]).hypot(b[1] - a[1]);
            let (ca, cb) = (cell(a), cell(b));
            for gx in ca.0.min(cb.0)..=ca.0.max(cb.0) {
                for gy in ca.1.min(cb.1)..=ca.1.max(cb.1) {
                    for &i in grid.get(&(gx, gy)).into_iter().flatten() {
                        let s = &segments[i];
                        if [s.0, s.1].iter().any(|k| *k == prev || *k == at) {
                            continue;
                        }
                        let Some((t, u)) = cross(a, b, s.2, s.3) else { continue };
                        let (z, other) = (a[2] + (b[2] - a[2]) * t, s.2[2] + (s.3[2] - s.2[2]) * u);
                        if other - z >= SEPARATION_M && fork_z - z >= RAMP_M {
                            return (Some("underpass"), b);
                        }
                        if z - other >= SEPARATION_M && z - fork_z >= RAMP_M {
                            return (Some("overpass"), b);
                        }
                    }
                }
            }
            let n = &nodes[&at];
            if len >= BRANCH_M || n.links.len() != 2 {
                return (None, b);
            }
            let Some(&(next, lanes)) = n.links.iter().find(|l| l.0 != prev) else { return (None, b) };
            if lanes == 0 || !nodes.contains_key(&next) {
                return (None, b);
            }
            (prev, at) = (at, next);
        }
    };
    let mut found = Vec::new();
    for (k, n) in nodes.iter().filter(|(_, n)| n.road && n.links.len() >= 3) {
        let out: Vec<(Option<&str>, [f32; 3], [f32; 3])> = n
            .links
            .iter()
            .filter(|(m, lanes)| *lanes > 0 && nodes.get(m).is_some_and(|o| o.road))
            .map(|(m, _)| {
                let (s, end) = branch(*k, *m);
                (s, end, nodes[m].pos)
            })
            .collect();
        // A split: a branch into a structure and a level branch leaving within `SPLIT_DEG` of each other, so a car
        // keeps to one side for either.
        let p = n.pos;
        let dir = |e: [f32; 3]| (e[1] - p[1]).atan2(e[0] - p[0]).to_degrees();
        let split = out.iter().filter(|a| a.0.is_some()).any(|a| {
            out.iter().filter(|b| b.0.is_none()).any(|b| {
                let d = (dir(a.2) - dir(b.2)).rem_euclid(360.0);
                d.min(360.0 - d) <= SPLIT_DEG
            })
        });
        if split {
            let ends: Vec<String> = out
                .iter()
                .map(|(s, e, _)| format!("{}->{:.1},{:.1},{:.1}", s.unwrap_or("level"), e[0], e[1], e[2]))
                .collect();
            found.push(format!("{:.1},{:.1},{:.1}: {}", p[0], p[1], p[2], ends.join("  ")));
        }
    }
    found.sort();
    println!("{} forks where a branch into a structure and a level one split", found.len());
    found.iter().for_each(|f| println!("  {f}"));
}
