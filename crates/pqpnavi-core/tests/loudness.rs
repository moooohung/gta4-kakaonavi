//! Every voice plays at the default woman voice's loudness, the shared effects at their own level beside it, and
//! nothing past full scale. The voice data is not in the repository, so this runs only on request:
//! `PQPNAVI_VOICES=<voices dir> cargo test --release -p pqpnavi-core --test loudness -- --ignored`.

use navpack::{Utterance, effect, phrase};
use pqpnavi_core::voice::{self, Effects, Voice};
use rodio::Source;
use std::path::PathBuf;

const WOMAN: &str = "snd_default_woman_kor";

/// Every phrase the guide composes that is said in one take, so what plays is that take.
fn phrases() -> impl Iterator<Item = u16> {
    phrase::COMPOSED.iter().copied().filter(|&p| !phrase::random_take(p))
}

fn voices_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("PQPNAVI_VOICES").expect("PQPNAVI_VOICES names the voices directory"))
}

/// Integrated loudness (LUFS) and sample peak of `source`.
fn measure(source: impl Source) -> (f64, f32) {
    let (channels, rate) = (source.channels().get(), source.sample_rate().get());
    let samples: Vec<f32> = source.collect();
    let mut meter = ebur128::EbuR128::new(channels.into(), rate, ebur128::Mode::I).unwrap();
    meter.add_frames_f32(&samples).unwrap();
    (meter.loudness_global().unwrap(), samples.iter().fold(0.0, |p, s| p.max(s.abs())))
}

fn decoded(mp3: &[u8]) -> rodio::Decoder<std::io::Cursor<Vec<u8>>> {
    rodio::Decoder::new(std::io::Cursor::new(mp3.to_vec())).unwrap()
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    (v[(n - 1) / 2] + v[n / 2]) / 2.0
}

/// The median loudness over `phrases` of `voice` as it plays, and the loudest sample it plays.
fn played(voice: &Voice, effects: &Effects) -> (f64, f32) {
    let (mut lufs, mut peak) = (Vec::new(), 0.0f32);
    for id in phrases() {
        for clip in voice.clips(&Utterance::from_ids(&[id]), effects) {
            let (l, p) = measure(clip.source().unwrap());
            lufs.push(l);
            peak = peak.max(p);
        }
    }
    (median(lufs), peak)
}

#[test]
#[ignore = "needs the voice data in PQPNAVI_VOICES"]
fn every_voice_plays_at_the_default_womans_loudness_within_full_scale() {
    let dir = voices_dir();
    let effects = Effects::load(&dir.join("effects"));
    let path = dir.join(format!("{WOMAN}.dlc"));
    let archive = navpack::Archive::parse(std::fs::read(&path).unwrap()).unwrap();
    // The woman voice's own audio, as the app plays it.
    let woman = median(phrases().map(|id| measure(decoded(archive.mp3(id).unwrap())).0).collect());
    let mut failures = Vec::new();
    for (id, name, path) in voice::list(&dir) {
        let v = Voice::load(&path, id.clone(), name.clone()).unwrap();
        let (lufs, peak) = played(&v, &effects);
        // Before, the voices spread from 1.9 LU below the woman voice to 4.9 LU above it.
        let tolerance = if id == WOMAN { 0.2 } else { 1.5 };
        println!("{id} {name}: {lufs:.1} LUFS, peak {peak:.3}");
        if (lufs - woman).abs() > tolerance || peak > 1.0 {
            failures.push(format!("{id} {name}: {lufs:.1} LUFS against {woman:.1}, peak {peak:.3}"));
        }
    }
    // The effects play as the app plays them beside the woman voice.
    let woman_voice = Voice::load(&path, WOMAN.into(), WOMAN.into()).unwrap();
    for name in effect::EFFECTS {
        let raw = measure(decoded(&std::fs::read(dir.join("effects").join(format!("{name}.mp3"))).unwrap()));
        let id = effect::id(name).unwrap();
        let clip = woman_voice.clips(&Utterance::from_ids(&[id]), &effects).remove(0);
        let (lufs, peak) = measure(clip.source().unwrap());
        if (lufs - raw.0).abs() > 0.2 || peak > 1.0 {
            failures.push(format!("effect {name}: {lufs:.1} LUFS against {:.1}, peak {peak:.3}", raw.0));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
