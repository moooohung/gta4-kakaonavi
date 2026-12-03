use gta6_pqpnavi::profile;
use gta6_pqpnavi::replay::{parse, replay};
use navpack::{Event, effect};
use pqpnavi_core::guide::{DEFAULT_HIGHWAY_SPEED_LIMIT_KMH, DEFAULT_SPEED_LIMIT_KMH, Limits, Phrasebook};
use std::collections::HashMap;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (root, id) = (Path::new(&args[1]), &args[2]);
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
    for path in &paths {
        let name = path.file_name().unwrap().to_string_lossy();
        let Ok(frames) = parse(&std::fs::read_to_string(path).unwrap()) else { continue };
        let r = replay(&frames, profile::config(limits), id, &books, |n| n - 1);
        for (i, (t, s)) in r.said.iter().enumerate().filter(|(_, (_, s))| s.event == Event::Recompute) {
            let next = r.said.get(i + 1);
            let cut = next.is_some_and(|(n, _)| *n < t + s.duration_ms);
            let lost: Vec<_> = r
                .dropped
                .iter()
                .filter(|(d, x)| *d >= t.saturating_sub(2_000) && *d <= t + 15_000 && x.node.is_some())
                .map(|(d, x)| format!("{:?}@{d}", x.event))
                .collect();
            println!(
                "RC {name} t={t} dur={} next={:?} cut={cut} dropped_maneuvers={lost:?}",
                s.duration_ms,
                next.map(|(n, x)| (x.event, *n))
            );
        }
        let dropped_turns = r.dropped.iter().filter(|(_, x)| x.node.is_some()).count();
        println!("FILE {name} dropped_place_cues={dropped_turns}");
    }
}
