//! Lists what the road data of a test drive log (PqpNavi.log or tests/data/session-*.log) holds for its fork and
//! lane phrases: the fork maneuvers the routes' roads prove, the roads out of their junctions the routes do not
//! take that go under or over another road, and where their lanes change between GPS points.
//! Usage: cargo run --example roadmarks -- <log>

use pqpnavi::replay::parse_slot;
use std::collections::HashSet;

fn main() {
    let path = std::env::args().nth(1).expect("log");
    let text = std::fs::read_to_string(path).expect("log");
    let (mut forks, mut others, mut lanes) = (HashSet::new(), HashSet::new(), HashSet::new());
    for line in text.lines().filter(|l| l.starts_with("ROUTE ") && l.contains(" nf=[")) {
        let Some((_, logged)) = parse_slot(line) else { continue };
        let at = |i: usize| {
            logged.slot.points.get(i).map_or(String::new(), |p| format!("{:.1},{:.1},{:.1}", p[0], p[1], p[2]))
        };
        if let Some(route) = pqpnavi::replay::ready_route(&logged) {
            for g in &route.given {
                forks.insert(format!("{} {:?}", at(g.index), g.maneuver));
            }
        }
        for r in &logged.roads.other_roads {
            let z0 = r.nodes[0].0[2];
            for &(i, t, z) in &r.crossings {
                let (a, b) = (r.nodes[i].0, r.nodes[i + 1].0);
                let rz = a[2] + (b[2] - a[2]) * t;
                if (rz - z).abs() >= 4.0 {
                    others.insert(format!(
                        "fork {} other road from z {z0:.1}: at z {rz:.1} crosses a road at z {z:.1}",
                        at(r.first)
                    ));
                }
            }
            if r.nodes.iter().any(|n| n.1) {
                others.insert(format!("fork {} other road enters a tunnel", at(r.first)));
            }
        }
        for c in &logged.roads.lane_changes {
            lanes.insert(format!(
                "{:.1},{:.1},{:.1} {}>{} (segment from {})",
                c.at[0],
                c.at[1],
                c.at[2],
                c.from,
                c.to,
                at(c.seg)
            ));
        }
    }
    for (title, set) in
        [("given maneuvers", forks), ("other roads under or over a road", others), ("lane changes", lanes)]
    {
        let mut v: Vec<String> = set.into_iter().collect();
        v.sort();
        println!("== {title}: {}", v.len());
        v.iter().for_each(|l| println!("  {l}"));
    }
}
