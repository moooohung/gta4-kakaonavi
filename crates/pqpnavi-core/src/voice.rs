//! Voices (`voices/<id>.dlc`, the KakaoNavi app's archives, named in `voices/voices.tsv`), the sound effects
//! they share, and the speaker that plays composed utterances. Phrases stay MP3 in memory and are decoded
//! while they play.

use crate::guide::Phrasebook;
use navpack::{Archive, Event, Utterance, When, compose, effect, phrase};
use rodio::Source;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

pub struct Voice {
    pub id: String,
    pub name: String,
    archive: Archive,
    pub book: Phrasebook,
}

/// A random index below `n` (n > 0).
pub fn random(n: usize) -> usize {
    use std::hash::BuildHasher;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seed = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    (std::collections::hash_map::RandomState::new().hash_one(seed) % n as u64) as usize
}

impl Voice {
    pub fn load(path: &Path, id: String, name: String) -> Result<Voice, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let archive = Archive::parse(bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        let book = archive.phrasebook();
        Ok(Voice { id, name, archive, book })
    }

    /// The audio of every clip of `u`: phrases in the take composed (a random one for those the app says so, the
    /// first the voice has for a phrase's own id), effects from `effects`.
    pub fn clips(&self, u: &Utterance, effects: &Effects) -> Vec<Vec<u8>> {
        u.ids()
            .iter()
            .filter_map(|&id| match effects.clips.get(&id) {
                Some((audio, _)) => Some(audio.clone()),
                None => {
                    let takes = self.archive.takes(id);
                    let pick = if phrase::random_take(id) { random(takes.len().max(1)) } else { 0 };
                    takes.get(pick).and_then(|&t| self.archive.mp3(t)).map(<[u8]>::to_vec)
                }
            })
            .collect()
    }

    /// The phrasebook the guide composes from: the voice's phrases and the shared effects.
    pub fn phrasebook(&self, effects: &Effects) -> Phrasebook {
        let mut book = self.book.clone();
        book.extend(effects.clips.iter().map(|(&id, &(_, ms))| (id, ms)));
        book
    }

    /// What the voice says when it is picked: its start phrase.
    pub fn preview(&self) -> Option<Utterance> {
        compose(Event::Start, When::Now, |id| self.book.contains_key(&id))
    }
}

/// The sound effects shared by the voices (`voices/effects/<name>.<ext>`, see `navpack::effect`), by effect id,
/// with their length.
#[derive(Default)]
pub struct Effects {
    clips: HashMap<u16, (Vec<u8>, u32)>,
}

impl Effects {
    /// Loads the effects found in `dir`; each is short, so it is decoded once to measure it.
    pub fn load(dir: &Path) -> Effects {
        let mut clips = HashMap::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let Some(id) = path.file_stem().and_then(|s| effect::id(&s.to_string_lossy())) else { continue };
            let measured = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|audio| {
                let d = rodio::Decoder::new(std::io::Cursor::new(audio.clone())).map_err(|e| e.to_string())?;
                let per_ms = d.sample_rate().get() as u64 * d.channels().get() as u64;
                Ok((audio, (d.count() as u64 * 1000 / per_ms) as u32))
            });
            match measured {
                Ok(clip) => {
                    clips.insert(id, clip);
                }
                Err(e) => crate::log!("effect {} not loaded: {e}", path.display()),
            }
        }
        Effects { clips }
    }

    pub fn loaded(&self) -> usize {
        self.clips.len()
    }
}

/// Installed voices in `voices` as (id, display name, archive), by id; the name falls back to the id.
pub fn list(voices: &Path) -> Vec<(String, String, PathBuf)> {
    let names = std::fs::read_to_string(voices.join("voices.tsv")).unwrap_or_default();
    let name_of = |id: &str| {
        names.lines().find_map(|l| l.split_once('\t').filter(|(i, _)| *i == id).map(|(_, n)| n.trim().to_owned()))
    };
    let mut out: Vec<(String, String, PathBuf)> = std::fs::read_dir(voices)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "dlc"))
        .filter_map(|p| {
            let id = p.file_stem()?.to_string_lossy().into_owned();
            let name = name_of(&id).unwrap_or_else(|| id.clone());
            Some((id, name, p))
        })
        .collect();
    out.sort();
    out
}

/// Plays one utterance at a time on the default output device.
pub struct Speaker {
    player: rodio::Player,
}

impl Speaker {
    /// Opens the device on a thread of its own, which keeps the device sink alive for the life of the game.
    pub fn open() -> Result<Speaker, String> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("PqpNavi audio".into())
            .spawn(move || match rodio::DeviceSinkBuilder::open_default_sink() {
                Ok(sink) => {
                    let _ = tx.send(Ok(rodio::Player::connect_new(sink.mixer())));
                    loop {
                        std::thread::park();
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                }
            })
            .map_err(|e| e.to_string())?;
        let player = rx.recv().map_err(|e| e.to_string())??;
        Ok(Speaker { player })
    }

    /// Changes the volume of what plays now and after.
    pub fn set_volume(&self, volume: f32) {
        self.player.set_volume(volume);
    }

    /// Holds what plays where it is, until `resume`.
    pub fn pause(&self) {
        self.player.pause();
    }

    pub fn resume(&self) {
        self.player.play();
    }

    /// Stops what plays and plays `clips` back to back.
    pub fn play(&self, clips: Vec<Vec<u8>>, volume: f32) {
        self.player.clear();
        self.player.set_volume(volume);
        for clip in clips {
            match rodio::Decoder::new(std::io::Cursor::new(clip)) {
                Ok(d) => self.player.append(d),
                Err(e) => crate::log!("audio: clip not decodable: {e}"),
            }
        }
        self.player.play();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZero;

    #[test]
    fn a_cue_paused_midway_plays_on_from_where_it_stopped() {
        let (player, mut out) = rodio::Player::new();
        let speaker = Speaker { player };
        let clip =
            rodio::buffer::SamplesBuffer::new(NonZero::new(1).unwrap(), NonZero::new(1000).unwrap(), [1.0; 1000]);
        speaker.player.append(clip);
        speaker.player.play();
        let mut heard = |samples| (&mut out).take(samples).filter(|&s| s != 0.0).count();
        let before = heard(300);
        speaker.pause();
        let during = heard(500);
        speaker.resume();
        let after = heard(1000);
        // The pause takes hold within one of the player's 5 ms control periods.
        assert!(during <= 5, "{during} samples heard while paused");
        assert_eq!(before + during + after, 1000, "{before} + {during} + {after}");
    }
}
