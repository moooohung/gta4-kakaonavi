//! The worker thread: waits for the title image, then reads the game ten times a second, runs the brain and
//! speaks its cues in the voice of the car the player drives.

use crate::autodrive::{AutoDrive, Seen};
use crate::gps::{self, Slot};
use crate::mem::{self, Image};
use crate::navi::{Brain, Car, Frame, cue_text, frame_line, route_line};
use crate::offsets::gps::SLOT_COUNT;
use crate::testpad;
use crate::world::{self, Player};
use crate::{probe, profile};
use pqpnavi_core::guide::{Phrasebook, RoadPoint, V3, dist2d};
use pqpnavi_core::log;
use pqpnavi_core::settings::Settings;
use pqpnavi_core::voice::{self, Effects, Speaker, Voice};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(100);
const IMAGE_POLL: Duration = Duration::from_millis(500);
/// Speed is the car's displacement over at least this long, so one late frame does not spike it.
const SPEED_WINDOW_MS: u32 = 400;
/// A longer gap between samples (a loading screen, a teleport) restarts the measurement.
const SPEED_GAP_MS: u32 = 2_000;
/// Route nodes in regions not yet streamed in are read again at most this often.
const ROADS_REFRESH_MS: u32 = 5_000;

static STOP: AtomicBool = AtomicBool::new(false);

/// Where the test pad is in a test run.
#[derive(Clone, Copy, PartialEq)]
enum PadPhase {
    /// Pressing A until the player ped exists, then Auto Drive for `autodrive_ms` (if set), or waiting
    /// `probe_after_ms` (if set) before the probe moves.
    FirstScreen {
        probe_after_ms: Option<u32>,
        autodrive_ms: Option<u32>,
    },
    WaitProbe {
        start_at: u32,
    },
    Probe {
        start_at: u32,
    },
    AutoDrive(AutoDrive),
    Done,
}

/// Called on DLL_PROCESS_DETACH: the worker ends and the game's GPS voice is given back.
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
    gps::unmute();
}

/// The folder `tools/PqpNavi-test.bat` keeps its state in, beside the game; `pending` in it holds the token of the
/// run whose test files are in place.
const RUNNER_STATE: &str = "_pqpnavi-test";
const RUN_TOKEN_VAR: &str = "PQPNAVI_TEST_RUN";

/// How this game was started, as far as PqpNavi's test behaviour goes.
#[derive(Debug, PartialEq)]
enum Launch {
    Normal,
    /// Started by the runner's supervisor: its token is in this process's environment and in the pending mark.
    Test,
    /// A run's test files are in place, but this game was not started by that run: PqpNavi stays off.
    LeftoverTest,
}

/// `token` is this process's `PQPNAVI_TEST_RUN`, `pending` the runner's pending mark, when they exist.
fn launch(token: Option<&str>, pending: Option<&str>) -> Launch {
    match (pending.map(str::trim), token.map(str::trim)) {
        (None, _) => Launch::Normal,
        (Some(mark), Some(token)) if !mark.is_empty() && mark == token => Launch::Test,
        (Some(_), _) => Launch::LeftoverTest,
    }
}

/// `PqpNavi.test.ini`, read only in a game the runner started: probe dumps, the search for the game's clock, a
/// trace of every tick, the voices folder, the test pad that gets past the first screen, and when after the
/// player appears it makes its probe moves, or how long the game's Auto Drive drives (autodrive.rs); the game's
/// own turn data logged raw; and when the run ends itself at the latest.
struct TestIni {
    probe_every_ms: Option<u32>,
    clock_scan: bool,
    trace: bool,
    voices: Option<PathBuf>,
    pass_first_screen: bool,
    pad_probe_after_ms: Option<u32>,
    autodrive_ms: Option<u32>,
    turns: bool,
    run_limit_ms: Option<u32>,
}

impl TestIni {
    const OFF: TestIni = TestIni {
        probe_every_ms: None,
        clock_scan: false,
        trace: false,
        voices: None,
        pass_first_screen: false,
        pad_probe_after_ms: None,
        autodrive_ms: None,
        turns: false,
        run_limit_ms: None,
    };

    fn load(path: &Path) -> TestIni {
        let Ok(text) = std::fs::read_to_string(path) else { return TestIni::OFF };
        let get = |key: &str| {
            text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()))
        };
        TestIni {
            probe_every_ms: Some(get("probe_every_ms").and_then(|v| v.parse().ok()).unwrap_or(5_000)),
            clock_scan: get("clock_scan") == Some("1"),
            trace: get("trace") != Some("0"),
            voices: get("voices").map(PathBuf::from),
            pass_first_screen: get("pass_first_screen") != Some("0"),
            pad_probe_after_ms: get("pad_probe_after_ms").and_then(|v| v.parse().ok()),
            autodrive_ms: get("autodrive_s").and_then(|v| v.parse::<u32>().ok()).map(|s| s * 1000),
            turns: get("turns") == Some("1"),
            run_limit_ms: get("run_limit_s").and_then(|v| v.parse::<u32>().ok()).map(|s| s * 1000),
        }
    }
}

fn module_dir(module: usize) -> PathBuf {
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(module as _, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    PathBuf::from(String::from_utf16_lossy(&buf[..len])).with_file_name("")
}

pub fn run(module: usize) {
    let dir = module_dir(module);
    log::open(&dir.join("PqpNavi.log"));
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    log!("==== PqpNavi6 {} loaded, unix={unix}, dir={}", env!("CARGO_PKG_VERSION"), dir.display());
    let token = std::env::var(RUN_TOKEN_VAR).ok();
    let pending = std::fs::read_to_string(dir.join(RUNNER_STATE).join("pending")).ok();
    let test = match launch(token.as_deref(), pending.as_deref()) {
        Launch::Normal => TestIni::OFF,
        Launch::Test => {
            log!("test run started by tools/PqpNavi-test.bat");
            TestIni::load(&dir.join("PqpNavi.test.ini"))
        }
        Launch::LeftoverTest => {
            log!(
                "test files of an unfinished test run are in place, but the runner did not start this game; PqpNavi stays off"
            );
            return;
        }
    };
    let started = Instant::now();
    let img = loop {
        if STOP.load(Ordering::Relaxed) {
            return;
        }
        if let Some(img) = mem::find_image() {
            break img;
        }
        std::thread::sleep(IMAGE_POLL);
    };
    log!("IMAGE {} base={:X} size={:X} after {} ms", img.name, img.base, img.size, started.elapsed().as_millis());
    let mut probe = test.probe_every_ms.map(|every| probe::Probe::new(every, test.clock_scan, &img, 0));
    let mut navi: Option<Navi> = None;
    let voices = test.voices.clone().unwrap_or_else(|| dir.join("PqpNavi").join("voices"));
    let clock = Instant::now();
    let mut pad = match test.pass_first_screen {
        true => PadPhase::FirstScreen { probe_after_ms: test.pad_probe_after_ms, autodrive_ms: test.autodrive_ms },
        false => PadPhase::Done,
    };
    let mut turns = test.turns.then(probe::TurnLog::default);
    while !STOP.load(Ordering::Relaxed) {
        std::thread::sleep(TICK);
        let now = clock.elapsed().as_millis() as u32;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if test.run_limit_ms.is_some_and(|limit| now >= limit) {
                end_game(&format!("the run reached run_limit_s ({} s)", now / 1000));
            }
            if pad != PadPhase::Done {
                pad = test_pad(&img, pad, now);
            }
            if let Some(p) = &mut probe {
                p.tick(&img, now);
            }
            if let Some(t) = &mut turns {
                t.tick(&img, now);
            }
            let Some(player) = world::player(&img) else { return };
            navi.get_or_insert_with(|| Navi::start(&dir.join("PqpNavi.ini"), &voices, test.trace))
                .tick(&img, &player, now);
        }));
        if r.is_err() {
            log!("worker panicked; PqpNavi disabled");
            testpad::set(None);
            gps::unmute();
            return;
        }
    }
    gps::unmute();
}

/// Moves the test pad on: A until the first screen gives way to the player ped (the first screen has none),
/// then the probe moves, each logged with the player's position and heading row so they can be read against
/// the clocks and the walk.
fn test_pad(img: &Image, phase: PadPhase, now: u32) -> PadPhase {
    let player = world::player(img);
    let next = match phase {
        PadPhase::FirstScreen { probe_after_ms, autodrive_ms } if player.is_some() => {
            log!("TESTPAD gt={now} player ped present; first screen passed");
            match (autodrive_ms, probe_after_ms) {
                (Some(ms), _) => PadPhase::AutoDrive(AutoDrive::new(now, ms)),
                (None, Some(after)) => PadPhase::WaitProbe { start_at: now + after },
                (None, None) => PadPhase::Done,
            }
        }
        PadPhase::AutoDrive(mut drive) => {
            let seen = player.as_ref().map(|p| Seen {
                in_car: p.vehicle.is_some(),
                pos: p.vehicle.as_ref().map_or(p.pos, |v| v.pos),
                route: (0..SLOT_COUNT).any(|i| gps::read_slot(img, i).is_some_and(|s| s.ready())),
            });
            let step = drive.tick(now, seen);
            testpad::set(Some(step.pad));
            if let Some(note) = &step.note {
                log!("AUTODRIVE gt={now} {note}");
            }
            if let Some(end) = &step.end {
                end_game(end);
            }
            PadPhase::AutoDrive(drive)
        }
        PadPhase::FirstScreen { .. } => {
            testpad::set(Some(testpad::first_screen(now)));
            return phase;
        }
        PadPhase::WaitProbe { start_at } if now >= start_at => PadPhase::Probe { start_at },
        PadPhase::Probe { start_at } => match testpad::probe_moves(now - start_at) {
            None => PadPhase::Done,
            Some((name, held)) => {
                let in_car = player.as_ref().is_some_and(|p| p.vehicle.is_some());
                testpad::set(Some(if in_car { held.driving() } else { held }));
                if let (Some(n), Some(p)) = (name, &player) {
                    let axes = [0x40, 0x50].map(|o| mem::v3(p.ped + o).unwrap_or_default());
                    log!(
                        "TESTPAD gt={now} move={n} in_car={} pos={:.2},{:.2},{:.2} cell={:?} fwd_hdg={:.1} right_hdg={:.1}",
                        in_car as u8,
                        p.pos[0],
                        p.pos[1],
                        p.pos[2],
                        world::cell(p.ped),
                        world::heading_deg(axes[1]),
                        world::heading_deg(axes[0])
                    );
                }
                PadPhase::Probe { start_at }
            }
        },
        other => other,
    };
    if matches!(next, PadPhase::Done | PadPhase::WaitProbe { .. }) {
        testpad::set(None);
    }
    if next == PadPhase::Done && phase != PadPhase::Done {
        log!("TESTPAD gt={now} done; pad disconnected");
    }
    next
}

/// Ends a test run's game without saving: Foxhound first when it started this process (so it does not come back
/// to its window), then this process. The runner, which waits for both, then puts the user's files and saves back.
fn end_game(why: &str) -> ! {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    log!("RUN END {why}; ending the game so the runner restores the user's files");
    testpad::set(None);
    gps::unmute();
    match parent_process() {
        Some((pid, name)) if name.eq_ignore_ascii_case("Foxhound.exe") => {
            let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
            let ended = !h.is_null() && unsafe { TerminateProcess(h, 0) } != 0;
            if !h.is_null() {
                unsafe { CloseHandle(h) };
            }
            log!("RUN END parent {name} pid={pid} ended={ended}");
        }
        other => log!("RUN END parent {other:?} left running"),
    }
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    unreachable!("TerminateProcess on the current process returned")
}

/// This process's parent: its id and executable name.
fn parent_process() -> Option<(u32, String)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut entries = Vec::new();
    let mut e: PROCESSENTRY32W = unsafe { core::mem::zeroed() };
    e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut ok = unsafe { Process32FirstW(snap, &mut e) } != 0;
    while ok {
        let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
        entries.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..len])));
        ok = unsafe { Process32NextW(snap, &mut e) } != 0;
    }
    unsafe { CloseHandle(snap) };
    let me = unsafe { GetCurrentProcessId() };
    let parent = entries.iter().find(|(pid, _, _)| *pid == me)?.1;
    entries.into_iter().find(|(pid, _, _)| *pid == parent).map(|(pid, _, name)| (pid, name))
}

fn game_focused() -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    pid == unsafe { GetCurrentProcessId() }
}

fn key_down(vk: i32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0
}

/// The car's speed from its recent positions (the speed field in `CVehicle` is not located yet).
#[derive(Default)]
struct Motion {
    samples: VecDeque<(u32, V3)>,
}

impl Motion {
    fn speed(&mut self, now: u32, pos: V3) -> f32 {
        if self.samples.back().is_some_and(|&(t, _)| now.wrapping_sub(t) > SPEED_GAP_MS) {
            self.samples.clear();
        }
        self.samples.push_back((now, pos));
        while self.samples.len() > 2 && now.wrapping_sub(self.samples[1].0) >= SPEED_WINDOW_MS {
            self.samples.pop_front();
        }
        let (t0, p0) = self.samples[0];
        let dt = now.wrapping_sub(t0);
        if dt == 0 {
            return 0.0;
        }
        let dz = pos[2] - p0[2];
        (dist2d(pos, p0).powi(2) + dz * dz).sqrt() * 1000.0 / dt as f32
    }
}

/// Road data for one slot's route, kept while its nodes stay the same; nodes in regions not streamed in yet
/// are read again every `ROADS_REFRESH_MS`.
#[derive(Default)]
struct SlotRoads {
    nodes: Vec<u32>,
    roads: Vec<RoadPoint>,
    complete: bool,
    read_at: u32,
}

impl SlotRoads {
    fn update(&mut self, img: &Image, nodes: &[u32], now: u32) -> bool {
        let stale = !self.complete && now.wrapping_sub(self.read_at) >= ROADS_REFRESH_MS;
        if self.nodes == nodes && !stale {
            return false;
        }
        (self.roads, self.complete) = world::road_points(img, nodes);
        (self.nodes, self.read_at) = (nodes.to_vec(), now);
        true
    }
}

struct Navi {
    settings: Settings,
    installed: Vec<(String, String, PathBuf)>,
    voices: HashMap<String, Voice>,
    effects: Effects,
    speaker: Option<Speaker>,
    brain: Brain,
    motion: Motion,
    roads: [SlotRoads; SLOT_COUNT],
    logged: [String; SLOT_COUNT],
    focused: bool,
    trace: bool,
    car_seen: Option<(u32, Option<bool>)>,
}

impl Navi {
    fn start(ini: &Path, voices_dir: &Path, trace: bool) -> Navi {
        let speaker = Speaker::open().inspect_err(|e| log!("audio: no output device: {e}")).ok();
        let settings = Settings::load(ini);
        let installed = voice::list(voices_dir);
        let ids: Vec<String> = installed.iter().map(|(id, _, _)| id.clone()).collect();
        let effects = Effects::load(&voices_dir.join("effects"));
        log!("voices in {}: {ids:?}, {} effects", voices_dir.display(), effects.loaded());
        let brain = Brain::new(profile::config(settings.limits()), &settings.owned_voice, ids, voice::random);
        Navi {
            settings,
            installed,
            voices: HashMap::new(),
            effects,
            speaker,
            brain,
            motion: Motion::default(),
            roads: Default::default(),
            logged: Default::default(),
            focused: true,
            trace,
            car_seen: None,
        }
    }

    fn gain(&self) -> f32 {
        if self.focused { self.settings.gain() } else { 0.0 }
    }

    fn play(&self, voice: &str, u: &navpack::Utterance) {
        if let (Some(speaker), Some(v)) = (&self.speaker, self.voices.get(voice)) {
            speaker.play(v.clips(u, &self.effects), self.gain());
        }
    }

    fn tick(&mut self, img: &Image, player: &Player, now: u32) {
        let focused = game_focused();
        if focused != self.focused {
            self.focused = focused;
            if let Some(s) = &self.speaker {
                s.set_volume(self.gain());
            }
            log!("FOCUS gt={now} focused={focused}");
        }
        let seen = player.vehicle.as_ref().map(|v| (v.guid, v.personal));
        if seen != self.car_seen {
            self.car_seen = seen;
            log!("CAR gt={now} car={:?} ptr={:X?}", seen, player.vehicle.as_ref().map(|v| v.ptr));
        }
        if self.speaker.is_some() && !self.installed.is_empty() {
            gps::mute(img);
        }

        let pos = player.vehicle.as_ref().map_or(player.pos, |v| v.pos);
        let car = player.vehicle.as_ref().map(|v| Car { guid: v.guid, personal: v.personal });
        let (heading_deg, speed) = match &player.vehicle {
            Some(v) => (world::heading_deg(v.axes[1]), self.motion.speed(now, pos)),
            None => {
                self.motion = Motion::default();
                (0.0, 0.0)
            }
        };

        let mut slots: Vec<Slot> = (0..SLOT_COUNT).map(|i| gps::read_slot(img, i).unwrap_or_default()).collect();
        for (i, s) in slots.iter_mut().enumerate() {
            let reversed = s.orient();
            let changed = self.roads[i].update(img, &s.nodes, now);
            if self.trace {
                let line = route_line(i, s, &self.roads[i].roads, reversed);
                if changed || line != self.logged[i] {
                    log!("{line}");
                    self.logged[i] = line;
                }
            }
        }
        let picked = gps::pick_slot(&slots);
        let route = gps::route_state(picked.map(|i| &slots[i]), picked.map_or(&[], |i| &self.roads[i].roads), pos);
        let frame = Frame {
            time_ms: now,
            car,
            pos,
            heading_deg,
            speed,
            route,
            foggy: world::weather(img).is_some_and(|w| w.foggy()),
            highway: false,
            key: focused && key_down(self.settings.switch_key),
        };
        if self.trace {
            log!("{}", frame_line(&frame));
        }

        let (voices, installed, effects) = (&mut self.voices, &self.installed, &self.effects);
        let mut load = |id: &str| -> Option<Phrasebook> {
            if !voices.contains_key(id) {
                let (_, name, path) = installed.iter().find(|(i, _, _)| i == id)?;
                let started = Instant::now();
                match Voice::load(path, id.to_owned(), name.clone()) {
                    Ok(v) => {
                        log!(
                            "VOICE loaded {id} {:?}: {} phrases in {} ms",
                            v.name,
                            v.book.len(),
                            started.elapsed().as_millis()
                        );
                        voices.insert(id.to_owned(), v);
                    }
                    Err(e) => {
                        log!("VOICE {id} not loaded: {e}");
                        return None;
                    }
                }
            }
            voices.get(id).map(|v| v.phrasebook(effects))
        };
        let out = self.brain.tick(&frame, &mut load);

        if let Some(v) = &out.entered {
            log!("VOICE gt={now} car={:08X} owned={} voice={}", v.car, v.owned, v.voice);
        }
        if let Some(v) = &out.switched {
            log!("SWITCH gt={now} car={:08X} owned={} voice={}", v.car, v.owned, v.voice);
            if let Some((preview, duration_ms)) = &out.preview {
                self.play(&v.voice, preview);
                log!("PREVIEW gt={now} voice={} dur={duration_ms}", v.voice);
            }
        }
        for d in &out.dropped {
            log!("DROP gt={now} {}", cue_text(d));
        }
        if let Some(say) = out.say {
            let voice = self.brain.voice().unwrap_or_default().to_owned();
            self.play(&voice, &say.utterance);
            log!("CUE gt={now} {} spd={speed:.1} voice={voice}", cue_text(&say));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_game_the_runner_started_is_a_test_run() {
        assert_eq!(launch(Some("12-34"), Some("12-34\r\n")), Launch::Test);
        // Test files left by a run that never restored, met by a normal launch or another run's game.
        assert_eq!(launch(None, Some("12-34\r\n")), Launch::LeftoverTest);
        assert_eq!(launch(Some("56-78"), Some("12-34")), Launch::LeftoverTest);
        assert_eq!(launch(None, Some("")), Launch::LeftoverTest);
        // No run is in place: a stray PqpNavi.test.ini or token changes nothing.
        assert_eq!(launch(None, None), Launch::Normal);
        assert_eq!(launch(Some("12-34"), None), Launch::Normal);
    }
}
