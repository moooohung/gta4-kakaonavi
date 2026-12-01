//! Looks for road contexts in a path node dump (PqpNavi.nodes.txt, written by the test driver's diag step):
//! highway nodes, roads over and under water, road links crossing other links at a different height, and
//! road links crossing train tracks at the same height.
//! Usage: cargo run --example nodescan -- <PqpNavi.nodes.txt> <GTA IV common/data/paths dir>

use std::collections::HashMap;

struct Node {
    pos: [f32; 3],
    flags: [u8; 4],
    water: Option<f32>,
    links: Vec<(u16, u16)>,
}

/// A link between two car nodes: their positions, then their (area, id) keys.
type CarLink = ([f32; 3], [f32; 3], (u16, u16), (u16, u16));

fn cross(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> Option<(f32, f32)> {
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

fn cluster(points: &[[f32; 3]], radius: f32) -> Vec<([f32; 3], usize)> {
    let mut out: Vec<([f32; 3], usize)> = Vec::new();
    for p in points {
        match out.iter_mut().find(|(c, _)| (c[0] - p[0]).hypot(c[1] - p[1]) < radius) {
            Some((_, n)) => *n += 1,
            None => out.push((*p, 1)),
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut nodes: HashMap<(u16, u16), Node> = HashMap::new();
    for line in std::fs::read_to_string(&args[1]).unwrap().lines() {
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
                    Some((it.next()?.parse().unwrap(), it.next()?.parse().unwrap()))
                })
                .collect()
        });
        nodes.insert(
            (w[0].parse().unwrap(), w[1].parse().unwrap()),
            Node { pos: [f(2), f(3), f(4)], flags: [h(5), h(6), h(7), h(8)], water: w[9].parse().ok(), links },
        );
    }
    println!("{} nodes", nodes.len());

    for byte in 0..4 {
        let counts: Vec<String> = (0..8)
            .map(|b| format!("b{b}={}", nodes.values().filter(|n| n.flags[byte] >> b & 1 == 1).count()))
            .collect();
        println!("flag byte +0x{:X}: {}", 0x1C + byte, counts.join(" "));
    }
    let car = |n: &Node| n.flags[0] & 0xF0 == 0 && !(n.pos[2] == 0.0 && n.water.is_some());

    println!("== per flag bit over road nodes: count, mean link length, junction share, mean z");
    for b in 0..32 {
        let members: Vec<&Node> = nodes.values().filter(|n| car(n) && n.flags[b / 8] >> (b % 8) & 1 == 1).collect();
        if members.is_empty() {
            continue;
        }
        let lens: Vec<f32> = members
            .iter()
            .flat_map(|n| {
                n.links.iter().filter_map(|l| nodes.get(l)).map(|m| (m.pos[0] - n.pos[0]).hypot(m.pos[1] - n.pos[1]))
            })
            .collect();
        let junction = members.iter().filter(|n| n.links.len() >= 3).count();
        println!(
            "  +0x{:X}.b{}: {:5} len={:5.1} junction={:4.2} z={:5.1}",
            0x1C + b / 8,
            b % 8,
            members.len(),
            lens.iter().sum::<f32>() / lens.len().max(1) as f32,
            junction as f32 / members.len() as f32,
            members.iter().map(|n| n.pos[2]).sum::<f32>() / members.len() as f32
        );
    }

    for (byte, bit) in [(1usize, 7u8), (2, 5), (3, 0), (3, 6), (2, 2)] {
        let members: Vec<[f32; 3]> =
            nodes.values().filter(|n| car(n) && n.flags[byte] >> bit & 1 == 1).map(|n| n.pos).collect();
        let clusters = cluster(&members, 150.0);
        println!(
            "== road nodes with +0x{:X}.b{bit}: {} in {} clusters (150 m)",
            0x1C + byte,
            members.len(),
            clusters.len()
        );
        for (c, k) in clusters.iter().take(30) {
            println!("  {:.0},{:.0},{:.0} x{k}", c[0], c[1], c[2]);
        }
    }

    let highway: Vec<[f32; 3]> = nodes.values().filter(|n| n.flags[3] & 3 == 3).map(|n| n.pos).collect();
    println!("== highway nodes: {} in clusters (200 m):", highway.len());
    for (c, k) in cluster(&highway, 200.0) {
        println!("  {:.0},{:.0},{:.0} x{k}", c[0], c[1], c[2]);
    }

    let over: Vec<[f32; 3]> =
        nodes.values().filter(|n| car(n) && n.water.is_some_and(|w| n.pos[2] > w + 3.0)).map(|n| n.pos).collect();
    let under: Vec<[f32; 3]> =
        nodes.values().filter(|n| car(n) && n.water.is_some_and(|w| n.pos[2] < w - 3.0)).map(|n| n.pos).collect();
    println!("== car nodes over water (z > water + 3): {}", over.len());
    for (c, k) in cluster(&over, 300.0) {
        println!("  {:.0},{:.0},{:.0} x{k}", c[0], c[1], c[2]);
    }
    println!("== car nodes under water (z < water - 3): {}", under.len());
    for (c, k) in cluster(&under, 300.0) {
        println!("  {:.0},{:.0},{:.0} x{k}", c[0], c[1], c[2]);
    }
    for (name, set) in [("over water", &over), ("under water", &under)] {
        let members: Vec<&Node> = nodes.values().filter(|n| set.contains(&n.pos)).collect();
        let bits: Vec<String> = (0..32)
            .filter_map(|b| {
                let k = members.iter().filter(|n| n.flags[b / 8] >> (b % 8) & 1 == 1).count();
                (k * 10 >= members.len() * 9 && !members.is_empty())
                    .then(|| format!("+0x{:X}.b{}", 0x1C + b / 8, b % 8))
            })
            .collect();
        println!("  bits set on >= 90% of the {name} nodes: {}", bits.join(" "));
    }

    let mut segs: Vec<CarLink> = Vec::new();
    for (k, n) in &nodes {
        if !car(n) {
            continue;
        }
        for l in &n.links {
            if let Some(m) = nodes.get(l)
                && *k < *l
                && car(m)
            {
                segs.push((n.pos, m.pos, *k, *l));
            }
        }
    }
    println!("== {} car links", segs.len());
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, s) in segs.iter().enumerate() {
        let (x0, x1) = (s.0[0].min(s.1[0]), s.0[0].max(s.1[0]));
        let (y0, y1) = (s.0[1].min(s.1[1]), s.0[1].max(s.1[1]));
        for gx in (x0 / 50.0).floor() as i32..=(x1 / 50.0).floor() as i32 {
            for gy in (y0 / 50.0).floor() as i32..=(y1 / 50.0).floor() as i32 {
                grid.entry((gx, gy)).or_default().push(i);
            }
        }
    }
    let mut level = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for cell in grid.values() {
        for (ai, &a) in cell.iter().enumerate() {
            for &b in &cell[ai + 1..] {
                let (sa, sb) = (&segs[a], &segs[b]);
                if [sa.2, sa.3].iter().any(|k| *k == sb.2 || *k == sb.3) || !seen.insert((a.min(b), a.max(b))) {
                    continue;
                }
                let Some((t, u)) =
                    cross([sa.0[0], sa.0[1]], [sa.1[0], sa.1[1]], [sb.0[0], sb.0[1]], [sb.1[0], sb.1[1]])
                else {
                    continue;
                };
                let za = sa.0[2] + (sa.1[2] - sa.0[2]) * t;
                let zb = sb.0[2] + (sb.1[2] - sb.0[2]) * u;
                if (za - zb).abs() >= 4.0 {
                    level.push([sa.0[0] + (sa.1[0] - sa.0[0]) * t, sa.0[1] + (sa.1[1] - sa.0[1]) * t, (za - zb).abs()]);
                }
            }
        }
    }
    println!("== car links crossing other car links with >= 4 m height difference: {}", level.len());
    for (c, k) in cluster(&level, 60.0).iter().take(40) {
        println!("  {:.0},{:.0} dz={:.1} x{k}", c[0], c[1], c[2]);
    }

    let mut tracks: Vec<([f32; 3], [f32; 3])> = Vec::new();
    for e in std::fs::read_dir(&args[2]).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_lowercase();
        if !name.starts_with("tracks") || name.contains("plane") {
            continue;
        }
        let pts: Vec<[f32; 3]> = std::fs::read_to_string(e.path())
            .unwrap()
            .lines()
            .skip(1)
            .filter_map(|l| {
                let v: Vec<f32> = l.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
                (v.len() == 3).then(|| [v[0], v[1], v[2]])
            })
            .collect();
        tracks.extend(pts.windows(2).map(|w| (w[0], w[1])));
    }
    let mut rail = Vec::new();
    for t in &tracks {
        for s in &segs {
            let Some((u, v)) = cross([t.0[0], t.0[1]], [t.1[0], t.1[1]], [s.0[0], s.0[1]], [s.1[0], s.1[1]]) else {
                continue;
            };
            let zt = t.0[2] + (t.1[2] - t.0[2]) * u;
            let zr = s.0[2] + (s.1[2] - s.0[2]) * v;
            rail.push(([t.0[0] + (t.1[0] - t.0[0]) * u, t.0[1] + (t.1[1] - t.0[1]) * u, 0.0], zt - zr));
        }
    }
    println!("== {} track segments; road crossings by track minus road height:", tracks.len());
    let same: Vec<[f32; 3]> = rail.iter().filter(|(_, dz)| dz.abs() < 2.5).map(|(p, _)| *p).collect();
    println!("  at the same height (< 2.5 m): {}", same.len());
    for (c, k) in cluster(&same, 30.0) {
        println!("    {:.0},{:.0} x{k}", c[0], c[1]);
    }
    let mut dzs: Vec<i32> = rail.iter().map(|(_, dz)| dz.round() as i32).collect();
    dzs.sort();
    println!("  height differences: {:?}", dzs);
}
