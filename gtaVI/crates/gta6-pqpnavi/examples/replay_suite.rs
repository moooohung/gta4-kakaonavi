use gta6_pqpnavi::profile;
use gta6_pqpnavi::replay::{parse, replay};
use navpack::{Event, effect};
use pqpnavi_core::guide::{
    DEFAULT_HIGHWAY_SPEED_LIMIT_KMH, DEFAULT_SPEED_LIMIT_KMH, Limits, Phrasebook, RouteState, V3,
};
use std::collections::HashMap;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let root = Path::new(&args[1]);
    let id = &args[2];
    let phrasebooks = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/phrasebooks");
    let mut voice: Phrasebook = std::fs::read_to_string(phrasebooks.join(format!("{id}.tsv")))
        .unwrap()
        .lines()
        .filter_map(|l| {
            let (id, ms) = l.split_once('\t')?;
            Some((id.parse().ok()?, ms.parse().ok()?))
        })
        .collect();
    voice.extend([(effect::ALARM, 760), (effect::START, 1540), (effect::LAST_STAGE, 630)]);
    let books = HashMap::from([(id.clone(), voice)]);
    let limits = Limits::from_kmh(DEFAULT_SPEED_LIMIT_KMH, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH);
    let mut paths: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "log"))
        .collect();
    paths.sort();
    let (mut files, mut count, mut failures) = (0, 0, 0);
    for path in &paths {
        let text = std::fs::read_to_string(path).unwrap();
        let frames = match parse(&text) {
            Ok(frames) => frames,
            Err(e) => {
                failures += 1;
                println!("PARSE {} {e}", path.file_name().unwrap().to_string_lossy());
                continue;
            }
        };
        let replayed = replay(&frames, profile::config(limits), id, &books, |n| n - 1);
        files += 1;
        count += replayed.said.iter().filter(|(_, s)| s.event == Event::Recompute).count();
        let name = path.file_name().unwrap().to_string_lossy();
        let mut previous: Option<Vec<V3>> = None;
        let mut ready_at = None;
        for frame in &frames {
            if let RouteState::Ready(route) = &frame.route
                && previous.as_ref().is_none_or(|old| old.as_slice() != route.points.as_slice())
            {
                ready_at = Some(frame.time_ms);
                previous = Some(route.points.clone());
                println!(
                    "READY {name} gt={} n={} first={:.2},{:.2} last={:.2},{:.2}",
                    frame.time_ms,
                    route.points.len(),
                    route.points[0][0],
                    route.points[0][1],
                    route.points[route.points.len() - 1][0],
                    route.points[route.points.len() - 1][1]
                );
            }
            if replayed.said.iter().any(|(t, s)| *t == frame.time_ms && s.event == Event::Recompute) {
                println!(
                    "RECOMPUTE {name} gt={} delay={:?}",
                    frame.time_ms,
                    ready_at.map(|r| frame.time_ms.saturating_sub(r))
                );
            }
        }
    }
    println!("SUMMARY files={files} recompute={count} parse_failures={failures} voice={id}");
}
