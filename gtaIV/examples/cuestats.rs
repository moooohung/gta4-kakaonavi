//! How busy the guide keeps the speaker over the recorded test drives, and how each "왼쪽/오른쪽 도로" cue
//! compares with the route's bend and the car's turn there.
//! Usage: cargo run --example cuestats -- [voice id, default snd_default_woman_kor]; CUESTATS_SPEEDUP=2 replays
//! the drives twice as fast.

use navpack::{Event, effect};
use pqpnavi::replay::Session;
use pqpnavi_core::guide::{Phrasebook, RouteState, cumulative, dist2d, maneuvers};
use std::path::Path;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let id = std::env::args().nth(1).unwrap_or("snd_default_woman_kor".into());
    let mut voice: Phrasebook = std::fs::read_to_string(root.join("tests/data/voices").join(format!("{id}.tsv")))
        .unwrap()
        .lines()
        .filter_map(|l| {
            let (id, ms) = l.split_once('\t')?;
            Some((id.parse().ok()?, ms.parse().ok()?))
        })
        .collect();
    voice.extend([(effect::ARRIVE, 760), (effect::START, 1540), (effect::LAST_STAGE, 630)]);
    let mut paths: Vec<_> = std::fs::read_dir(root.join("tests/data"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "log"))
        .collect();
    paths.sort();

    let (mut drive_ms, mut talk_ms, mut cues) = (0u64, 0u64, 0usize);
    // Seconds spoken per event, stage cues apart.
    let mut by_event: std::collections::BTreeMap<String, usize> = Default::default();
    let mut gaps: Vec<f32> = Vec::new();
    for path in &paths {
        let mut session = Session::parse(&std::fs::read_to_string(path).unwrap());
        // The same drives at `speedup` times the AI's speed, as a player drives.
        let speedup: f32 = std::env::var("CUESTATS_SPEEDUP").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let t0 = session.ticks.first().map_or(0, |t| t.snap.time_ms);
        for t in &mut session.ticks {
            t.snap.time_ms = t0 + ((t.snap.time_ms - t0) as f32 / speedup) as u32;
            t.snap.speed *= speedup;
        }
        for e in &mut session.ends {
            e.time_ms = t0 + (e.time_ms.saturating_sub(t0) as f32 / speedup) as u32;
        }
        let (said, _) = session.replay(&voice);
        let mut runs: Vec<u32> = session.ticks.iter().map(|t| t.run).filter(|&r| r > 0).collect();
        runs.dedup();
        for run in runs {
            let ticks: Vec<_> = session.ticks.iter().filter(|t| t.run == run).collect();
            let span = ticks.last().unwrap().snap.time_ms - ticks[0].snap.time_ms;
            let run_said: Vec<_> = said.iter().filter(|s| s.run == run).collect();
            drive_ms += span as u64;
            talk_ms += run_said.iter().map(|s| s.say.duration_ms as u64).sum::<u64>();
            cues += run_said.len();
            for s in &run_said {
                let stage = if s.say.at_m.is_some() { "@stage" } else { "" };
                *by_event.entry(format!("{:?}{stage}", s.say.event)).or_default() += s.say.duration_ms as usize / 1000;
            }
            if let Some(RouteState::Ready(route)) =
                ticks.iter().map(|t| &t.snap.route).find(|r| matches!(r, RouteState::Ready(_)))
            {
                let cum = cumulative(&route.points);
                let mans = maneuvers(route, |id| voice.contains_key(&id));
                gaps.extend(mans.windows(2).map(|w| cum[w[1].index] - cum[w[0].index]));
            }
        }
        for s in said.iter().filter(|s| matches!(s.say.event, Event::KeepLeft | Event::KeepRight)) {
            let (Some(node), None) = (s.say.node, s.say.at_m) else { continue };
            let ticks: Vec<_> =
                session.ticks.iter().filter(|t| t.run == s.run && t.snap.time_ms >= s.time_ms).collect();
            let Some(i) = (0..ticks.len())
                .filter(|&i| dist2d(ticks[i].snap.pos, node) < 15.0)
                .min_by(|&a, &b| dist2d(ticks[a].snap.pos, node).total_cmp(&dist2d(ticks[b].snap.pos, node)))
            else {
                continue;
            };
            let at_dist = |from: usize, forward: bool| {
                let mut j = from;
                while dist2d(ticks[j].snap.pos, ticks[from].snap.pos) < 30.0 {
                    match forward {
                        true if j + 1 < ticks.len() => j += 1,
                        false if j > 0 => j -= 1,
                        _ => break,
                    }
                }
                ticks[j].snap.heading_deg
            };
            let car = ((at_dist(i, true) - at_dist(i, false)) + 540.0).rem_euclid(360.0) - 180.0;
            let route = match &ticks[0].snap.route {
                RouteState::Ready(r) => r,
                _ => continue,
            };
            let m = maneuvers(route, |id| voice.contains_key(&id)).into_iter().find(|m| dist2d(m.node, node) < 1.0);
            println!(
                "{} run {} {:?} at {:.0},{:.0}: route bends {:+.0}, car turned {car:+.0}",
                path.file_name().unwrap().to_string_lossy(),
                s.run,
                s.say.event,
                node[0],
                node[1],
                m.map_or(f32::NAN, |m| m.turn_deg)
            );
        }
    }
    gaps.sort_by(f32::total_cmp);
    let share = |m: f32| gaps.iter().filter(|&&g| g <= m).count() as f32 / gaps.len().max(1) as f32 * 100.0;
    println!(
        "{cues} cues in {:.0} s of driving: one every {:.1} s, talking {:.0}% of the time",
        drive_ms as f32 / 1000.0,
        drive_ms as f32 / 1000.0 / cues.max(1) as f32,
        talk_ms as f32 / drive_ms.max(1) as f32 * 100.0
    );
    println!("{by_event:?}");
    println!(
        "{} gaps between maneuvers: {:.0}% within 60 m, {:.0}% within 120 m, median {:.0} m",
        gaps.len(),
        share(60.0),
        share(120.0),
        gaps.get(gaps.len() / 2).copied().unwrap_or(0.0)
    );
}
