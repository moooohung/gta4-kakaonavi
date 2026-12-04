//! What PqpNavi decides each tick, as plain data in and out so a logged drive replays exactly: the voice of
//! the car the player is in, the voice switch key, and the guide's cues.

use crate::gps::Slot;
use crate::map::RouteMap;
use navpack::{Event, Utterance, When, compose, effect};
use pqpnavi_core::cars::Cars;
use pqpnavi_core::guide::{
    Guide, GuideConfig, Phrasebook, RoadPoint, RouteState, Say, Snapshot, SpeedLimit, V3, Weather,
};
use std::collections::{HashMap, HashSet};

/// Pause after a voice preview before the guide may speak.
const GAP_MS: u32 = 250;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Car {
    pub guid: u32,
    /// The runtime ownership decision from the vehicle's population flags.
    pub personal: Option<bool>,
}

/// Everything the game shows PqpNavi in one tick.
#[derive(Clone, Debug)]
pub struct Frame {
    pub time_ms: u32,
    pub car: Option<Car>,
    pub pos: V3,
    pub heading_deg: f32,
    pub speed: f32,
    pub route: RouteState,
    pub weather: Weather,
    /// The speed limit of the road node nearest the car.
    pub limit: SpeedLimit,
    /// The voice switch key is down.
    pub key: bool,
    /// The game is paused.
    pub paused: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VoiceChange {
    pub car: u32,
    pub voice: String,
    pub owned: bool,
}

#[derive(Debug, Default)]
pub struct Out {
    pub say: Option<Say>,
    pub dropped: Vec<Say>,
    /// The player got into a car, which speaks in this voice.
    pub entered: Option<VoiceChange>,
    /// The switch key gave the current car this voice.
    pub switched: Option<VoiceChange>,
    /// The new voice's start phrase, played as its preview, and its length.
    pub preview: Option<(Utterance, u32)>,
    /// The player got out of the car: what plays stops.
    pub got_out: bool,
}

pub struct Brain {
    guide: Guide,
    cars: Cars,
    owned_voice: String,
    /// Installed voices that loaded or have not been tried; one that fails to load leaves.
    ids: Vec<String>,
    books: HashMap<String, Phrasebook>,
    car: Option<u32>,
    /// Cars that got their first voice before their personal flag could be read, until it reads or the switch key
    /// chooses their voice.
    unsettled: HashSet<u32>,
    voice: Option<String>,
    key_was_down: bool,
    random: fn(usize) -> usize,
    /// While the game is paused the guide holds: it is not stepped, and its clock leaves the paused time out, so
    /// on resume it goes on where it stopped.
    paused_since: Option<u32>,
    paused_ms: u32,
}

/// Loads a voice's phrasebook (with the shared effects); None when it does not load.
pub type Load<'a> = dyn FnMut(&str) -> Option<Phrasebook> + 'a;

impl Brain {
    pub fn new(config: GuideConfig, owned_voice: &str, ids: Vec<String>, random: fn(usize) -> usize) -> Brain {
        Brain {
            guide: Guide::with_config(Phrasebook::new(), config),
            cars: Cars::default(),
            owned_voice: owned_voice.to_owned(),
            ids,
            books: HashMap::new(),
            car: None,
            unsettled: HashSet::new(),
            voice: None,
            key_was_down: false,
            random,
            paused_since: None,
            paused_ms: 0,
        }
    }

    pub fn voice(&self) -> Option<&str> {
        self.voice.as_deref()
    }

    fn ensure(&mut self, id: &str, load: &mut Load) -> bool {
        if self.books.contains_key(id) {
            return true;
        }
        match load(id) {
            Some(book) => {
                self.books.insert(id.to_owned(), book);
                true
            }
            None => {
                self.ids.retain(|i| i != id);
                false
            }
        }
    }

    fn use_voice(&mut self, id: &str) {
        self.guide.set_voice(self.books[id].clone());
        self.voice = Some(id.to_owned());
    }

    fn enter(&mut self, car: u32, load: &mut Load) -> Option<VoiceChange> {
        loop {
            let (voice, owned) =
                self.cars.enter(car, 0, &self.owned_voice, &self.ids, self.random).map(|(v, o)| (v.to_owned(), o))?;
            if self.ensure(&voice, load) {
                self.use_voice(&voice);
                return Some(VoiceChange { car, voice, owned });
            }
            self.cars.forget(car);
        }
    }

    /// The current car, and only it, gets the voice after its own; the guide holds while its preview plays.
    fn next_voice(&mut self, now: u32, load: &mut Load, out: &mut Out) {
        let Some(car) = self.car else { return };
        let Some(current) = self.cars.voice(car).map(str::to_owned) else { return };
        while !self.ids.is_empty() {
            let next = self.ids.iter().position(|i| *i == current).map_or(0, |c| (c + 1) % self.ids.len());
            let id = self.ids[next].clone();
            if !self.ensure(&id, load) {
                continue;
            }
            let owned = self.cars.set_voice(car, &id);
            self.use_voice(&id);
            let book = &self.books[&id];
            out.preview =
                compose(Event::Start, When::Now, |p| p < effect::EFFECT_BASE && book.contains_key(&p)).map(|u| {
                    let duration_ms: u32 = u.ids().iter().map(|p| book[p]).sum();
                    self.guide.hold(now + duration_ms + GAP_MS);
                    (u, duration_ms)
                });
            out.switched = Some(VoiceChange { car, voice: id, owned });
            self.unsettled.remove(&car);
            return;
        }
    }

    pub fn tick(&mut self, f: &Frame, load: &mut Load) -> Out {
        let mut out = Out::default();
        if f.paused {
            self.paused_since.get_or_insert(f.time_ms);
            self.key_was_down = f.key;
            return out;
        }
        if let Some(since) = self.paused_since.take() {
            self.paused_ms = self.paused_ms.wrapping_add(f.time_ms.wrapping_sub(since));
        }
        let now = f.time_ms.wrapping_sub(self.paused_ms);
        if let Some(car) = f.car.filter(|c| c.personal == Some(true)) {
            self.cars.note_owned(car.guid);
        }
        match f.car {
            None => self.car = None,
            Some(c) => {
                // The flag read at last: a car that turns out to be the player's own gets the owned voice, unless
                // the switch key already chose one for it.
                let settled_own = c.personal.is_some() && self.unsettled.remove(&c.guid) && c.personal == Some(true);
                if settled_own {
                    self.cars.forget(c.guid);
                }
                if settled_own || self.car != Some(c.guid) {
                    self.car = Some(c.guid);
                    if self.cars.voice(c.guid).is_none() && c.personal.is_none() {
                        self.unsettled.insert(c.guid);
                    }
                    out.entered = self.enter(c.guid, load);
                }
            }
        }
        if f.key && !self.key_was_down {
            self.next_voice(now, load, &mut out);
        }
        self.key_was_down = f.key;
        let step = self.guide.step(&Snapshot {
            time_ms: now,
            driving: f.car.is_some(),
            pos: f.pos,
            heading_deg: f.heading_deg,
            speed: f.speed,
            route: f.route.clone(),
            weather: f.weather,
            limit: f.limit,
        });
        (out.say, out.dropped, out.got_out) = (step.say, step.dropped, step.got_out);
        out
    }
}

fn v3_text(p: V3) -> String {
    format!("{:.2},{:.2},{:.2}", p[0], p[1], p[2])
}

/// A route point's road in a log: a hex code (bit 0 junction, 1 fast, 2 tunnel, 3 limit known, 4 highway, 5 urban
/// expressway, lanes from bit 8), then `/` and the posted limit where the game posts one.
pub fn road_word(r: &RoadPoint) -> String {
    let code = r.junction as u16
        | (r.fast as u16) << 1
        | (r.tunnel as u16) << 2
        | (r.limit.is_some() as u16) << 3
        | ((r.limit == Some(SpeedLimit::Highway)) as u16) << 4
        | (r.urban as u16) << 5
        | (r.lanes as u16) << 8;
    match r.limit {
        Some(SpeedLimit::Posted(ms)) => format!("{code:X}/{ms}"),
        _ => format!("{code:X}"),
    }
}

pub fn road_of(word: &str) -> Option<RoadPoint> {
    let (code, posted) = match word.split_once('/') {
        Some((code, ms)) => (code, Some(SpeedLimit::Posted(ms.parse().ok()?))),
        None => (word, None),
    };
    let code = u16::from_str_radix(code, 16).ok()?;
    Some(RoadPoint {
        junction: code & 1 != 0,
        fast: code & 2 != 0,
        urban: code & 0x20 != 0,
        tunnel: code & 4 != 0,
        limit: posted.or((code & 8 != 0).then(|| SpeedLimit::setting(code & 0x10 != 0))),
        lanes: (code >> 8) as u8,
    })
}

/// A speed limit in a log: `city`, `highway`, or the posted limit in m/s.
pub fn limit_text(l: SpeedLimit) -> String {
    match l {
        SpeedLimit::City => "city".to_owned(),
        SpeedLimit::Highway => "highway".to_owned(),
        SpeedLimit::Posted(ms) => ms.to_string(),
    }
}

pub fn limit_of(text: &str) -> Option<SpeedLimit> {
    match text {
        "city" => Some(SpeedLimit::City),
        "highway" => Some(SpeedLimit::Highway),
        ms => ms.parse().ok().map(SpeedLimit::Posted),
    }
}

/// `T` line: one tick of the drive; its route comes from the `ROUTE` lines before it.
pub fn frame_line(f: &Frame) -> String {
    let own = |c: &Car| match c.personal {
        Some(true) => "1",
        Some(false) => "0",
        None => "?",
    };
    let car = f.car.map_or("0".to_owned(), |c| format!("{:08X} own={}", c.guid, own(&c)));
    format!(
        "T gt={} car={car} pos={} hdg={:.1} spd={:.2} fog={} rain={} lim={} key={} pause={}",
        f.time_ms,
        v3_text(f.pos),
        f.heading_deg,
        f.speed,
        (f.weather == Weather::Fog) as u8,
        (f.weather == Weather::Rain) as u8,
        limit_text(f.limit),
        f.key as u8,
        f.paused as u8
    )
}

/// `ROUTE` line: a slot whose contents changed, with the road node each of its points matched (0: none), the road
/// there, and what the map shows of the route.
pub fn route_line(i: usize, s: &Slot, nodes: &[u32], roads: &[RoadPoint], map: &RouteMap, reversed: bool) -> String {
    let pts: Vec<String> = s.points.iter().map(|p| v3_text(*p)).collect();
    let nodes: Vec<String> = nodes.iter().map(|n| format!("{n:08X}")).collect();
    let rd: Vec<String> = roads.iter().map(road_word).collect();
    let turns = s.turns.as_ref().map_or("?".to_owned(), |t| {
        let entries: Vec<String> =
            t.iter().map(|t| format!("{}:{}:{}:{}", t.index, t.flag, t.maneuver, t.side)).collect();
        format!("[{}]", entries.join(" "))
    });
    format!(
        "ROUTE slot={i} state={} active={} calc={} dirty={} n={} rev={} dest={} rem={:.1} pts=[{}] nodes=[{}] road=[{}] turns={}{}",
        s.state,
        s.active,
        s.calc,
        s.dirty,
        s.points.len(),
        reversed as u8,
        v3_text(s.dest),
        s.remaining_m,
        pts.join(";"),
        nodes.join(" "),
        rd.join(" "),
        turns,
        map.log()
    )
}
