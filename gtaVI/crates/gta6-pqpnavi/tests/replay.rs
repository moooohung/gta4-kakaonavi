//! Deterministic drives on Leonida-scale routes, written as the `T` and `ROUTE` lines PqpNavi.log holds,
//! parsed back and replayed through the connector's brain with the GTA 6 profile. The voices are phrasebooks
//! of the app's archives (`tests/data/phrasebooks/<voice id>.tsv`: phrase id, longest take in ms), so no
//! audio is needed.

use gta6_pqpnavi::gps::Slot;
use gta6_pqpnavi::navi::{Car, Frame, frame_line, route_line};
use gta6_pqpnavi::profile;
use gta6_pqpnavi::replay::{Replayed, parse, replay};
use gta6_pqpnavi::roads::{self, Link, Node};
use navpack::{Event, effect, phrase};
use pqpnavi_core::guide::{
    DEFAULT_HIGHWAY_SPEED_LIMIT_KMH, DEFAULT_SPEED_LIMIT_KMH, Limits, Phrasebook, RoadPoint, RouteState, SpeedLimit,
    V3, Weather, dist2d,
};
use std::collections::HashMap;
use std::path::Path;

/// The app's 뽀로로 voice, the default voice of the player's own cars.
const PORORO: &str = "20150514-00033";
const WOMAN: &str = "snd_default_woman_kor";
const TICK_MS: u32 = 100;

fn books() -> HashMap<String, Phrasebook> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/phrasebooks");
    [PORORO, WOMAN]
        .into_iter()
        .map(|id| {
            let mut book: Phrasebook = std::fs::read_to_string(dir.join(format!("{id}.tsv")))
                .unwrap()
                .lines()
                .filter_map(|l| {
                    let (p, ms) = l.split_once('\t')?;
                    Some((p.parse().ok()?, ms.parse().ok()?))
                })
                .collect();
            // The shared effects (the app's snd_0, snd_3 and snd_5).
            book.extend([(effect::ARRIVE, 760), (effect::START, 1540), (effect::LAST_STAGE, 630)]);
            (id.to_owned(), book)
        })
        .collect()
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
        let slot = Slot {
            state: 1,
            active: 1,
            calc: if calculating { 2 } else { 0 },
            dest,
            points: points.to_vec(),
            ..Slot::default()
        };
        self.log += &route_line(0, &slot, &[], roads, false);
        self.log.push('\n');
    }

    fn clear_route(&mut self) {
        self.log += &route_line(0, &Slot::default(), &[], &[], false);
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
                flags: hex(c[4]),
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
    let points: Vec<V3> = nodes.iter().map(|n| n.pos).collect();
    let matched: Vec<Option<Node>> = nodes.iter().cloned().map(Some).collect();
    let mut d = Drive::new(points[0]);
    d.get_in(0x0404, true);
    d.route(&points, &roads::road_points(&matched), *points.last().unwrap(), false);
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
    assert!(!all.contains(&Event::RedLightCamera), "{all:?}");
}
