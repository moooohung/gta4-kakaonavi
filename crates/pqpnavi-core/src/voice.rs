//! Voices (`voices/<id>.dlc`, the KakaoNavi app's archives, named in `voices/voices.tsv`), the sound effects
//! they share, and the speaker that plays composed utterances. Phrases stay MP3 in memory and are decoded
//! while they play.

use crate::guide::Phrasebook;
use navpack::{Archive, Event, Utterance, When, compose, effect, phrase};
use rodio::Source;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, mpsc};

/// The loudness every voice plays at: the default woman voice's (`snd_default_woman_kor`, -14.91) by `loudness`,
/// so the volume setting keeps its meaning for that voice, and the shared effects, played as they are, keep the
/// level the app gives them beside it.
const TARGET_LUFS: f64 = -14.9;
/// The phrases a voice's loudness is taken from, each in its first take: "이어서", "잠시 후", distances, left and
/// right, and the greetings.
const MEASURED: [u16; 8] = [100, 101, 102, 104, 300, 301, 900, 901];

pub struct Voice {
    pub id: String,
    pub name: String,
    archive: Arc<Archive>,
    pub book: Phrasebook,
    /// What the voice's audio is multiplied by to play at `TARGET_LUFS`, set once measured.
    gain: Gain,
}

/// A gain that may still be being measured.
type Gain = Arc<OnceLock<f32>>;

/// Settles a gain at 1 if its measurement ends without one.
struct Unmeasured(Gain);

impl Drop for Unmeasured {
    fn drop(&mut self) {
        let _ = self.0.set(1.0);
    }
}

/// The audio of one clip of an utterance and the gain it plays at.
pub struct Clip {
    audio: Vec<u8>,
    gain: Gain,
}

impl Clip {
    /// What the clip plays: its audio decoded at its gain, kept within full scale, after silence while its gain is
    /// still being measured.
    pub fn source(self) -> Result<impl Source + Send + 'static, String> {
        let decoder = rodio::Decoder::new(std::io::Cursor::new(self.audio)).map_err(|e| e.to_string())?;
        Ok(Limit::new(decoder, self.gain))
    }
}

/// A voice's loudness in LUFS: the median over `MEASURED` of each phrase's integrated loudness (EBU R 128).
fn loudness(archive: &Archive) -> Option<f64> {
    let mut each: Vec<f64> = MEASURED.iter().filter_map(|&id| integrated_lufs(archive.mp3(id)?)).collect();
    each.sort_by(f64::total_cmp);
    let n = each.len();
    (n > 0).then(|| (each[(n - 1) / 2] + each[n / 2]) / 2.0)
}

fn integrated_lufs(mp3: &[u8]) -> Option<f64> {
    let decoder = rodio::Decoder::new(std::io::Cursor::new(mp3.to_vec())).ok()?;
    let mode = ebur128::Mode::I;
    let mut meter = ebur128::EbuR128::new(decoder.channels().get().into(), decoder.sample_rate().get(), mode).ok()?;
    let samples: Vec<f32> = decoder.collect();
    meter.add_frames_f32(&samples).ok()?;
    meter.loudness_global().ok().filter(|l| l.is_finite())
}

/// `input` at `gain`, held within full scale: where a frame would pass it, the gain dips to just what that frame
/// allows, easing down over the `window` frames before it and back up over the `window` frames after.
struct Limit<S> {
    input: S,
    /// The gain until it is measured, then `gain`. The audio thread plays silence meanwhile rather than wait for
    /// it: a new cue clears the player, and that waits for the audio thread.
    pending: Option<Gain>,
    gain: f32,
    format: (rodio::ChannelCount, rodio::SampleRate),
    channels: usize,
    window: usize,
    /// Frames read, counting the silent ones that follow the end of the input.
    read: usize,
    ended: bool,
    /// The samples of the frames read and not yet played.
    samples: VecDeque<f32>,
    /// For each frame read and not yet played, the most it may be multiplied by.
    allowed: VecDeque<f32>,
    /// The least of the last `window` frames' `allowed`, kept as candidates (frame, allowed) in increasing order.
    least: VecDeque<(usize, f32)>,
    /// That least for each frame read and not yet played, and their sum.
    smoothed: VecDeque<f32>,
    sum: f64,
    frame: Vec<f32>,
    at: usize,
}

impl<S: Source> Limit<S> {
    fn new(input: S, gain: Gain) -> Limit<S> {
        let format = (input.channels(), input.sample_rate());
        let window = (format.1.get() / 100).max(1) as usize;
        Limit {
            input,
            pending: Some(gain),
            gain: 1.0,
            format,
            channels: format.0.get() as usize,
            window,
            read: 0,
            ended: false,
            samples: VecDeque::new(),
            allowed: VecDeque::new(),
            least: VecDeque::new(),
            smoothed: VecDeque::new(),
            sum: 0.0,
            frame: Vec::new(),
            at: 0,
        }
    }

    /// Reads the next frame, or a silent one past the end of the input; false once the input has none left.
    fn read_frame(&mut self) -> bool {
        let mut peak = 0.0f32;
        if !self.ended {
            match self.input.next() {
                Some(first) => {
                    let mut frame: Vec<f32> = vec![first];
                    frame.extend((1..self.channels).map(|_| self.input.next().unwrap_or(0.0)));
                    peak = frame.iter().fold(0.0f32, |p, s| p.max(s.abs())) * self.gain;
                    self.samples.extend(frame);
                }
                None => self.ended = true,
            }
        }
        let allowed = if peak > 1.0 { 1.0 / peak } else { 1.0 };
        while self.least.back().is_some_and(|&(_, a)| a >= allowed) {
            self.least.pop_back();
        }
        self.least.push_back((self.read, allowed));
        while self.least.front().is_some_and(|&(f, _)| f + self.window <= self.read) {
            self.least.pop_front();
        }
        let least = self.least[0].1;
        self.smoothed.push_back(least);
        self.sum += least as f64;
        self.allowed.push_back(allowed);
        self.read += 1;
        !self.ended
    }

    /// The next frame to play into `frame`; false once every frame has played.
    fn play_frame(&mut self) -> bool {
        if let Some(gain) = &self.pending {
            match gain.get() {
                Some(&gain) => {
                    self.gain = gain;
                    self.pending = None;
                }
                None => {
                    self.frame.clear();
                    self.frame.resize(self.channels, 0.0);
                    self.at = 0;
                    return true;
                }
            }
        }
        while self.allowed.len() < self.window {
            if !self.read_frame() && self.samples.is_empty() {
                return false;
            }
        }
        if self.samples.is_empty() {
            return false;
        }
        // Each of the `window` leasts averaged spans this frame, so their mean is no more than it allows.
        let allowed = self.allowed.pop_front().unwrap_or(1.0);
        let gain = self.gain * (self.sum / self.window as f64).min(allowed as f64) as f32;
        self.sum -= self.smoothed.pop_front().unwrap_or(0.0) as f64;
        self.frame.clear();
        // The clamp only takes up the rounding of the product.
        let frame = self.samples.drain(..self.channels).map(|s| (s * gain).clamp(-1.0, 1.0));
        self.frame.extend(frame);
        self.at = 0;
        true
    }
}

impl<S: Source> Iterator for Limit<S> {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<rodio::Sample> {
        if self.at == self.frame.len() && !self.play_frame() {
            return None;
        }
        self.at += 1;
        Some(self.frame[self.at - 1])
    }
}

impl<S: Source> Source for Limit<S> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.format.0
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.format.1
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.input.total_duration()
    }
}

/// A random index below `n` (n > 0).
pub fn random(n: usize) -> usize {
    use std::hash::BuildHasher;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seed = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    (std::collections::hash_map::RandomState::new().hash_one(seed) % n as u64) as usize
}

impl Voice {
    /// Reads the voice's archive; its gain is measured meanwhile on a thread of its own, since decoding its long
    /// greetings takes several times as long as the read, and the game thread never waits for it.
    pub fn load(path: &Path, id: String, name: String) -> Result<Voice, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let archive = Archive::parse(bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Voice::measured_by(id, name, archive, |a| {
            loudness(a).map_or(1.0, |lufs| 10f64.powf((TARGET_LUFS - lufs) / 20.0) as f32)
        }))
    }

    /// The voice of `archive`, its gain found by `measure` on a thread of its own.
    fn measured_by(
        id: String,
        name: String,
        archive: Archive,
        measure: impl FnOnce(&Archive) -> f32 + Send + 'static,
    ) -> Voice {
        let archive = Arc::new(archive);
        let book = archive.phrasebook();
        let gain = Gain::default();
        let (measured, settled) = (archive.clone(), Unmeasured(gain.clone()));
        let spawned = std::thread::Builder::new().name("PqpNavi loudness".into()).spawn(move || {
            let _ = settled.0.set(measure(&measured));
        });
        if let Err(e) = spawned {
            crate::log!("voice {id}: loudness not measured: {e}");
        }
        Voice { id, name, archive, book, gain }
    }

    /// The audio of every clip of `u`: phrases in the take composed (a random one for those the app says so, the
    /// first the voice has for a phrase's own id) at the voice's gain, effects from `effects` as they are.
    pub fn clips(&self, u: &Utterance, effects: &Effects) -> Vec<Clip> {
        u.ids()
            .iter()
            .filter_map(|&id| match effects.clips.get(&id) {
                Some((audio, _)) => Some(Clip { audio: audio.clone(), gain: Arc::new(OnceLock::from(1.0)) }),
                None => {
                    let takes = self.archive.takes(id);
                    let pick = if phrase::random_take(id) { random(takes.len().max(1)) } else { 0 };
                    let audio = takes.get(pick).and_then(|&t| self.archive.mp3(t))?.to_vec();
                    Some(Clip { audio, gain: self.gain.clone() })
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

    /// Stops what plays.
    pub fn stop(&self) {
        self.player.clear();
    }

    /// Stops what plays and plays `clips` back to back.
    pub fn play(&self, clips: Vec<Clip>, volume: f32) {
        self.player.clear();
        self.player.set_volume(volume);
        for clip in clips {
            match clip.source() {
                Ok(s) => self.player.append(s),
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

    /// An archive of phrase 101 alone: one silent MPEG-1 layer III frame (128 kbit/s, 44.1 kHz).
    fn one_phrase_archive() -> Archive {
        let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
        frame.resize(417, 0);
        let mut bytes = vec![0, 1, 0, 101];
        bytes.extend(12u32.to_be_bytes());
        bytes.extend((frame.len() as u32).to_be_bytes());
        bytes.extend(frame);
        Archive::parse(bytes).unwrap()
    }

    #[test]
    fn a_voice_hands_out_its_clips_while_its_loudness_is_still_being_measured() {
        // GTA IV previews a voice the frame it loads it: the clips must not wait for the measurement there.
        let (release, measuring) = mpsc::channel::<()>();
        let voice = Voice::measured_by("v".into(), "v".into(), one_phrase_archive(), move |_| {
            let _ = measuring.recv();
            2.0
        });
        let (done, clips) = mpsc::channel();
        std::thread::spawn(move || done.send(voice.clips(&Utterance::from_ids(&[101]), &Effects::default()).len()));
        let handed = clips.recv_timeout(std::time::Duration::from_secs(2));
        let _ = release.send(());
        assert_eq!(handed, Ok(1));
    }

    #[test]
    fn a_clip_asked_for_before_its_gain_is_measured_plays_silence_and_then_all_of_itself_at_that_gain() {
        let gain = Gain::default();
        let clip = rodio::buffer::SamplesBuffer::new(NonZero::new(1).unwrap(), NonZero::new(1000).unwrap(), [0.2; 100]);
        let mut source = Limit::new(clip, gain.clone());
        let waiting: Vec<f32> = (&mut source).take(10).collect();
        let _ = gain.set(2.0);
        let played: Vec<f32> = source.collect();
        assert_eq!(waiting, [0.0; 10]);
        assert_eq!(played.len(), 100);
        assert!(played.iter().all(|s| (s - 0.4).abs() < 1e-6), "{played:?}");
    }

    #[test]
    fn a_new_cue_stops_one_still_waiting_for_its_voices_gain_at_once() {
        // GTA IV plays cues from the game's frame, and a new cue first clears the player, which waits for the audio
        // thread to drop what plays.
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let (player, mut out) = rodio::Player::new();
        let speaker = Speaker { player };
        let gain = Gain::default();
        let clip = rodio::buffer::SamplesBuffer::new(NonZero::new(1).unwrap(), NonZero::new(1000).unwrap(), [0.2; 100]);
        speaker.player.append(Limit::new(clip, gain.clone()));
        speaker.player.play();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            while !stopped.load(Relaxed) {
                out.next();
            }
        });
        let (done, cleared) = mpsc::channel();
        std::thread::spawn(move || {
            speaker.play(Vec::new(), 1.0);
            let _ = done.send(());
        });
        let waited = cleared.recv_timeout(std::time::Duration::from_secs(2));
        stop.store(true, Relaxed);
        let _ = gain.set(1.0);
        assert_eq!(waited, Ok(()));
    }

    #[test]
    fn a_voice_whose_measurement_fails_plays_as_it_is() {
        let voice = Voice::measured_by("v".into(), "v".into(), one_phrase_archive(), |_| panic!("no loudness"));
        assert_eq!(*voice.gain.wait(), 1.0);
    }

    #[test]
    fn a_boosted_clip_plays_within_full_scale_and_at_its_gain_away_from_its_peaks() {
        // 10 ms is 10 frames at 1 kHz. Doubled, a stretch at 0.9 would play at 1.8.
        let level = |i: usize| if (500..600).contains(&i) { 0.9 } else { 0.2 };
        let samples: Vec<f32> = (0..1100).map(|i| if i % 2 == 0 { level(i) } else { -level(i) }).collect();
        let clip = rodio::buffer::SamplesBuffer::new(NonZero::new(1).unwrap(), NonZero::new(1000).unwrap(), samples);
        let played: Vec<f32> = Limit::new(clip, Arc::new(OnceLock::from(2.0))).collect();
        assert_eq!(played.len(), 1100);
        assert!(played.iter().all(|s| s.abs() <= 1.0), "{played:?}");
        let far: Vec<usize> = (0..1100).filter(|&i| !(480..620).contains(&i)).collect();
        assert!(far.iter().all(|&i| (played[i].abs() - 0.4).abs() < 1e-6), "{played:?}");
        assert!(played[520..580].iter().all(|s| (s.abs() - 1.0).abs() < 1e-5), "{:?}", &played[500..600]);
    }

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
