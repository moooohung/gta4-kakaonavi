//! The voice data to ship: every voice named in `voices.tsv` has its archive, every archive holds every phrase
//! the composition uses, and every take of those phrases and every shared effect decodes. The data is not in
//! the repository, so these run only on request:
//! `PQPNAVI_VOICES=<voices dir> cargo test -p pqpnavi-core --test archives -- --ignored`.

use navpack::{Archive, effect, phrase};
use rodio::Source;
use std::path::PathBuf;

fn voices_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("PQPNAVI_VOICES").expect("PQPNAVI_VOICES names the voices directory"))
}

/// The decoded length of `mp3` in ms.
fn decoded_ms(audio: &[u8]) -> Result<u64, String> {
    let d = rodio::Decoder::new(std::io::Cursor::new(audio.to_vec())).map_err(|e| e.to_string())?;
    let per_ms = d.sample_rate().get() as u64 * d.channels().get() as u64;
    Ok(d.count() as u64 * 1000 / per_ms)
}

#[test]
#[ignore = "needs the voice data in PQPNAVI_VOICES"]
fn every_shipped_voice_holds_and_decodes_every_composed_phrase() {
    let dir = voices_dir();
    let tsv = std::fs::read_to_string(dir.join("voices.tsv")).unwrap();
    let mut named: Vec<String> = tsv.lines().filter_map(|l| l.split('\t').next()).map(str::to_owned).collect();
    let mut found: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "dlc"))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    named.sort();
    found.sort();
    assert!(!found.is_empty());
    assert_eq!(named, found, "voices.tsv and the archives disagree");

    // A voice without the call for attention says the cue without it (`navpack::compose`).
    let optional = [phrase::ATTENTION];
    // 김기사 has no climbing-lane phrase, so it would skip that warning; neither game marks climbing lanes yet.
    let known_gaps = [("20131001-00001", phrase::CLIMBING_LANE)];
    let mut failures = Vec::new();
    for id in &found {
        let archive = Archive::parse(std::fs::read(dir.join(format!("{id}.dlc"))).unwrap()).unwrap();
        for &p in phrase::COMPOSED {
            let takes = archive.takes(p);
            if takes.is_empty() && !optional.contains(&p) && !known_gaps.contains(&(id.as_str(), p)) {
                failures.push(format!("{id}: phrase {p} missing"));
            }
            for t in takes {
                match decoded_ms(archive.mp3(t).unwrap()) {
                    Ok(ms) if ms > 0 => {}
                    Ok(_) => failures.push(format!("{id}: take {t} decodes to nothing")),
                    Err(e) => failures.push(format!("{id}: take {t} does not decode: {e}")),
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "needs the voice data in PQPNAVI_VOICES"]
fn every_shared_effect_ships_and_decodes() {
    for name in effect::EFFECTS {
        let audio = std::fs::read(voices_dir().join("effects").join(format!("{name}.mp3"))).unwrap();
        assert!(decoded_ms(&audio).unwrap() > 0, "{name}");
    }
}
