//! The worker thread: waits for the title image, then reads the game ten times a second, runs the brain and
//! speaks its cues in the voice of the car the player drives.

use crate::autodrive::{self, AutoDrive, Seen};
use crate::autosave;
use crate::course::{self, Course};
use crate::gps::{self, Slot};
use crate::guidance;
use crate::map::{self, RouteMap};
use crate::mem::{self, Image};
use crate::navi::{Brain, Car, Frame, frame_line, route_line};
use crate::offsets::{gps::SLOT_COUNT, ped};
use crate::testpad;
use crate::world::{self, Player};
use crate::{input, natives, probe, profile, roads};
use pqpnavi_core::guide::{Phrasebook, RoadPoint, V3, Weather, cue_text, dist2d};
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

/// The pause probe: the pad connected and released first (the first Start of a pad that connected with it held
/// did not open the menu, evidence 7.9), then the probe moves' pause and resume (testpad.rs), then released a
/// moment so the resume press is taken.
const PAUSE_PROBE_CONNECT_MS: u32 = 1_000;
const PAUSE_PROBE_MS: u32 = PAUSE_PROBE_CONNECT_MS + 8_600;

static STOP: AtomicBool = AtomicBool::new(false);

/// Where the test pad is in a test run.
#[derive(Clone, Copy, PartialEq)]
enum PadPhase {
    /// Pressing A until the player ped exists, then the Auto Drive takeover (if `autodrive`), or waiting
    /// `probe_after_ms` (if set) before the probe moves.
    FirstScreen {
        probe_after_ms: Option<u32>,
        autodrive: bool,
    },
    WaitProbe {
        start_at: u32,
    },
    Probe {
        start_at: u32,
    },
    Smoke {
        start_at: u32,
        guid: Option<u32>,
        positioned: bool,
    },
    /// Watching for the moments to take the car over into Auto Drive, for the rest of the run.
    AutoDrive,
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
/// player appears it makes its probe moves, or takes the car over into the game's Auto Drive whenever the user
/// leaves it idle (autodrive.rs); the game's own turn data logged raw; a course driven through the game's
/// script commands (course.rs); and when after the player is first seen in a car the pad pauses the game for 8 s,
/// even while a course holds the pad off. `probe_every_ms=0` turns the probe off, and `navi=0` leaves the guide
/// unstarted and ends the worker once the pad is done, so a run with the pad alone can be set against one with the
/// guide as normal play runs it.
struct TestIni {
    probe_every_ms: Option<u32>,
    navi: bool,
    clock_scan: bool,
    trace: bool,
    voices: Option<PathBuf>,
    pass_first_screen: bool,
    pad_probe_after_ms: Option<u32>,
    pause_after_ms: Option<u32>,
    autodrive: bool,
    turns: bool,
    course: Option<Course>,
    owned_probe: bool,
}

impl TestIni {
    const OFF: TestIni = TestIni {
        probe_every_ms: None,
        navi: true,
        clock_scan: false,
        trace: false,
        voices: None,
        pass_first_screen: false,
        pad_probe_after_ms: None,
        pause_after_ms: None,
        autodrive: false,
        turns: false,
        course: None,
        owned_probe: false,
    };

    fn load(path: &Path) -> TestIni {
        let Ok(text) = std::fs::read_to_string(path) else { return TestIni::OFF };
        let get = |key: &str| {
            text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim()))
        };
        TestIni {
            probe_every_ms: match get("probe_every_ms").and_then(|v| v.parse().ok()) {
                Some(0) => None,
                every => Some(every.unwrap_or(5_000)),
            },
            navi: get("navi") != Some("0"),
            clock_scan: get("clock_scan") == Some("1"),
            trace: get("trace") != Some("0"),
            voices: get("voices").map(PathBuf::from),
            pass_first_screen: get("pass_first_screen") != Some("0"),
            pad_probe_after_ms: get("pad_probe_after_ms").and_then(|v| v.parse().ok()),
            pause_after_ms: get("pause_after_ms").and_then(|v| v.parse().ok()),
            autodrive: get("autodrive") == Some("1"),
            turns: get("turns") == Some("1"),
            owned_probe: get("owned_probe") == Some("1"),
            course: Course::parse(get).unwrap_or_else(|e| {
                log!("COURSE not run: {e}");
                None
            }),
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
    let launched = launch(token.as_deref(), pending.as_deref());
    let test = match launched {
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
        true => PadPhase::FirstScreen { probe_after_ms: test.pad_probe_after_ms, autodrive: test.autodrive },
        false => PadPhase::Done,
    };
    let mut drive = AutoDrive::default();
    let mut turns = test.turns.then(probe::TurnLog::default);
    let mut course = test.course.filter(|_| course::install(&img));
    let mut saves = (launched == Launch::Test).then(autosave::Watch::default);
    let (mut pause_after, mut pause_from) = (test.pause_after_ms, None::<u32>);
    while !STOP.load(Ordering::Relaxed) {
        if !test.navi && pad == PadPhase::Done && pause_from.is_none() {
            log!("navi=0: the pad is done; the worker ends");
            return;
        }
        std::thread::sleep(TICK);
        let now = clock.elapsed().as_millis() as u32;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Some(s) = &mut saves {
                s.tick(&img, now);
            }
            match pause_from.and_then(|from| now.checked_sub(from)) {
                Some(t) if t < PAUSE_PROBE_MS => {
                    let (name, held) = t
                        .checked_sub(PAUSE_PROBE_CONNECT_MS)
                        .and_then(testpad::probe_moves)
                        .unwrap_or((None, testpad::RELEASED));
                    if let Some(n) = name {
                        log!("TESTPAD gt={now} move={n}");
                    }
                    testpad::set(Some(held));
                }
                Some(_) => {
                    testpad::set(None);
                    pause_from = None;
                    log!("TESTPAD gt={now} pause probe done; pad disconnected");
                }
                None if pad != PadPhase::Done => pad = test_pad(&img, pad, &mut drive, now, test.owned_probe),
                None => {}
            }
            if let Some(p) = &mut probe {
                p.tick(&img, now);
            }
            if let Some(t) = &mut turns {
                t.tick(&img, now);
            }
            if !test.navi {
                return;
            }
            let Some(player) = world::player(&img) else { return };
            if player.vehicle.is_some()
                && let Some(after) = pause_after.take()
            {
                pause_from = Some(now + after);
            }
            if let Some(c) = course.take() {
                course::start(img.clone(), c, &STOP);
            }
            navi.get_or_insert_with(|| {
                Navi::start(&img, &dir.join("PqpNavi.ini"), &voices, test.trace, launched == Launch::Test, test.owned_probe)
            })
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

/// Whether the test pad must hold nothing in `phase`. A course (course.rs) owns the player from the moment its hook
/// is installed, before the first pad phase, until it hands the player over. Only the first screen's A presses go on meanwhile: the
/// first screen has no player ped, the course waits for one, and the phase ends the tick the ped appears.
fn pad_gated(phase: PadPhase, course_active: bool) -> bool {
    course_active && !matches!(phase, PadPhase::FirstScreen { .. })
}

/// Moves the test pad on: A until the first screen gives way to the player ped (the first screen has none),
/// then the Auto Drive takeover, or the probe moves, each logged with the player's position and heading row so
/// they can be read against the clocks and the walk. While a course runs, the pad is let go and the phase waits.
fn test_pad(img: &Image, phase: PadPhase, drive: &mut AutoDrive, now: u32, owned_probe: bool) -> PadPhase {
    if pad_gated(phase, course::active()) {
        testpad::set(None);
        return phase;
    }
    let player = world::player(img);
    let next = match phase {
        PadPhase::FirstScreen { probe_after_ms, autodrive } if player.is_some() => {
            log!("TESTPAD gt={now} player ped present; first screen passed");
            if owned_probe {
                testpad::force_probe(true);
                return PadPhase::Smoke { start_at: now + 45_000, guid: None, positioned: false };
            }
            match (autodrive, probe_after_ms) {
                (true, _) => {
                    testpad::set(None);
                    input::watch();
                    log!(
                        "AUTODRIVE gt={now} watching: in a car with a route and {} s without input, the pad starts Auto Drive",
                        autodrive::IDLE_MS / 1000
                    );
                    PadPhase::AutoDrive
                }
                (false, Some(after)) => PadPhase::WaitProbe { start_at: now + after },
                (false, None) => PadPhase::Done,
            }
        }
        PadPhase::AutoDrive => {
            let seen = player.as_ref().map(|p| Seen {
                in_car: p.vehicle.is_some(),
                pos: p.vehicle.as_ref().map_or(p.pos, |v| v.pos),
                route: (0..SLOT_COUNT).any(|i| gps::read_slot(img, i).is_some_and(|s| s.ready())),
                idle_ms: testpad::user_idle_ms(),
            });
            let step = drive.tick(now, seen);
            if step.arm {
                testpad::arm();
            }
            testpad::set(step.pad);
            if let Some(note) = &step.note {
                log!("AUTODRIVE gt={now} {note}");
            }
            if let (Some(why), Some(s)) = (step.waiting, seen) {
                log!("AUTODRIVE gt={now} waiting for {why}; user input {} ms ago", s.idle_ms);
            }
            return phase;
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
        PadPhase::Smoke { start_at, guid, positioned } => {
            let mut guid = guid;
            let mut positioned = positioned;
            if !positioned && let Some(player) = &player {
                let ganado = world::vehicles_near(img, player.pos, 120.0).into_iter()
                    .find(|c| world::model_key(c.ptr) == Some(0x65A4_6D35_B8A9_CFAD));
                if let Some(car) = ganado {
                    let at = [car.pos[0] - car.axes[0][0] * 2.5, car.pos[1] - car.axes[0][1] * 2.5, car.pos[2] + 0.3];
                    match natives::teleport(img, at, -51.3) {
                        Ok(()) => log!("TESTPAD gt={now} ganado teleport={at:?} guid={:08X} called", car.guid),
                        Err(e) => log!("TESTPAD gt={now} ganado teleport failed: {e}"),
                    }
                    (guid, positioned) = (Some(car.guid), true);
                } else if now >= 45_000 {
                    let at = [-3182.712, -6653.0615, 2.792503];
                    match natives::teleport(img, at, -51.3) {
                        Ok(()) => log!("TESTPAD gt={now} ganado saved-spot teleport={at:?} called"),
                        Err(e) => log!("TESTPAD gt={now} ganado saved-spot teleport failed: {e}"),
                    }
                    positioned = true;
                }
            }
            if now < start_at { return PadPhase::Smoke { start_at, guid, positioned }; }
            let target = player.as_ref().and_then(|p| smoke_target(img, p, guid));
            if let Some((name, held)) = testpad::owned_moves_toward(now - start_at, target) {
                testpad::set(Some(if player.as_ref().is_some_and(|p| p.vehicle.is_some()) { held.driving() } else { held }));
                if let (Some(name), Some(p)) = (name, &player) {
                    log!("TESTPAD gt={now} move={name} in_car={} pos={:.2},{:.2},{:.2}", p.vehicle.is_some() as u8, p.pos[0], p.pos[1], p.pos[2]);
                }
                PadPhase::Smoke { start_at, guid, positioned }
            } else {
                testpad::force_probe(false);
                testpad::set(None);
                log!("TESTPAD gt={now} ganado smoke done; pad disconnected");
                PadPhase::Done
            }
        }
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

fn smoke_target(img: &Image, player: &Player, guid: Option<u32>) -> Option<([f32; 2], f32)> {
    let right = mem::v3(player.ped + ped::MATRIX)?;
    let forward = mem::v3(player.ped + ped::MATRIX + 0x10)?;
    let (ptr, pos) = world::vehicles_near(img, player.pos, 120.0).into_iter()
        .filter(|c| guid.is_none_or(|g| c.guid == g))
        .filter(|c| world::model_key(c.ptr) == Some(0x65A4_6D35_B8A9_CFAD))
        .map(|c| (c.ptr, c.pos))
        .filter(|(_, pos)| (pos[2] - player.pos[2]).abs() < 3.0)
        .min_by(|(_, a), (_, b)| {
            let da = (a[0] - player.pos[0]).powi(2) + (a[1] - player.pos[1]).powi(2);
            let db = (b[0] - player.pos[0]).powi(2) + (b[1] - player.pos[1]).powi(2);
            da.total_cmp(&db)
        })?;
    let axis = mem::v3(ptr + ped::MATRIX)?;
    let door = [pos[0] - axis[0] * 2.5, pos[1] - axis[1] * 2.5];
    let delta = [door[0] - player.pos[0], door[1] - player.pos[1]];
    let len = (delta[0] * delta[0] + delta[1] * delta[1]).sqrt();
    if len < 0.1 { return Some(([0.0, 0.0], len)); }
    Some(([(delta[0] * right[0] + delta[1] * right[1]) / len, (delta[0] * forward[0] + delta[1] * forward[1]) / len], len))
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum SpeedFrom {
    Game,
    Positions,
}

impl SpeedFrom {
    fn word(self) -> &'static str {
        match self {
            SpeedFrom::Game => "game",
            SpeedFrom::Positions => "pos",
        }
    }
}

/// How old the game's own speed reading may be and still be the car's speed. The reading is taken in a script
/// call (natives.rs), so it stops when the game stops: through a stall like the 0.8 s one of `c4b-uturn-h2` the
/// last reading is the speed the car had. Scripts also stop asking for the player ped for 10 s and more while the
/// car stands (evidence 7.7); past this age the speed comes from the car's positions.
const GAME_SPEED_MAX_AGE: Duration = Duration::from_millis(SPEED_GAP_MS as u64);
/// A reading taken longer than the positions' window before the car last moved is older news than the positions:
/// in `c3-speed-pause-k4` it held 1.61 m/s for 0.9 s while the car pulled away to 3.5 m/s, and in `-k2` 2.76 m/s
/// 1.2 s old while the car stood at 0.03 m/s.
const GAME_SPEED_LEAD: Duration = Duration::from_millis(SPEED_WINDOW_MS as u64);

/// The car's speed: the game's `GET_ENTITY_SPEED` reading (m/s, and its age) while it is fresh enough, else
/// `moved`, the speed from the car's positions. `still` is how long the car's place has read the same: through a
/// stall the place stops with the reading, so the reading holds.
fn car_speed(game: Option<(f32, Duration)>, moved: f32, still: Duration) -> (f32, SpeedFrom) {
    match game {
        Some((speed, age)) if age <= GAME_SPEED_MAX_AGE && age <= still + GAME_SPEED_LEAD => (speed, SpeedFrom::Game),
        _ => (moved, SpeedFrom::Positions),
    }
}

/// The car's speed from its recent positions, for when the game's own reading is missing or stale.
#[derive(Default)]
struct Motion {
    samples: VecDeque<(u32, V3)>,
    /// When the car's place last read different.
    moved_at: u32,
}

impl Motion {
    /// How long the car's place has read the same, as of the last `speed`.
    fn still(&self, now: u32) -> Duration {
        Duration::from_millis(now.wrapping_sub(self.moved_at).into())
    }

    fn speed(&mut self, now: u32, pos: V3) -> f32 {
        if self.samples.back().is_none_or(|&(_, p)| p != pos) {
            self.moved_at = now;
        }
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

/// Road data for one slot's route, kept while its points stay the same; a route that wanted regions not streamed in
/// yet is read again every `ROADS_REFRESH_MS`.
#[derive(Default)]
struct SlotRoads {
    points: Vec<V3>,
    /// The node each point matched, 0 for none.
    nodes: Vec<u32>,
    roads: Vec<RoadPoint>,
    map: RouteMap,
    complete: bool,
    read_at: u32,
}

impl SlotRoads {
    fn update(&mut self, img: &Image, points: &[V3], now: u32) -> bool {
        let stale = !self.complete && now.wrapping_sub(self.read_at) >= ROADS_REFRESH_MS;
        if self.points == points && !stale {
            return false;
        }
        let mut graph = roads::Live::new(|r| world::region_whole(img, r));
        let nodes = roads::match_route(&mut graph, points);
        self.nodes = nodes.iter().map(|n| n.as_ref().map_or(0, |n| n.addr)).collect();
        self.roads = roads::road_points(&nodes);
        self.map = map::read(points, &nodes, &mut graph);
        (self.points, self.complete, self.read_at) = (points.to_vec(), graph.complete(), now);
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
    /// What last went wrong reading each slot (`GPSREAD` lines when it changes).
    read_trouble: [Option<&'static str>; SLOT_COUNT],
    /// The slot the guidance followed last tick.
    picked: Option<usize>,
    /// The guide is heard: the game window is in front, or this is a test run, which runs behind the user's work.
    focused: bool,
    speak_unfocused: bool,
    /// The game's pause bytes as last read; None while unreadable.
    pause: Option<world::Pause>,
    trace: bool,
    car_diag: crate::car_diag::CarDiag,
    smoke: bool,
    speed_from: Option<SpeedFrom>,
}

impl Navi {
    fn start(img: &Image, ini: &Path, voices_dir: &Path, trace: bool, speak_unfocused: bool, smoke: bool) -> Navi {
        match natives::install(img) {
            Ok(()) => log!("NATIVES installed; the car's speed is the game's GET_ENTITY_SPEED"),
            Err(e) => log!("NATIVES not installed ({e}); the car's speed comes from its positions"),
        }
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
            read_trouble: Default::default(),
            picked: None,
            focused: true,
            speak_unfocused,
            pause: None,
            trace,
            car_diag: crate::car_diag::CarDiag::new(),
            smoke,
            speed_from: None,
        }
    }

    fn paused(&self) -> bool {
        self.pause.is_some_and(world::Pause::paused)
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
        let heard = focused || self.speak_unfocused;
        let pause = world::pause(img);
        if heard != self.focused || pause != self.pause {
            if heard != self.focused {
                log!("FOCUS gt={now} focused={heard}");
            }
            if pause != self.pause {
                match pause {
                    Some(p) => log!(
                        "PAUSE gt={now} paused={} timer={:02X},{:02X} requests={:02X}",
                        p.paused() as u8,
                        p.timer[0],
                        p.timer[1],
                        p.requests
                    ),
                    None => log!("PAUSE gt={now} unreadable"),
                }
            }
            let was_paused = self.paused();
            (self.focused, self.pause) = (heard, pause);
            if let Some(s) = &self.speaker {
                s.set_volume(self.gain());
                // The guide's clock stops with the game, so the cue it is timing stops there too.
                match (was_paused, self.paused()) {
                    (false, true) => s.pause(),
                    (true, false) => s.resume(),
                    _ => {}
                }
            }
        }
        self.car_diag.tick(img, player, now, self.smoke);
        // Read before muting again: whether the game's GPS voice stayed muted since the last tick.
        guidance::mute(gps::muted(img));
        if self.speaker.is_some() && !self.installed.is_empty() {
            gps::mute(img);
        }

        let pos = player.vehicle.as_ref().map_or(player.pos, |v| v.pos);
        let car = player.vehicle.as_ref().map(|v| Car { guid: v.guid, personal: v.personal });
        let (heading_deg, speed, moved) = match &player.vehicle {
            Some(v) => {
                let moved = self.motion.speed(now, pos);
                let (speed, from) = car_speed(natives::player_speed(), moved, self.motion.still(now));
                if self.speed_from != Some(from) {
                    log!("SPEED gt={now} from={}", from.word());
                    self.speed_from = Some(from);
                }
                (world::heading_deg(v.axes[1]), speed, moved)
            }
            None => {
                self.motion = Motion::default();
                (0.0, 0.0, 0.0)
            }
        };

        let mut slots: Vec<Slot> = Vec::with_capacity(SLOT_COUNT);
        // Only the slot being followed is worth a skipped tick; another torn slot reads as empty this tick.
        let (followed, mut torn) = (self.picked, false);
        for (i, logged) in self.read_trouble.iter_mut().enumerate() {
            let (slot, trouble) = match gps::read_slot(img, i) {
                Some(s) if s.turns.is_none() => (s, Some("turn table unreadable; turns from the route's shape")),
                Some(s) => (s, None),
                // No GPS manager (a loading screen): no route.
                None if gps::slot_base(img, i).is_none() => (Slot::default(), None),
                None if followed == Some(i) => {
                    torn = true;
                    (Slot::default(), Some("the followed slot changed under every read; tick skipped"))
                }
                None => (Slot::default(), Some("the slot changed under every read; read as empty")),
            };
            if (i == 0 || followed == Some(i)) && trouble.is_some() {
                guidance::gap(now);
            }
            if trouble != *logged {
                log!("GPSREAD gt={now} slot={i} {}", trouble.unwrap_or("read whole"));
                *logged = trouble;
            }
            slots.push(slot);
        }
        if torn {
            return;
        }
        for (i, s) in slots.iter_mut().enumerate() {
            let reversed = s.orient();
            let changed = self.roads[i].update(img, &s.points, now);
            if self.trace {
                let r = &self.roads[i];
                let line = route_line(i, s, &r.nodes, &r.roads, &r.map, reversed);
                if changed || line != self.logged[i] {
                    log!("{line}");
                    self.logged[i] = line;
                }
            }
        }
        guidance::route(now, &slots[0], &self.roads[0].roads, &self.roads[0].map, pos);
        if car.is_some() {
            guidance::sample(now, pos);
        }
        let picked = gps::pick_slot(&slots);
        self.picked = picked;
        let route = match picked {
            Some(i) => gps::route_state(Some(&slots[i]), &self.roads[i].roads, &self.roads[i].map, pos),
            None => gps::route_state(None, &[], &RouteMap::default(), pos),
        };
        let frame = Frame {
            time_ms: now,
            car,
            pos,
            heading_deg,
            speed,
            route,
            weather: world::weather(img).map_or(Weather::Clear, |w| w.kind()),
            limit: roads::limit_at(img, pos),
            key: focused && key_down(self.settings.switch_key),
            paused: self.paused(),
        };
        if self.trace {
            log!("{} pspd={moved:.2}", frame_line(&frame));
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
            let audible = self.speaker.is_some() && self.voices.contains_key(&voice) && self.gain() > 0.0;
            self.play(&voice, &say.utterance);
            log!("CUE gt={now} {} spd={speed:.1} voice={voice} audible={}", cue_text(&say), u8::from(audible));
            guidance::said(now, &say, speed, audible);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use navpack::{Event, effect};
    use pqpnavi_core::guide::{DEFAULT_HIGHWAY_SPEED_LIMIT_KMH, DEFAULT_SPEED_LIMIT_KMH, Limits};

    #[test]
    fn while_a_course_runs_no_pad_phase_after_the_first_screen_may_press() {
        let after_first_screen =
            [PadPhase::WaitProbe { start_at: 0 }, PadPhase::Probe { start_at: 0 }, PadPhase::AutoDrive, PadPhase::Done];
        let first_screen = PadPhase::FirstScreen { probe_after_ms: Some(1), autodrive: true };
        for phase in after_first_screen {
            assert!(pad_gated(phase, true), "a course is running but the pad may press");
            assert!(!pad_gated(phase, false), "no course, yet the pad is held off");
        }
        assert!(!pad_gated(first_screen, true), "the first screen could never be passed with a course set");
    }

    #[test]
    fn the_game_speed_holds_while_the_car_place_reads_frozen_and_positions_speak_only_without_a_reading() {
        // c3-speed-pause-k2 gt 97612: the place read the same for 0.2 s, the positions gave 6.72 m/s, and the
        // game's reading, 271 ms old, 14.41 m/s.
        let ms = Duration::from_millis;
        assert_eq!(car_speed(Some((14.41, ms(271))), 6.72, ms(200)), (14.41, SpeedFrom::Game));
        assert_eq!(car_speed(Some((14.41, ms(2_500))), 4.1, ms(2_500)), (4.1, SpeedFrom::Positions));
        assert_eq!(car_speed(None, 4.1, ms(0)), (4.1, SpeedFrom::Positions));
    }

    #[test]
    fn a_game_reading_older_than_the_cars_last_move_gives_way_to_its_positions() {
        let ms = Duration::from_millis;
        // c3-speed-pause-k2 gt 110668: the car stopping, the reading 1.2 s old.
        assert_eq!(car_speed(Some((2.76, ms(1_200))), 0.03, ms(0)), (0.03, SpeedFrom::Positions));
        // Once the car stands, that reading stays older than its last move.
        assert_eq!(car_speed(Some((2.76, ms(1_900))), 0.0, ms(700)), (0.0, SpeedFrom::Positions));
    }

    /// `log` with each `T` line's `spd=` chosen again by `car_speed`: the run's game reading where it took one
    /// (after `SPEED from=game`), as old as the ticks it has read the same, against the speed from the positions.
    fn respeed(log: &str) -> String {
        let field = |line: &'_ str, key: &str| {
            line.split_whitespace().find_map(|w| w.strip_prefix(key)?.strip_prefix('=')).map(str::to_owned)
        };
        let (mut from_game, mut motion, mut reading) = (false, Motion::default(), (String::new(), 0u32));
        let mut out = Vec::new();
        for line in log.lines() {
            if line.starts_with("SPEED ") {
                from_game = field(line, "from").as_deref() == Some("game");
            }
            if !line.starts_with("T ") || field(line, "car").as_deref() == Some("0") {
                out.push(line.to_owned());
                continue;
            }
            let now: u32 = field(line, "gt").unwrap().parse().unwrap();
            let pos: Vec<f32> = field(line, "pos").unwrap().split(',').map(|v| v.parse().unwrap()).collect();
            let spd = field(line, "spd").unwrap();
            if reading.0 != spd {
                reading = (spd.clone(), now);
            }
            let moved = motion.speed(now, [pos[0], pos[1], pos[2]]);
            let game = from_game.then(|| (spd.parse().unwrap(), Duration::from_millis((now - reading.1).into())));
            let (speed, _) = car_speed(game, moved, motion.still(now));
            out.push(line.replacen(&format!(" spd={spd} "), &format!(" spd={speed:.2} "), 1));
        }
        out.join("\n")
    }

    #[test]
    fn both_turns_after_the_k4_pause_get_their_cue_4_s_ahead_from_speeds_that_follow_the_car() {
        // c3-speed-pause-k4 from the car's entry to its second turn, in its voice 20140723-00018 (greeting 9.4 s).
        // The game reading read 1.61 m/s from gt 72458 to 73376 while the car pulled away to 3.5 m/s, so the first
        // turn's cue came due only once too late to fit, and the greeting took both turns' time.
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        let log = respeed(&std::fs::read_to_string(data.join("gta6-c3-pause-k4.log")).unwrap());
        let voice = "20140723-00018";
        let mut book: Phrasebook = std::fs::read_to_string(data.join(format!("phrasebooks/{voice}.tsv")))
            .unwrap()
            .lines()
            .filter_map(|l| {
                let (p, ms) = l.split_once('\t')?;
                Some((p.parse().ok()?, ms.parse().ok()?))
            })
            .collect();
        book.extend([(effect::ALARM, 760), (effect::START, 1540), (effect::LAST_STAGE, 630)]);
        let frames = crate::replay::parse(&log).unwrap();
        let limits = Limits::from_kmh(DEFAULT_SPEED_LIMIT_KMH, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH);
        let books = HashMap::from([(voice.to_owned(), book)]);
        let r = crate::replay::replay(&frames, crate::profile::config(limits), voice, &books, |_| 0);
        for turn in [[-426.6, 662.6, 2.0], [-439.4, 817.3, 1.5]] {
            let last = r
                .said
                .iter()
                .rfind(|(_, s)| s.event == Event::TurnRight && s.node.is_some_and(|n| dist2d(n, turn) <= 1.0))
                .map(|(t, s)| {
                    let speed = frames.iter().find(|f| f.time_ms == *t).unwrap().speed;
                    (*t, s.remaining_m.unwrap() / speed)
                });
            assert!(last.is_some_and(|(_, ahead_s)| ahead_s >= 4.0), "turn {turn:?}: {last:?}");
        }
    }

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
