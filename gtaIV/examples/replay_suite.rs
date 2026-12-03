use navpack::{Event, effect};
use pqpnavi::replay::{Session, evaluate};
use pqpnavi_core::guide::{
    DEFAULT_HIGHWAY_SPEED_LIMIT_KMH, DEFAULT_SPEED_LIMIT_KMH, Limits, Phrasebook, RouteState, V3,
};
use std::path::Path;

fn main() {
    let id = std::env::args().nth(1).expect("voice id");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut voice: Phrasebook = std::fs::read_to_string(root.join("voices").join(format!("{id}.tsv")))
        .unwrap()
        .lines()
        .filter_map(|l| {
            let (id, ms) = l.split_once('\t')?;
            Some((id.parse().ok()?, ms.parse().ok()?))
        })
        .collect();
    voice.extend([(effect::ALARM, 760), (effect::START, 1540), (effect::LAST_STAGE, 630)]);
    let mut paths: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "log"))
        .collect();
    paths.sort();
    let limits = Limits::from_kmh(DEFAULT_SPEED_LIMIT_KMH, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH);
    let (mut files, mut count, mut failures) = (0, 0, 0);
    for path in &paths {
        let session = Session::parse(&std::fs::read_to_string(path).unwrap());
        let (said, _) = session.replay_with(&voice, limits);
        let report = evaluate(&session, &|_| &voice, &said);
        files += 1;
        count += said.iter().filter(|s| s.say.event == Event::Recompute).count();
        failures += report.failures.len();
        let name = path.file_name().unwrap().to_string_lossy();
        let mut previous: Option<Vec<V3>> = None;
        let mut ready_at = None;
        for tick in &session.ticks {
            if let RouteState::Ready(route) = &tick.snap.route
                && previous.as_ref().is_none_or(|old| old.as_slice() != route.points.as_slice())
            {
                ready_at = Some(tick.snap.time_ms);
                previous = Some(route.points.clone());
                println!(
                    "READY {name} gt={} n={} first={:.2},{:.2} last={:.2},{:.2}",
                    tick.snap.time_ms,
                    route.points.len(),
                    route.points[0][0],
                    route.points[0][1],
                    route.points[route.points.len() - 1][0],
                    route.points[route.points.len() - 1][1]
                );
            }
            for said in said.iter().filter(|s| s.run == tick.run && s.time_ms == tick.snap.time_ms) {
                if said.say.event == Event::Recompute {
                    println!(
                        "RECOMPUTE {name} gt={} delay={:?}",
                        said.time_ms,
                        ready_at.map(|r| said.time_ms.saturating_sub(r))
                    );
                }
            }
        }
        for failure in report.failures {
            println!("FAIL {name} {failure}");
        }
    }
    println!("SUMMARY files={files} recompute={count} failures={failures} voice={id}");
}
