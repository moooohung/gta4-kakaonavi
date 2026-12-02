//! Test driver, only active when PqpNavi.test.ini exists: an AI chauffeur drives the player's car along the
//! GPS route to targets around the map, logging the car every tick so the spoken cues can be checked against it.

use crate::natives::{self as n, V3};
use crate::navi::{key_pressed, weather};
use crate::world;
use pqpnavi_core::guide::Weather;
use pqpnavi_core::log;
use std::path::{Path, PathBuf};

const VK_F9: i32 = 0x78;
/// A generator spawns its car once the player comes within 155 m (0xB75320, 0xEB229C) after having been
/// farther (flag 0x01 at +0x29, set at 0xB75CAB), but not within 120 m unless it has flag 0x02. So the player
/// goes this far away for this long, then back to this distance; the generator gets until `OWNED_GEN_WAIT_MS`.
const OWNED_AWAY_M: f32 = 300.0;
const OWNED_AWAY_MS: u32 = 3_000;
const OWNED_NEAR_M: f32 = 140.0;
const OWNED_GEN_WAIT_MS: u32 = 30_000;
/// The detour heads for a road node this far to the car's left, until it is this close or this long has passed.
const DETOUR_M: f32 = 150.0;
const DETOUR_DONE_M: f32 = 20.0;
const DETOUR_MAX_MS: u32 = 30_000;
/// The player stands on foot this long before taking the next car, long enough for the guide to drop the route.
const JACK_ON_FOOT_MS: u32 = 3_000;

struct Config {
    runs: u32,
    autostart: bool,
    autostart_delay_ms: u32,
    distance: f32,
    max_detour: f32,
    speed: f32,
    mission_task: bool,
    drive_flag: u32,
    style: u32,
    stop_radius: f32,
    arrive_radius: f32,
    timeout_ms: u32,
    follow_gps: bool,
    /// Voice ids the runs speak in, in turn ("id,id"); empty keeps the car's voice.
    voices: Vec<String>,
    /// Dump path nodes and car generators, and walk the player into a car, before the runs.
    diag: bool,
    model: std::ffi::CString,
    driver_model: std::ffi::CString,
    driver_pedtype: u32,
    /// Weather forced for the series (eWeatherType), released when it ends.
    weather: Option<u32>,
    /// Run targets in order ("x,y,z;x,y,z"), cycled; random targets when empty.
    targets: Vec<V3>,
    owned_test: bool,
    /// Seconds into each run when the car leaves the route once, so the GPS reroutes.
    detour_at_s: Option<u32>,
    /// Seconds into each run when the player leaves the car and takes another standing at the road, mid-route.
    jack_at_s: Option<u32>,
    /// End the game once the series finishes, so PqpNavi-test.bat, which waits for the game to exit, puts the
    /// user's settings back on its own.
    quit_when_done: bool,
    /// The game runs behind the user's windows (PqpNavi-test.bat starts it minimized): the voice speaks without
    /// the game window in front, and the game's windows cannot take the foreground.
    background: bool,
}

impl Config {
    fn load(path: &Path) -> Config {
        let mut c = Config {
            runs: 3,
            autostart: false,
            autostart_delay_ms: 20_000,
            distance: 700.0,
            max_detour: 1.6,
            speed: 16.0,
            mission_task: true,
            drive_flag: 0,
            style: 2,
            stop_radius: 10.0,
            arrive_radius: 25.0,
            timeout_ms: 360_000,
            follow_gps: true,
            voices: Vec::new(),
            diag: false,
            model: c"SULTAN".into(),
            driver_model: c"M_M_TAXIDRIVER".into(),
            driver_pedtype: 1,
            weather: None,
            targets: Vec::new(),
            owned_test: false,
            detour_at_s: None,
            jack_at_s: None,
            quit_when_done: false,
            background: false,
        };
        let text = std::fs::read_to_string(path).unwrap_or_default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let int = || v.parse::<u32>().ok();
            let float = || v.parse::<f32>().ok();
            match k {
                "runs" => c.runs = int().unwrap_or(c.runs),
                "autostart" => c.autostart = v == "1",
                "autostart_delay_s" => c.autostart_delay_ms = int().map_or(c.autostart_delay_ms, |s| s * 1000),
                "distance" => c.distance = float().unwrap_or(c.distance),
                "max_detour" => c.max_detour = float().unwrap_or(c.max_detour),
                "speed" => c.speed = float().unwrap_or(c.speed),
                "task" => c.mission_task = v != "drive_to_coord",
                "drive_flag" => c.drive_flag = int().unwrap_or(c.drive_flag),
                "style" => c.style = int().unwrap_or(c.style),
                "stop_radius" => c.stop_radius = float().unwrap_or(c.stop_radius),
                "arrive_radius" => c.arrive_radius = float().unwrap_or(c.arrive_radius),
                "timeout_s" => c.timeout_ms = int().map_or(c.timeout_ms, |s| s * 1000),
                "follow_gps" => c.follow_gps = v == "1",
                "quit_when_done" => c.quit_when_done = v == "1",
                "background" => c.background = v == "1",
                "voices" => c.voices = v.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
                "diag" => c.diag = v == "1",
                "model" => c.model = std::ffi::CString::new(v).unwrap_or(c.model.clone()),
                "driver_model" => c.driver_model = std::ffi::CString::new(v).unwrap_or(c.driver_model.clone()),
                "driver_pedtype" => c.driver_pedtype = int().unwrap_or(c.driver_pedtype),
                "weather" => c.weather = int(),
                "owned_test" => c.owned_test = v == "1",
                "detour_at_s" => c.detour_at_s = int(),
                "jack_at_s" => c.jack_at_s = int(),
                "targets" => {
                    c.targets = v
                        .split(';')
                        .filter_map(|t| {
                            let f: Vec<f32> = t.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                            (f.len() == 3).then(|| [f[0], f[1], f[2]])
                        })
                        .collect()
                }
                _ => {}
            }
        }
        c
    }
}

struct Run {
    veh: u32,
    target: V3,
    /// GPS route being followed (signature), the index of the route point driven to next, and that point.
    route_sig: u64,
    waypoint: usize,
    driving_to: Option<V3>,
    blip: u32,
    start_ms: u32,
    last_moving_ms: u32,
    reissues: u32,
    traveled: f32,
    last_pos: V3,
    /// The detour under way (the node driven to, since when), and whether this run had it.
    detour: Option<(V3, u32)>,
    detoured: bool,
    /// Since when the player is out of the car to take another, and whether this run had it.
    jack_since: Option<u32>,
    jacked: bool,
}

enum State {
    Idle,
    /// Diagnostics before the runs: path nodes requested, then dumped.
    DiagNodes {
        since_ms: u32,
    },
    /// The player walks to a parked car and gets in as driver, so the log shows the car's owned flag as the
    /// player takes it.
    DiagEnterModel {
        model: u32,
        since_ms: u32,
    },
    DiagEntering {
        veh: u32,
        since_ms: u32,
        seated_ms: Option<u32>,
    },
    /// Owned-car runs: an owned car generator (as a safehouse has) spawns a car, the player gets in as driver,
    /// and the runs then drive that car.
    OwnedGen {
        cargen: u32,
        spot: V3,
        since_ms: u32,
        back: bool,
    },
    OwnedEntering {
        cargen: u32,
        veh: u32,
        since_ms: u32,
        seated_ms: Option<u32>,
    },
    WaitModel {
        car_model: Option<u32>,
        driver_model: u32,
        since_ms: u32,
    },
    Driving(Run),
}

pub struct AutoTest {
    cfg: Config,
    ini: PathBuf,
    state: State,
    key_was_down: bool,
    first_playing_ms: Option<u32>,
    autostarted: bool,
    runs_left: u32,
    run_no: u32,
    spawned: Option<u32>,
    driver: Option<u32>,
    player: u32,
    ped: u32,
    pending_target: Option<V3>,
    switch_voice: Option<VoiceSwitch>,
    no_activate_at: Option<u32>,
}

/// How often a background test run checks that the game's windows cannot be activated.
const NO_ACTIVATE_MS: u32 = 1_000;

/// Makes the visible top-level windows of the game unable to become the foreground window, so a background test
/// run keeps behind the user's windows even when the user closes or minimizes theirs, which hands the foreground to
/// the next window in line, or clicks the game's.
fn no_activate_windows() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowThreadProcessId, IsWindowVisible, SetWindowLongW,
        WS_EX_NOACTIVATE,
    };
    unsafe extern "system" fn each(w: HWND, _: LPARAM) -> i32 {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(w, &mut pid) };
        if pid == unsafe { GetCurrentProcessId() } && unsafe { IsWindowVisible(w) } != 0 {
            let style = unsafe { GetWindowLongW(w, GWL_EXSTYLE) } as u32;
            if style & WS_EX_NOACTIVATE == 0 {
                unsafe { SetWindowLongW(w, GWL_EXSTYLE, (style | WS_EX_NOACTIVATE) as i32) };
                log!("WINDOW {w:?} made unable to take the foreground");
            }
        }
        1
    }
    unsafe { EnumWindows(Some(each), 0) };
}

pub enum VoiceSwitch {
    To(String),
}

fn dist2d(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}
fn dist3d(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

impl AutoTest {
    /// None unless `ini` exists; its settings are re-read at the start of every series.
    pub fn new(ini: PathBuf) -> Option<AutoTest> {
        ini.is_file().then(|| AutoTest {
            cfg: Config::load(&ini),
            ini,
            state: State::Idle,
            key_was_down: false,
            first_playing_ms: None,
            autostarted: false,
            runs_left: 0,
            run_no: 0,
            spawned: None,
            driver: None,
            player: 0,
            ped: 0,
            pending_target: None,
            switch_voice: None,
            no_activate_at: None,
        })
    }

    /// Gives the chauffeur its drive task.
    fn drive(&self, veh: u32, target: V3) {
        let Some(ped) = self.driver else { return };
        if self.cfg.mission_task {
            n::task_car_mission_goto(ped, veh, target, self.cfg.speed, self.cfg.style, self.cfg.stop_radius);
        } else {
            n::task_drive_to(
                ped,
                veh,
                target,
                self.cfg.speed,
                self.cfg.drive_flag,
                self.cfg.style,
                self.cfg.stop_radius,
            );
        }
    }

    /// A series is running; PqpNavi then logs every route change.
    pub fn running(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// The test runs with the game window behind the user's windows.
    pub fn background(&self) -> bool {
        self.cfg.background
    }

    /// The voice switch the test wants, once.
    pub fn take_voice_switch(&mut self) -> Option<VoiceSwitch> {
        self.switch_voice.take()
    }

    pub fn tick(&mut self, player: u32, ped: u32, now: u32) {
        self.player = player;
        self.ped = ped;
        if self.cfg.background && self.no_activate_at.is_none_or(|t| now.wrapping_sub(t) >= NO_ACTIVATE_MS) {
            self.no_activate_at = Some(now);
            no_activate_windows();
        }

        let key = key_pressed(VK_F9);
        let pressed = key && !self.key_was_down;
        self.key_was_down = key;

        let first = *self.first_playing_ms.get_or_insert(now);
        let autostart =
            self.cfg.autostart && !self.autostarted && now.wrapping_sub(first) >= self.cfg.autostart_delay_ms;
        if autostart {
            self.autostarted = true;
        }

        if pressed || autostart {
            if matches!(self.state, State::Idle) {
                self.cfg = Config::load(&self.ini);
                log!(
                    "SERIES start runs={} trigger={} task={} speed={} style={} flag={}",
                    self.cfg.runs,
                    if pressed { "F9" } else { "autostart" },
                    if self.cfg.mission_task { "mission" } else { "drive_to_coord" },
                    self.cfg.speed,
                    self.cfg.style,
                    self.cfg.drive_flag
                );
                self.runs_left = self.cfg.runs;
                n::set_player_control(player, false);
                n::set_char_invincible(ped, true);
                n::set_wanted_suppressed(player, true);
                if let Some(w) = self.cfg.weather {
                    n::force_weather_now(w);
                    log!("WEATHER forced {w}");
                }
                if self.cfg.diag {
                    n::load_all_path_nodes(true);
                    self.state = State::DiagNodes { since_ms: now };
                } else if self.cfg.owned_test {
                    self.start_owned_test(now);
                } else {
                    self.begin_run(now);
                }
            } else if pressed {
                self.end_run("aborted by F9", true);
            }
            return;
        }

        match &mut self.state {
            State::Idle => {}
            State::DiagNodes { since_ms } => {
                if now.wrapping_sub(*since_ms) < 5_000 {
                    return;
                }
                self.dump_world();
                n::load_all_path_nodes(false);
                for name in [c"bm_tollbooth01", c"bm_E1_tollbooth01"] {
                    let model = n::hash_key(name);
                    for at in [[834.0, -452.0, 13.0], [944.0, -568.0, 13.0]] {
                        log!("DIAG object {name:?} within 60 m of {at:?}: {}", n::object_of_type_near(at, 60.0, model));
                    }
                }
                log!("DIAG weather={}", n::current_weather());
                if n::is_char_in_any_car(ped) {
                    self.begin_run(now);
                    return;
                }
                let ambient = n::closest_car(n::char_coordinates(ped), 80.0);
                if ambient != 0 {
                    log!(
                        "DIAG ambient car {ambient} model={:08X} owned flag before entry={:?}",
                        n::car_model(ambient),
                        world::owned_by_player(ambient)
                    );
                    n::task_enter_car_as_driver(ped, ambient);
                    self.state = State::DiagEntering { veh: ambient, since_ms: now, seated_ms: None };
                } else {
                    let model = n::hash_key(&self.cfg.model);
                    n::request_model(model);
                    self.state = State::DiagEnterModel { model, since_ms: now };
                }
            }
            State::DiagEnterModel { model, since_ms } => {
                let model = *model;
                if !n::has_model_loaded(model) {
                    if now.wrapping_sub(*since_ms) > 15_000 {
                        log!("DIAG model not loaded after 15 s");
                        self.begin_run(now);
                    }
                    return;
                }
                let Some(veh) = self.spawn_car(model) else {
                    self.finish_series();
                    return;
                };
                n::task_enter_car_as_driver(ped, veh);
                log!(
                    "DIAG player told to enter car {veh} as driver; owned flag before={:?}",
                    world::owned_by_player(veh)
                );
                self.state = State::DiagEntering { veh, since_ms: now, seated_ms: None };
            }
            State::DiagEntering { veh, since_ms, seated_ms } => {
                let veh = *veh;
                if n::is_char_in_any_car(ped) {
                    let seated = *seated_ms.get_or_insert(now);
                    if now.wrapping_sub(seated) < 2_000 {
                        return;
                    }
                } else if now.wrapping_sub(*since_ms) < 30_000 {
                    return;
                }
                log!(
                    "DIAG enter done: in car={} owned flag={:?}",
                    n::is_char_in_any_car(ped),
                    world::owned_by_player(veh)
                );
                self.begin_run(now);
            }
            State::OwnedGen { cargen, spot, since_ms, back } => {
                let (cargen, spot) = (*cargen, *spot);
                if !*back && now.wrapping_sub(*since_ms) >= OWNED_AWAY_MS {
                    *back = true;
                    let near = n::closest_car_node([spot[0] - OWNED_NEAR_M, spot[1], spot[2]]).unwrap_or([
                        spot[0] - OWNED_NEAR_M,
                        spot[1],
                        spot[2],
                    ]);
                    n::set_char_coordinates(ped, near);
                    log!(
                        "OWNED player back at {:.1},{:.1}, {:.0} m from the generator",
                        near[0],
                        near[1],
                        dist2d(near, spot)
                    );
                }
                n::create_cars_on_generators_near(spot, 5.0);
                if now.wrapping_sub(*since_ms) / 5_000 != now.wrapping_sub(*since_ms).saturating_sub(50) / 5_000 {
                    for g in world::generators().iter().filter(|g| dist2d(g.pos, spot) < 2.0) {
                        let raw: Vec<String> = g.raw.iter().map(|b| format!("{b:02X}")).collect();
                        log!("OWNED gen {} flags={:02X} raw={}", g.index, g.flags, raw.join(""));
                    }
                }
                let veh = n::closest_car(spot, 8.0);
                if veh != 0 && world::owned_generator_cars().contains(&veh) {
                    log!(
                        "OWNED generator {cargen} spawned car {veh} model={:08X} owned flag={:?} and holds it",
                        n::car_model(veh),
                        world::owned_by_player(veh)
                    );
                    n::warp_char_into_car(ped, veh);
                    self.state = State::OwnedEntering { cargen, veh, since_ms: now, seated_ms: None };
                } else if now.wrapping_sub(*since_ms) > OWNED_GEN_WAIT_MS {
                    log!("OWNED generator {cargen} spawned no car it holds in {} s", OWNED_GEN_WAIT_MS / 1000);
                    n::delete_car_generator(cargen);
                    self.begin_run(now);
                }
            }
            State::OwnedEntering { cargen, veh, since_ms, seated_ms } => {
                let (cargen, veh) = (*cargen, *veh);
                if n::is_char_in_any_car(ped) {
                    let seated = *seated_ms.get_or_insert(now);
                    if now.wrapping_sub(seated) >= 3_000 {
                        log!("OWNED in car {veh}: owned flag={:?}; the runs drive it", world::owned_by_player(veh));
                        n::delete_car_generator(cargen);
                        self.begin_run(now);
                    }
                } else if now.wrapping_sub(*since_ms) > 40_000 {
                    log!("OWNED player did not get in car {veh} in 40 s");
                    n::delete_car_generator(cargen);
                    self.begin_run(now);
                }
            }
            State::WaitModel { car_model, driver_model, since_ms } => {
                let (car_model, driver_model) = (*car_model, *driver_model);
                if !car_model.is_none_or(n::has_model_loaded) || !n::has_model_loaded(driver_model) {
                    if now.wrapping_sub(*since_ms) > 15_000 {
                        log!("SPAWN failed: models not loaded after 15 s");
                        self.finish_series();
                    }
                    return;
                }
                let veh = match car_model {
                    Some(model) => match self.spawn_car(model) {
                        Some(veh) => veh,
                        None => {
                            self.finish_series();
                            return;
                        }
                    },
                    None => n::car_char_is_using(ped),
                };
                n::warp_char_into_car_as_passenger(ped, veh, 0);
                let driver = n::create_char_inside_car(veh, self.cfg.driver_pedtype, driver_model);
                n::mark_model_as_no_longer_needed(driver_model);
                n::make_chauffeur(driver);
                self.driver = Some(driver);
                log!("SPAWN driver={driver} in car={veh}; player moved to passenger seat");
                self.start_drive(veh, now);
            }
            State::Driving(run) => {
                if self.cfg.jack_at_s.is_some_and(|s| now.wrapping_sub(run.start_ms) >= s * 1000) && !run.jacked {
                    run.jacked = true;
                    run.jack_since = Some(now);
                    let (old_car, at) = (run.veh, n::char_coordinates(ped));
                    n::warp_char_from_car_to(ped, [at[0] + 4.0, at[1], at[2] + 1.0]);
                    n::request_model(n::hash_key(&self.cfg.model));
                    n::request_model(n::hash_key(&self.cfg.driver_model));
                    log!("JACK gt={now} player left car {old_car}");
                    return;
                }
                if let Some(since) = run.jack_since {
                    let (car_model, driver_model) = (n::hash_key(&self.cfg.model), n::hash_key(&self.cfg.driver_model));
                    let ready = n::has_model_loaded(car_model) && n::has_model_loaded(driver_model);
                    if now.wrapping_sub(since) < JACK_ON_FOOT_MS || !ready {
                        return;
                    }
                    run.jack_since = None;
                    let pos = n::char_coordinates(ped);
                    let Some((node, heading)) = n::closest_car_node_with_heading(pos) else {
                        self.end_run("no road node to jack a car on", true);
                        return;
                    };
                    let veh = n::create_car(car_model, [node[0], node[1], node[2] + 1.0]);
                    n::set_car_heading(veh, heading);
                    n::set_car_on_ground_properly(veh);
                    let driver = n::create_char_inside_car(veh, self.cfg.driver_pedtype, driver_model);
                    n::make_chauffeur(driver);
                    n::warp_char_into_car_as_passenger(ped, veh, 0);
                    let old = (run.veh, self.driver.replace(driver));
                    run.veh = veh;
                    run.driving_to = None;
                    run.route_sig = 0;
                    run.last_moving_ms = now;
                    let target = run.target;
                    if let Some(d) = old.1 {
                        n::delete_char(d);
                    }
                    n::mark_car_as_no_longer_needed(old.0);
                    if let Some(s) = self.spawned.replace(veh) {
                        n::mark_car_as_no_longer_needed(s);
                    }
                    n::make_indestructible(ped, veh);
                    log!("JACK gt={now} player in car {veh} driven by {driver}");
                    self.drive(veh, target);
                    return;
                }
                let driver_ok = self.driver.is_some_and(|d| !n::is_char_dead(d));
                if !n::is_char_in_any_car(ped) || n::is_car_dead(run.veh) || !driver_ok {
                    self.end_run("lost the car or driver", true);
                    return;
                }
                let pos = n::char_coordinates(ped);
                let heading = n::car_heading(run.veh);
                let speed = n::car_speed(run.veh);
                run.traveled += dist3d(pos, run.last_pos);
                run.last_pos = pos;
                if speed > 1.0 {
                    run.last_moving_ms = now;
                }
                let d = dist2d(pos, run.target);
                let t = now.wrapping_sub(run.start_ms);
                let still_ms = now.wrapping_sub(run.last_moving_ms);
                let (veh, target, reissues, traveled) =
                    (run.veh, run.driving_to.unwrap_or(run.target), run.reissues, run.traveled);
                let weather = weather(n::current_weather());
                log!(
                    "T run={} t={t} gt={now} dist={d:.1} trav={traveled:.1} pos={:.1},{:.1},{:.1} hdg={heading:.1} spd={speed:.1} fog={} rain={}",
                    self.run_no,
                    pos[0],
                    pos[1],
                    pos[2],
                    u8::from(weather == Weather::Fog),
                    u8::from(weather == Weather::Rain),
                );
                if self.detour(pos, heading, t, now) {
                    return;
                }
                self.follow_route(pos);
                if d < self.cfg.arrive_radius {
                    self.end_run("arrived", false);
                } else if t > self.cfg.timeout_ms {
                    self.end_run("timeout", false);
                } else if still_ms > 15_000 {
                    if reissues >= 3 {
                        self.end_run("stuck", false);
                    } else {
                        if let State::Driving(run) = &mut self.state {
                            run.reissues += 1;
                            run.last_moving_ms = now;
                        }
                        log!("STUCK re-issuing drive task ({})", reissues + 1);
                        self.drive(veh, target);
                    }
                }
            }
        }
    }

    /// Creates the car on the road node nearest the player, facing the road direction that leads to the
    /// next run's target, and remembers that target for the run.
    fn spawn_car(&mut self, model: u32) -> Option<u32> {
        let pos = n::char_coordinates(self.ped);
        let Some((node, heading)) = n::closest_car_node_with_heading(pos) else {
            log!("SPAWN failed: no car node near {:.1},{:.1},{:.1}", pos[0], pos[1], pos[2]);
            return None;
        };
        let target = self.pick_target(self.run_no + 1, node);
        let ahead = |h: f32| {
            let r = h.to_radians();
            [node[0] - 30.0 * r.sin(), node[1] + 30.0 * r.cos(), node[2]]
        };
        let heading = match target {
            Some(t) if n::travel_distance(ahead(heading + 180.0), t) < n::travel_distance(ahead(heading), t) => {
                (heading + 180.0) % 360.0
            }
            _ => heading,
        };
        self.pending_target = target;
        log!("SPAWN create_car at {:.1},{:.1},{:.1} heading {:.1}", node[0], node[1], node[2], heading);
        let veh = n::create_car(model, [node[0], node[1], node[2] + 1.0]);
        n::set_car_heading(veh, heading);
        n::set_car_on_ground_properly(veh);
        n::mark_model_as_no_longer_needed(model);
        log!("SPAWN car={veh}");
        self.spawned = Some(veh);
        Some(veh)
    }

    /// Puts an owned car generator on a road node about 40 m from the player, and moves the player out of its
    /// range (see `OWNED_AWAY_M`).
    fn start_owned_test(&mut self, now: u32) {
        let pos = n::char_coordinates(self.ped);
        let Some((spot, heading)) = n::closest_car_node_with_heading([pos[0] + 40.0, pos[1], pos[2]]) else {
            log!("OWNED no road node near {:.1},{:.1}", pos[0], pos[1]);
            self.begin_run(now);
            return;
        };
        let model = n::hash_key(&self.cfg.model);
        n::request_model(model);
        let cargen = n::create_owned_car_generator(spot, heading, model);
        let away = n::closest_car_node([spot[0] - OWNED_AWAY_M, spot[1], spot[2]]).unwrap_or([
            spot[0] - OWNED_AWAY_M,
            spot[1],
            spot[2],
        ]);
        n::set_char_coordinates(self.ped, away);
        log!(
            "OWNED generator {cargen} at {:.1},{:.1},{:.1}; player moved to {:.1},{:.1}",
            spot[0],
            spot[1],
            spot[2],
            away[0],
            away[1]
        );
        self.state = State::OwnedGen { cargen, spot, since_ms: now, back: false };
    }

    /// Loads the chauffeur's model, and a car's when the player is on foot; the run starts once they are in.
    fn begin_run(&mut self, now: u32) {
        let model = |name: &std::ffi::CString| {
            let hash = n::hash_key(name);
            n::request_model(hash);
            log!("SPAWN request model {name:?} hash={hash:08X}");
            hash
        };
        let car_model = (!n::is_char_in_any_car(self.ped)).then(|| model(&self.cfg.model));
        let driver_model = model(&self.cfg.driver_model);
        self.state = State::WaitModel { car_model, driver_model, since_ms: now };
    }

    /// The configured target of the run, or a road node about `distance` away from `pos`, in a direction that
    /// differs per run. Nodes whose road distance is far longer than the straight line sit across water, behind
    /// bridges a fresh save keeps closed. Configured targets are not moved to the closest car node, which can be
    /// hundreds of metres off for a target outside the streamed areas.
    fn pick_target(&self, run_no: u32, pos: V3) -> Option<V3> {
        if !self.cfg.targets.is_empty() {
            return Some(self.cfg.targets[(run_no as usize - 1) % self.cfg.targets.len()]);
        }
        (0..16).find_map(|attempt| {
            let ang = ((run_no as f32) * 137.5 + attempt as f32 * 22.5).to_radians();
            let want = [pos[0] + self.cfg.distance * ang.cos(), pos[1] + self.cfg.distance * ang.sin(), pos[2]];
            n::closest_car_node(want).filter(|node| {
                let straight = dist2d(*node, pos);
                straight > self.cfg.distance * 0.5 && n::travel_distance(pos, *node) < straight * self.cfg.max_detour
            })
        })
    }

    fn start_drive(&mut self, veh: u32, now: u32) {
        let ped = self.ped;
        n::make_indestructible(ped, veh);
        let pos = n::char_coordinates(ped);
        self.run_no += 1;
        let target = self.pending_target.take().or_else(|| self.pick_target(self.run_no, pos));
        let Some(target) = target else {
            log!("RUN {} failed: no target node around {:.1},{:.1}", self.run_no, pos[0], pos[1]);
            self.finish_series();
            return;
        };
        if !self.cfg.voices.is_empty() {
            let id = &self.cfg.voices[(self.run_no as usize - 1) % self.cfg.voices.len()];
            self.switch_voice = Some(VoiceSwitch::To(id.clone()));
        }
        let blip = n::add_route_blip(target);
        self.drive(veh, target);
        log!(
            "RUN {} start car={} from={:.1},{:.1},{:.1} target={:.1},{:.1},{:.1} straight={:.1} route={:.1}",
            self.run_no,
            veh,
            pos[0],
            pos[1],
            pos[2],
            target[0],
            target[1],
            target[2],
            dist2d(pos, target),
            n::travel_distance(pos, target)
        );
        self.state = State::Driving(Run {
            veh,
            target,
            blip,
            start_ms: now,
            last_moving_ms: now,
            reissues: 0,
            traveled: 0.0,
            last_pos: pos,
            route_sig: 0,
            waypoint: 0,
            driving_to: None,
            detour: None,
            detoured: false,
            jack_since: None,
            jacked: false,
        });
    }

    /// With `detour_at_s`, sends the car once off the route, to a road node to its side, so the GPS reroutes;
    /// true while the detour lasts.
    fn detour(&mut self, pos: V3, heading: f32, t: u32, now: u32) -> bool {
        let State::Driving(run) = &mut self.state else { return false };
        if let Some((to, since)) = run.detour {
            if dist2d(pos, to) > DETOUR_DONE_M && now.wrapping_sub(since) < DETOUR_MAX_MS {
                return true;
            }
            run.detour = None;
            run.driving_to = None;
            run.route_sig = 0;
            let (veh, target) = (run.veh, run.target);
            log!("DETOUR done at {:.1},{:.1}", pos[0], pos[1]);
            self.drive(veh, target);
            return false;
        }
        let due = self.cfg.detour_at_s.is_some_and(|s| t >= s * 1000);
        if !due || run.detoured {
            return false;
        }
        run.detoured = true;
        let r = (heading + 90.0).to_radians();
        let Some(to) = n::closest_car_node([pos[0] - DETOUR_M * r.sin(), pos[1] + DETOUR_M * r.cos(), pos[2]]) else {
            return false;
        };
        run.detour = Some((to, now));
        let veh = run.veh;
        log!("DETOUR to {:.1},{:.1},{:.1}", to[0], to[1], to[2]);
        self.drive(veh, to);
        true
    }

    /// With `follow_gps`, drives the car point by point along the game's GPS route to the target, so the
    /// car takes the turns the GPS voice announces.
    fn follow_route(&mut self, pos: V3) {
        use std::hash::{Hash, Hasher};
        let State::Driving(run) = &self.state else { return };
        if !self.cfg.follow_gps {
            return;
        }
        let target = run.target;
        let Some((slot, s)) = (0..2)
            .map(|i| (i, crate::gps::slot(i)))
            .find(|(_, s)| s.state == 3 && dist2d(s.dest, target) < 5.0 && s.points.len() >= 2)
        else {
            return;
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        slot.hash(&mut h);
        for p in &s.points {
            p.map(f32::to_bits).hash(&mut h);
        }
        let sig = h.finish();
        let State::Driving(run) = &mut self.state else { return };
        if run.route_sig != sig {
            run.route_sig = sig;
            run.waypoint = 1;
        }
        while run.waypoint < s.points.len() && dist2d(s.points[run.waypoint], pos) < 15.0 {
            run.waypoint += 1;
        }
        let next = s.points.get(run.waypoint).copied().unwrap_or(target);
        if run.driving_to == Some(next) {
            return;
        }
        run.driving_to = Some(next);
        let (veh, waypoint) = (run.veh, run.waypoint);
        log!(
            "WAYPOINT slot={slot} point={waypoint}/{} -> {:.1},{:.1},{:.1}",
            s.points.len(),
            next[0],
            next[1],
            next[2]
        );
        self.drive(veh, next);
    }

    /// Writes every loaded path node to PqpNavi.nodes.txt and logs the car generators in use.
    fn dump_world(&self) {
        use std::fmt::Write;
        let nodes = world::nodes();
        let mut text = String::new();
        for nd in &nodes {
            let links: Vec<String> = nd
                .links
                .iter()
                .map(|l| {
                    format!(
                        "{}:{}:{:02X}{:02X}{:02X}{:02X}",
                        l.to.0, l.to.1, l.data[0], l.data[1], l.data[2], l.data[3]
                    )
                })
                .collect();
            let water = n::water_height(nd.pos[0], nd.pos[1], nd.pos[2]).map_or("-".to_owned(), |h| format!("{h:.2}"));
            let _ = writeln!(
                text,
                "{} {} {:.3} {:.3} {:.3} {:02X} {:02X} {:02X} {:02X} {water} {}",
                nd.area,
                nd.id,
                nd.pos[0],
                nd.pos[1],
                nd.pos[2],
                nd.flags[0],
                nd.flags[1],
                nd.flags[2],
                nd.flags[3],
                links.join(",")
            );
        }
        let path = self.ini.with_extension("").with_extension("nodes.txt");
        let written = std::fs::write(&path, text);
        let areas: std::collections::HashSet<u16> = nodes.iter().map(|nd| nd.area).collect();
        log!(
            "DIAG nodes: {} in {} areas, {} road, written to {} ({:?})",
            nodes.len(),
            areas.len(),
            nodes.iter().filter(|nd| nd.road()).count(),
            path.display(),
            written.err()
        );
        for g in world::generators() {
            let raw: Vec<String> = g.raw.iter().map(|b| format!("{b:02X}")).collect();
            log!(
                "GEN {} pos={:.1},{:.1},{:.1} flags={:02X} owned={} raw={}",
                g.index,
                g.pos[0],
                g.pos[1],
                g.pos[2],
                g.flags,
                g.flags & 0x04 != 0,
                raw.join("")
            );
        }
    }

    /// Moves a stuck car onto a road node about 150 m away, so the next run does not start in the same jam.
    fn relocate(&self, veh: u32, from: V3) {
        let ang = (self.run_no as f32 * 97.0).to_radians();
        let want = [from[0] + 150.0 * ang.cos(), from[1] + 150.0 * ang.sin(), from[2]];
        if let Some((node, heading)) = n::closest_car_node_with_heading(want) {
            n::set_car_coordinates(veh, node);
            n::set_car_heading(veh, heading);
            n::set_car_on_ground_properly(veh);
            log!("RELOCATE car to {:.1},{:.1},{:.1} heading {:.1}", node[0], node[1], node[2], heading);
        }
    }

    fn end_run(&mut self, reason: &str, abort_series: bool) {
        let ped = self.ped;
        let state = std::mem::replace(&mut self.state, State::Idle);
        let State::Driving(run) = state else {
            log!("SERIES {reason}");
            self.finish_series();
            return;
        };
        n::remove_blip(run.blip);
        let pos = n::char_coordinates(ped);
        log!("RUN {} end: {} dist={:.1} trav={:.1}", self.run_no, reason, dist2d(pos, run.target), run.traveled);
        self.runs_left = self.runs_left.saturating_sub(1);
        let car_ok =
            n::is_char_in_any_car(ped) && !n::is_car_dead(run.veh) && self.driver.is_some_and(|d| !n::is_char_dead(d));
        if !abort_series && self.runs_left > 0 && car_ok {
            if reason == "stuck" {
                self.relocate(run.veh, pos);
            }
            self.start_drive(run.veh, n::game_timer());
        } else {
            self.finish_series();
        }
    }

    fn finish_series(&mut self) {
        let (player, ped) = (self.player, self.ped);
        self.state = State::Idle;
        self.runs_left = 0;
        if let Some(driver) = self.driver.take() {
            n::delete_char(driver);
        }
        if n::is_char_in_any_car(ped) {
            let veh = n::car_char_is_using(ped);
            if !n::is_car_dead(veh) {
                n::warp_char_into_car(ped, veh);
            }
        }
        if let Some(veh) = self.spawned.take() {
            n::mark_car_as_no_longer_needed(veh);
        }
        n::clear_char_tasks(ped);
        n::set_wanted_suppressed(player, false);
        n::set_char_invincible(ped, false);
        n::set_player_control(player, true);
        if self.cfg.weather.is_some() {
            n::release_weather();
        }
        log!("SERIES finished");
        if self.cfg.quit_when_done {
            log!("SERIES quitting the game");
            use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
            unsafe { TerminateProcess(GetCurrentProcess(), 0) };
        }
    }
}
