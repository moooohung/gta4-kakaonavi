//! The plugin at run time: reads the GPS route and the roads under it every frame, runs the guide, and
//! speaks its cues in the voice of the car the player drives.

use crate::cars::Cars;
use crate::gps::{Slot, pick_slot, route_state};
use crate::guide::{Crossing, Guide, Phrasebook, Say, Snapshot};
use crate::natives as n;
use crate::settings::Settings;
use crate::voice::{self, Effects, Speaker, Voice};
use crate::world::{self, Roads};
use crate::{gps, log};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const GAP_MS: u32 = 250;
pub const FOGGY: u32 = 6;
/// Road data is re-read when route points are missing from it (areas stream in), at most this often.
const ROADS_REFRESH_MS: u32 = 5_000;
const PRUNE_MS: u32 = 10_000;

type PointKey = (i32, i32, i32);

fn point_key(p: [f32; 3]) -> PointKey {
    ((p[0] * 8.0).round() as i32, (p[1] * 8.0).round() as i32, (p[2] * 64.0).round() as i32)
}

/// Road data along the current route, kept while the route's points stay the same.
#[derive(Default)]
struct RouteRoads {
    sig: u64,
    node_flags: Vec<[u8; 4]>,
    crossings: Vec<Crossing>,
}

pub struct Navi {
    settings: Settings,
    /// Installed voices (id, display name, archive) by id; a voice loads when a car first speaks in it.
    installed: Vec<(String, String, PathBuf)>,
    ids: Vec<String>,
    voices: HashMap<String, Voice>,
    effects: Effects,
    /// The voice in use, and the car it belongs to.
    voice: Option<String>,
    car: Option<u32>,
    cars: Cars,
    speaker: Option<Speaker>,
    guide: Guide,
    key_was_down: bool,
    roads: Option<(u32, Roads)>,
    crossings: HashMap<(PointKey, PointKey), Vec<(f32, f32)>>,
    route: RouteRoads,
    route_sig: [u64; 2],
    last_prune: u32,
    /// Logs every route slot change, for checking test runs against the route.
    pub trace: bool,
    car_seen: Option<(u32, Option<bool>, bool, bool)>,
}

pub fn key_pressed(vk: i32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
        pid == windows_sys::Win32::System::Threading::GetCurrentProcessId()
            && (GetAsyncKeyState(vk) as u16 & 0x8000) != 0
    }
}

fn cue_text(s: &Say) -> String {
    let mut t = format!("event={}", s.event.name());
    if let Some(m) = s.at_m {
        t += &format!(" at={m}");
    }
    if let Some(r) = s.remaining_m {
        t += &format!(" rem={r:.1}");
    }
    if let Some(p) = s.node {
        t += &format!(" node={:.1},{:.1},{:.1}", p[0], p[1], p[2]);
    }
    let ids: Vec<String> = s.utterance.ids().iter().map(u16::to_string).collect();
    t + &format!(" dur={} phrases={}", s.duration_ms, ids.join(","))
}

fn points_sig(s: &Slot) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.state.hash(&mut h);
    s.flags.hash(&mut h);
    for p in &s.points {
        p.map(f32::to_bits).hash(&mut h);
    }
    h.finish()
}

impl Navi {
    /// Lists the voices in `voices_dir` and opens the audio device.
    pub fn start(ini: &Path, voices_dir: &Path) -> Navi {
        let speaker = Speaker::open().inspect_err(|e| log!("audio: no output device: {e}")).ok();
        let settings = Settings::load(ini);
        let installed = voice::list(voices_dir);
        let navi = Navi {
            guide: Guide::new(Phrasebook::new(), settings.limits()),
            settings,
            ids: installed.iter().map(|(id, _, _)| id.clone()).collect(),
            installed,
            voices: HashMap::new(),
            effects: Effects::load(&voices_dir.join("effects")),
            voice: None,
            car: None,
            cars: Cars::default(),
            speaker,
            key_was_down: false,
            roads: None,
            crossings: HashMap::new(),
            route: RouteRoads::default(),
            route_sig: [0; 2],
            last_prune: 0,
            trace: false,
            car_seen: None,
        };
        log!("voices: {:?}, {} effects", navi.ids, navi.effects.loaded());
        gps::set_muted(navi.speaker.is_some() && !navi.ids.is_empty());
        navi
    }

    /// Loads voice `id` if needed; a voice that does not load leaves the installed list.
    fn ensure_voice(&mut self, id: &str) -> bool {
        if self.voices.contains_key(id) {
            return true;
        }
        let Some((_, name, path)) = self.installed.iter().find(|(i, _, _)| i == id) else { return false };
        let started = std::time::Instant::now();
        match Voice::load(path, id.to_owned(), name.clone()) {
            Ok(v) => {
                log!(
                    "VOICE loaded {id} {:?}: {} phrases in {} ms",
                    v.name,
                    v.book.len(),
                    started.elapsed().as_millis()
                );
                self.voices.insert(id.to_owned(), v);
                true
            }
            Err(e) => {
                log!("VOICE {id} not loaded: {e}");
                self.ids.retain(|i| i != id);
                false
            }
        }
    }

    fn use_voice(&mut self, id: &str) {
        if let Some(v) = self.voices.get(id) {
            self.guide.set_voice(v.phrasebook(&self.effects));
            self.voice = Some(id.to_owned());
        }
    }

    /// Gives the car the player just got into its voice.
    fn enter_car(&mut self, car: u32, now: u32) {
        let model = n::car_model(car);
        loop {
            let entered = self.cars.enter(car, model, &self.settings.owned_voice, &self.ids, voice::random);
            let Some((voice, owned)) = entered.map(|(v, o)| (v.to_owned(), o)) else { return };
            if self.ensure_voice(&voice) {
                log!("VOICE gt={now} car={car} model={model:08X} owned={owned} voice={voice}");
                self.use_voice(&voice);
                return;
            }
            self.cars.forget(car);
        }
    }

    /// Switches to voice `id` the way the switch key does, for the test driver.
    pub fn switch_to(&mut self, ped: u32, now: u32, id: &str) {
        self.sync_car(ped, now);
        if self.ensure_voice(id) {
            self.apply_switch(now, id.to_owned());
        }
    }

    /// Notices the car the player got into (or left) and returns it, 0 on foot.
    fn sync_car(&mut self, ped: u32, now: u32) -> u32 {
        let car = if n::is_char_in_any_car(ped) { n::car_char_is_using(ped) } else { 0 };
        if car == 0 {
            self.car = None;
        } else if self.car != Some(car) {
            self.car = Some(car);
            self.enter_car(car, now);
        }
        car
    }

    /// Switches the current car, and only it, to the next voice pack and plays the new voice's preview; nothing
    /// on foot.
    pub fn next_voice(&mut self, ped: u32, now: u32) {
        self.sync_car(ped, now);
        let Some(current) = self.car.and_then(|c| self.cars.voice(c)).map(str::to_owned) else { return };
        loop {
            if self.ids.is_empty() {
                return;
            }
            let next = self.ids.iter().position(|i| *i == current).map_or(0, |c| (c + 1) % self.ids.len());
            let id = self.ids[next].clone();
            if self.ensure_voice(&id) {
                self.apply_switch(now, id);
                return;
            }
        }
    }

    fn apply_switch(&mut self, now: u32, id: String) {
        let Some(car) = self.car else { return };
        let owned = self.cars.set_voice(car, &id);
        self.use_voice(&id);
        log!("SWITCH gt={now} car={:?} owned={owned} voice={id}", self.car);
        let gain = self.settings.gain();
        if let (Some(speaker), Some(v)) = (&self.speaker, self.voices.get(&id))
            && let Some(u) = v.preview()
        {
            let duration_ms: u32 = u.ids().iter().map(|i| v.book[i]).sum();
            speaker.play(v.clips(&u, &self.effects), gain);
            self.guide.hold(now + duration_ms + GAP_MS);
            log!("PREVIEW gt={now} voice={id} dur={duration_ms}");
        }
    }

    /// Node flags and crossing roads for the points of `slot`.
    fn route_roads(&mut self, slot: &Slot, now: u32) {
        let sig = points_sig(slot);
        if sig == self.route.sig {
            return;
        }
        let stale = self.roads.as_ref().is_none_or(|(t, roads)| {
            now.wrapping_sub(*t) >= ROADS_REFRESH_MS && slot.points.iter().any(|p| roads.flags_at(*p).is_none())
        });
        if stale {
            let started = std::time::Instant::now();
            let roads = Roads::read();
            log!("ROADS gt={now} {} road nodes read in {} ms", roads.node_count(), started.elapsed().as_millis());
            self.roads = Some((now, roads));
            self.crossings.clear();
        }
        let Some((_, roads)) = &self.roads else { return };
        let node_flags = slot.points.iter().map(|p| roads.flags_at(*p).unwrap_or_default()).collect();
        let mut crossings = Vec::new();
        for (seg, w) in slot.points.windows(2).enumerate() {
            let found =
                self.crossings.entry((point_key(w[0]), point_key(w[1]))).or_insert_with(|| roads.crossings(w[0], w[1]));
            crossings.extend(found.iter().map(|&(t, z)| Crossing { seg, t, z }));
        }
        self.route = RouteRoads { sig, node_flags, crossings };
    }

    fn log_routes(&mut self, slots: &[Slot], picked: Option<usize>) {
        for (i, s) in slots.iter().enumerate() {
            let sig = points_sig(s);
            if sig == self.route_sig[i] {
                continue;
            }
            self.route_sig[i] = sig;
            let pts: Vec<String> = s.points.iter().map(|p| format!("{:.1},{:.1},{:.1}", p[0], p[1], p[2])).collect();
            let flags: Vec<String> = s.flags.iter().map(|f| format!("{f:02X}")).collect();
            let mut extra = String::new();
            if picked == Some(i) && s.state == 3 {
                let nf: Vec<String> =
                    self.route.node_flags.iter().map(|f| f.iter().map(|b| format!("{b:02X}")).collect()).collect();
                let cross: Vec<String> =
                    self.route.crossings.iter().map(|c| format!("{}:{:.3}:{:.2}", c.seg, c.t, c.z)).collect();
                extra = format!(" nf=[{}] cross=[{}]", nf.join(" "), cross.join(";"));
            }
            log!(
                "ROUTE slot={i} state={} n={} dest={:.1},{:.1},{:.1} off={:.1} pts=[{}] flags=[{}]{extra}",
                s.state,
                s.points.len(),
                s.dest[0],
                s.dest[1],
                s.dest[2],
                s.off_route,
                pts.join(";"),
                flags.join(" ")
            );
        }
    }

    /// Logs the car the player uses whenever it, its +0xF16 "has been owned" bit (set by any use, so diagnostic
    /// only) or the player's state in it changes.
    fn observe_car(&mut self, ped: u32, now: u32) {
        let car = n::car_char_is_using(ped);
        let state = (car, world::owned_by_player(car), n::is_char_in_any_car(ped), n::is_char_getting_in_to_a_car(ped));
        if self.car_seen != Some(state) {
            self.car_seen = Some(state);
            let model = if car != 0 { n::car_model(car) } else { 0 };
            log!(
                "CAR gt={now} handle={car} model={model:08X} had_bit={:?} in={} entering={}",
                state.1,
                state.2,
                state.3
            );
        }
    }

    pub fn tick(&mut self, ped: u32, now: u32) {
        self.observe_car(ped, now);
        let key = key_pressed(self.settings.switch_key);
        if key && !self.key_was_down {
            self.next_voice(ped, now);
        }
        self.key_was_down = key;

        if now.wrapping_sub(self.last_prune) >= PRUNE_MS {
            self.last_prune = now;
            self.cars.retain(n::does_vehicle_exist);
        }
        // Every tick: a generator lets go of its car the moment the player takes control of it.
        for car in world::owned_generator_cars() {
            self.cars.note_owned(car);
        }

        let car = self.sync_car(ped, now);
        let driving = car != 0;
        let pos = n::char_coordinates(ped);
        let (heading_deg, speed) = if car != 0 { (n::car_heading(car), n::car_speed(car)) } else { (0.0, 0.0) };

        let slots = [gps::slot(0), gps::slot(1)];
        let picked = pick_slot(&slots);
        let picked_index = picked.map(|s| if std::ptr::eq(s, &slots[0]) { 0 } else { 1 });
        if let Some(s) = picked.filter(|s| s.state == 3) {
            self.route_roads(s, now);
        }
        if self.trace {
            self.log_routes(&slots, picked_index);
        }
        let route = match picked.filter(|s| s.state == 3) {
            Some(_) => route_state(picked, &self.route.node_flags, self.route.crossings.clone()),
            None => route_state(picked, &[], Vec::new()),
        };
        let foggy = n::current_weather() == FOGGY;
        let step = self.guide.step(&Snapshot { time_ms: now, driving, pos, heading_deg, speed, route, foggy });
        for d in &step.dropped {
            log!("DROP gt={now} {}", cue_text(d));
        }
        let Some(say) = step.say else { return };
        let gain = self.settings.gain();
        let voice = self.voice.clone().unwrap_or_default();
        if let (Some(speaker), Some(v)) = (&self.speaker, self.voices.get(&voice)) {
            speaker.play(v.clips(&say.utterance, &self.effects), gain);
        }
        log!("CUE gt={now} {} spd={speed:.1} voice={voice}", cue_text(&say));
    }
}
