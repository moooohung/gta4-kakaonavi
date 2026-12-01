//! Prints a voice archive's phrasebook (phrase id, longest take in ms) as the replay tests read it, and with
//! `--check` decodes every phrase to compare its decoded length with the one read from its frame headers.
//! Usage: cargo run --example phrasebook -- <voice.dlc> [--check]

use navpack::Archive;
use rodio::Source;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let archive = Archive::parse(std::fs::read(&args[1]).expect("archive")).expect("parse");
    let mut book: Vec<(u16, u32)> = archive.phrasebook().into_iter().collect();
    book.sort();
    if args.get(2).is_some_and(|a| a == "--check") {
        let mut worst = (0u16, 0i64);
        for &(id, _) in &book {
            for take in archive.takes(id) {
                let mp3 = archive.mp3(take).unwrap().to_vec();
                let header_ms = navpack::mp3_duration_ms(&mp3).unwrap() as i64;
                let d = rodio::Decoder::new_mp3(std::io::Cursor::new(mp3)).expect("decode");
                let (channels, rate) = (d.channels().get() as i64, d.sample_rate().get() as i64);
                let decoded_ms = d.count() as i64 * 1000 / (rate * channels);
                if (decoded_ms - header_ms).abs() > worst.1.abs() {
                    worst = (take, decoded_ms - header_ms);
                }
            }
        }
        println!("{} phrases; largest decoded-minus-header difference {} ms (phrase {})", book.len(), worst.1, worst.0);
        return;
    }
    for (id, ms) in book {
        println!("{id}\t{ms}");
    }
}
