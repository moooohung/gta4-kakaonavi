//! Checks the cues an in-game test series spoke (CUE lines of PqpNavi.log) against the car's actual turns.
//! Usage: cargo run --example cuecheck -- <PqpNavi.log> <voices dir> [unix time of the session's load line]

use navpack::Event;
use pqpnavi::replay::{Report, Session, evaluate};
use pqpnavi_core::guide::{Phrasebook, V3, dist2d};
use pqpnavi_core::voice::Voice;
use std::collections::HashMap;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&args[1]).expect("log");
    let text = match args.get(3) {
        Some(unix) => &text[text.find(&format!("unix={unix}")).expect("session")..],
        None => &text[text.rfind("==== PqpNavi").unwrap_or(0)..],
    };
    let text = &text[..text[1..].find("==== PqpNavi").map_or(text.len(), |i| i + 1)];
    let session = Session::parse(text);
    let mut voices: HashMap<String, Phrasebook> = HashMap::new();
    for (_, id) in &session.run_voices {
        if !voices.contains_key(id) {
            let path = Path::new(&args[2]).join(format!("{id}.dlc"));
            voices.insert(id.clone(), Voice::load(&path, id.clone(), id.clone()).expect("voice").book);
        }
    }
    let none = Phrasebook::new();
    let voice_of = |run: u32| -> &Phrasebook {
        session.run_voices.iter().find(|(r, _)| *r == run).map_or(&none, |(_, id)| &voices[id])
    };
    let report = evaluate(&session, &voice_of, &session.logged);
    for line in &report.lines {
        println!("{line}");
    }
    for (run, id) in &session.run_voices {
        println!("run {run}: voice {id}");
    }
    println!(
        "{} cues, {} junctions checked, {} skipped, {} failures",
        session.logged.len(),
        report.turns_checked,
        report.turns_skipped,
        report.failures.len()
    );
    verdicts(&session, &report);
}

/// The same pass marks as GTA 6's course runs (gtaVI course.rs): the car stopped within the arrive radius, 90% of
/// the ticks measured against a route are within `ON_ROUTE_M` of it (the game's own off-route distance) with at
/// least `MEASURED_SHARE` of the ticks measured, and every junction the car took on the route heard its last cue
/// `LEAD_MS` or more ahead.
fn verdicts(session: &Session, report: &Report) {
    const ON_ROUTE_M: f32 = 8.0;
    const MEASURED_SHARE: f32 = 0.8;
    const LEAD_MS: u32 = 4_000;
    let pass = |ok: bool| if ok { "PASS" } else { "FAIL" };
    let mut runs: Vec<u32> = session.ticks.iter().map(|t| t.run).collect();
    runs.dedup();
    for run in runs {
        let end = session.ends.iter().find(|e| e.run == run);
        let arrived = end.is_some_and(|e| e.reason == "arrived");
        let all = session.ticks.iter().filter(|t| t.run == run).count();
        let mut off: Vec<f32> =
            session.ticks.iter().filter(|t| t.run == run && t.off_route >= 0.0).map(|t| t.off_route).collect();
        off.sort_by(f32::total_cmp);
        let q = |f: f32| off.get(((off.len().max(1) - 1) as f32 * f).round() as usize).copied().unwrap_or(f32::NAN);
        let within = off.iter().filter(|&&d| d <= ON_ROUTE_M).count();
        let on_route = !off.is_empty()
            && within as f32 >= 0.9 * off.len() as f32
            && off.len() as f32 >= MEASURED_SHARE * all as f32;
        // The last cue of each junction is the one that started closest to it.
        let mut last: Vec<(V3, Event, u32)> = Vec::new();
        for &(_, node, event, lead) in report.leads.iter().filter(|l| l.0 == run) {
            match last.iter_mut().find(|(n, ..)| dist2d(*n, node) < 3.0) {
                Some(l) if lead < l.2 => *l = (node, event, lead),
                Some(_) => {}
                None => last.push((node, event, lead)),
            }
        }
        let wrong = report
            .failures
            .iter()
            .filter(|f| f.starts_with(&format!("run {run} ")) || f.starts_with(&format!("run {run}:")))
            .count();
        let early = last.iter().all(|l| l.2 >= LEAD_MS);
        println!(
            "run {run} verdict: arrival {} ({}); on-route {} (median {:.1} m, p90 {:.1} m, max {:.1} m; {} of {all} ticks \
             measured); guidance {} ({} junctions, {} with a last cue under {} s; {wrong} failures)",
            pass(arrived),
            end.map_or("no end".to_owned(), |e| format!("{} {:.1} m from the target", e.reason, e.dist)),
            pass(on_route),
            q(0.5),
            q(0.9),
            q(1.0),
            off.len(),
            pass(early && wrong == 0),
            last.len(),
            last.iter().filter(|l| l.2 < LEAD_MS).count(),
            LEAD_MS / 1000,
        );
        for (node, event, lead) in &last {
            println!("  {event:?} at {:.1},{:.1}: last cue {:.1} s ahead", node[0], node[1], *lead as f32 / 1000.0);
        }
    }
}
