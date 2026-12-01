//! Checks the cues an in-game test series spoke (CUE lines of PqpNavi.log) against the car's actual turns.
//! Usage: cargo run --example cuecheck -- <PqpNavi.log> <voices dir> [unix time of the session's load line]

use pqpnavi::replay::{Session, evaluate};
use pqpnavi_core::guide::Phrasebook;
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
}
