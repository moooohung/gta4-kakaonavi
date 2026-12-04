//! The plugin at run time: reads the GPS route and the roads under it every frame, runs the guide, and
//! speaks its cues in the voice of the car the player drives.

use crate::gps::{LaneChange, Slot, SlotRoads, pick_slot, route_state};
use crate::natives as n;
use crate::rails::Rails;
use crate::world::{self, OtherRoad, Roads};
use crate::{gps, text};
use pqpnavi_core::cars::Cars;
use pqpnavi_core::guide::{
    Crossing, Guide, Junctions, Landmark, Phrasebook, Route, RouteState, Snapshot, SpeedLimit, V3, Weather, cue_text,
    is_highway,
};
use pqpnavi_core::log;
use pqpnavi_core::settings::Settings;
use pqpnavi_core::voice::{self, Effects, Speaker, Voice};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const GAP_MS: u32 = 250;

/// The weather of eWeatherType `w` (see `natives::current_weather`): rain (4), drizzle (5) and lightning, the
/// thunderstorm (7), wet the road.
pub fn weather(w: u32) -> Weather {
    match w {
        4 | 5 | 7 => Weather::Rain,
        6 => Weather::Fog,
        _ => Weather::Clear,
    }
}
/// The path network is re-read when part of the route is missing from it (areas stream in), at most this often.
const ROADS_REFRESH_MS: u32 = 5_000;
const PRUNE_MS: u32 = 10_000;
/// The street of the road node nearest the car is looked up at most this often.
const STREET_REFRESH_MS: u32 = 1_000;

type PointKey = (i32, i32, i32);

fn point_key(p: [f32; 3]) -> PointKey {
    ((p[0] * 8.0).round() as i32, (p[1] * 8.0).round() as i32, (p[2] * 64.0).round() as i32)
}

/// The game's English text by key.
type Names = HashMap<u32, String>;

/// The English name of the street with text key `key`; a name missing from the text is no name, so the street
/// counts as city.
fn street_name(english: &Names, key: u32) -> &str {
    english.get(&key).map_or("", |s| s.trim())
}

/// Sets `street` to the name of the street with text key `key`, or leaves it when no named road node was in
/// range, so a stretch of unnamed nodes keeps the last street's limit. Returns whether it changed.
fn take_street(street: &mut String, english: &Names, key: Option<u32>) -> bool {
    let Some(name) = key.map(|k| street_name(english, k)).filter(|n| !n.is_empty() && n != street) else {
        return false;
    };
    *street = name.to_owned();
    true
}

/// What the path network holds along one route segment.
struct Segment {
    /// The links of the path between the segment's ends, when it was found.
    path: Option<Vec<(u8, V3)>>,
    crossings: Vec<(f32, f32)>,
    /// The last link into the segment's end (byte +5), and the ends of its links that reach traffic lights.
    last_link: u8,
    signals: Vec<V3>,
    /// The toll booth sites its path runs through, by centre.
    tolls: Vec<V3>,
    /// Where its path crosses a train track at the road's level.
    rails: Vec<V3>,
}

/// Road data along the current route, from the path network as last read (with when). It is kept while the
/// route's points stay the same, unless some of it was missing: areas stream in as the car drives, so then the
/// network is read again at most every `ROADS_REFRESH_MS`.
#[derive(Default)]
struct RouteRoads {
    network: Option<(u32, Roads)>,
    segments: HashMap<(PointKey, PointKey), Segment>,
    sig: u64,
    roads: SlotRoads,
    complete: bool,
    rails: Rails,
}

impl RouteRoads {
    /// Brings the road data up to date with the ready route of `slot` (points signature `sig`); `read` reads the
    /// network, and `english` names streets.
    fn update(&mut self, slot: &Slot, sig: u64, now: u32, read: impl FnOnce() -> Roads, english: &Names) {
        let refresh_due = self.network.as_ref().is_none_or(|(t, _)| now.wrapping_sub(*t) >= ROADS_REFRESH_MS);
        if sig == self.sig && (self.complete || !refresh_due) {
            return;
        }
        self.sig = sig;
        self.resolve(slot, english);
        if !self.complete && refresh_due {
            self.network = Some((now, read()));
            self.segments.clear();
            self.resolve(slot, english);
        }
    }

    fn resolve(&mut self, slot: &Slot, english: &Names) {
        let Some((_, network)) = &self.network else {
            (self.roads, self.complete) = (SlotRoads::default(), false);
            return;
        };
        let points = &slot.points;
        let nodes: Vec<Option<([u8; 4], u32)>> = points.iter().map(|p| network.node_at(*p)).collect();
        let mut complete = nodes.iter().all(Option::is_some);
        let mut roads = SlotRoads {
            node_flags: nodes.iter().map(|n| n.map_or([0; 4], |n| n.0)).collect(),
            streets: nodes.iter().map(|n| n.map_or("", |n| street_name(english, n.1)).to_owned()).collect(),
            links: vec![0],
            ..SlotRoads::default()
        };
        let mut last_lanes: Option<(u8, V3)> = None;
        for (seg, w) in points.windows(2).enumerate() {
            let found = self.segments.entry((point_key(w[0]), point_key(w[1]))).or_insert_with(|| {
                let path = network.path(w[0], w[1]);
                let links = path.as_deref().unwrap_or_default();
                let mut tolls: Vec<V3> = links.iter().filter_map(|l| gps::toll_site(l.1)).collect();
                tolls.dedup();
                let nodes: Vec<V3> = [w[0]].into_iter().chain(links.iter().map(|l| l.1)).collect();
                Segment {
                    crossings: network.crossings(w[0], w[1]),
                    last_link: links.last().map_or(0, |l| l.0),
                    signals: links.iter().filter(|l| gps::signalled(l.0)).map(|l| l.1).collect(),
                    tolls,
                    rails: nodes.windows(2).flat_map(|n| self.rails.level_crossings(n[0], n[1])).collect(),
                    path,
                }
            });
            complete &= found.path.is_some();
            if found.path.is_none() {
                last_lanes = None;
            }
            for &(byte, end) in found.path.iter().flatten() {
                let lanes = byte & gps::LINK_LANES;
                if let Some((from, at)) = last_lanes.filter(|&(from, _)| from != lanes) {
                    roads.lane_changes.push(LaneChange { seg, at, from, to: lanes });
                }
                last_lanes = Some((lanes, end));
            }
            roads.crossings.extend(found.crossings.iter().map(|&(t, z)| Crossing { seg, t, z }));
            roads.links.push(found.last_link);
            roads.signals.extend(found.signals.iter().map(|&at| Landmark { seg, at }));
            for &at in &found.tolls {
                if !roads.tolls.iter().any(|t| t.at == at) {
                    roads.tolls.push(Landmark { seg, at });
                }
            }
            roads.rails.extend(found.rails.iter().map(|&at| Landmark { seg, at }));
        }
        if let RouteState::Ready(route) = route_state(Some(slot), &roads) {
            let paths: Vec<Option<&[(u8, V3)]>> =
                points.windows(2).map(|w| self.segments[&(point_key(w[0]), point_key(w[1]))].path.as_deref()).collect();
            let (junctions, other_roads, retry) = network.junction_geometry(&route, &paths);
            (roads.junctions, roads.other_roads) = (junctions, other_roads);
            complete &= !retry;
        }
        (self.roads, self.complete) = (roads, complete);
    }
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
    route: RouteRoads,
    route_log: RouteLog,
    last_prune: u32,
    /// Logs every route slot change, for checking test runs against the route.
    pub trace: bool,
    car_seen: Option<(u32, Option<bool>, bool, bool)>,
    /// The name of the street of the named road node nearest the car, and when it was looked up.
    street: String,
    street_read: Option<u32>,
    /// The game's English text by key, for the street names the speed limits are told by.
    english: Names,
    /// The game window had focus at the last tick. The game keeps running but goes silent without it (FusionFix
    /// BlockOnLostFocus = 0), so the voice goes silent too.
    focused: bool,
    /// A test run with the game behind the user's windows: the voice speaks without focus.
    pub background: bool,
}

/// The game's window is the foreground window.
fn game_focused() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    pid == unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessId() }
}

pub fn key_pressed(vk: i32) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    game_focused() && (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0
}

/// The ROUTE line's `jn` field: for each junction group whose roads are known, its first point index, then the
/// directions of the approach, the selected road and the other roads, as `first:ax,ay>sx,sy|x,y,x,y` joined by
/// `;` (`replay::parse_slot` reads it back). Each number is written in full, so a replay decides as the plugin did.
fn junctions_field(route: &Route) -> String {
    let xy = |d: [f32; 2]| format!("{},{}", d[0], d[1]);
    let groups: Vec<String> = route
        .junctions
        .entries(route)
        .map(|(first, g)| {
            let others: Vec<String> = g.alternatives().map(xy).collect();
            format!("{first}:{}>{}|{}", xy(g.approach()), xy(g.selected()), others.join(","))
        })
        .collect();
    groups.join(";")
}

/// The ROUTE line's `or` field: each road out of a junction group the route does not take, as its group's first
/// point index, its nodes (position, 1 for a tunnel node) and the road links crossing it (link, fraction along
/// it, height of the other road), as `first>x,y,z,1 x,y,z,0|i:t:z i:t:z` joined by `;`.
fn other_roads_field(roads: &[OtherRoad]) -> String {
    let road = |r: &OtherRoad| {
        let nodes: Vec<String> =
            r.nodes.iter().map(|(p, t)| format!("{:.3},{:.3},{:.3},{}", p[0], p[1], p[2], u8::from(*t))).collect();
        let cross: Vec<String> = r.crossings.iter().map(|(i, t, z)| format!("{i}:{t:.3}:{z:.2}")).collect();
        format!("{}>{}|{}", r.first, nodes.join(" "), cross.join(" "))
    };
    roads.iter().map(road).collect::<Vec<_>>().join(";")
}

/// What the ROUTE lines last told of each GPS slot: its points signature, and its junction roads, the other roads
/// out of them and rail crossings, which a later read of the network can fill in for the same points.
#[derive(Default)]
struct RouteLog([(u64, Junctions, Vec<OtherRoad>, Vec<Landmark>); 2]);

impl RouteLog {
    /// The ROUTE lines of the slots whose points, junction roads or rail crossings changed since their last line;
    /// the ready slot `picked` gets the road data `roads` along it.
    fn lines(&mut self, slots: &[Slot], picked: Option<usize>, roads: &SlotRoads) -> Vec<String> {
        let mut out = Vec::new();
        for (i, s) in slots.iter().enumerate() {
            let ready = picked == Some(i) && s.state == 3;
            let told = match ready {
                true => (points_sig(s), roads.junctions.clone(), roads.other_roads.clone(), roads.rails.clone()),
                false => (points_sig(s), Junctions::default(), Vec::new(), Vec::new()),
            };
            if told == self.0[i] {
                continue;
            }
            self.0[i] = told;
            let pts: Vec<String> = s.points.iter().map(|p| format!("{:.1},{:.1},{:.1}", p[0], p[1], p[2])).collect();
            let flags: Vec<String> = s.flags.iter().map(|f| format!("{f:02X}")).collect();
            let mut extra = String::new();
            if ready {
                let r = roads;
                let nf: Vec<String> =
                    r.node_flags.iter().map(|f| f.iter().map(|b| format!("{b:02X}")).collect()).collect();
                let cross: Vec<String> =
                    r.crossings.iter().map(|c| format!("{}:{:.3}:{:.2}", c.seg, c.t, c.z)).collect();
                let ln: Vec<String> = r.links.iter().map(|l| format!("{l:02X}")).collect();
                let landmarks = |ls: &[Landmark]| {
                    let l: Vec<String> =
                        ls.iter().map(|l| format!("{}:{:.3},{:.3},{:.3}", l.seg, l.at[0], l.at[1], l.at[2])).collect();
                    l.join(";")
                };
                let jn = match route_state(Some(s), r) {
                    RouteState::Ready(route) => junctions_field(&route),
                    _ => String::new(),
                };
                let lc: Vec<String> = r
                    .lane_changes
                    .iter()
                    .map(|c| format!("{}:{:.3},{:.3},{:.3}:{}>{}", c.seg, c.at[0], c.at[1], c.at[2], c.from, c.to))
                    .collect();
                extra = format!(
                    " nf=[{}] cross=[{}] ln=[{}] sig=[{}] toll=[{}] rail=[{}] jn=[{jn}] or=[{}] lc=[{}] st=[{}]",
                    nf.join(" "),
                    cross.join(";"),
                    ln.join(" "),
                    landmarks(&r.signals),
                    landmarks(&r.tolls),
                    landmarks(&r.rails),
                    other_roads_field(&r.other_roads),
                    lc.join(";"),
                    r.streets.join(";")
                );
            }
            out.push(format!(
                "ROUTE slot={i} state={} n={} dest={:.1},{:.1},{:.1} off={:.1} pts=[{}] flags=[{}]{extra}",
                s.state,
                s.points.len(),
                s.dest[0],
                s.dest[1],
                s.dest[2],
                s.off_route,
                pts.join(";"),
                flags.join(" ")
            ));
        }
        out
    }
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
    /// Lists the voices in `voices_dir`, reads the English text of the GXT file `english` and the train tracks
    /// in the paths directory `paths`, and opens the audio device.
    pub fn start(ini: &Path, voices_dir: &Path, english: &Path, paths: &Path) -> Navi {
        let speaker = Speaker::open().inspect_err(|e| log!("audio: no output device: {e}")).ok();
        let settings = Settings::load(ini);
        let installed = voice::list(voices_dir);
        let english_text = text::read_from_disk(english).inspect_err(|e| log!("english text: {e}")).ok();
        let english_text = english_text.and_then(|b| text::main_table(&b));
        log!("english text: {} entries from {}", english_text.as_ref().map_or(0, Names::len), english.display());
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
            route: RouteRoads { rails: Rails::load(paths), ..RouteRoads::default() },
            route_log: RouteLog::default(),
            last_prune: 0,
            trace: false,
            car_seen: None,
            street: String::new(),
            street_read: None,
            english: english_text.unwrap_or_default(),
            focused: true,
            background: false,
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
        let gain = self.gain();
        if let (Some(speaker), Some(v)) = (&self.speaker, self.voices.get(&id))
            && let Some(u) = v.preview()
        {
            let duration_ms: u32 = u.ids().iter().map(|i| v.book[i]).sum();
            speaker.play(v.clips(&u, &self.effects), gain);
            self.guide.hold(now + duration_ms + GAP_MS);
            log!("PREVIEW gt={now} voice={id} dur={duration_ms}");
        }
    }

    fn log_routes(&mut self, slots: &[Slot], picked: Option<usize>) {
        for line in self.route_log.lines(slots, picked, &self.route.roads) {
            log!("{line}");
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

    /// The voice's volume: the setting's, or none while the game window is in the background outside a background
    /// test run.
    fn gain(&self) -> f32 {
        if self.focused || self.background { self.settings.gain() } else { 0.0 }
    }

    pub fn tick(&mut self, ped: u32, now: u32) {
        let focused = game_focused();
        if focused != self.focused {
            self.focused = focused;
            if let Some(speaker) = &self.speaker {
                speaker.set_volume(self.gain());
            }
            log!("FOCUS gt={now} focused={focused} gain={}", self.gain());
        }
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
        if driving && self.street_read.is_none_or(|t| now.wrapping_sub(t) >= STREET_REFRESH_MS) {
            self.street_read = Some(now);
            let key = world::nearest_road_street(pos, |k| !street_name(&self.english, k).is_empty());
            if take_street(&mut self.street, &self.english, key) {
                log!("STREET gt={now} key={:08X} name={}", key.unwrap_or_default(), self.street);
            }
        }

        let slots = [gps::slot(0), gps::slot(1)];
        let picked = pick_slot(&slots);
        let picked_index = picked.map(|s| if std::ptr::eq(s, &slots[0]) { 0 } else { 1 });
        if let Some(s) = picked.filter(|s| s.state == 3) {
            self.route.update(
                s,
                points_sig(s),
                now,
                || {
                    let started = std::time::Instant::now();
                    let roads = Roads::read();
                    log!(
                        "ROADS gt={now} {} road nodes read in {} ms",
                        roads.node_count(),
                        started.elapsed().as_millis()
                    );
                    roads
                },
                &self.english,
            );
        }
        if self.trace {
            self.log_routes(&slots, picked_index);
        }
        let route = match picked.filter(|s| s.state == 3) {
            Some(_) => route_state(picked, &self.route.roads),
            None => route_state(picked, &SlotRoads::default()),
        };
        let weather = weather(n::current_weather());
        let limit = SpeedLimit::setting(is_highway(&self.street));
        let step = self.guide.step(&Snapshot { time_ms: now, driving, pos, heading_deg, speed, route, weather, limit });
        if step.got_out {
            if let Some(speaker) = &self.speaker {
                speaker.stop();
            }
            log!("GOTOUT gt={now} voice stopped");
        }
        for d in &step.dropped {
            log!("DROP gt={now} {}", cue_text(d));
        }
        let Some(say) = step.say else { return };
        let gain = self.gain();
        let voice = self.voice.clone().unwrap_or_default();
        if let (Some(speaker), Some(v)) = (&self.speaker, self.voices.get(&voice)) {
            speaker.play(v.clips(&say.utterance, &self.effects), gain);
        }
        log!("CUE gt={now} {} spd={speed:.1} voice={voice}", cue_text(&say));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::network;
    use navpack::Event;
    use pqpnavi_core::guide::{JunctionGeometry, maneuvers};

    const POINTS: [V3; 3] = [[0.0, 0.0, 0.0], [0.0, 100.0, 0.0], [0.0, 200.0, 0.0]];

    /// The route's roads with the area of its last point loaded or not; lights end the link into it. The nodes
    /// are on streets with text keys 1, 2 and 3.
    fn roads(loaded: bool) -> Roads {
        let points = [[0.0, 0.0], [0.0, 100.0], [0.0, 200.0]];
        let mut nodes = match loaded {
            true => network(&points, &[(0, 1, 0x01, 0x01), (1, 2, 0x41, 0x01)]),
            false => network(&points[..2], &[(0, 1, 0x01, 0x01)]),
        };
        nodes.iter_mut().enumerate().for_each(|(i, n)| n.street = i as u32 + 1);
        Roads::from_nodes(&nodes)
    }

    fn english() -> Names {
        Names::from([(1, "Union Drive East".into()), (2, " Bridge Lane North ".into())])
    }

    fn unread() -> Roads {
        panic!("the network was read again")
    }

    #[test]
    fn route_first_read_with_an_area_unloaded_gets_its_lights_once_the_area_loads() {
        let mut route = RouteRoads::default();
        route.update(&slot(), 1, 1_000, || roads(false), &english());
        assert!(route.roads.signals.is_empty());
        route.update(&slot(), 1, 1_000 + ROADS_REFRESH_MS - 1, unread, &english());
        route.update(&slot(), 1, 1_000 + ROADS_REFRESH_MS, || roads(true), &english());
        assert_eq!(route.roads.signals, [Landmark { seg: 1, at: [0.0, 200.0, 0.0] }]);
        assert_eq!(route.roads.links, [0, 0x01, 0x41]);
    }

    #[test]
    fn a_track_across_the_routes_road_at_its_level_is_a_logged_rail_crossing() {
        let track = |z| Rails::from_tracks(&[vec![[-50.0, 150.0, z], [50.0, 150.0, z]]]);
        let crossings = |rails| {
            let mut route = RouteRoads { rails, ..RouteRoads::default() };
            route.update(&slot(), 1, 1_000, || roads(true), &english());
            let lines = RouteLog::default().lines(&[slot()], Some(0), &route.roads);
            let (_, logged) = crate::replay::parse_slot(&lines[0]).unwrap();
            let RouteState::Ready(r) = route_state(Some(&logged.slot), &logged.roads) else { panic!("no route") };
            r.rail_crossings
        };
        assert_eq!(crossings(track(0.5)), [Landmark { seg: 1, at: [0.0, 150.0, 0.0] }]);
        assert_eq!(crossings(track(6.0)), []);
    }

    #[test]
    fn a_route_is_logged_again_when_a_later_read_finds_its_rail_crossing() {
        let rails = Rails::from_tracks(&[vec![[-50.0, 150.0, 0.5], [50.0, 150.0, 0.5]]]);
        let (mut route, mut log) = (RouteRoads { rails, ..RouteRoads::default() }, RouteLog::default());
        route.update(&slot(), 1, 1_000, || roads(false), &english());
        assert_eq!(log.lines(&[slot()], Some(0), &route.roads).len(), 1);
        route.update(&slot(), 1, 1_000 + ROADS_REFRESH_MS, || roads(true), &english());
        let lines = log.lines(&[slot()], Some(0), &route.roads);
        let (_, logged) = crate::replay::parse_slot(&lines[0]).unwrap();
        assert_eq!(logged.roads.rails, [Landmark { seg: 1, at: [0.0, 150.0, 0.0] }]);
    }

    #[test]
    fn complete_route_is_not_read_again() {
        let mut route = RouteRoads::default();
        route.update(&slot(), 1, 1_000, || roads(true), &english());
        route.update(&slot(), 1, 60_000, unread, &english());
        assert_eq!(route.roads.signals.len(), 1);
    }

    #[test]
    fn each_route_point_is_named_by_its_own_node_and_unknown_names_are_empty() {
        let mut route = RouteRoads::default();
        route.update(&slot(), 1, 1_000, || roads(true), &english());
        assert_eq!(route.roads.streets, ["Union Drive East", "Bridge Lane North", ""]);
        let RouteState::Ready(r) = route_state(Some(&slot()), &route.roads) else { panic!("no route") };
        let limits: Vec<Option<SpeedLimit>> = r.roads.iter().map(|p| p.limit).collect();
        assert_eq!(limits, [Some(SpeedLimit::Highway), Some(SpeedLimit::City), None]);
    }

    #[test]
    fn off_route_street_keeps_its_last_name_until_a_named_node_is_in_range() {
        let mut street = String::new();
        let names: Vec<(bool, String)> = [Some(1), None, Some(3), Some(2)]
            .into_iter()
            .map(|key| (take_street(&mut street, &english(), key), street.clone()))
            .collect();
        let expected = [(true, "Union Drive East"), (false, "Union Drive East"), (false, "Union Drive East")];
        assert_eq!(names[..3], expected.map(|(c, s)| (c, s.to_owned())));
        assert_eq!(names[3], (true, "Bridge Lane North".to_owned()));
        assert!(is_highway(&names[2].1) && !is_highway(&names[3].1));
    }

    fn slot() -> Slot {
        Slot { state: 3, points: POINTS.to_vec(), flags: vec![2; 3], ..Slot::default() }
    }

    /// North to a junction at 0,100, then the route's road 10 degrees right and another road 40 degrees right (so
    /// the route keeps straight on the left branch), with or without the area of the other road loaded.
    fn fork(loaded: bool) -> Roads {
        let points = [[0.0, 0.0], [0.0, 100.0], [8.682, 149.240], [32.139, 138.302]];
        let mut nodes = network(&points, &[(0, 1, 0x02, 0x02), (1, 2, 0x02, 0x02), (1, 3, 0x02, 0x02)]);
        if !loaded {
            nodes.pop();
        }
        Roads::from_nodes(&nodes)
    }

    fn fork_slot() -> Slot {
        let points = vec![[0.0, 0.0, 0.0], [0.0, 100.0, 0.0], [8.682, 149.240, 0.0]];
        Slot { state: 3, points, flags: vec![2, 3, 2], ..Slot::default() }
    }

    fn events(slot: &Slot, roads: &SlotRoads) -> Vec<Event> {
        let RouteState::Ready(r) = route_state(Some(slot), roads) else { panic!("no route") };
        maneuvers(&r, |_| true).iter().map(|m| m.event).collect()
    }

    #[test]
    fn a_fork_whose_other_road_is_unloaded_at_first_gets_its_side_once_the_area_loads() {
        let mut route = RouteRoads::default();
        route.update(&fork_slot(), 1, 1_000, || fork(false), &english());
        assert_eq!(events(&fork_slot(), &route.roads), []);
        route.update(&fork_slot(), 1, 1_000 + ROADS_REFRESH_MS, || fork(true), &english());
        assert_eq!(events(&fork_slot(), &route.roads), [Event::StraightLeft]);
        route.update(&fork_slot(), 1, 60_000, unread, &english());
    }

    #[test]
    fn a_logged_route_replays_the_junction_roads_the_plugin_had() {
        let mut route = RouteRoads::default();
        route.update(&fork_slot(), 1, 1_000, || fork(true), &english());
        let lines = RouteLog::default().lines(&[fork_slot()], Some(0), &route.roads);
        let (_, logged) = crate::replay::parse_slot(&lines[0]).unwrap();
        assert_eq!(events(&logged.slot, &logged.roads), [Event::StraightLeft]);
        assert_eq!(logged.roads.junctions, route.roads.junctions);
    }

    #[test]
    fn a_logged_route_replays_the_fork_road_it_does_not_take() {
        let mut route = RouteRoads::default();
        route.update(&fork_slot(), 1, 1_000, || fork(true), &english());
        let lines = RouteLog::default().lines(&[fork_slot()], Some(0), &route.roads);
        let (_, logged) = crate::replay::parse_slot(&lines[0]).unwrap();
        let other: Vec<(usize, Vec<[f32; 3]>)> =
            logged.roads.other_roads.iter().map(|r| (r.first, r.nodes.iter().map(|n| n.0).collect())).collect();
        assert_eq!(other, [(1, vec![[0.0, 100.0, 0.0], [32.125, 138.25, 0.0]])]);
    }

    #[test]
    fn a_fork_whose_other_road_dips_under_a_road_puts_the_route_beside_the_underpass() {
        use pqpnavi_core::guide::{Fork, GivenManeuver, Maneuver, Side, Structure};
        // The fork of `fork`, with its other road dipping 6 m to node 3, under a road (nodes 4 and 5) at the
        // fork's height that crosses it 80 % along.
        let points = [[0.0, 0.0], [0.0, 100.0], [8.682, 149.240], [32.139, 138.302], [18.05, 137.07], [33.37, 124.21]];
        let links = [(0, 1, 0x02, 0x02), (1, 2, 0x02, 0x02), (1, 3, 0x02, 0x02), (4, 5, 0x02, 0x02)];
        let mut nodes = network(&points, &links);
        nodes[3].pos[2] = -6.0;
        let mut route = RouteRoads::default();
        route.update(&fork_slot(), 1, 1_000, || Roads::from_nodes(&nodes), &english());
        let lines = RouteLog::default().lines(&[fork_slot()], Some(0), &route.roads);
        let (_, logged) = crate::replay::parse_slot(&lines[0]).unwrap();
        let RouteState::Ready(r) = route_state(Some(&logged.slot), &logged.roads) else { panic!("no route") };
        let beside = Maneuver::Fork(Structure::Underpass, Fork::Beside(Side::Left));
        assert_eq!(r.given, [GivenManeuver { index: 1, maneuver: beside }]);
    }

    #[test]
    fn a_logged_route_replays_where_its_lanes_change_between_gps_points() {
        // Two lanes north to 0,50, which the GPS leaves out, then one lane on to 0,100 and 0,200.
        let nodes = network(
            &[[0.0, 0.0], [0.0, 50.0], [0.0, 100.0], [0.0, 200.0]],
            &[(0, 1, 0x02, 0x02), (1, 2, 0x01, 0x01), (2, 3, 0x01, 0x01)],
        );
        let slot = Slot { state: 3, points: POINTS.to_vec(), flags: vec![2; 3], ..Slot::default() };
        let mut route = RouteRoads::default();
        route.update(&slot, 1, 1_000, || Roads::from_nodes(&nodes), &english());
        let lines = RouteLog::default().lines(&[slot], Some(0), &route.roads);
        let (_, logged) = crate::replay::parse_slot(&lines[0]).unwrap();
        assert_eq!(logged.roads.lane_changes, [LaneChange { seg: 0, at: [0.0, 50.0, 0.0], from: 2, to: 1 }]);
    }

    #[test]
    fn junction_roads_replay_from_the_log_bit_for_bit() {
        let mut roads = SlotRoads::default();
        let RouteState::Ready(r) = route_state(Some(&fork_slot()), &roads) else { panic!("no route") };
        let g = JunctionGeometry::new([0.0, 1.0], [0.1234567, 0.9876543], vec![[0.42261827, 0.90630776]]);
        roads.junctions = Junctions::for_route(&r, vec![(1, g.unwrap())]).unwrap();
        let lines = RouteLog::default().lines(&[fork_slot()], Some(0), &roads);
        let (_, logged) = crate::replay::parse_slot(&lines[0]).unwrap();
        assert_eq!(logged.roads.junctions, roads.junctions);
    }

    #[test]
    fn a_route_is_logged_again_when_a_later_read_finds_its_junction_roads() {
        let (mut route, mut log) = (RouteRoads::default(), RouteLog::default());
        route.update(&fork_slot(), 1, 1_000, || fork(false), &english());
        assert_eq!(log.lines(&[fork_slot()], Some(0), &route.roads).len(), 1);
        assert_eq!(log.lines(&[fork_slot()], Some(0), &route.roads), Vec::<String>::new());
        route.update(&fork_slot(), 1, 1_000 + ROADS_REFRESH_MS, || fork(true), &english());
        let lines = log.lines(&[fork_slot()], Some(0), &route.roads);
        let (_, logged) = crate::replay::parse_slot(&lines[0]).unwrap();
        assert_eq!(events(&logged.slot, &logged.roads), [Event::StraightLeft]);
    }
}
