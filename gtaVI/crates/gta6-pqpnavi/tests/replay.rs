//! Deterministic drives on Leonida-scale routes, written as the `T` and `ROUTE` lines PqpNavi.log holds,
//! parsed back and replayed through the connector's brain with the GTA 6 profile. The voices are phrasebooks
//! of the app's archives (`tests/data/phrasebooks/<voice id>.tsv`: phrase id, longest take in ms), so no
//! audio is needed.

use gta6_pqpnavi::gps::{GameTurn, Slot};
use gta6_pqpnavi::map::{self, RouteMap, Table};
use gta6_pqpnavi::navi::{Car, Frame, frame_line, route_line};
use gta6_pqpnavi::profile;
use gta6_pqpnavi::replay::{Replayed, parse, replay};
use gta6_pqpnavi::roads::{self, Link, Node};
use navpack::{Event, effect, phrase};
use pqpnavi_core::guide::{
    Clock, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH, DEFAULT_SPEED_LIMIT_KMH, Fork, Lane, Limits, Maneuver, Phrasebook,
    RoadPoint, RouteState, Side, SpeedLimit, Structure, V3, Weather, Zone, dist2d,
};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::path::Path;

/// The app's 뽀로로 voice, the default voice of the player's own cars.
const PORORO: &str = "20150514-00033";
const WOMAN: &str = "snd_default_woman_kor";
/// The voice of the Mandy run c3-speed-pause-k4, its start greeting 9.4 s long.
const K4_VOICE: &str = "20140723-00018";
const TICK_MS: u32 = 100;

fn book(id: &str) -> Phrasebook {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/phrasebooks");
    let mut book: Phrasebook = std::fs::read_to_string(dir.join(format!("{id}.tsv")))
        .unwrap()
        .lines()
        .filter_map(|l| {
            let (p, ms) = l.split_once('\t')?;
            Some((p.parse().ok()?, ms.parse().ok()?))
        })
        .collect();
    // The shared effects (the app's snd_0, snd_3 and snd_5).
    book.extend([(effect::ALARM, 760), (effect::START, 1540), (effect::LAST_STAGE, 630)]);
    book
}

fn books() -> HashMap<String, Phrasebook> {
    [PORORO, WOMAN].into_iter().map(|id| (id.to_owned(), book(id))).collect()
}

fn kmh(v: f32) -> f32 {
    v / 3.6
}

/// A drive written tick by tick as PqpNavi.log lines.
struct Drive {
    log: String,
    t: u32,
    car: Option<Car>,
    pos: V3,
    heading: f32,
    limit: SpeedLimit,
    weather: Weather,
    paused: bool,
}

impl Drive {
    fn new(pos: V3) -> Drive {
        Drive {
            log: String::new(),
            t: 1_000,
            car: None,
            pos,
            heading: 0.0,
            limit: SpeedLimit::City,
            weather: Weather::Clear,
            paused: false,
        }
    }

    fn line(&mut self, key: bool, speed: f32) {
        let f = Frame {
            time_ms: self.t,
            car: self.car,
            pos: self.pos,
            heading_deg: self.heading,
            speed,
            route: RouteState::None,
            weather: self.weather,
            limit: self.limit,
            key,
            paused: self.paused,
        };
        self.log += &frame_line(&f);
        self.log.push('\n');
        self.t += TICK_MS;
    }

    fn wait(&mut self, ms: u32) {
        for _ in 0..ms / TICK_MS {
            self.line(false, 0.0);
        }
    }

    /// The game paused for `ms`, the car where it stopped.
    fn pause(&mut self, ms: u32) {
        self.paused = true;
        self.wait(ms);
        self.paused = false;
    }

    fn press(&mut self) {
        self.line(true, 0.0);
        self.line(false, 0.0);
    }

    fn get_in(&mut self, guid: u32, personal: bool) {
        self.get_in_reading(guid, Some(personal));
    }

    /// Gets in while the car's personal flag reads `personal` (None: unreadable).
    fn get_in_reading(&mut self, guid: u32, personal: Option<bool>) {
        self.car = Some(Car { guid, personal });
        self.wait(500);
    }

    fn get_out(&mut self) {
        self.car = None;
        self.wait(500);
    }

    /// Sets GPS slot 0 to a route along `points` to `dest`, with `roads` at each point; no points while the
    /// game calculates it.
    fn route(&mut self, points: &[V3], roads: &[RoadPoint], dest: V3, calculating: bool) {
        self.mapped_route(points, roads, &RouteMap::default(), dest, calculating);
    }

    /// `route`, with what the map shows of it.
    fn mapped_route(&mut self, points: &[V3], roads: &[RoadPoint], map: &RouteMap, dest: V3, calculating: bool) {
        self.turned_route(points, roads, map, None, dest, calculating);
    }

    /// `mapped_route`, with the game's turn table `turns`.
    fn turned_route(
        &mut self,
        points: &[V3],
        roads: &[RoadPoint],
        map: &RouteMap,
        turns: Option<Vec<GameTurn>>,
        dest: V3,
        calculating: bool,
    ) {
        let slot = Slot {
            state: 1,
            active: 1,
            calc: if calculating { 2 } else { 0 },
            dest,
            points: points.to_vec(),
            turns,
            ..Slot::default()
        };
        self.log += &route_line(0, &slot, &[], roads, map, false);
        self.log.push('\n');
    }

    fn clear_route(&mut self) {
        self.log += &route_line(0, &Slot::default(), &[], &[], &RouteMap::default(), false);
        self.log.push('\n');
    }

    /// Drives along `path` at `speed` m/s, one line per tick.
    fn go(&mut self, path: &[V3], speed: f32) {
        for w in path.windows(2) {
            let len = dist2d(w[0], w[1]);
            self.heading = (-(w[1][0] - w[0][0])).atan2(w[1][1] - w[0][1]).to_degrees();
            let mut along = dist2d(self.pos, w[0]).min(len);
            while along < len {
                let t = along / len;
                self.pos = [w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t, w[0][2]];
                self.line(false, speed);
                along += speed * TICK_MS as f32 / 1000.0;
            }
            self.pos = w[1];
        }
    }

    fn replay(&self) -> Replayed {
        let limits = Limits::from_kmh(DEFAULT_SPEED_LIMIT_KMH, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH);
        replay(&parse(&self.log).unwrap(), profile::config(limits), PORORO, &books(), |n| n - 1)
    }
}

/// Points every 100 m from `from` to `to`, both included.
fn line(from: V3, to: V3) -> Vec<V3> {
    let n = (dist2d(from, to) / 100.0).round().max(1.0) as usize;
    (0..=n).map(|i| lerp(from, to, i as f32 / n as f32)).collect()
}

fn lerp(a: V3, b: V3, t: f32) -> V3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn road(fast: bool, junction: bool, lanes: u8) -> RoadPoint {
    RoadPoint { junction, fast, lanes, limit: Some(SpeedLimit::setting(fast)), ..RoadPoint::default() }
}

/// Interstate 3 km north, an exit to the right onto a street, and 400 m east to the destination.
fn highway_route() -> (Vec<V3>, Vec<RoadPoint>, V3) {
    let exit = [0.0, 3_000.0, 0.0];
    let dest = [400.0, 3_000.0, 0.0];
    let mut points = line([0.0, 0.0, 0.0], exit);
    let mut roads: Vec<RoadPoint> = points.iter().map(|_| road(true, false, 3)).collect();
    *roads.last_mut().unwrap() = road(true, true, 3);
    points.extend(line(exit, dest).into_iter().skip(1));
    roads.resize(points.len(), road(false, false, 1));
    (points, roads, dest)
}

fn events(said: &[(u32, pqpnavi_core::guide::Say)]) -> Vec<Event> {
    said.iter().map(|(_, s)| s.event).collect()
}

/// The highway route at `speed`, then the street after the exit at 50 km/h.
fn highway_drive(speed: f32) -> Replayed {
    let (points, roads, dest) = highway_route();
    let exit = roads.iter().position(|r| r.junction).unwrap();
    let mut d = Drive::new(points[0]);
    d.get_in(0x0101, true);
    d.route(&points, &roads, dest, false);
    d.go(&points[..=exit], speed);
    d.go(&points[exit..], kmh(50.0));
    d.wait(3_000);
    d.clear_route();
    d.wait(2_000);
    d.replay()
}

#[test]
fn highway_exit_cues_count_down_in_order_from_start_to_arrival() {
    for speed in [kmh(60.0), kmh(100.0), kmh(140.0)] {
        let r = highway_drive(speed);
        let said = events(&r.said);
        // The first read of the car is the GPS fix, then the route starts.
        assert_eq!(said[..2], [Event::GpsConnected, Event::Start], "{said:?}");
        assert_eq!(said.last(), Some(&Event::Arrive), "{said:?}");
        assert_eq!(said.iter().filter(|e| **e == Event::Start).count(), 1, "{said:?}");
        let exit: Vec<(u32, Option<u32>)> =
            r.said.iter().filter(|(_, s)| s.event == Event::ExitRight).map(|(t, s)| (*t, s.at_m)).collect();
        let stages: Vec<Option<u32>> = exit.iter().map(|e| e.1).collect();
        if speed < kmh(70.0) {
            // The app's fast tier, then the cue timed by the car's speed.
            assert_eq!(stages, [Some(2_100), Some(1_100), Some(650), None], "{said:?}");
        }
        assert_eq!((stages.first(), stages.last()), (Some(&Some(2_100)), Some(&None)), "{stages:?}");
        assert!(stages[..stages.len() - 1].windows(2).all(|w| w[0] > w[1]), "{stages:?}");
        // One place's cues start at least 12 s apart (a tick of slack for when the guide looked).
        assert!(exit.windows(2).all(|w| w[1].0 - w[0].0 >= 12_000 - TICK_MS), "{exit:?}");
    }
}

#[test]
fn a_pause_holds_the_guide_and_on_resume_it_goes_on_as_if_no_time_had_passed() {
    let drive = |pause_ms: u32| {
        let (points, roads, dest) = highway_route();
        let exit = roads.iter().position(|r| r.junction).unwrap();
        let mut d = Drive::new(points[0]);
        d.get_in(0x0101, true);
        d.route(&points, &roads, dest, false);
        // Paused while the GPS fix is still being said, with the route start due once its words end.
        let paused = (d.t, d.t + pause_ms);
        d.pause(pause_ms);
        d.go(&points[..=exit], kmh(100.0));
        d.go(&points[exit..], kmh(50.0));
        d.wait(3_000);
        (d.replay(), paused)
    };
    let (plain, _) = drive(0);
    let (held, (from, to)) = drive(60_000);
    let in_pause: Vec<_> = held.said.iter().chain(&held.dropped).filter(|(t, _)| (from..to).contains(t)).collect();
    assert!(in_pause.is_empty(), "said while paused: {in_pause:?}");
    let resumed = |r: &Replayed, shift: u32| -> Vec<(u32, Event, Option<u32>)> {
        r.said
            .iter()
            .chain(&r.dropped)
            .map(|(t, s)| (if *t >= from { t - shift } else { *t }, s.event, s.at_m))
            .collect()
    };
    let plain = resumed(&plain, 0);
    assert!(plain.iter().any(|c| c.1 == Event::Start && c.0 >= from), "{plain:?}");
    assert_eq!(resumed(&held, 60_000), plain);
}

#[test]
fn spoken_distance_is_never_more_than_the_distance_left() {
    for speed in [kmh(60.0), kmh(100.0), kmh(140.0)] {
        let r = highway_drive(speed);
        let named: Vec<(u32, f32)> =
            r.said.iter().filter_map(|(_, s)| Some((s.utterance.distance_m()?, s.remaining_m?))).collect();
        assert!(named.len() >= 4, "{named:?}");
        for (m, rem) in named {
            assert!(m as f32 <= rem, "says {m} m with {rem:.1} m left");
        }
    }
}

/// Drives a straight 6 km street at `speed` with no route, the road node nearest the car limited to `limit`;
/// returns what was said from moving off, timed from then.
fn free_drive(speed: f32, limit: SpeedLimit) -> Vec<(u32, Event)> {
    let mut d = Drive::new([0.0, 0.0, 0.0]);
    d.limit = limit;
    d.get_in(0x0202, false);
    let start = d.t;
    d.go(&[[0.0, 0.0, 0.0], [0.0, 6_000.0, 0.0]], speed);
    d.replay().said.iter().filter(|(t, _)| *t >= start).map(|(t, s)| (t - start, s.event)).collect()
}

fn speeding(said: &[(u32, Event)]) -> Vec<u32> {
    said.iter().filter(|(_, e)| *e == Event::Speeding).map(|(t, _)| *t).collect()
}

#[test]
fn moving_off_without_a_destination_says_safe_driving_once() {
    let mut d = Drive::new([0.0, 0.0, 0.0]);
    d.get_in(0x0202, false);
    let start = d.t;
    d.go(&[[0.0, 0.0, 0.0], [0.0, 6_000.0, 0.0]], kmh(50.0));
    let r = d.replay();
    let said: Vec<(u32, Event)> = r.said.iter().map(|(t, s)| (*t, s.event)).collect();
    // The car's first read is the GPS fix; safe driving follows once its words end.
    let gps_ends = start - 500 + books()[WOMAN][&phrase::GPS_CONNECTED];
    assert_eq!(said[..1], [(start - 500, Event::GpsConnected)], "{said:?}");
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(said[1].1, Event::SafeStart, "{said:?}");
    assert!((gps_ends..gps_ends + TICK_MS).contains(&said[1].0), "{said:?}");
}

#[test]
fn rain_the_game_reports_in_the_log_is_warned_on_the_drive() {
    let mut d = Drive::new([0.0, 0.0, 0.0]);
    d.weather = Weather::Rain;
    d.get_in(0x0202, false);
    d.go(&[[0.0, 0.0, 0.0], [0.0, 2_000.0, 0.0]], kmh(50.0));
    let r = d.replay();
    let all: Vec<Event> = r.said.iter().chain(&r.dropped).map(|(_, s)| s.event).collect();
    assert_eq!(all.iter().filter(|e| **e == Event::Rain).count(), 1, "{all:?}");
}

#[test]
fn speeding_is_warned_after_5_s_over_80_or_110_and_at_most_once_a_minute() {
    assert_eq!(speeding(&free_drive(kmh(78.0), SpeedLimit::City)), []);
    assert_eq!(speeding(&free_drive(kmh(108.0), SpeedLimit::Highway)), []);
    for (speed, limit) in [(kmh(90.0), SpeedLimit::City), (kmh(120.0), SpeedLimit::Highway)] {
        let warnings = speeding(&free_drive(speed, limit));
        assert!(warnings.len() >= 2, "{warnings:?}");
        assert!((5_000..5_000 + 2 * TICK_MS).contains(&warnings[0]), "{warnings:?}");
        assert!(warnings.windows(2).all(|w| w[1] - w[0] >= 60_000), "{warnings:?}");
    }
    // On the route the route's own streets set the limit: 100 km/h on the Interstate is legal.
    assert!(!events(&highway_drive(kmh(100.0)).said).contains(&Event::Speeding));
    assert!(events(&highway_drive(kmh(125.0)).said).contains(&Event::Speeding));
}

#[test]
fn owned_car_speaks_pororo_and_f10_switches_only_the_current_car() {
    let mut d = Drive::new([0.0, 0.0, 0.0]);
    d.wait(500);
    d.get_in(0xA, true);
    d.press();
    d.get_out();
    d.get_in(0xB, false);
    d.press();
    d.get_out();
    d.get_in(0xA, true);
    d.get_out();
    d.get_in(0xC, true);
    d.get_out();
    d.get_in(0xB, false);
    let r = d.replay();
    let switched: Vec<(u32, &str, bool)> = r.switched.iter().map(|(_, v)| (v.car, v.voice.as_str(), v.owned)).collect();
    assert_eq!(switched, [(0xA, WOMAN, true), (0xB, PORORO, false)]);
    // A keeps the voice it was switched to, C (another owned car) still speaks 뽀로로, B keeps its own switch.
    let entered: Vec<(u32, &str, bool)> = r.entered.iter().map(|(_, v)| (v.car, v.voice.as_str(), v.owned)).collect();
    assert_eq!(
        entered,
        [(0xA, PORORO, true), (0xB, WOMAN, false), (0xA, WOMAN, true), (0xC, PORORO, true), (0xB, PORORO, false)]
    );
}

#[test]
fn a_street_car_the_game_later_marks_keeps_the_random_voice_it_got_on_entry() {
    let mut d = Drive::new([0.0, 0.0, 0.0]);
    d.get_in(0xB, false);
    d.get_in(0xB, true);
    d.get_in(0xB, false);
    d.get_out();
    d.get_in(0xB, true);
    let entered: Vec<(u32, String, bool)> =
        d.replay().entered.iter().map(|(_, v)| (v.car, v.voice.clone(), v.owned)).collect();
    assert_eq!(entered, [(0xB, WOMAN.to_owned(), false), (0xB, WOMAN.to_owned(), false)]);
}

#[test]
fn a_car_entered_before_its_personal_flag_reads_gets_its_voice_once_the_flag_reads() {
    let voices = |steps: &[(u32, Option<bool>, bool)]| {
        let mut d = Drive::new([0.0, 0.0, 0.0]);
        for &(guid, personal, press) in steps {
            d.get_in_reading(guid, personal);
            if press {
                d.press();
            }
        }
        let r = d.replay();
        r.entered.iter().chain(&r.switched).map(|(t, v)| (*t, v.car, v.voice.clone(), v.owned)).collect::<Vec<_>>()
    };
    let without_times = |v: Vec<(u32, u32, String, bool)>| {
        let mut v = v;
        v.sort_by_key(|e| e.0);
        v.into_iter().map(|(_, car, voice, owned)| (car, voice, owned)).collect::<Vec<_>>()
    };
    // The player's own car: a stand-in voice while unreadable, 뽀로로 once the flag reads.
    assert_eq!(
        without_times(voices(&[(0xA, None, false), (0xA, Some(true), false)])),
        [(0xA, WOMAN.to_owned(), false), (0xA, PORORO.to_owned(), true)]
    );
    // Another car keeps its voice when the flag reads false.
    assert_eq!(
        without_times(voices(&[(0xB, None, false), (0xB, Some(false), false)])),
        [(0xB, WOMAN.to_owned(), false)]
    );
    // A voice the switch key chose meanwhile stays.
    assert_eq!(
        without_times(voices(&[(0xC, None, true), (0xC, Some(true), false)])),
        [(0xC, WOMAN.to_owned(), false), (0xC, PORORO.to_owned(), false)]
    );
    // Got out before the flag read: the player's own car speaks 뽀로로 when next entered with the flag readable.
    let mut d = Drive::new([0.0, 0.0, 0.0]);
    d.get_in_reading(0xD, None);
    d.get_out();
    d.get_in_reading(0xD, Some(true));
    let entered: Vec<(u32, String, bool)> =
        d.replay().entered.iter().map(|(_, v)| (v.car, v.voice.clone(), v.owned)).collect();
    assert_eq!(entered, [(0xD, WOMAN.to_owned(), false), (0xD, PORORO.to_owned(), true)]);
}

#[test]
fn leaving_the_route_announces_a_recalculation_and_guides_on_the_new_route() {
    let (points, roads, dest) = highway_route();
    let mut d = Drive::new(points[0]);
    d.get_in(0x0101, true);
    d.route(&points, &roads, dest, false);
    d.go(&points[..6], kmh(80.0));
    // The car takes a ramp west; the game recalculates, then routes it back east along y = 600.
    let detour = [points[5], [-100.0, 600.0, 0.0]];
    d.go(&detour, kmh(50.0));
    let left_at = d.t;
    d.route(&[], &[], dest, true);
    d.wait(1_500);
    let back: Vec<V3> = line([-100.0, 600.0, 0.0], [400.0, 600.0, 0.0])
        .into_iter()
        .chain(line([400.0, 600.0, 0.0], dest).into_iter().skip(1))
        .collect();
    let mut back_roads: Vec<RoadPoint> = back.iter().map(|_| road(false, false, 1)).collect();
    back_roads[5] = road(false, true, 2);
    d.route(&back, &back_roads, dest, false);
    d.go(&back, kmh(60.0));
    d.wait(3_000);
    let r = d.replay();
    let said = events(&r.said);
    assert_eq!(said.iter().filter(|e| **e == Event::Start).count(), 1, "{said:?}");
    let recompute: Vec<u32> = r.said.iter().filter(|(_, s)| s.event == Event::Recompute).map(|(t, _)| *t).collect();
    assert_eq!(recompute.len(), 1, "{said:?}");
    assert!(recompute[0] >= left_at, "{recompute:?} before {left_at}");
    let turn = r.said.iter().find(|(t, s)| *t > recompute[0] && s.event == Event::TurnLeft);
    assert!(turn.is_some_and(|(_, s)| s.node == Some(back[5])), "{said:?}");
    assert_eq!(said.last(), Some(&Event::Arrive), "{said:?}");
}

fn replay_log(log: &str) -> Replayed {
    let limits = Limits::from_kmh(DEFAULT_SPEED_LIMIT_KMH, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH);
    replay(&parse(log).unwrap(), profile::config(limits), PORORO, &books(), |n| n - 1)
}

/// The turn cues said within 10 m of `at`.
fn cues_at(r: &Replayed, at: V3) -> Vec<(u32, Event, Option<u32>)> {
    r.said
        .iter()
        .filter(|(_, s)| s.node.is_some_and(|n| dist2d(n, at) <= 10.0))
        .filter(|(_, s)| matches!(s.event, Event::TurnLeft | Event::TurnRight | Event::KeepLeft | Event::KeepRight))
        .map(|(t, s)| (*t, s.event, s.at_m))
        .collect()
}

#[test]
fn the_left_turns_the_game_listed_on_the_0302_drive_are_announced_from_its_turn_table() {
    // The junctions where the car turned left (evidence 7.6), each the route point after the one the game lists:
    // at the route start, game code (5, 2), where the car turned +94°; later (4, 2), where the route bends +106°.
    for (file, turn) in
        [("gta6-0302-left-at-start.log", [-3058.9, -6534.1, 0.0]), ("gta6-0302-left-turn.log", [-2327.3, -5767.1, 0.0])]
    {
        let log = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(file)).unwrap();
        let listed = cues_at(&replay_log(&log), turn);
        assert!(!listed.is_empty() && listed.iter().all(|c| c.1 == Event::TurnLeft), "{file}: {listed:?}");
        // The connector of that run had no turn table: no cue at either turn.
        let without: String =
            log.lines().map(|l| l.find(" turns=[").map_or(l, |i| &l[..i])).collect::<Vec<_>>().join("\n");
        assert_eq!(cues_at(&replay_log(&without), turn), [], "{file}");
    }
}

#[test]
fn a_car_driving_away_from_its_route_gets_no_turn_cue_while_its_place_reads_frozen() {
    // From the Mandy run c4b-uturn-h2: from gt 151453 the car's place read the same while it headed away from the
    // route, its speed read down to 0, and the keep-right cue for the junction 305 m behind it was said.
    let log =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gta6-c4b-uturn-frozen.log"))
            .unwrap();
    let behind: Vec<_> =
        cues_at(&replay_log(&log), [-1184.6, -103.7, 0.0]).into_iter().filter(|c| c.0 >= 151_400).collect();
    assert_eq!(behind, [], "{behind:?}");
}

fn fixture(file: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(file)).unwrap()
}

#[test]
fn a_fork_the_map_names_replaces_its_own_turn_and_not_the_turn_before_it() {
    // From the Mandy run c3-right-turns-ds-t1 (gt 383000 to 427000), its routes' map read from nodes.tsv: the route
    // turns left at (-10.0, 2181.6), then 80 m on keeps right at a fork beside an overpass at (-4.7, 2262.2), which
    // the map names. Both junctions are one junction group.
    let r = replay_log(&fixture("gta6-c3-jog-fork.log"));
    let turn = cues_at(&r, [-10.0, 2181.6, 0.0]);
    assert!(!turn.is_empty() && turn.iter().all(|c| c.1 == Event::TurnLeft), "{turn:?}");
    let fork: Vec<Event> = r
        .said
        .iter()
        .filter(|(_, s)| s.node.is_some_and(|n| dist2d(n, [-4.7, 2262.2, 0.0]) <= 10.0))
        .map(|(_, s)| s.event)
        .collect();
    assert!(fork.contains(&Event::Overpass) && !fork.contains(&Event::KeepRight), "{fork:?}");
}

#[test]
fn informational_cues_leave_the_tunnel_stages_and_the_speeding_warning_their_turn() {
    // From the Mandy run c6-x339-tunnel-n4-y1 (gt 95000 to 126000): a steep grade and then a keep-going cue took the
    // speaker, so the tunnel's 350 m stage was dropped as late, its cue at the entrance came 65 m before it, and
    // the speeding warning raised meanwhile went stale.
    let r = replay_log(&fixture("gta6-c6-tunnel-contention.log"));
    let tunnel: Vec<_> = r.said.iter().filter(|(_, s)| s.event == Event::Tunnel).map(|(_, s)| s).collect();
    assert_eq!(tunnel.iter().map(|s| s.at_m).collect::<Vec<_>>(), [Some(350), None], "{tunnel:?}");
    // The cue at the entrance starts at least 9 s ahead of it (`AT_TURN_LEAD_S`), at the car's 18 m/s or more.
    assert!(tunnel[1].remaining_m.is_some_and(|m| m >= 150.0), "{tunnel:?}");
    let dropped: Vec<Event> = r.dropped.iter().map(|(_, s)| s.event).collect();
    assert!(!dropped.contains(&Event::Tunnel) && !dropped.contains(&Event::Speeding), "{dropped:?}");
    assert!(events(&r.said).contains(&Event::Speeding), "{:?}", events(&r.said));
}

#[test]
fn a_turn_cue_waiting_behind_the_greeting_still_ends_a_second_ahead_as_the_car_speeds_up() {
    // From the Mandy run c3-speed-pause-k4 in its voice: the 10.9 s greeting began at gt 74188, and the cue at the
    // second right turn waited for its end while the car sped up from 12.4 to 14.5 m/s, so it began 45 m (3.1 s)
    // ahead, too close for its lead effect.
    let log = fixture("gta6-c3-pause-k4.log");
    let frames = parse(&log).unwrap();
    let limits = Limits::from_kmh(DEFAULT_SPEED_LIMIT_KMH, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH);
    let books = HashMap::from([(K4_VOICE.to_owned(), book(K4_VOICE))]);
    let r = replay(&frames, profile::config(limits), K4_VOICE, &books, |_| 0);
    let (t, cue) = r
        .said
        .iter()
        .find(|(_, s)| s.at_m.is_none() && s.node.is_some_and(|n| dist2d(n, [-439.4, 817.3, 0.0]) <= 1.0))
        .unwrap();
    let speed = frames.iter().find(|f| f.time_ms == *t).unwrap().speed;
    let ahead_s = cue.remaining_m.unwrap() / speed;
    assert!(cue.utterance.phrases().any(|id| id == effect::LAST_STAGE), "{t}: {cue:?}");
    assert!(ahead_s >= cue.duration_ms as f32 / 1000.0 + 1.0, "{t}: {ahead_s} s ahead, {cue:?}");
}

/// The Mandy run c6-x339-tunnel-x1 from gt 45000 to 90000 in its voice: the keep-left at (732.2, -734.0) cut the
/// 12.9 s greeting at gt 70577, and at gt 71085 the game rerouted the car onto a route that turns left at
/// (748.9, -622.4) instead.
fn tunnel_reroute() -> (Vec<Frame>, Replayed) {
    const VOICE: &str = "20140723-00017";
    let frames = parse(&fixture("gta6-c6-tunnel-reroute.log")).unwrap();
    let limits = Limits::from_kmh(DEFAULT_SPEED_LIMIT_KMH, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH);
    let books = HashMap::from([(VOICE.to_owned(), book(VOICE))]);
    let r = replay(&frames, profile::config(limits), VOICE, &books, |_| 0);
    (frames, r)
}

#[test]
fn a_new_route_is_announced_once_the_turn_cues_free_the_speaker() {
    let (_, r) = tunnel_reroute();
    let recompute: Vec<u32> = r.said.iter().filter(|(_, s)| s.event == Event::Recompute).map(|(t, _)| *t).collect();
    assert!(recompute.iter().any(|&t| t >= 71_085), "{recompute:?}");
    let dropped: Vec<u32> = r.dropped.iter().filter(|(_, s)| s.event == Event::Recompute).map(|(t, _)| *t).collect();
    assert_eq!(dropped, [], "{dropped:?}");
}

#[test]
fn a_cue_of_the_replaced_route_gives_way_to_the_new_routes_turn() {
    // The keep-left cue played on, so the new route's turn cue came 146 m ahead, too close for its lead effect.
    let (frames, r) = tunnel_reroute();
    let (t, cue) = r
        .said
        .iter()
        .find(|(_, s)| s.at_m.is_none() && s.node.is_some_and(|n| dist2d(n, [748.9, -622.4, 0.0]) <= 1.0))
        .unwrap();
    let speed = frames.iter().find(|f| f.time_ms == *t).unwrap().speed;
    let ahead_s = cue.remaining_m.unwrap() / speed;
    assert!(cue.utterance.phrases().any(|id| id == effect::LAST_STAGE), "{t}: {cue:?}");
    assert!(ahead_s >= cue.duration_ms as f32 / 1000.0 + 1.0, "{t}: {ahead_s} s ahead, {cue:?}");
}

#[test]
fn the_route_start_due_while_the_game_was_paused_is_said_after_it_resumes() {
    // From the Mandy run c3-speed-pause-k4: the game paused at gt 61964 while the GPS fix was being said, its route
    // came meanwhile, and it resumed at gt 70333.
    let log =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gta6-c3-pause-k4.log")).unwrap();
    let start = |log: &str| replay_log(log).said.iter().find(|(_, s)| s.event == Event::Start).map(|(t, _)| *t);
    assert!(start(&log).is_some_and(|t| t >= 70_333), "{:?}", start(&log));
    let unpaused = log.replace(" pause=1 ", " pause=0 ");
    assert!(start(&unpaused).is_some_and(|t| t < 70_333), "{:?}", start(&unpaused));
}

/// The rows of `nodes.tsv` (a dump of the game's `nodes*.bin`) along the street 7ab93050 the way its traffic goes,
/// from (825.5, -971.0) to (273.4, 273.2): 60 mph, 40 mph from the junction at (816.1, -944.6) to the one at
/// (734.7, -733.8), 60 mph again, and the tunnel from (493.5, -635.9) along x = 339 to (286.7, 247.8).
fn tunnel_street() -> Vec<Node> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/nodes-x339-tunnel.tsv");
    let hex = |s: &str| u32::from_str_radix(s, 16).unwrap();
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .skip(1)
        .map(|row| {
            let c: Vec<&str> = row.split('\t').collect();
            let f = |i: usize| c[i].parse::<f32>().unwrap();
            let links = c[10]
                .split(' ')
                .map(|l| {
                    let [to, _, forward, flags] = l.split('/').collect::<Vec<_>>()[..] else { panic!("{l}") };
                    Link { to: hex(to), flags: hex(flags), lanes_forward: forward.parse().unwrap() }
                })
                .collect();
            Node {
                addr: hex(c[0]),
                pos: [f(1), f(2), f(3)],
                flags: u64::from_str_radix(c[4], 16).unwrap(),
                class: c[5].parse().unwrap(),
                street: hex(c[6]),
                link_count: c[7].parse().unwrap(),
                speed_limit: f(9),
                links,
                ..Node::default()
            }
        })
        .collect()
}

fn index_of(nodes: &[Node], addr: u32) -> usize {
    nodes.iter().position(|n| n.addr == addr).unwrap()
}

/// Drives `nodes` at `speed` with the game's route along them to the last, its roads read from the nodes, moving
/// off once 뽀로로's 15.75 s greeting has played.
fn street_drive(nodes: &[Node], speed: f32) -> (Drive, Replayed) {
    mapped_drive(nodes, &RouteMap::default(), Weather::Clear, speed)
}

/// `street_drive` with `map` of the route, in `weather`.
fn mapped_drive(nodes: &[Node], map: &RouteMap, weather: Weather, speed: f32) -> (Drive, Replayed) {
    turned_drive(nodes, map, None, weather, speed)
}

/// `mapped_drive` with the game's turn table `turns`.
fn turned_drive(
    nodes: &[Node],
    map: &RouteMap,
    turns: Option<Vec<GameTurn>>,
    weather: Weather,
    speed: f32,
) -> (Drive, Replayed) {
    let points: Vec<V3> = nodes.iter().map(|n| n.pos).collect();
    let matched: Vec<Option<Node>> = nodes.iter().cloned().map(Some).collect();
    let mut d = Drive::new(points[0]);
    d.weather = weather;
    d.get_in(0x0404, true);
    d.turned_route(&points, &roads::road_points(&matched), map, turns, *points.last().unwrap(), false);
    d.wait(17_000);
    d.go(&points, speed);
    d.wait(3_000);
    let r = d.replay();
    (d, r)
}

#[test]
fn the_x_339_tunnel_is_announced_before_its_entrance_and_a_route_short_of_it_has_no_tunnel_cue() {
    let nodes = tunnel_street();
    let entrance = nodes[index_of(&nodes, 0x0190_0906)].pos;
    // 15 m/s keeps under every limit of the street.
    let (_, r) = street_drive(&nodes, 15.0);
    let tunnel: Vec<_> = r.said.iter().map(|(_, s)| s).filter(|s| s.event == Event::Tunnel).collect();
    // The app's 350 m road-warning stage, then the cue as the car nears it, both for the entrance and before the
    // car reaches it.
    assert_eq!(tunnel.iter().map(|s| s.at_m).collect::<Vec<_>>(), [Some(350), None], "{tunnel:?}");
    assert!(tunnel.iter().all(|s| s.node == Some(entrance) && s.remaining_m.is_some_and(|m| m > 0.0)), "{tunnel:?}");
    // The same street up to the node before the tunnel.
    let (_, r) = street_drive(&nodes[..index_of(&nodes, 0x0190_0906)], 15.0);
    assert!(!events(&r.said).contains(&Event::Tunnel), "{:?}", events(&r.said));
}

#[test]
fn speeding_on_the_route_is_told_by_the_posted_limit_of_each_street() {
    let nodes = tunnel_street();
    let stretch = [nodes[index_of(&nodes, 0x0022_0907)].pos, nodes[index_of(&nodes, 0x0118_0907)].pos];
    // 22 m/s (49 mph) is under the 80 km/h city setting and the 60 mph limits, over the 40 mph one.
    let (d, r) = street_drive(&nodes, 22.0);
    let frames = parse(&d.log).unwrap();
    let at = |t: u32| frames.iter().find(|f| f.time_ms == t).unwrap().pos;
    let warned: Vec<V3> = r.said.iter().filter(|(_, s)| s.event == Event::Speeding).map(|(t, _)| at(*t)).collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
    // Between the two junctions of the 40 mph stretch, in plan view.
    let along = (warned[0][1] - stretch[0][1]) / (stretch[1][1] - stretch[0][1]);
    assert!((0.0..=1.0).contains(&along), "{warned:?}");
    // 17 m/s (38 mph) is under every limit of the street.
    let (_, r) = street_drive(&nodes, 17.0);
    assert!(!events(&r.said).contains(&Event::Speeding), "{:?}", events(&r.said));
}

#[test]
fn off_the_route_the_posted_limit_of_the_nearest_node_holds() {
    // 40 mph posted: 50 km/h is under it, 70 km/h over it, though the city setting is 80 km/h.
    let forty = SpeedLimit::Posted(17.875);
    assert_eq!(speeding(&free_drive(kmh(50.0), forty)), []);
    assert!(!speeding(&free_drive(kmh(70.0), forty)).is_empty());
}

/// The rows of `tests/data/<file>`, cut from `nodes.tsv` along routes and around them, as a road graph.
fn graph(file: &str) -> Table {
    Table::parse(&std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(file)).unwrap())
        .unwrap()
}

/// A link the game's traffic does not take (`offsets::path::LINK_BLOCKED`).
const LINK_BLOCKED: u32 = 4;

/// The route the GPS draws from node `from` to node `to`: the shortest drive along the links cars take.
fn gps_route(t: &Table, from: u32, to: u32) -> Vec<Node> {
    let mut best: HashMap<u32, (f32, u32)> = HashMap::from([(from, (0.0, from))]);
    let mut open = BinaryHeap::from([Reverse((0u32, from))]);
    while let Some(Reverse((cost, addr))) = open.pop() {
        let cost = f32::from_bits(cost);
        if addr == to {
            break;
        }
        if cost > best[&addr].0 {
            continue;
        }
        let n = t.get(addr).unwrap();
        for l in n.links.iter().filter(|l| l.lanes_forward > 0 && l.flags & LINK_BLOCKED == 0) {
            let Some(m) = t.get(l.to).filter(|m| roads::car_node(m)) else { continue };
            let c = cost + dist2d(n.pos, m.pos);
            if best.get(&m.addr).is_none_or(|b| c < b.0) {
                best.insert(m.addr, (c, addr));
                open.push(Reverse((c.to_bits(), m.addr)));
            }
        }
    }
    let mut route = vec![to];
    while route[route.len() - 1] != from {
        route.push(best[&route[route.len() - 1]].1);
    }
    route.iter().rev().map(|a| t.get(*a).unwrap().clone()).collect()
}

/// A route of the GPS through places the road graph shows, and what the map names at each.
struct Mapped {
    file: &'static str,
    from: u32,
    to: u32,
    given: Vec<([f32; 2], Maneuver, Option<Lane>)>,
    zones: Vec<([f32; 2], Zone)>,
    /// Where the route goes over (true) or under another road, as the guide reads the crossings.
    structures: Vec<([f32; 2], bool)>,
    /// Where the map places the toll structures the route passes (`placements` of `levels.rpf`).
    tolls: Vec<[f32; 2]>,
    /// Where the route crosses a railway track's link at its level.
    rails: Vec<[f32; 2]>,
    weather: Weather,
}

fn clock(h: u8) -> Clock {
    Clock::new(h).unwrap()
}

/// Routes through each kind of place the map names, cut from `nodes.tsv` with the roads around them.
fn mapped_routes() -> Vec<Mapped> {
    let at = |file, from, to| Mapped {
        file,
        from,
        to,
        given: Vec::new(),
        zones: Vec::new(),
        structures: Vec::new(),
        tolls: Vec::new(),
        rails: Vec::new(),
        weather: Weather::Clear,
    };
    vec![
        // On a freeway, the route keeps right onto another freeway's street where its own goes on as a carriageway;
        // further on, the other road out of a fork climbs over a road. Lanes drop before and after.
        Mapped {
            given: vec![
                ([-941.8, 867.0], Maneuver::HighwayChange(Side::Right), None),
                ([-986.2, 753.8], Maneuver::Fork(Structure::Overpass, Fork::Beside(Side::Right)), None),
            ],
            zones: vec![([-883.1, 1174.8], Zone::Narrows), ([-1177.6, 553.7], Zone::Narrows)],
            ..at("nodes-freeway-change.tsv", 0x01f3_09f4, 0x0054_09b7)
        },
        // The road forks at (-1957.3, -889.7), one road into a tunnel: the route passes beside it, or takes it.
        Mapped {
            given: vec![([-1957.3, -889.7], Maneuver::Fork(Structure::Tunnel, Fork::Beside(Side::Left)), None)],
            zones: vec![([-1933.4, -891.9], Zone::Narrows), ([-1833.8, -686.8], Zone::Narrows)],
            ..at("nodes-tunnel-fork.tsv", 0x017e_0901, 0x0459_0902)
        },
        Mapped {
            given: vec![([-1957.3, -889.7], Maneuver::Fork(Structure::Tunnel, Fork::Into(Side::Right)), None)],
            ..at("nodes-tunnel-fork.tsv", 0x017e_0901, 0x009d_0902)
        },
        // A roundabout entered at (-1160.8, -1509.5), left by its first exit and by its second.
        Mapped {
            given: vec![([-1160.8, -1509.5], Maneuver::Roundabout(clock(2)), Some(Lane::Exit(1)))],
            ..at("nodes-roundabout.tsv", 0x049b_088b, 0x038e_08c7)
        },
        Mapped {
            given: vec![([-1160.8, -1509.5], Maneuver::Roundabout(clock(11)), Some(Lane::Exit(2)))],
            ..at("nodes-roundabout.tsv", 0x024b_088c, 0x0271_08c7)
        },
        // The road splits around an island at (-2004.8, -764.4) and joins again at its next junction.
        Mapped {
            given: vec![([-2004.8, -764.4], Maneuver::JoinAfterBranch, None)],
            ..at("nodes-split-rejoin.tsv", 0x03ec_0902, 0x0238_0902)
        },
        // At (-242.4, 2003.2) the road forks: one road dips under another, the route takes it, then passes beneath
        // a road; or the route keeps beside it and forks again where the other road climbs over one.
        Mapped {
            given: vec![([-242.4, 2003.2], Maneuver::Fork(Structure::Underpass, Fork::Into(Side::Left)), None)],
            ..at("nodes-underpass-fork.tsv", 0x0354_0a31, 0x0486_0a30)
        },
        Mapped {
            given: vec![
                ([-242.4, 2003.2], Maneuver::Fork(Structure::Underpass, Fork::Beside(Side::Right)), None),
                ([-340.9, 2031.9], Maneuver::Fork(Structure::Overpass, Fork::Beside(Side::Left)), None),
            ],
            ..at("nodes-underpass-fork.tsv", 0x0354_0a31, 0x045b_0a31)
        },
        // Roads the route climbs over, and one it dips under, with no fork by them.
        Mapped { structures: vec![([-3049.1, 925.0], true)], ..at("nodes-over-under.tsv", 0x0313_09b4, 0x0036_09f0) },
        Mapped { structures: vec![([-948.3, 459.0], false)], ..at("nodes-over-under.tsv", 0x0398_097c, 0x04fa_09b8) },
        // The street of the x = 339 tunnel, under the sea from (535.0, -634.0), in rain.
        Mapped {
            zones: vec![([535.0, -634.0], Zone::FloodsInRain)],
            weather: Weather::Rain,
            ..at("nodes-x339-tunnel-area.tsv", 0x0013_0907, 0x0168_097e)
        },
        // Through the toll plaza ma_mar_01_toll northbound and southbound, where the lanes drop from three to one
        // beyond it; turning back short of it.
        Mapped { tolls: vec![[-2483.75, -3961.38]], ..at("nodes-toll-plaza.tsv", 0x012f_075d, 0x00e4_0799) },
        Mapped {
            tolls: vec![[-2483.75, -3961.38]],
            zones: vec![([-2494.65, -4059.98], Zone::Narrows), ([-2494.58, -4117.43], Zone::Narrows)],
            ..at("nodes-toll-plaza.tsv", 0x00e2_0799, 0x0131_075d)
        },
        at("nodes-toll-plaza.tsv", 0x00db_0799, 0x00de_0799),
        // Barentine Dr: eastbound through ds_18_tollbooth; westbound on the other carriageway, past the booth's end.
        Mapped { tolls: vec![[-894.471, -1635.136]], ..at("nodes-toll-barentine.tsv", 0x0261_088c, 0x01c5_088c) },
        at("nodes-toll-barentine.tsv", 0x01ff_088c, 0x02b5_088c),
        // Delamore Dr past nb_road_tollbooth_01 between its lanes; Atlantic Ave past the end of Delamore Dr.
        Mapped { tolls: vec![[723.870, 2976.905]], ..at("nodes-toll-delamore.tsv", 0x009f_0aab, 0x011e_0aab) },
        at("nodes-toll-delamore.tsv", 0x0152_0aab, 0x011e_0aab),
        // I-404 under the toll gantry's reader over each carriageway; the on-ramp climbing beside it, which drops to
        // one lane.
        Mapped { tolls: vec![[-1917.671, 243.514]], ..at("nodes-toll-i404.tsv", 0x0219_0979, 0x0330_097a) },
        Mapped { tolls: vec![[-1919.458, 264.563]], ..at("nodes-toll-i404.tsv", 0x035d_097a, 0x024c_0979) },
        Mapped {
            zones: vec![([-1929.62, 223.07], Zone::Narrows)],
            ..at("nodes-toll-i404.tsv", 0x01e3_0979, 0x030a_097a)
        },
        // vi_10_entry_toll_01: southbound in by the lane whose barrier stays shut for a car until it is let in (the
        // Mandy runs toll-vi10, toll-vi10-south-i1); northbound out by the lane whose barrier opens by itself
        // (toll-vi10-north-i1).
        Mapped { tolls: vec![[658.485, 360.647]], ..at("nodes-toll-vi10.tsv", 0x00ea_097f, 0x00c5_097f) },
        at("nodes-toll-vi10.tsv", 0x00c7_097f, 0x00ec_097f),
        // An oval roundabout around (-1177, -1886), every ring node flagged a roundabout by the game though its radii
        // vary by a third: entered from the south-east at (-1158.5, -1881.8), left by its second exit, to the north.
        Mapped {
            given: vec![([-1158.5, -1881.8], Maneuver::Roundabout(clock(11)), Some(Lane::Exit(2)))],
            ..at("nodes-roundabout-oval.tsv", 0x009b_088b, 0x035f_088b)
        },
        // US-70 over the railway at (-110.97, 3772.15), the end of its link there flagged a level crossing, both
        // ways.
        Mapped { rails: vec![[-110.97, 3772.15]], ..at("nodes-rail-crossing.tsv", 0x00da_0b21, 0x013b_0b22) },
        Mapped { rails: vec![[-110.97, 3772.15]], ..at("nodes-rail-crossing.tsv", 0x013b_0b22, 0x00da_0b21) },
        // The junction at (74.0, 4189.1), flagged a level crossing for its link west over the track at (33.10,
        // 4182.15), 42 m away: through it west over the track, and through it south on the side the track does
        // not cross.
        Mapped { rails: vec![[33.10, 4182.15]], ..at("nodes-rail-junction.tsv", 0x028b_0b22, 0x0115_0b5d) },
        at("nodes-rail-junction.tsv", 0x028b_0b22, 0x0282_0b22),
        // SR-27 over a railway the road graph draws no track of (none within 182 m), at (-2535.45, 3884.31): the
        // node the game flags, a crossing model 1.5 m from it.
        Mapped { rails: vec![[-2535.45, 3884.31]], ..at("nodes-rail-undrawn.tsv", 0x0174_0b1c, 0x0196_0b1d) },
        // A street 16 m west of a track at its level for 160 m, then through the junction at (-1550.8, 458.8),
        // flagged a level crossing for the street east of it over the track, and on north with the track 8 m to
        // 12 m east of it: no link of the route meets a track link.
        at("nodes-rail-alongside.tsv", 0x036b_097a, 0x000b_09b6),
    ]
}

/// Within a metre of `at` in plan view.
fn near(p: V3, at: [f32; 2]) -> bool {
    (p[0] - at[0]).hypot(p[1] - at[1]) <= 1.0
}

#[test]
fn the_map_names_each_place_its_nodes_show_on_the_route_and_no_other() {
    for m in mapped_routes() {
        let mut g = graph(m.file);
        let nodes = gps_route(&g, m.from, m.to);
        let points: Vec<V3> = nodes.iter().map(|n| n.pos).collect();
        let matched: Vec<Option<Node>> = nodes.iter().cloned().map(Some).collect();
        let map = map::read(&points, &matched, &mut g);
        let place = |i: usize| [points[i][0], points[i][1]];
        let given: Vec<_> = map
            .given
            .iter()
            .map(|g| {
                let lane = map.lanes.iter().find(|l| l.index == g.index).map(|l| l.lane);
                (place(g.index), g.maneuver, lane)
            })
            .collect();
        let zones: Vec<_> = map.zones.iter().map(|z| (place(z.index), z.zone)).collect();
        assert_eq!(map.lanes.len(), given.iter().filter(|g| g.2.is_some()).count(), "{}: {:?}", m.file, map.lanes);
        let same = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.1;
        assert!(
            given.len() == m.given.len()
                && given.iter().zip(&m.given).all(|(a, b)| same(a.0, b.0) && (a.1, a.2) == (b.1, b.2)),
            "{} {:08x}: {given:?}",
            m.file,
            m.to
        );
        assert!(
            zones.len() == m.zones.len() && zones.iter().zip(&m.zones).all(|(a, b)| same(a.0, b.0) && a.1 == b.1),
            "{} {:08x}: {zones:?}",
            m.file,
            m.to
        );
        let tolls: Vec<[f32; 2]> = map.tolls.iter().map(|t| [t.at[0], t.at[1]]).collect();
        assert!(
            tolls.len() == m.tolls.len() && tolls.iter().zip(&m.tolls).all(|(&a, &b)| same(a, b)),
            "{} {:08x}: {tolls:?}",
            m.file,
            m.to
        );
        let rails: Vec<[f32; 2]> = map.rails.iter().map(|r| [r.at[0], r.at[1]]).collect();
        assert!(
            rails.len() == m.rails.len() && rails.iter().zip(&m.rails).all(|(&a, &b)| same(a, b)),
            "{} {:08x}: {rails:?}",
            m.file,
            m.to
        );
    }
}

#[test]
fn the_places_the_map_names_are_announced_there_and_nowhere_else() {
    for m in mapped_routes() {
        let mut g = graph(m.file);
        let nodes = gps_route(&g, m.from, m.to);
        let points: Vec<V3> = nodes.iter().map(|n| n.pos).collect();
        let matched: Vec<Option<Node>> = nodes.iter().cloned().map(Some).collect();
        let map = map::read(&points, &matched, &mut g);
        let (_, r) = mapped_drive(&nodes, &map, m.weather, 15.0);
        let mut places: Vec<([f32; 2], Event, Option<u16>)> = m
            .given
            .iter()
            .map(|&(at, maneuver, lane)| {
                let event = match maneuver {
                    Maneuver::Fork(s, _) => [Event::Tunnel, Event::Overpass, Event::Underpass][[
                        Structure::Tunnel,
                        Structure::Overpass,
                        Structure::Underpass,
                    ]
                    .iter()
                    .position(|x| *x == s)
                    .unwrap()],
                    Maneuver::HighwayChange(Side::Left) => Event::HighwayChangeLeft,
                    Maneuver::HighwayChange(Side::Right) => Event::HighwayChangeRight,
                    Maneuver::Roundabout(_) => Event::Roundabout,
                    Maneuver::JoinAfterBranch => Event::JoinAfterBranch,
                    other => panic!("{other:?}"),
                };
                let exit = lane.map(|l| match l {
                    Lane::Exit(1) => 2104,
                    Lane::Exit(2) => 2105,
                    other => panic!("{other:?}"),
                });
                (at, event, exit)
            })
            .collect();
        places.extend(
            m.zones
                .iter()
                .map(|&(at, z)| (at, if z == Zone::Narrows { Event::RoadNarrows } else { Event::FloodProne }, None)),
        );
        places.extend(
            m.structures.iter().map(|&(at, over)| (at, if over { Event::Overpass } else { Event::Underpass }, None)),
        );
        places.extend(m.tolls.iter().map(|&at| (at, Event::Toll, None)));
        places.extend(m.rails.iter().map(|&at| (at, Event::RailCrossing, None)));
        let mapped = [
            Event::Tunnel,
            Event::Overpass,
            Event::Underpass,
            Event::HighwayChangeLeft,
            Event::HighwayChangeRight,
            Event::Roundabout,
            Event::JoinAfterBranch,
            Event::RoadNarrows,
            Event::FloodProne,
            Event::Toll,
            Event::RailCrossing,
        ];
        // A cue said, or raised and given up for a more urgent one.
        let said: Vec<&pqpnavi_core::guide::Say> =
            r.said.iter().chain(&r.dropped).map(|(_, s)| s).filter(|s| mapped.contains(&s.event)).collect();
        let tunnel_entrances: Vec<V3> = nodes
            .windows(2)
            .filter(|w| {
                roads::road_points(&[Some(w[0].clone()), Some(w[1].clone())])
                    .iter()
                    .map(|r| r.tunnel)
                    .collect::<Vec<_>>()
                    == [false, true]
            })
            .map(|w| w[1].pos)
            .collect();
        for s in &said {
            let at = s.node.unwrap();
            let named = places.iter().any(|p| p.1 == s.event && near(at, p.0));
            // The road's own tunnel flag announces the tunnel where the route enters it, as before the map.
            let entrance = s.event == Event::Tunnel && tunnel_entrances.iter().any(|&e| dist2d(e, at) <= 1.0);
            // An overpass or underpass only where the route starts to climb or dip to it, though the guide reads the
            // route from the car on, which past that start shows the ramp no more.
            assert!(named || entrance, "{} {:08x}: {:?} at {at:?}", m.file, m.to, s.event);
        }
        for (at, event, exit) in &places {
            let cues: Vec<_> = said.iter().filter(|s| s.event == *event && near(s.node.unwrap(), *at)).collect();
            assert!(!cues.is_empty(), "{} {:08x}: no {event:?} at {at:?} in {said:?}", m.file, m.to);
            if let Some(id) = exit {
                assert!(cues.iter().any(|s| s.utterance.phrases().any(|p| p == *id)), "{}: {cues:?}", m.file);
            }
        }
    }
}

#[test]
fn the_route_through_the_ma_mar_toll_plaza_hears_400_before_it() {
    let mut g = graph("nodes-toll-plaza.tsv");
    let nodes = gps_route(&g, 0x012f_075d, 0x00e4_0799);
    let points: Vec<V3> = nodes.iter().map(|n| n.pos).collect();
    let matched: Vec<Option<Node>> = nodes.iter().cloned().map(Some).collect();
    let map = map::read(&points, &matched, &mut g);
    let (_, r) = mapped_drive(&nodes, &map, Weather::Clear, 15.0);
    let toll: Vec<_> = r.said.iter().map(|(_, s)| s).filter(|s| s.event == Event::Toll).collect();
    assert!(!toll.is_empty(), "{:?}", events(&r.said));
    assert!(
        toll.iter().all(|s| s.node.is_some_and(|p| near(p, [-2483.75, -3961.38]))
            && s.remaining_m.is_some_and(|m| m > 0.0)
            && s.utterance.phrases().any(|p| p == phrase::TOLL)),
        "{toll:?}"
    );
}

#[test]
fn a_route_over_the_track_round_the_corner_of_the_sr120_junction_crosses_it_where_it_meets_the_track() {
    // The route the game drew in the Mandy run rail-sr120-south after the car had gone west over the track: east
    // over it again and round the junction at (74.0, 4189.1) to the south, its corner point 32 m from that junction's
    // node and 14 m from a track node.
    let points: Vec<V3> = vec![
        [22.70, 4165.38, 3.20],
        [28.60, 4165.99, 3.15],
        [50.92, 4164.36, 3.08],
        [67.45, 4150.34, 3.01],
        [70.16, 4141.18, 2.96],
        [72.87, 4132.02, 2.92],
        [76.52, 4120.16, 2.86],
        [80.86, 4106.56, 2.77],
    ];
    let mut g = graph("nodes-rail-junction.tsv");
    let matched = roads::match_route(&mut g, &points);
    let map = map::read(&points, &matched, &mut g);
    // Where the segment from point 1 to point 2 meets the track's link from (33.99, 4178.16) to (37.28, 4163.33).
    let rails: Vec<(usize, [f32; 2])> = map.rails.iter().map(|r| (r.seg, [r.at[0], r.at[1]])).collect();
    assert!(
        matches!(rails[..], [(1, at)] if (at[0] - 36.82).hypot(at[1] - 4165.39) < 0.1),
        "{rails:?} from {:?}",
        matched.iter().map(|n| n.as_ref().map(|n| n.addr)).collect::<Vec<_>>()
    );
}

#[test]
fn a_route_round_the_far_corner_of_the_sr120_junction_crosses_no_track_there() {
    // The route the game drew in the Mandy run rail-sr120-north-m2: west along the road north-east of the junction
    // at (74.0, 4189.1) and round its corner to the north, the corner cut 32 m from the junction's node, so the
    // node runs break either side of it. The track the junction is flagged for runs 40 m and more west of the route.
    let points: Vec<V3> = vec![
        [144.73, 4196.00, 3.62],
        [144.32, 4197.28, 3.64],
        [138.52, 4209.56, 3.79],
        [126.39, 4212.82, 3.56],
        [120.63, 4210.67, 3.44],
        [114.80, 4208.63, 3.28],
        [108.77, 4207.45, 3.22],
        [95.72, 4211.94, 3.26],
        [86.88, 4222.36, 3.28],
        [83.70, 4233.15, 3.32],
        [80.53, 4243.94, 3.36],
        [76.85, 4257.51, 3.43],
        [73.91, 4269.02, 3.50],
        [70.98, 4280.53, 3.56],
    ];
    let mut g = graph("nodes-rail-junction.tsv");
    let matched = roads::match_route(&mut g, &points);
    let map = map::read(&points, &matched, &mut g);
    assert!(
        map.rails.is_empty(),
        "{:?} from {:?}",
        map.rails,
        matched.iter().map(|n| n.as_ref().map(|n| n.addr)).collect::<Vec<_>>()
    );
}

#[test]
fn the_turns_just_before_and_after_a_roundabout_are_said_and_only_those_round_its_ring_are_its_cue() {
    // A right turn at the junction (-1988.2, -2543.2), the roundabout at (-1938, -2531) entered from the west 54 m on
    // and left by its third exit to the north, then a left turn at the junction (-1969.6, -2454.6) 73 m after it.
    let mut g = graph("nodes-roundabout-turns.tsv");
    let mut nodes = gps_route(&g, 0x0147_0812, 0x0035_084e);
    for (from, to) in [(0x0035_084e, 0x0082_084e), (0x0082_084e, 0x015b_084e)] {
        nodes.extend(gps_route(&g, from, to).into_iter().skip(1));
    }
    let points: Vec<V3> = nodes.iter().map(|n| n.pos).collect();
    let matched: Vec<Option<Node>> = nodes.iter().cloned().map(Some).collect();
    let map = map::read(&points, &matched, &mut g);
    let at = |addr| points[index_of(&nodes, addr)];
    let listed = |addr, maneuver, side| GameTurn { index: index_of(&nodes, addr) as u32 - 1, flag: 2, maneuver, side };
    // The ring's turns as the game lists the oval's in the Mandy run rbt-oval: left past an exit, left past a road
    // in, right out.
    let turns = vec![
        listed(0x002d_084e, 2, 1),
        listed(0x0044_084e, 2, 2),
        listed(0x0072_084e, 2, 2),
        listed(0x0082_084e, 4, 1),
        listed(0x0157_084e, 2, 2),
    ];
    let entry = index_of(&nodes, 0x004a_084e);
    let ring: Vec<V3> = (entry + 1..=index_of(&nodes, 0x0082_084e)).map(|i| points[i]).collect();
    let on_ring = |p: V3| ring.iter().any(|&q| dist2d(p, q) <= 1.0);
    let (_, r) = turned_drive(&nodes, &map, Some(turns), Weather::Clear, 15.0);
    let cues: Vec<_> = r.said.iter().chain(&r.dropped).map(|(_, s)| s).collect();
    // Each named in a cue of its own or as the next maneuver of the one before, the roundabout too close after the
    // right turn for a cue of its own.
    let said = |event, node| {
        r.said.iter().any(|(_, s)| {
            (s.event == event && s.node == Some(node)) || s.then.is_some_and(|t| t.event == event && t.node == node)
        })
    };
    assert!(said(Event::TurnRight, at(0x002d_084e)), "{cues:?}");
    assert!(said(Event::Roundabout, at(0x004a_084e)), "{cues:?}");
    assert!(said(Event::TurnLeft, at(0x0157_084e)), "{cues:?}");
    for s in &cues {
        let at_entry = |p: V3, event| dist2d(p, at(0x004a_084e)) > 1.0 || event == Event::Roundabout;
        assert!(s.node.is_none_or(|p| !on_ring(p) && at_entry(p, s.event)), "{s:?}");
        assert!(s.then.is_none_or(|t| !on_ring(t.node) && at_entry(t.node, t.event)), "{s:?}");
    }
}

#[test]
fn the_game_s_turns_around_a_roundabout_are_its_exit_cue_and_no_cues_of_their_own() {
    let mut g = graph("nodes-roundabout-oval.tsv");
    let nodes = gps_route(&g, 0x009b_088b, 0x035f_088b);
    let points: Vec<V3> = nodes.iter().map(|n| n.pos).collect();
    let matched: Vec<Option<Node>> = nodes.iter().cloned().map(Some).collect();
    let map = map::read(&points, &matched, &mut g);
    // As the game listed the ring in the Mandy run rbt-oval: left past the first exit, left past the road in from
    // the north-east, right out by the second exit.
    let turns = |nodes: &[Node]| {
        let listed =
            |addr, maneuver, side| GameTurn { index: index_of(nodes, addr) as u32 - 1, flag: 2, maneuver, side };
        Some(vec![listed(0x01be_088b, 2, 2), listed(0x01fb_088b, 2, 2), listed(0x01ef_088b, 4, 1)])
    };
    let entry = index_of(&nodes, 0x01a6_088b);
    let ring: Vec<V3> = (entry..=index_of(&nodes, 0x01ef_088b)).map(|i| points[i]).collect();
    let on_ring = |p: V3| ring.iter().any(|&q| dist2d(p, q) <= 1.0);
    let (_, r) = turned_drive(&nodes, &map, turns(&nodes), Weather::Clear, 15.0);
    let cues: Vec<_> = r.said.iter().chain(&r.dropped).map(|(_, s)| s).collect();
    for s in &cues {
        assert!(s.node.is_none_or(|p| !on_ring(p) || s.event == Event::Roundabout), "{s:?}");
        assert!(s.then.is_none_or(|t| !on_ring(t.node)), "{s:?}");
    }
    let mut said = cues.iter().filter(|s| s.event == Event::Roundabout).flat_map(|s| s.utterance.phrases());
    assert!(said.any(|p| p == 2105), "{cues:?}");
    // The game drops the points the car has passed, so on the ring its route starts at the entry, with no road in
    // before the ring.
    let on = &nodes[entry..];
    let points: Vec<V3> = on.iter().map(|n| n.pos).collect();
    let matched: Vec<Option<Node>> = on.iter().cloned().map(Some).collect();
    let map = map::read(&points, &matched, &mut g);
    let (_, r) = turned_drive(on, &map, turns(on), Weather::Clear, 15.0);
    let cues: Vec<_> = r.said.iter().chain(&r.dropped).map(|(_, s)| s).collect();
    assert!(cues.iter().all(|s| s.node.is_none_or(|p| !on_ring(p))), "{cues:?}");
}

#[test]
fn the_i97_fork_says_203_for_i404_but_not_for_staying_on_i97() {
    let mut g = graph("nodes-freeway-change.tsv");
    let spoken_at_fork = |g: &mut Table, dest| {
        let nodes = gps_route(g, 0x01f3_09f4, dest);
        let points: Vec<_> = nodes.iter().map(|n| n.pos).collect();
        let matched: Vec<_> = nodes.iter().cloned().map(Some).collect();
        let map = map::read(&points, &matched, g);
        let (_, replayed) = mapped_drive(&nodes, &map, Weather::Clear, 15.0);
        replayed
            .said
            .into_iter()
            .map(|(_, s)| s)
            .filter(|s| s.node.is_some_and(|p| near(p, [-941.85, 867.01])))
            .flat_map(|s| s.utterance.phrases().collect::<Vec<_>>())
            .collect::<Vec<_>>()
    };
    assert!(spoken_at_fork(&mut g, 0x0054_09b7).contains(&phrase::AT_JUNCTION));
    assert!(!spoken_at_fork(&mut g, 0x044f_09b8).contains(&phrase::AT_JUNCTION));
    let mut local_road =
        Table::parse(&include_str!("data/nodes-freeway-change.tsv").replace("\tc10dc0e0\t", "\tad657a68\t")).unwrap();
    assert!(!spoken_at_fork(&mut local_road, 0x0054_09b7).contains(&phrase::AT_JUNCTION));
}

#[test]
fn no_camera_warning_is_ever_given() {
    // Downtown: a junction every 100 m for 1.5 km, where GTA IV's cells would have put red-light cameras.
    let dest = [600.0, 1_500.0, 0.0];
    let mut points = line([0.0, 0.0, 0.0], [0.0, 1_500.0, 0.0]);
    let mut roads: Vec<RoadPoint> = points.iter().map(|_| road(false, true, 2)).collect();
    points.extend(line([0.0, 1_500.0, 0.0], dest).into_iter().skip(1));
    roads.resize(points.len(), road(false, true, 2));
    let mut d = Drive::new(points[0]);
    d.get_in(0x0303, false);
    d.route(&points, &roads, dest, false);
    d.go(&points, kmh(50.0));
    d.wait(3_000);
    let r = d.replay();
    let all: Vec<Event> = r.said.iter().chain(&r.dropped).map(|(_, s)| s.event).collect();
    assert!(all.contains(&Event::TurnRight), "{all:?}");
    for event in [Event::RedLightCamera, Event::UnprotectedLeft, Event::Toll] {
        assert!(!all.contains(&event), "{all:?}");
    }
}
