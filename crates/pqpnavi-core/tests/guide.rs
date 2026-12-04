//! Drives a car along made-up routes through the guide and checks what it says, phrase by phrase: compound
//! turns, the straight-on cue, the distance stages, the road-context, fog, speeding, red-light camera, toll and
//! lane cues, and how a voice that lacks phrases still speaks.

use navpack::{Event, effect, phrase};
use pqpnavi_core::guide::{
    CameraMode, Clock, Crossing, Fork, GivenLane, GivenManeuver, GivenTurn, GivenZone, Guide, GuideConfig,
    JunctionGeometry, Junctions, Landmark, Lane, Limits, Maneuver, Phrasebook, RoadPoint, Route, RouteState, Say, Side,
    Snapshot, SpeedLimit, Stage, Stages, Structure, Toll, TurnKind, V3, Weather, Zone, has_camera, highway_by_name,
    is_highway, is_highway_with, maneuvers,
};

const STEP_M: f32 = 20.0;
const TICK_MS: u32 = 100;
const PHRASE_MS: u32 = 800;

/// A voice with every phrase the guide uses but the call for attention and "GPS가 연결되었습니다", except `missing`,
/// each `ms` long.
fn book_ms(ms: u32, missing: &[u16]) -> Phrasebook {
    (100..=110)
        .chain(200..=205)
        .chain(300..=353)
        .chain(400..=449)
        .chain([700])
        .chain(900..=905)
        .chain([907, 1001, 1003, 1005, 1010, 1012, 1013, 1017, 1040, 1090, 2101, 2102])
        .chain(2104..=2110)
        .chain([9001, 9005, 9006])
        .chain(2200..=2209)
        .filter(|id| !missing.contains(id))
        .map(|id| (id, ms))
        .collect()
}

fn book(missing: &[u16]) -> Phrasebook {
    book_ms(PHRASE_MS, missing)
}

/// A voice without the "직진입니다", tunnel and speed-limit phrases.
const SPARSE_MISSING: &[u16] = &[phrase::STRAIGHT, phrase::ENTER_TUNNEL, phrase::CHECK_SPEED_LIMIT];

#[derive(Clone, Copy)]
struct Leg {
    /// Direction in heading degrees (0 faces +y, growing to the left).
    dir: f32,
    len: f32,
    /// The point where the leg starts is a junction.
    junction: bool,
    /// The road along the leg.
    road: RoadPoint,
    z: f32,
}

fn leg(dir: f32, len: f32) -> Leg {
    Leg { dir, len, junction: false, road: RoadPoint::default(), z: 0.0 }
}

fn turn(dir: f32, len: f32) -> Leg {
    Leg { junction: true, ..leg(dir, len) }
}

fn fast(l: Leg) -> Leg {
    Leg { road: RoadPoint { fast: true, ..l.road }, ..l }
}

fn tunnel(l: Leg) -> Leg {
    Leg { road: RoadPoint { tunnel: true, ..l.road }, ..l }
}

fn unit(dir: f32) -> [f32; 2] {
    let r = dir.to_radians();
    [-r.sin(), r.cos()]
}

fn build(legs: &[Leg]) -> Route {
    let mut r = Route { points: vec![[0.0, 0.0, legs[0].z]], roads: vec![legs[0].road], ..Route::default() };
    for l in legs {
        if l.junction {
            r.roads.last_mut().unwrap().junction = true;
        }
        let u = unit(l.dir);
        for _ in 0..(l.len / STEP_M).round() as usize {
            let p = *r.points.last().unwrap();
            r.points.push([p[0] + u[0] * STEP_M, p[1] + u[1] * STEP_M, l.z]);
            r.roads.push(l.road);
        }
    }
    r.dest = *r.points.last().unwrap();
    r
}

struct Drive {
    speed: f32,
    /// The weather turns to this once the car is this far along.
    weather_after: Option<(Weather, f32)>,
    /// The speed limit of the road node nearest the car.
    limit: SpeedLimit,
}

const CITY: Drive = at(12.0);

const fn at(speed: f32) -> Drive {
    Drive { speed, weather_after: None, limit: SpeedLimit::City }
}

fn limits() -> Limits {
    Limits::from_kmh(80, 110)
}

/// The landmarks of the route that starts at point `k`.
fn from_point(landmarks: &[Landmark], k: usize) -> Vec<Landmark> {
    landmarks.iter().filter(|l| l.seg >= k).map(|l| Landmark { seg: l.seg - k, ..*l }).collect()
}

/// The game's turn list of the route that starts at point `k`.
fn turns_from(route: &Route, k: usize) -> Option<Vec<GivenTurn>> {
    let turns = route.turns.as_ref()?;
    Some(turns.iter().filter(|t| t.index >= k).map(|t| GivenTurn { index: t.index - k, ..*t }).collect())
}

/// The route as the game shows it once the car passed point `k`.
fn trimmed(route: &Route, k: usize) -> Route {
    Route {
        dest: route.dest,
        points: route.points[k..].to_vec(),
        roads: route.roads[k..].to_vec(),
        crossings: route.crossings.iter().filter(|c| c.seg >= k).map(|c| Crossing { seg: c.seg - k, ..*c }).collect(),
        signals: from_point(&route.signals, k),
        tolls: route
            .tolls
            .iter()
            .filter(|t| t.site.seg >= k)
            .map(|t| Toll { site: Landmark { seg: t.site.seg - k, ..t.site }, ..*t })
            .collect(),
        rail_crossings: from_point(&route.rail_crossings, k),
        rest_areas: from_point(&route.rest_areas, k),
        turns: turns_from(route, k),
        lanes: route.lanes.iter().filter(|l| l.index >= k).map(|l| GivenLane { index: l.index - k, ..*l }).collect(),
        given: route
            .given
            .iter()
            .filter(|g| g.index >= k)
            .map(|g| GivenManeuver { index: g.index - k, ..*g })
            .collect(),
        alternatives: route.alternatives.iter().filter(|&&a| a >= k).map(|a| a - k).collect(),
        zones: route.zones.iter().filter(|z| z.index >= k).map(|z| GivenZone { index: z.index - k, ..*z }).collect(),
        ..Route::default()
    }
}

/// What the guide said while a car drove the whole route, with how far along the route the car was then.
fn drive(route: &Route, book: &Phrasebook, d: Drive) -> Vec<(f32, Say)> {
    let p = &route.points;
    let mut cum = vec![0.0];
    for w in p.windows(2) {
        cum.push(cum.last().unwrap() + ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt());
    }
    let total = *cum.last().unwrap();
    let mut guide = Guide::new(book.clone(), limits());
    let mut said = Vec::new();
    let (mut along, mut time) = (0.0f32, 1_000u32);
    while along <= total + 30.0 {
        let a = along.min(total);
        let k = cum.partition_point(|&c| c <= a).clamp(1, p.len() - 1) - 1;
        let t = (a - cum[k]) / (cum[k + 1] - cum[k]);
        let pos: V3 = [p[k][0] + (p[k + 1][0] - p[k][0]) * t, p[k][1] + (p[k + 1][1] - p[k][1]) * t, p[k][2]];
        let heading_deg = (-(p[k + 1][0] - p[k][0])).atan2(p[k + 1][1] - p[k][1]).to_degrees();
        let snap = Snapshot {
            time_ms: time,
            driving: true,
            pos,
            heading_deg,
            speed: d.speed,
            route: if a < total { RouteState::Ready(trimmed(route, k)) } else { RouteState::None },
            weather: d.weather_after.filter(|&(_, m)| a >= m).map_or(Weather::Clear, |(w, _)| w),
            limit: d.limit,
        };
        if let Some(s) = guide.step(&snap).say {
            said.push((a, s));
        }
        along += d.speed * TICK_MS as f32 / 1000.0;
        time += TICK_MS;
    }
    for (_, s) in &said {
        if let (Some(named), Some(rem)) = (s.utterance.distance_m(), s.remaining_m) {
            assert!(named as f32 <= rem, "{s:?} names {named} m with {rem:.0} m left");
        }
    }
    said
}

fn events(said: &[(f32, Say)]) -> Vec<(Event, Option<u32>)> {
    said.iter().map(|(_, s)| (s.event, s.at_m)).collect()
}

fn phrases(said: &[(f32, Say)], event: Event) -> Vec<Vec<u16>> {
    said.iter().filter(|(_, s)| s.event == event).map(|(_, s)| s.utterance.ids().to_vec()).collect()
}

fn said_before(said: &[(f32, Say)], event: Event, along: f32) -> bool {
    said.iter().any(|(a, s)| s.event == event && *a < along)
}

#[test]
fn city_turn_gets_each_city_stage_then_soon() {
    let route = build(&[leg(0.0, 1_400.0), turn(-90.0, 200.0)]);
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::TurnRight), [vec![104, 301], vec![102, 301], vec![101, 301]]);
}

/// A route through `points` (x, y), with the points whose index is in `junctions` at junctions.
fn logged_route(points: &[[f32; 2]], junctions: &[usize]) -> Route {
    Route {
        points: points.iter().map(|p| [p[0], p[1], 0.0]).collect(),
        roads: (0..points.len())
            .map(|i| RoadPoint { junction: junctions.contains(&i), ..RoadPoint::default() })
            .collect(),
        ..Route::default()
    }
}

fn given(index: usize, kind: TurnKind, side: Side) -> GivenTurn {
    GivenTurn { index, kind, side }
}

#[test]
fn a_turn_the_game_lists_is_announced_where_the_route_shape_shows_none() {
    // A GTA 6 route without road nodes: no junction and no bend where the game turns left.
    let mut route = build(&[leg(0.0, 1_400.0), leg(0.0, 200.0)]);
    assert!(phrases(&drive(&route, &book(&[]), CITY), Event::TurnLeft).is_empty());
    route.turns = Some(vec![given(70, TurnKind::Turn, Side::Left)]);
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::TurnLeft), [vec![104, 300], vec![102, 300], vec![101, 300]]);
}

#[test]
fn a_game_turn_list_replaces_the_turns_the_route_shape_shows() {
    let mut route = build(&[leg(0.0, 1_400.0), turn(-90.0, 200.0)]);
    route.turns = Some(Vec::new());
    assert!(phrases(&drive(&route, &book(&[]), CITY), Event::TurnRight).is_empty());
}

#[test]
fn each_listed_kind_and_side_becomes_its_cue() {
    let mut route = build(&[leg(0.0, 1_000.0)]);
    route.turns = Some(vec![
        given(10, TurnKind::Turn, Side::Right),
        given(20, TurnKind::Keep, Side::Left),
        given(30, TurnKind::Exit, Side::Right),
        given(40, TurnKind::UTurn, Side::Left),
        given(99, TurnKind::Turn, Side::Left),
    ]);
    let events: Vec<Event> = maneuvers(&route, |_| true).iter().map(|m| m.event).collect();
    assert_eq!(events, [Event::TurnRight, Event::KeepLeft, Event::ExitRight, Event::UTurn]);
}

#[test]
fn highway_entries_and_exits_still_come_from_the_fast_stretches_with_a_game_turn_list() {
    let mut route = build(&[leg(0.0, 400.0), fast(leg(0.0, 800.0)), turn(-40.0, 300.0)]);
    let shape: Vec<Event> = maneuvers(&route, |_| true).iter().map(|m| m.event).collect();
    assert_eq!(shape, [Event::HighwayEnter, Event::ExitRight]);
    route.turns = Some(Vec::new());
    let listed: Vec<Event> = maneuvers(&route, |_| true).iter().map(|m| m.event).collect();
    assert_eq!(listed, shape);
}

#[test]
fn a_highway_exit_takes_the_side_of_the_game_turn_at_it() {
    let mut route = build(&[leg(0.0, 400.0), fast(leg(0.0, 800.0)), turn(-40.0, 300.0)]);
    let exit = maneuvers(&route, |_| true).iter().find(|m| m.event == Event::ExitRight).unwrap().index;
    route.turns = Some(vec![given(exit, TurnKind::Turn, Side::Left)]);
    let events: Vec<(usize, Event)> = maneuvers(&route, |_| true).iter().map(|m| (m.index, m.event)).collect();
    assert!(events.contains(&(exit, Event::ExitLeft)), "{events:?}");
    assert!(!events.iter().any(|(_, e)| *e == Event::ExitRight), "{events:?}");
}

#[test]
fn a_highway_exit_without_a_game_turn_at_it_ignores_a_later_turn_on_the_stretch() {
    let mut route = build(&[leg(0.0, 400.0), fast(leg(0.0, 800.0)), fast(turn(-40.0, 100.0)), leg(-40.0, 300.0)]);
    let exit = maneuvers(&route, |_| true).iter().find(|m| m.event == Event::ExitRight).unwrap().index;
    route.turns = Some(vec![given(exit + 4, TurnKind::Turn, Side::Left)]);
    let events: Vec<(usize, Event)> = maneuvers(&route, |_| true).iter().map(|m| (m.index, m.event)).collect();
    assert!(events.contains(&(exit, Event::ExitRight)), "{events:?}");
    assert!(!events.iter().any(|(_, e)| *e == Event::ExitLeft), "{events:?}");
}

#[test]
fn a_highway_exit_takes_the_side_of_the_game_turn_nearest_it_not_a_later_one() {
    let mut route = build(&[leg(0.0, 400.0), fast(leg(0.0, 800.0)), fast(turn(-40.0, 100.0)), leg(-40.0, 300.0)]);
    let exit = maneuvers(&route, |_| true).iter().find(|m| m.event == Event::ExitRight).unwrap().index;
    route.turns = Some(vec![given(exit + 2, TurnKind::Turn, Side::Right), given(exit, TurnKind::Turn, Side::Left)]);
    let events: Vec<(usize, Event)> = maneuvers(&route, |_| true).iter().map(|m| (m.index, m.event)).collect();
    assert!(events.contains(&(exit, Event::ExitLeft)), "{events:?}");
    assert!(!events.iter().any(|(_, e)| *e == Event::ExitRight), "{events:?}");
}

#[test]
fn a_highway_entry_replaces_only_the_game_turn_at_its_ramp() {
    let mut route = build(&[leg(0.0, 400.0), lanes(fast(leg(0.0, 800.0)), 2)]);
    let enter = maneuvers(&route, |_| true).iter().find(|m| m.event == Event::HighwayEnter).unwrap().index;
    route.roads[enter - 2].lanes = 2;
    route.turns = Some(vec![given(enter - 2, TurnKind::Turn, Side::Right), given(enter, TurnKind::Turn, Side::Left)]);
    let points = maneuvers(&route, |_| true);
    let events: Vec<(usize, Event)> = points.iter().map(|m| (m.index, m.event)).collect();
    assert_eq!(events, [(enter - 2, Event::TurnRight), (enter, Event::HighwayEnter)]);
    assert_eq!(points[0].lanes, 2);
}

#[test]
fn a_crossing_the_gps_draws_as_a_zigzag_is_one_maneuver_the_way_the_road_goes() {
    // Logged GPS routes: the car bore left through both crossings, by 24 and 31 degrees.
    let bear_left = logged_route(
        &[[940.0, 0.0], [1001.2, 113.6], [1086.1, 247.1], [1098.0, 247.1], [1099.2, 321.9], [1100.0, 400.0]],
        &[2, 3],
    );
    let events: Vec<Event> = maneuvers(&bear_left, |_| true).iter().map(|m| m.event).collect();
    assert_eq!(events, [Event::KeepLeft]);
    let left_then_right = logged_route(
        &[[966.0, -200.0], [966.0, -84.9], [966.0, -7.1], [941.9, 14.4], [949.0, 16.2], [993.5, 95.9], [1020.0, 150.0]],
        &[2, 3, 4],
    );
    let events: Vec<Event> = maneuvers(&left_then_right, |_| true).iter().map(|m| m.event).collect();
    assert_eq!(events, [Event::KeepLeft, Event::TurnRight]);
}

#[test]
fn the_bend_of_a_jog_is_kept_when_the_map_gives_its_roads() {
    // GTA IV: the road bends 49 degrees left where its only other road leaves 90 degrees right, 32 m before the
    // route turns right. Without a cue there, "잠시 후 우회전" came before that first right road.
    let mut route = logged_route(
        &[[966.0, -200.0], [966.0, -84.9], [966.0, -7.1], [941.9, 14.4], [949.0, 16.2], [993.5, 95.9], [1020.0, 150.0]],
        &[2, 3, 4],
    );
    let bend = JunctionGeometry::new([0.0, 21.0], [-15.125, 13.125], vec![[18.0, 0.0]]).unwrap();
    let turn =
        JunctionGeometry::new([-14.75, 13.0], [9.625, 15.375], vec![[-14.625, 12.75], [14.625, 11.875]]).unwrap();
    route.junctions = Junctions::for_route(&route, vec![(2, bend), (3, turn)]).unwrap();
    let events: Vec<Event> = maneuvers(&route, |_| true).iter().map(|m| m.event).collect();
    assert_eq!(events, [Event::KeepLeft, Event::TurnRight]);
}

/// The maneuvers of a jog: the road bends 40 degrees left at a junction whose other roads leave at `others`
/// (bends from the approach), and 30 m on the route turns 70 degrees right.
fn jog(others: &[f32]) -> Vec<Event> {
    let (a, b) = (unit(40.0), unit(-30.0));
    let p2 = [a[0] * 30.0, 30.0 + a[1] * 30.0];
    let mut route =
        logged_route(&[[0.0, -100.0], [0.0, 30.0], p2, [p2[0] + b[0] * 100.0, p2[1] + b[1] * 100.0]], &[1, 2]);
    let bend = JunctionGeometry::new(unit(0.0), a, others.iter().map(|&d| unit(d)).collect()).unwrap();
    let turn = JunctionGeometry::new(a, b, vec![a]).unwrap();
    route.junctions = Junctions::for_route(&route, vec![(1, bend), (2, turn)]).unwrap();
    maneuvers(&route, |_| true).iter().map(|m| m.event).collect()
}

#[test]
fn a_jogs_bend_is_said_only_where_a_road_on_the_next_turns_side_could_take_the_car() {
    assert_eq!(jog(&[-90.0]), [Event::KeepLeft, Event::TurnRight]);
    // A road leaving left of the route's road: "왼쪽 방향" would point at it.
    assert_eq!(jog(&[65.0]), [Event::TurnRight]);
    assert_eq!(jog(&[-90.0, 65.0]), [Event::TurnRight]);
    // No other road, or one too close to the route's road to tell apart: nothing to steer clear of.
    assert_eq!(jog(&[]), [Event::TurnRight]);
    assert_eq!(jog(&[30.0]), [Event::TurnRight]);
}

/// The maneuvers of a route that runs north to a junction at its point 1 and leaves it bending `bend` degrees
/// (positive left), where the map gives the roads there, if any, as bends from the approach: the route's road
/// and the other roads a car can leave on.
fn at_junction(bend: f32, roads: Option<(f32, &[f32])>) -> Vec<Event> {
    let out = unit(bend);
    let mut route = logged_route(&[[0.0, 0.0], [0.0, 100.0], [out[0] * 100.0, 100.0 + out[1] * 100.0]], &[1]);
    if let Some((selected, others)) = roads {
        let roads = JunctionGeometry::new(unit(0.0), unit(selected), others.iter().map(|&d| unit(d)).collect());
        route.junctions = Junctions::for_route(&route, vec![(1, roads.unwrap())]).unwrap();
    }
    maneuvers(&route, |_| true).iter().map(|m| m.event).collect()
}

#[test]
fn a_fork_is_kept_to_the_side_of_the_route_road_from_the_other_road_not_the_way_it_bends() {
    // The route bends 10 degrees right, the other road 40 degrees right: the route takes the left road.
    assert_eq!(at_junction(-10.0, Some((-10.0, &[-40.0]))), [Event::KeepLeft]);
    // The route bends 30 degrees right, the other road 5 degrees left: the route takes the right road.
    assert_eq!(at_junction(-30.0, Some((-30.0, &[5.0]))), [Event::KeepRight]);
    // The route goes straight on while a road peels off to the right.
    assert_eq!(at_junction(0.0, Some((0.0, &[-35.0]))), [Event::KeepLeft]);
}

#[test]
fn the_middle_of_three_roads_and_a_lone_bend_get_no_keep_cue() {
    assert_eq!(at_junction(0.0, Some((0.0, &[35.0, -35.0]))), []);
    assert_eq!(at_junction(40.0, Some((40.0, &[]))), []);
}

#[test]
fn going_straight_through_a_slanted_crossroads_gets_no_keep_cue() {
    // The route's road bends 30 degrees left; the cross road leaves 100 degrees left and 80 right.
    assert_eq!(at_junction(30.0, Some((30.0, &[100.0, -80.0]))), []);
}

#[test]
fn turns_and_u_turns_go_the_way_of_the_route_road_not_its_gps_chord() {
    // The GPS chord bends 40 degrees right, but the road the route takes leaves at 90.
    assert_eq!(at_junction(-40.0, Some((-90.0, &[0.0]))), [Event::TurnRight]);
    assert_eq!(at_junction(-40.0, Some((170.0, &[0.0, -90.0]))), [Event::UTurn]);
}

#[test]
fn a_junction_whose_roads_are_unknown_is_judged_by_the_route_bend() {
    assert_eq!(at_junction(30.0, None), [Event::KeepLeft]);
    assert_eq!(at_junction(-90.0, None), [Event::TurnRight]);
}

#[test]
fn a_highway_exit_is_on_the_side_of_the_road_that_continues_the_highway() {
    // The exit bends 10 degrees left, the highway 30 degrees left: the exit leaves on the right.
    let mut route = build(&[fast(leg(0.0, 400.0)), turn(10.0, 200.0)]);
    let exit: Vec<Event> = maneuvers(&route, |_| true).iter().map(|m| m.event).collect();
    assert_eq!(exit, [Event::ExitLeft]);
    let roads = JunctionGeometry::new(unit(0.0), unit(10.0), vec![unit(30.0)]).unwrap();
    route.junctions = Junctions::for_route(&route, vec![(20, roads)]).unwrap();
    let exit: Vec<Event> = maneuvers(&route, |_| true).iter().map(|m| m.event).collect();
    assert_eq!(exit, [Event::ExitRight]);
}

#[test]
fn junction_roads_must_start_one_junction_group_each() {
    let route = logged_route(&[[0.0, 0.0], [0.0, 100.0], [0.0, 200.0]], &[1]);
    let roads = || JunctionGeometry::new([0.0, 1.0], [0.0, 1.0], vec![[1.0, 0.0]]).unwrap();
    assert!(Junctions::for_route(&route, vec![(1, roads())]).is_some());
    assert_eq!(Junctions::for_route(&route, vec![(2, roads())]), None);
    assert_eq!(Junctions::for_route(&route, vec![(1, roads()), (1, roads())]), None);
    assert_eq!(JunctionGeometry::new([0.0, 0.0], [0.0, 1.0], vec![]), None);
    assert_eq!(JunctionGeometry::new([0.0, 1.0], [0.0, 1.0], vec![[f32::NAN, 1.0]]), None);
}

#[test]
fn fast_car_skips_the_stages_that_would_follow_the_next_cue_within_12_s() {
    let route = build(&[leg(0.0, 1_400.0), turn(-90.0, 200.0)]);
    let said = drive(&route, &book(&[]), at(30.0));
    assert_eq!(phrases(&said, Event::TurnRight), [vec![104, 301], vec![101, 301]]);
    let fast_road = build(&[fast(leg(0.0, 1_600.0)), fast(turn(-90.0, 200.0))]);
    let turns: Vec<Option<u32>> = drive(&fast_road, &book(&[]), at(25.0))
        .iter()
        .filter(|(_, s)| s.event == Event::TurnRight)
        .map(|(_, s)| s.at_m)
        .collect();
    assert_eq!(turns, [Some(1_100), Some(550), None]);
}

#[test]
fn turn_on_a_fast_road_gets_the_fast_stages() {
    let route = build(&[fast(leg(0.0, 1_600.0)), fast(turn(-90.0, 200.0))]);
    let said = drive(&route, &book(&[]), CITY);
    let turns: Vec<Option<u32>> =
        said.iter().filter(|(_, s)| s.event == Event::TurnRight).map(|(_, s)| s.at_m).collect();
    assert_eq!(turns, [Some(1_100), Some(550), Some(330), None]);
    assert_eq!(phrases(&said, Event::TurnRight)[0], [109, 301]);
}

#[test]
fn voice_without_soon_says_the_bare_maneuver_at_the_turn() {
    let route = build(&[leg(0.0, 1_400.0), turn(-90.0, 200.0)]);
    let said = drive(&route, &book(&[phrase::SOON]), CITY);
    assert_eq!(phrases(&said, Event::TurnRight), [vec![104, 301], vec![102, 301], vec![301]]);
}

#[test]
fn late_stage_names_a_shorter_distance_or_soon() {
    // The route appears 450 m before the turn: the 550 m stage is spoken at once, as "400m 앞".
    let route = build(&[leg(0.0, 450.0), turn(90.0, 300.0)]);
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::TurnLeft)[0], [103, 300]);
}

#[test]
fn turn_cue_that_no_longer_fits_gives_up_its_effect_before_its_words() {
    let mut voice = book(&[phrase::START]);
    voice.insert(effect::LAST_STAGE, 2000);
    let fx_turn = vec![effect::LAST_STAGE, phrase::SOON, phrase::TURN_LEFT];
    let far = drive(&build(&[leg(0.0, 200.0), turn(90.0, 200.0)]), &voice, CITY);
    assert_eq!(phrases(&far, Event::TurnLeft).last(), Some(&fx_turn));
    // The route shows up 40 m before the turn: the 3.6 s cue would end past it, the 1.6 s words do not.
    let near = drive(&build(&[leg(0.0, 40.0), turn(90.0, 200.0)]), &voice, CITY);
    assert_eq!(phrases(&near, Event::TurnLeft), [vec![phrase::SOON, phrase::TURN_LEFT]]);
}

#[test]
fn stage_that_would_repeat_the_next_stage_distance_is_skipped() {
    // The route appears 380 m before the turn: the 550 m stage could only say "300m 앞", which the 330 m
    // stage says moments later.
    let route = build(&[leg(0.0, 380.0), turn(90.0, 300.0)]);
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::TurnLeft), [vec![102, 300], vec![101, 300]]);
}

#[test]
fn close_second_turn_ends_every_cue_of_the_first_with_and_then() {
    let route = build(&[leg(0.0, 600.0), turn(90.0, 60.0), turn(0.0, 400.0)]);
    let said = drive(&route, &book(&[]), CITY);
    let chained = [vec![104, 300, 100, 301], vec![102, 300, 100, 301], vec![101, 300, 100, 301]];
    assert_eq!(phrases(&said, Event::TurnLeft), chained);
    let second = route.points[33];
    let thens: Vec<_> = said.iter().filter(|(_, s)| s.event == Event::TurnLeft).map(|(_, s)| s.then).collect();
    assert!(thens.iter().all(|t| t.is_some_and(|t| t.event == Event::TurnRight && t.node == second)), "{thens:?}");
}

/// The cues of the first of two left turns `gap` metres apart, the first on a fast road or not.
fn first_of_two_turns(gap: f32, on_fast: bool) -> Vec<Vec<u16>> {
    let road = |l| if on_fast { fast(l) } else { l };
    let route = build(&[road(leg(0.0, 1_400.0)), road(turn(90.0, gap)), road(turn(180.0, 400.0))]);
    let first = route.points[70];
    let said = drive(&route, &book(&[]), CITY);
    let at_first = |s: &Say| s.event == Event::TurnLeft && s.node == Some(first);
    said.into_iter().filter(|(_, s)| at_first(s)).map(|(_, s)| s.utterance.ids().to_vec()).collect()
}

#[test]
fn a_maneuver_is_named_with_the_one_before_it_below_kakaonavis_distances() {
    let chained = |p: &Vec<u16>| p.ends_with(&[300, 100, 300]);
    for (gap, on_fast, expected) in
        [(240.0, false, true), (260.0, false, false), (440.0, true, true), (460.0, true, false)]
    {
        let first = first_of_two_turns(gap, on_fast);
        assert!(
            !first.is_empty() && first.iter().all(|p| chained(p) == expected),
            "{gap} m, fast {on_fast}: {first:?}"
        );
    }
}

#[test]
fn close_second_turn_gets_its_own_cue_once_the_car_is_past_the_first() {
    // From GTA 6 runs: "이어서" followed the first turn's own cue, and past that turn the second was never
    // announced again.
    let route = build(&[leg(0.0, 150.0), turn(90.0, 60.0), turn(0.0, 400.0)]);
    let said = drive(&route, &book(&[]), CITY);
    let e = events(&said);
    assert!(said.iter().any(|(a, s)| s.event == Event::TurnLeft && s.at_m.is_none() && *a < 150.0), "{e:?}");
    let own = said.iter().find(|(a, s)| *a > 150.0 && s.event == Event::TurnRight && s.at_m.is_none());
    assert!(own.is_some_and(|(a, _)| *a < 210.0), "{e:?}");
}

#[test]
fn close_second_turn_in_a_voice_without_and_then_gets_its_own_cue_past_the_first() {
    let route = build(&[leg(0.0, 600.0), turn(90.0, 60.0), turn(0.0, 400.0)]);
    let said = drive(&route, &book(&[phrase::AND_THEN]), CITY);
    assert_eq!(phrases(&said, Event::TurnLeft), [vec![104, 300], vec![102, 300], vec![101, 300]]);
    assert!(said.iter().all(|(_, s)| s.then.is_none()));
    let own = said.iter().find(|(_, s)| s.event == Event::TurnRight).map(|(a, _)| *a);
    assert!(own.is_some_and(|a| a > 600.0 && a < 660.0), "{:?}", events(&said));
}

#[test]
fn far_next_instruction_gets_a_straight_on_cue_after_the_turn() {
    let route = build(&[leg(0.0, 400.0), turn(90.0, 1_000.0)]);
    let after_turn = |b: &Phrasebook| {
        drive(&route, b, CITY)
            .into_iter()
            .filter(|(a, s)| s.event == Event::ContinueStraight && *a > 400.0)
            .map(|(_, s)| s.utterance.ids().to_vec())
            .collect::<Vec<_>>()
    };
    assert_eq!(after_turn(&book(&[])), [vec![313]]);
    assert_eq!(after_turn(&book(&[313])), [vec![338]]);
    assert_eq!(after_turn(&book(&[313, 338])), [vec![2106]]);
}

#[test]
fn near_next_instruction_gets_no_straight_on_cue() {
    let route = build(&[leg(0.0, 400.0), turn(90.0, 300.0), turn(0.0, 300.0)]);
    let said = drive(&route, &book(&[]), CITY);
    assert!(!said.iter().any(|(a, s)| s.event == Event::ContinueStraight && *a > 400.0), "{:?}", events(&said));
}

#[test]
fn highway_entry_and_exit_are_announced() {
    let route = build(&[leg(0.0, 400.0), fast(leg(0.0, 800.0)), turn(-40.0, 300.0)]);
    let said = drive(&route, &book(&[]), at(25.0));
    assert!(said_before(&said, Event::HighwayEnter, 400.0), "{:?}", events(&said));
    assert!(said.iter().any(|(a, s)| s.event == Event::ExitRight && *a > 400.0 && *a < 1_200.0), "{:?}", events(&said));
    assert!(phrases(&said, Event::ExitRight).iter().all(|p| p.ends_with(&[phrase::RIGHT_SIDE, phrase::HIGHWAY_EXIT])));
    assert!(!said.iter().any(|(_, s)| s.event == Event::KeepRight), "{:?}", events(&said));
}

#[test]
fn tunnel_is_announced_before_it_starts_unless_the_voice_has_no_tunnel_phrase() {
    let route = build(&[leg(0.0, 500.0), tunnel(Leg { z: -20.0, ..leg(0.0, 300.0) }), leg(0.0, 300.0)]);
    let said = drive(&route, &book(&[]), CITY);
    assert!(said_before(&said, Event::Tunnel, 500.0), "{:?}", events(&said));
    assert_eq!(phrases(&said, Event::Tunnel)[0], [102, 340]);
    assert!(!drive(&route, &book(SPARSE_MISSING), CITY).iter().any(|(_, s)| s.event == Event::Tunnel));
}

#[test]
fn short_tunnel_flag_run_is_ignored() {
    let route = build(&[leg(0.0, 500.0), tunnel(leg(0.0, 20.0)), leg(0.0, 300.0)]);
    assert!(!drive(&route, &book(&[]), CITY).iter().any(|(_, s)| s.event == Event::Tunnel));
}

fn fork(index: usize, structure: Structure, fork: Fork) -> Vec<GivenManeuver> {
    vec![GivenManeuver { index, maneuver: Maneuver::Fork(structure, fork) }]
}

#[test]
fn a_fork_into_a_tunnel_is_its_maneuver_named_with_its_side() {
    let mut route = build(&[leg(0.0, 1_400.0), turn(15.0, 300.0)]);
    route.given = fork(70, Structure::Tunnel, Fork::Into(Side::Left));
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::Tunnel), [vec![104, 342], vec![102, 342], vec![101, 342]]);
}

#[test]
fn a_fork_beside_an_overpass_replaces_the_keep_at_its_junction() {
    let mut route = build(&[leg(0.0, 1_400.0), turn(-35.0, 300.0)]);
    assert_eq!(phrases(&drive(&route, &book(&[]), CITY), Event::KeepRight).len(), 3);
    route.given = fork(70, Structure::Overpass, Fork::Beside(Side::Right));
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::Overpass), [vec![104, 349], vec![102, 349], vec![101, 349]]);
    assert!(phrases(&said, Event::KeepRight).is_empty(), "{:?}", events(&said));
}

#[test]
fn a_voice_without_the_side_of_a_fork_says_the_road_beside_the_overpass_or_underpass() {
    for (structure, event, beside) in
        [(Structure::Overpass, Event::Overpass, 309), (Structure::Underpass, Event::Underpass, 311)]
    {
        let mut route = build(&[leg(0.0, 1_400.0), turn(-35.0, 300.0)]);
        route.given = fork(70, structure, Fork::Beside(Side::Right));
        let said = drive(&route, &book(&[349, 353]), CITY);
        assert_eq!(phrases(&said, event), [vec![104, beside], vec![102, beside], vec![101, beside]]);
    }
}

#[test]
fn a_fork_the_voice_cannot_say_leaves_the_keep_at_its_junction() {
    let mut route = build(&[leg(0.0, 1_400.0), turn(-35.0, 300.0)]);
    route.given = fork(70, Structure::Overpass, Fork::Beside(Side::Right));
    let said = drive(&route, &book(&[349, 309]), CITY);
    assert_eq!(phrases(&said, Event::KeepRight), [vec![104, 304], vec![102, 304], vec![101, 304]]);
    assert!(phrases(&said, Event::Overpass).is_empty(), "{:?}", events(&said));
}

#[test]
fn a_maneuver_the_map_names_at_a_junction_is_said_in_its_words_at_every_stage() {
    let hour = |h| Clock::new(h).unwrap();
    for (maneuver, event, words) in [
        (Maneuver::Rotary(hour(3)), Event::Rotary, vec![204, 323]),
        (Maneuver::Roundabout(hour(4)), Event::Roundabout, vec![205, 324]),
        (Maneuver::Direction(hour(2)), Event::Direction, vec![322]),
        (Maneuver::HighwayChange(Side::Right), Event::HighwayChangeRight, vec![203, 304]),
        (Maneuver::Straight(Side::Right), Event::StraightRight, vec![334]),
        (Maneuver::JoinAfterBranch, Event::JoinAfterBranch, vec![337]),
    ] {
        let mut route = build(&[leg(0.0, 1_400.0), turn(-60.0, 300.0)]);
        route.given = vec![GivenManeuver { index: 70, maneuver }];
        let said = drive(&route, &book(&[]), CITY);
        let staged: Vec<Vec<u16>> = [104, 102, 101].iter().map(|&d| [vec![d], words.clone()].concat()).collect();
        assert_eq!(phrases(&said, event), staged, "{event:?}: {:?}", events(&said));
        assert!(phrases(&said, Event::TurnRight).is_empty(), "{event:?}: {:?}", events(&said));
    }
}

#[test]
fn an_unprotected_left_is_said_only_where_the_map_names_it_and_the_voice_has_it() {
    let mut route = build(&[leg(0.0, 1_400.0), turn(90.0, 300.0)]);
    let plain = drive(&route, &book(&[]), CITY);
    assert!(phrases(&plain, Event::UnprotectedLeft).is_empty());
    route.given = vec![GivenManeuver { index: 70, maneuver: Maneuver::UnprotectedLeft }];
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::UnprotectedLeft), [vec![104, 339], vec![102, 339], vec![101, 339]]);
    let without = drive(&route, &book(&[phrase::UNPROTECTED_LEFT]), CITY);
    assert!(phrases(&without, Event::UnprotectedLeft).is_empty());
    assert_eq!(phrases(&without, Event::TurnLeft).len(), 3, "{:?}", events(&without));
}

#[test]
fn a_voice_with_the_call_for_attention_opens_only_the_far_stage_with_it() {
    let mut voice = book(&[]);
    voice.insert(phrase::ATTENTION, PHRASE_MS);
    let fast_turn = build(&[fast(leg(0.0, 1_600.0)), fast(turn(-90.0, 200.0))]);
    let said = drive(&fast_turn, &voice, CITY);
    assert_eq!(phrases(&said, Event::TurnRight), [vec![800, 109, 301], vec![104, 301], vec![102, 301], vec![101, 301]]);
    // This Liberty City scale has no far stage in the city.
    let city_turn = build(&[leg(0.0, 1_400.0), turn(90.0, 300.0)]);
    let said = drive(&city_turn, &voice, CITY);
    assert_eq!(phrases(&said, Event::TurnLeft), [vec![104, 300], vec![102, 300], vec![101, 300]]);
}

#[test]
fn a_voice_that_says_the_gps_is_connected_says_it_once_when_the_car_is_first_read() {
    let route = build(&[leg(0.0, 600.0)]);
    assert!(phrases(&drive(&route, &book(&[]), CITY), Event::GpsConnected).is_empty());
    let mut voice = book(&[]);
    voice.insert(phrase::GPS_CONNECTED, PHRASE_MS);
    let said = drive(&route, &voice, CITY);
    assert_eq!(phrases(&said, Event::GpsConnected), [vec![phrase::GPS_CONNECTED]]);
    assert!(said.iter().position(|(_, s)| s.event == Event::GpsConnected) < Some(2), "{:?}", events(&said));
}

#[test]
fn a_marked_stretch_is_warned_of_once_where_it_begins() {
    for (zone, event, id) in [
        (Zone::Narrows, Event::RoadNarrows, phrase::ROAD_NARROWS),
        (Zone::ClimbingLane, Event::ClimbingLane, phrase::CLIMBING_LANE),
    ] {
        let mut route = build(&[leg(0.0, 1_400.0)]);
        assert!(phrases(&drive(&route, &book(&[]), CITY), event).is_empty());
        route.zones = vec![GivenZone { index: 35, zone }];
        let said = drive(&route, &book(&[]), CITY);
        let warned: Vec<&(f32, Say)> = said.iter().filter(|(_, s)| s.event == event).collect();
        assert_eq!(warned.len(), 1, "{event:?}: {:?}", events(&said));
        assert_eq!(warned[0].1.utterance.ids(), [id]);
        // Said as the at-maneuver cue is, 9 s ahead at the car's speed.
        let before = 700.0 - warned[0].0;
        assert!((before - 9.0 * CITY.speed).abs() < 5.0, "{event:?} warned {before:.0} m before");
        assert!(phrases(&drive(&route, &book(&[id]), CITY), event).is_empty());
    }
}

#[test]
fn a_road_that_floods_is_warned_of_only_in_rain() {
    let mut route = build(&[leg(0.0, 1_400.0)]);
    route.zones = vec![GivenZone { index: 35, zone: Zone::FloodsInRain }];
    assert!(phrases(&drive(&route, &book(&[]), CITY), Event::FloodProne).is_empty());
    let rain = Drive { weather_after: Some((Weather::Rain, 0.0)), ..CITY };
    assert_eq!(phrases(&drive(&route, &book(&[]), rain), Event::FloodProne), [vec![phrase::FLOODING]]);
}

#[test]
fn another_routes_branch_is_warned_of_once_at_the_first_stage() {
    let mut route = build(&[leg(0.0, 2_000.0)]);
    assert!(phrases(&drive(&route, &book(&[]), CITY), Event::AlternativeRoute).is_empty());
    route.alternatives = vec![75];
    let said = drive(&route, &book(&[]), CITY);
    let warned: Vec<&(f32, Say)> = said.iter().filter(|(_, s)| s.event == Event::AlternativeRoute).collect();
    assert_eq!(warned.len(), 1, "{:?}", events(&said));
    // The first city stage of this Liberty City scale is 550 m, "500m 앞".
    assert_eq!(warned[0].1.utterance.ids(), [104, phrase::ALTERNATIVE_ROUTE]);
    assert!((1_500.0 - warned[0].0 - 550.0).abs() < 5.0, "warned {:.0} m before", 1_500.0 - warned[0].0);
}

#[test]
fn the_maneuvers_listed_for_a_voice_keep_the_turn_at_a_fork_it_cannot_say() {
    let mut route = build(&[leg(0.0, 1_400.0), turn(-35.0, 300.0)]);
    route.given = fork(70, Structure::Overpass, Fork::Beside(Side::Right));
    let events: Vec<Event> = maneuvers(&route, |id| id != 349 && id != 309).iter().map(|m| m.event).collect();
    assert_eq!(events, [Event::KeepRight]);
}

#[test]
fn the_tunnel_a_fork_leads_into_gets_no_cue_of_its_own() {
    let underground = tunnel(Leg { z: -20.0, ..leg(-15.0, 300.0) });
    let mut route = build(&[leg(0.0, 1_400.0), turn(-15.0, 100.0), underground, leg(-15.0, 300.0)]);
    route.given = fork(70, Structure::Tunnel, Fork::Into(Side::Right));
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::Tunnel), [vec![104, 344], vec![102, 344], vec![101, 344]]);
}

fn grade_separated(route_z: f32, other_z: f32) -> Route {
    let ramp = |z| Leg { z, ..leg(0.0, 100.0) };
    let mut route = build(&[leg(0.0, 400.0), ramp(route_z * 0.5), ramp(route_z), ramp(route_z * 0.5), leg(0.0, 400.0)]);
    // At the top (or bottom) of the ramp, 500 to 600 m along.
    let seg = route.points.iter().position(|p| p[1] >= 550.0).unwrap();
    route.crossings.push(Crossing { seg, t: 0.5, z: other_z });
    route
}

#[test]
fn overpass_and_underpass_follow_which_road_is_on_top() {
    let over = drive(&grade_separated(8.0, 0.0), &book(&[]), CITY);
    assert!(
        said_before(&over, Event::Overpass, 650.0) && !said_before(&over, Event::Underpass, 2_000.0),
        "{:?}",
        events(&over)
    );
    assert!(phrases(&over, Event::Overpass).iter().all(|p| p.ends_with(&[phrase::ENTER_OVERPASS])));
    let under = drive(&grade_separated(-8.0, 0.0), &book(&[]), CITY);
    assert!(
        said_before(&under, Event::Underpass, 650.0) && !said_before(&under, Event::Overpass, 2_000.0),
        "{:?}",
        events(&under)
    );
    let level = drive(&grade_separated(0.0, 0.0), &book(&[]), CITY);
    assert!(level.iter().all(|(_, s)| !matches!(s.event, Event::Overpass | Event::Underpass)), "{:?}", events(&level));
}

#[test]
fn a_greeting_waits_for_the_stage_of_an_overpass_it_would_run_into() {
    // The overpass's 330 m stage comes due some 105 m on. A 20 s greeting started at once plays until the car is
    // 240 m on, under the 231 m below which that stage would name too little, and an overpass cue cannot cut it.
    let route = grade_separated(8.0, 0.0);
    let mut voice = book(&[]);
    voice.insert(phrase::START, 20_000);
    let said = drive(&route, &voice, CITY);
    let over: Vec<Option<u32>> = said.iter().filter(|(_, s)| s.event == Event::Overpass).map(|(_, s)| s.at_m).collect();
    assert_eq!(over, [Some(330), None], "{:?}", events(&said));
    assert!(events(&said).contains(&(Event::Start, None)), "{:?}", events(&said));
}

/// 500 m on the level, then `rise` metres up (down when negative) over 200 m, then level again.
fn hill(rise: f32) -> Route {
    let mut legs = vec![leg(0.0, 500.0)];
    legs.extend((1..=10).map(|i| Leg { z: rise * i as f32 / 10.0, ..leg(0.0, 20.0) }));
    legs.push(Leg { z: rise, ..leg(0.0, 500.0) });
    build(&legs)
}

#[test]
fn a_grade_of_10_percent_or_more_is_warned_once_before_it_up_or_down() {
    for rise in [24.0, -24.0] {
        let said = drive(&hill(rise), &book(&[]), CITY);
        let grades: Vec<&(f32, Say)> = said.iter().filter(|(_, s)| s.event == Event::SteepGrade).collect();
        assert_eq!(grades.len(), 1, "{:?}", events(&said));
        let (along, say) = grades[0];
        assert_eq!(say.utterance.ids(), [102, phrase::STEEP_GRADE]);
        assert!((500.0 - along - 330.0).abs() < 5.0, "warned {:.0} m before the grade", 500.0 - along);
    }
}

#[test]
fn a_gentler_grade_or_a_voice_without_the_phrase_gets_no_grade_cue() {
    let grades = |route: &Route, book: &Phrasebook| {
        drive(route, book, CITY).iter().filter(|(_, s)| s.event == Event::SteepGrade).count()
    };
    assert_eq!(grades(&hill(16.0), &book(&[])), 0);
    assert_eq!(grades(&hill(24.0), &book(&[phrase::STEEP_GRADE])), 0);
}

#[test]
fn a_warning_held_up_past_its_distance_by_another_is_still_said() {
    // A red-light camera at the top of a grade: the first warning holds the speaker until the other's "300m 앞"
    // no longer fits.
    let mut route = shifted(hill(-24.0), -60.0, -440.0);
    let seg = route.points.iter().position(|p| p[1] >= 60.0).unwrap();
    route.signals.push(Landmark { seg, at: route.points[seg] });
    let said = drive(&route, &book_ms(3_000, &[]), at(18.0));
    for event in [Event::RedLightCamera, Event::SteepGrade] {
        assert!(said.iter().any(|(_, s)| s.event == event), "{event:?} missing from {:?}", events(&said));
    }
}

#[test]
fn sharp_bend_without_junction_is_a_sharp_curve() {
    let route = build(&[leg(0.0, 500.0), leg(90.0, 400.0)]);
    let said = drive(&route, &book(&[]), CITY);
    assert!(said_before(&said, Event::SharpCurve, 500.0), "{:?}", events(&said));
    assert_eq!(phrases(&said, Event::SharpCurve), [vec![phrase::SHARP_CURVE]]);
    assert!(!said.iter().any(|(_, s)| s.event == Event::TurnLeft), "{:?}", events(&said));
}

#[test]
fn gentle_bend_is_no_sharp_curve() {
    let route = build(&[leg(0.0, 500.0), leg(20.0, 400.0)]);
    assert!(!drive(&route, &book(&[]), CITY).iter().any(|(_, s)| s.event == Event::SharpCurve));
}

#[test]
fn fog_or_rain_setting_in_is_announced_once() {
    let route = build(&[leg(0.0, 1_500.0)]);
    for (weather, event, phrase) in
        [(Weather::Fog, Event::Fog, phrase::FOG), (Weather::Rain, Event::Rain, phrase::SLIPPERY_ROAD)]
    {
        let said = drive(&route, &book(&[]), Drive { weather_after: Some((weather, 300.0)), ..at(12.0) });
        let warned: Vec<f32> = said.iter().filter(|(_, s)| s.event == event).map(|(a, _)| *a).collect();
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(warned[0] >= 300.0);
        assert_eq!(phrases(&said, event), [vec![phrase]]);
    }
}

/// When (s after the start) the guide warned of the weather while a car without a route drove through
/// `weather(s)` for `seconds`.
fn weather_warnings(seconds: u32, weather: impl Fn(u32) -> Weather) -> Vec<(u32, Event)> {
    let mut guide = Guide::new(book(&[]), limits());
    (0..seconds * 1_000)
        .step_by(TICK_MS as usize)
        .filter_map(|t| {
            let snap = Snapshot {
                time_ms: 1_000 + t,
                driving: true,
                pos: [0.0; 3],
                heading_deg: 0.0,
                speed: 10.0,
                route: RouteState::None,
                weather: weather(t / 1_000),
                limit: SpeedLimit::City,
            };
            guide.step(&snap).say.filter(|s| matches!(s.event, Event::Fog | Event::Rain)).map(|s| (t / 1_000, s.event))
        })
        .collect()
}

#[test]
fn each_weather_is_warned_of_again_only_10_minutes_after_its_last_warning() {
    let said = weather_warnings(700, |s| match s {
        10..20 | 40..50 | 650.. => Weather::Rain,
        60..70 => Weather::Fog,
        _ => Weather::Clear,
    });
    assert_eq!(said, [(10, Event::Rain), (60, Event::Fog), (650, Event::Rain)]);
}

/// When (ms after the start) the guide warned of speeding while a car without a route drove for 10 s at
/// `speed(ms)` with its nearest road node on `street`, with limits of 80 km/h in the city and 110 km/h on
/// highways.
fn speeding_warnings(street: &str, book: &Phrasebook, speed: impl Fn(u32) -> f32) -> Vec<u32> {
    let mut guide = Guide::new(book.clone(), limits());
    (0..10_000)
        .step_by(TICK_MS as usize)
        .filter_map(|t| {
            let snap = Snapshot {
                time_ms: 1_000 + t,
                driving: true,
                pos: [0.0; 3],
                heading_deg: 0.0,
                speed: speed(t),
                route: RouteState::None,
                weather: Weather::Clear,
                limit: SpeedLimit::setting(is_highway(street)),
            };
            guide.step(&snap).say.filter(|s| s.event == Event::Speeding).map(|s| {
                assert_eq!(s.utterance.ids(), [phrase::CHECK_SPEED_LIMIT]);
                t
            })
        })
        .collect()
}

#[test]
fn speeding_is_warned_above_the_limit_of_the_street() {
    let warned = |street: &str, kmh: f32| !speeding_warnings(street, &book(&[]), |_| kmh / 3.6).is_empty();
    assert!(warned("Bismarck Ave", 81.0) && !warned("Bismarck Ave", 79.0));
    assert!(warned("", 81.0) && !warned("", 79.0));
    assert!(warned("Broker - Dukes Expressway", 111.0) && !warned("Broker - Dukes Expressway", 109.0));
    assert!(warned("Union Drive East", 111.0) && !warned("Union Drive West", 109.0));
    assert!(warned("Bridge Lane North", 81.0) && warned("Bridge Lane South", 81.0));
}

/// Whether the guide warned of speeding while a car drove at `kmh` along a straight 1.5 km route whose points
/// are on a highway, a city street or an unnamed one (None), with the road node nearest the car on a highway or
/// not.
fn speeding_on_route(route_highway: Option<bool>, nearest_highway: bool, kmh: f32) -> bool {
    speeding_on_limits(route_highway.map(SpeedLimit::setting), SpeedLimit::setting(nearest_highway), kmh)
}

/// Whether the guide warned of speeding while a car drove at `kmh` along a straight 1.5 km route whose points
/// have the limit `route` (None: unknown), with the road node nearest the car limited to `nearest`.
fn speeding_on_limits(route: Option<SpeedLimit>, nearest: SpeedLimit, kmh: f32) -> bool {
    let road = RoadPoint { limit: route, ..RoadPoint::default() };
    let route = build(&[Leg { road, ..leg(0.0, 1_500.0) }]);
    let said = drive(&route, &book(&[]), Drive { limit: nearest, ..at(kmh / 3.6) });
    said.iter().any(|(_, s)| s.event == Event::Speeding)
}

#[test]
fn a_posted_limit_replaces_the_city_and_highway_settings() {
    let mph = |m: f32| SpeedLimit::Posted(m * 0.44704);
    // 40 mph is 64 km/h: 70 km/h on it speeds though the city setting is 80 km/h.
    assert!(speeding_on_limits(Some(mph(40.0)), SpeedLimit::City, 70.0));
    assert!(!speeding_on_limits(Some(mph(40.0)), SpeedLimit::City, 60.0));
    // 70 mph is 113 km/h: 112 km/h is legal though the highway setting is 110 km/h.
    assert!(!speeding_on_limits(Some(mph(70.0)), SpeedLimit::Highway, 112.0));
    // Off the route, or on route points of unknown limit, the nearest node's posted limit counts.
    assert!(speeding_on_limits(None, mph(40.0), 70.0));
    assert!(!speeding_on_limits(None, mph(70.0), 112.0));
}

#[test]
fn speeding_on_a_route_is_told_by_the_route_points_street_not_the_nearest_node() {
    assert!(!speeding_on_route(Some(true), false, 105.0));
    assert!(speeding_on_route(Some(false), true, 90.0));
    assert!(speeding_on_route(Some(true), true, 115.0));
}

#[test]
fn unnamed_route_points_take_the_nearest_named_streets_limit() {
    assert!(!speeding_on_route(None, true, 105.0));
    assert!(speeding_on_route(None, false, 90.0));
}

/// The times the guide said "안전운전을 시작합니다" over ticks of whether the player drives, the speed in m/s and
/// whether the game has a route.
fn safe_starts(ticks: &[(bool, f32, bool)]) -> Vec<u32> {
    let route = build(&[leg(0.0, 1_500.0)]);
    let mut guide = Guide::new(book(&[]), limits());
    ticks
        .iter()
        .enumerate()
        .filter_map(|(i, &(driving, speed, routed))| {
            let t = i as u32 * TICK_MS;
            let snap = Snapshot {
                time_ms: 1_000 + t,
                driving,
                pos: [0.0; 3],
                heading_deg: 0.0,
                speed,
                route: if routed { RouteState::Ready(route.clone()) } else { RouteState::None },
                weather: Weather::Clear,
                limit: SpeedLimit::City,
            };
            guide.step(&snap).say.filter(|s| s.event == Event::SafeStart).map(|s| {
                assert_eq!(s.utterance.ids(), [phrase::SAFE_DRIVING]);
                t
            })
        })
        .collect()
}

#[test]
fn moving_off_without_a_destination_starts_safe_driving_once_per_ride() {
    let ride = |n: usize, speed: f32| std::iter::repeat_n((true, speed, false), n);
    let out = std::iter::repeat_n((false, 0.0, false), 5);
    let ticks: Vec<_> = ride(20, 0.0).chain(ride(30, 10.0)).chain(ride(5, 0.0)).chain(ride(30, 10.0)).collect();
    assert_eq!(safe_starts(&ticks), [2_000], "standing in the car says nothing; moving off says it once");
    let two_rides: Vec<_> = ride(20, 10.0).chain(out).chain(ride(20, 10.0)).collect();
    assert_eq!(safe_starts(&two_rides), [0, 2_500], "getting in again starts a new ride");
    let routed: Vec<_> = std::iter::repeat_n((true, 10.0, true), 40).collect();
    assert!(safe_starts(&routed).is_empty(), "a route gets the route start instead");
}

#[test]
fn speeding_is_warned_once_held_for_5_s() {
    let held = speeding_warnings("Bismarck Ave", &book(&[]), |_| 25.0);
    assert_eq!(held, [5_000]);
    let brief = speeding_warnings("Bismarck Ave", &book(&[]), |t| if t < 4_900 { 25.0 } else { 20.0 });
    assert!(brief.is_empty(), "{brief:?}");
}

#[test]
fn voice_without_the_speed_limit_phrase_does_not_warn() {
    assert!(speeding_warnings("Bismarck Ave", &book(&[phrase::CHECK_SPEED_LIMIT]), |_| 25.0).is_empty());
}

#[test]
fn highway_streets_are_told_by_whole_words_of_their_names_unless_they_end_in_a_street_type() {
    for name in ["Broker - Dukes Expressway", "Plumbers SKYWAY", "East Borough Bridge", "Booth Tunnel"] {
        assert!(highway_by_name(name), "{name}");
    }
    for name in ["", "Bismarck Ave", "Bridgeview Ave", "Tunnel_Rd", "Expressways", "Union Drive East"] {
        assert!(!highway_by_name(name), "{name}");
    }
    for name in ["Bridge Lane North", "Bridge Lane South", "Tunnel Street", "Parkway Road", "Bridge Way West"] {
        assert!(!highway_by_name(name), "{name}");
    }
}

#[test]
fn freeways_get_the_highway_limit_even_without_a_highway_word() {
    for name in ["Union Drive East", "Union Drive West", "Algonquin - Dukes Expressway", "Booth Tunnel"] {
        assert!(is_highway(name), "{name}");
    }
    for name in ["Union Drive", "Bridge Lane North", "Bridge Lane South", "Bismarck Ave", ""] {
        assert!(!is_highway(name), "{name}");
    }
}

#[test]
fn camera_cells_follow_crime_and_consequence() {
    // The predicate's outputs listed in the Crime and Consequence extraction report.
    for p in [[0.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [120.0, 0.0, 0.0]] {
        assert!(has_camera(p), "{p:?}");
    }
    for p in [[-120.0, -120.0, 0.0], [240.0, 360.0, 0.0]] {
        assert!(!has_camera(p), "{p:?}");
    }
}

fn shifted(mut route: Route, dx: f32, dy: f32) -> Route {
    route.points.iter_mut().for_each(|p| *p = [p[0] + dx, p[1] + dy, p[2]]);
    route.dest = *route.points.last().unwrap();
    route
}

/// A 1200 m drive north along x = -60 from y = -700, with traffic lights at `signal_y` (the point there): at
/// -60,60 in camera cell (-1, 0), or at -60,-60 in cell (-1, -1), which has none.
fn signalled_route(signal_y: f32) -> Route {
    let mut route = shifted(build(&[leg(0.0, 1_200.0)]), -60.0, -700.0);
    let seg = route.points.iter().position(|p| p[1] >= signal_y).unwrap();
    route.signals.push(Landmark { seg, at: route.points[seg] });
    route
}

#[test]
fn signal_in_a_camera_cell_is_warned_once_with_its_distance() {
    let said = drive(&signalled_route(60.0), &book(&[]), CITY);
    let warnings: Vec<&(f32, Say)> = said.iter().filter(|(_, s)| s.event == Event::RedLightCamera).collect();
    assert_eq!(warnings.len(), 1, "{:?}", events(&said));
    let (along, say) = warnings[0];
    assert_eq!(say.utterance.ids(), [102, phrase::RED_LIGHT_CAMERA]);
    assert!((760.0 - along - 330.0).abs() < 5.0, "warned {:.0} m before the lights", 760.0 - along);
}

#[test]
fn a_red_light_camera_chimes_once_as_the_car_reaches_it() {
    let mut voice = book(&[]);
    voice.insert(effect::ALARM, 760);
    let said = drive(&signalled_route(60.0), &voice, CITY);
    let chimes: Vec<&(f32, Say)> = said.iter().filter(|(_, s)| s.event == Event::Alarm).collect();
    assert_eq!(chimes.len(), 1, "{:?}", events(&said));
    let (along, say) = chimes[0];
    assert_eq!(say.utterance.ids(), [effect::ALARM]);
    assert!((760.0..860.0).contains(along), "chimed {:.0} m past the lights", along - 760.0);
    // Without the chime, nothing is said there.
    assert!(!drive(&signalled_route(60.0), &book(&[]), CITY).iter().any(|(_, s)| s.event == Event::Alarm));
}

#[test]
fn signal_outside_camera_cells_or_voice_without_the_phrase_gets_no_camera_warning() {
    let warned = |route: &Route, book: &Phrasebook| {
        drive(route, book, CITY).iter().any(|(_, s)| s.event == Event::RedLightCamera)
    };
    assert!(!warned(&signalled_route(-60.0), &book(&[])));
    assert!(!warned(&signalled_route(60.0), &book(&[phrase::RED_LIGHT_CAMERA])));
}

#[test]
fn standing_car_gets_no_camera_warning() {
    let route = signalled_route(60.0);
    let mut guide = Guide::new(book(&[]), limits());
    let warned = (0..100).any(|i| {
        let snap = Snapshot {
            time_ms: 1_000 + i * TICK_MS,
            driving: true,
            pos: [-60.0, -250.0, 0.0],
            heading_deg: 0.0,
            speed: 0.0,
            route: RouteState::Ready(route.clone()),
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        guide.step(&snap).say.is_some_and(|s| s.event == Event::RedLightCamera)
    });
    assert!(!warned);
}

/// A 1400 m drive along x = 0, north from y = 0 or south from y = 1400, through a toll site centred 12 m off the
/// GPS line at y = 700 (the line between two GPS points cuts across the bend through the toll lanes).
fn toll_route(north: bool) -> Route {
    let mut route = match north {
        true => build(&[leg(0.0, 1_400.0)]),
        false => shifted(build(&[leg(180.0, 1_400.0)]), 0.0, 1_400.0),
    };
    let seg = route.points.iter().position(|p| (p[1] - 700.0).abs() < 1.0).unwrap();
    route.tolls.push(Toll { site: Landmark { seg, at: [-12.0, 700.0, 0.0] }, fare_won: None });
    route
}

#[test]
fn a_toll_with_a_fare_the_voice_can_say_gets_it_at_the_booth() {
    let mut route = toll_route(true);
    route.tolls[0].fare_won = Some(2_500);
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::Toll), [vec![102, phrase::TOLL], vec![401, 432, 425, 402]]);
    route.tolls[0].fare_won = Some(12_500);
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::Toll), [vec![102, phrase::TOLL], vec![401, 441, 432, 425, 402]]);
    route.tolls[0].fare_won = Some(2_505);
    assert_eq!(phrases(&drive(&route, &book(&[]), CITY), Event::Toll), [vec![102, phrase::TOLL]]);
}

#[test]
fn a_rail_crossing_of_two_tracks_is_warned_once_with_its_distance() {
    let mut route = build(&[leg(0.0, 1_400.0)]);
    route.rail_crossings =
        vec![Landmark { seg: 35, at: [0.0, 710.0, 0.0] }, Landmark { seg: 35, at: [0.0, 714.0, 0.0] }];
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::RailCrossing), [vec![102, phrase::RAIL_CROSSING]]);
    assert!(phrases(&drive(&route, &book(&[phrase::RAIL_CROSSING]), CITY), Event::RailCrossing).is_empty());
}

#[test]
fn the_last_rest_area_on_the_route_is_named_the_last() {
    let mut route = build(&[leg(0.0, 2_000.0)]);
    route.rest_areas =
        vec![Landmark { seg: 75, at: [-15.0, 1_510.0, 0.0] }, Landmark { seg: 30, at: [-15.0, 610.0, 0.0] }];
    let said = drive(&route, &book(&[]), CITY);
    let rest: Vec<(Event, Vec<u16>)> = said
        .iter()
        .filter(|(_, s)| matches!(s.event, Event::RestArea | Event::LastRestArea))
        .map(|(_, s)| (s.event, s.utterance.ids().to_vec()))
        .collect();
    assert_eq!(
        rest,
        [(Event::RestArea, vec![102, phrase::REST_AREA]), (Event::LastRestArea, vec![102, phrase::LAST_REST_AREA])]
    );
}

#[test]
fn toll_booth_on_the_route_is_announced_once_either_way() {
    for north in [true, false] {
        let said = drive(&toll_route(north), &book(&[]), CITY);
        let tolls: Vec<&(f32, Say)> = said.iter().filter(|(_, s)| s.event == Event::Toll).collect();
        assert_eq!(tolls.len(), 1, "{:?}", events(&said));
        let (along, say) = tolls[0];
        assert_eq!(say.utterance.ids(), [102, phrase::TOLL]);
        assert!((700.0 - along - 330.0).abs() < 5.0, "announced {:.0} m before the toll", 700.0 - along);
    }
}

#[test]
fn voice_without_the_toll_phrase_gets_no_toll_cue() {
    assert!(!drive(&toll_route(true), &book(&[phrase::TOLL]), CITY).iter().any(|(_, s)| s.event == Event::Toll));
}

fn lanes(l: Leg, lanes: u8) -> Leg {
    Leg { road: RoadPoint { lanes, ..l.road }, ..l }
}

#[test]
fn turn_from_a_multi_lane_road_gets_its_lane_cue_after_the_last_stage() {
    let right = build(&[lanes(leg(0.0, 1_400.0), 2), turn(-90.0, 200.0)]);
    let said = drive(&right, &book(&[]), CITY);
    let around: Vec<(Event, Option<u32>)> =
        events(&said).into_iter().filter(|(e, _)| matches!(e, Event::TurnRight | Event::LaneRight)).collect();
    assert_eq!(
        around,
        [
            (Event::TurnRight, Some(550)),
            (Event::TurnRight, Some(330)),
            (Event::LaneRight, None),
            (Event::TurnRight, None)
        ]
    );
    assert_eq!(phrases(&said, Event::LaneRight), [vec![phrase::RIGHT_LANES]]);
    let left = build(&[lanes(leg(0.0, 1_400.0), 3), turn(90.0, 200.0)]);
    assert_eq!(phrases(&drive(&left, &book(&[]), at(20.0)), Event::LaneLeft), [vec![phrase::LEFT_LANES]]);
}

#[test]
fn highway_exit_gets_its_lane_cue() {
    let route = build(&[leg(0.0, 400.0), lanes(fast(leg(0.0, 800.0)), 3), turn(-40.0, 300.0)]);
    let said = drive(&route, &book(&[]), at(25.0));
    assert_eq!(phrases(&said, Event::LaneRight), [vec![phrase::RIGHT_LANES]], "{:?}", events(&said));
}

#[test]
fn single_lane_road_or_voice_without_the_phrase_gets_no_lane_cue() {
    let lane_cues = |route: &Route, book: &Phrasebook| {
        drive(route, book, at(20.0))
            .iter()
            .filter(|(_, s)| matches!(s.event, Event::LaneLeft | Event::LaneRight))
            .count()
    };
    assert_eq!(lane_cues(&build(&[lanes(leg(0.0, 1_400.0), 1), turn(-90.0, 200.0)]), &book(&[])), 0);
    assert_eq!(lane_cues(&build(&[leg(0.0, 1_400.0), turn(-90.0, 200.0)]), &book(&[])), 0);
    let two = build(&[lanes(leg(0.0, 1_400.0), 2), turn(-90.0, 200.0)]);
    assert_eq!(lane_cues(&two, &book(&[phrase::RIGHT_LANES])), 0);
}

fn lane_cues(said: &[(f32, Say)]) -> Vec<(Event, Vec<u16>)> {
    said.iter()
        .filter(|(_, s)| matches!(s.event, Event::LaneLeft | Event::LaneRight))
        .map(|(_, s)| (s.event, s.utterance.ids().to_vec()))
        .collect()
}

#[test]
fn a_lane_the_game_names_follows_the_maneuver_in_its_stage_cues_instead_of_the_lane_cue() {
    for (lane, id) in [
        (Lane::Number(3), 2202),
        (Lane::Number(6), 2205),
        (Lane::Exit(1), 2104),
        (Lane::Exit(2), 2105),
        (Lane::Road(Side::Right, 1), 2107),
        (Lane::Road(Side::Right, 2), 2108),
        (Lane::Road(Side::Left, 1), 2109),
        (Lane::Road(Side::Left, 2), 2110),
    ] {
        let mut route = build(&[lanes(leg(0.0, 1_400.0), 3), turn(-90.0, 200.0)]);
        route.lanes = vec![GivenLane { index: 70, lane }];
        let said = drive(&route, &book(&[]), CITY);
        assert_eq!(lane_cues(&said), [], "{lane:?}");
        assert_eq!(phrases(&said, Event::TurnRight), [vec![104, 301, id], vec![102, 301, id], vec![101, 301]]);
    }
}

#[test]
fn a_named_lane_belongs_to_the_maneuver_at_its_junction_group_only() {
    // The GPS draws the crossing as two junction nodes 20 m apart; the lane is named at the first.
    let mut route = build(&[leg(0.0, 1_380.0), turn(0.0, 20.0), turn(-90.0, 200.0)]);
    route.lanes = vec![GivenLane { index: 69, lane: Lane::Number(2) }, GivenLane { index: 40, lane: Lane::Number(1) }];
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::TurnRight), [vec![104, 301, 2201], vec![102, 301, 2201], vec![101, 301]]);
}

#[test]
fn a_named_lane_the_voice_cannot_say_is_left_out_and_no_side_stands_in() {
    // The game names the leftmost lane for a right turn; "오른쪽 차로" would send the car the other way.
    let mut route = build(&[lanes(leg(0.0, 1_400.0), 3), turn(-90.0, 200.0)]);
    route.lanes = vec![GivenLane { index: 70, lane: Lane::Number(1) }];
    let said = drive(&route, &book(&[2200]), CITY);
    assert_eq!(lane_cues(&said), []);
    assert_eq!(phrases(&said, Event::TurnRight), [vec![104, 301], vec![102, 301], vec![101, 301]]);
}

#[test]
fn long_greeting_yields_to_a_turn_cue() {
    let route = build(&[leg(0.0, 200.0), turn(90.0, 300.0)]);
    let mut voice = book(&[]);
    voice.insert(phrase::START, 18_000);
    let said = drive(&route, &voice, CITY);
    assert_eq!(events(&said)[..2], [(Event::Start, None), (Event::TurnLeft, None)]);
}

/// What the guide says in 25 s, with the time since the route came in, when it comes in `remaining_m` before a
/// right turn with a start greeting `greeting_ms` long and the car drives at `speed(ms since then)`.
fn greeting_drive(remaining_m: f32, greeting_ms: u32, speed: impl Fn(u32) -> f32) -> Vec<(u32, Event, Option<u32>)> {
    let route = build(&[leg(0.0, 540.0), turn(-90.0, 900.0)]);
    let mut voice = book_ms(1_000, &[]);
    voice.insert(phrase::START, greeting_ms);
    let mut guide = Guide::new(voice, limits());
    let mut said = Vec::new();
    let mut along = 540.0 - remaining_m;
    for t in (0..25_000).step_by(TICK_MS as usize) {
        let k = (along / STEP_M) as usize;
        let ahead = Route { points: route.points[k..].to_vec(), roads: route.roads[k..].to_vec(), ..route.clone() };
        let snap = Snapshot {
            time_ms: 1_000 + t,
            driving: true,
            pos: [0.0, along, 0.0],
            heading_deg: 0.0,
            speed: speed(t),
            route: RouteState::Ready(ahead),
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| (t, s.event, s.at_m)));
        along += speed(t) * TICK_MS as f32 / 1000.0;
    }
    said
}

#[test]
fn greeting_plays_in_full_when_the_turn_cue_can_wait() {
    // From a play log: after jacking a car mid-route, the 12.9 s start greeting began with the car standing
    // 538 m before a right turn, and the 550 m turn cue cut it 16 ms later. Here the car stands for 5 s, then
    // drives off at 15 m/s.
    let said = greeting_drive(538.0, 12_915, |t| if t < 5_000 { 0.0 } else { 15.0 });
    assert_eq!(said[0], (0, Event::Start, None));
    let (turn_at, event, at_m) = said[1];
    assert_eq!((event, at_m), (Event::TurnRight, Some(550)), "{said:?}");
    assert!(turn_at >= 12_915, "{said:?}");
}

#[test]
fn greeting_waits_only_when_its_audio_would_make_the_turn_cue_late() {
    // The 550 m cue is late below 400 m, where it could name no more than the 330 m stage's "300m 앞". At 10 m/s a
    // 10 s greeting and the pause after it cover 102.5 m: from 504 m the greeting plays first, from 501 m the
    // turn cue does and the greeting follows it.
    let first_two = |remaining_m| greeting_drive(remaining_m, 10_000, |_| 10.0)[..2].to_vec();
    let said = first_two(504.0);
    assert_eq!(said[0].1, Event::Start, "{said:?}");
    assert!(said[1].0 >= 10_000 && (said[1].1, said[1].2) == (Event::TurnRight, Some(550)), "{said:?}");
    let said = first_two(501.0);
    assert_eq!((said[0].1, said[0].2), (Event::TurnRight, Some(550)), "{said:?}");
    assert_eq!(said[1].1, Event::Start, "{said:?}");
}

#[test]
fn a_greeting_goes_first_in_a_car_standing_at_its_first_turn() {
    // GTA 6 play: the player took a car standing 5 m before a turn with the destination already set; the cue at the
    // turn played first and the 9.6 s greeting after it. A standing car makes no cue late by waiting.
    let said = greeting_drive(5.0, 9_571, |_| 0.0);
    assert_eq!(said[0], (0, Event::Start, None), "{said:?}");
    let (turn_at, event, at_m) = said[1];
    assert_eq!((event, at_m), (Event::TurnRight, None), "{said:?}");
    assert!(turn_at >= 9_571, "{said:?}");
}

#[test]
fn the_cue_at_the_turn_cuts_the_greeting_once_the_standing_car_drives_off() {
    // The same car drives off 3 s into the greeting and reaches the turn 2.5 s later: the turn is still announced
    // before it gets there.
    let said = greeting_drive(5.0, 9_571, |t| if t < 3_000 { 0.0 } else { 2.0 });
    assert_eq!(said[0], (0, Event::Start, None), "{said:?}");
    let turn = said.iter().find(|&&(_, e, at_m)| e == Event::TurnRight && at_m.is_none());
    assert!(turn.is_some_and(|&(t, _, _)| (3_000..5_500).contains(&t)), "{said:?}");
}

#[test]
fn getting_out_stops_the_cue_that_plays_and_frees_the_speaker() {
    // GTA 6 play: the voice played on after the player got out of the car.
    let route = build(&[leg(0.0, 600.0), turn(90.0, 300.0)]);
    let mut voice = book(&[]);
    voice.insert(phrase::START, 15_000);
    let mut guide = Guide::new(voice, limits());
    // In the rain, the rain warning and the GPS notice wait behind the greeting.
    let snap = |time_ms, driving: bool| Snapshot {
        time_ms,
        driving,
        pos: [0.0, 0.0, 0.0],
        heading_deg: 0.0,
        speed: 0.0,
        route: RouteState::Ready(route.clone()),
        weather: Weather::Rain,
        limit: SpeedLimit::City,
    };
    let first = guide.step(&snap(1_000, true));
    assert_eq!(first.say.map(|s| s.event), Some(Event::Start));
    assert!(!first.got_out);
    let out = guide.step(&snap(3_000, false));
    assert!(out.got_out, "the greeting plays on after the player got out");
    assert_eq!(out.say.map(|s| s.event), None, "a notice of the drive plays once the player is on foot");
    for t in (3_100..5_000).step_by(TICK_MS as usize) {
        let on_foot = guide.step(&snap(t, false));
        assert!(!on_foot.got_out);
        assert_eq!(on_foot.say.map(|s| s.event), None, "on foot at {t}");
    }
    let back = guide.step(&snap(4_000, true));
    assert_eq!(back.say.map(|s| s.event), Some(Event::Start), "the new greeting waits out the stopped one");
}

#[test]
fn a_greeting_never_costs_the_turn_its_last_cue() {
    for tenth_m in 600..2_000 {
        let start_m = tenth_m as f32 / 10.0;
        let said = greeting_drive(start_m, 5_000, |_| 10.0);
        assert!(said.iter().any(|&(_, e, at_m)| e == Event::TurnRight && at_m.is_none()), "from {start_m} m: {said:?}");
    }
}

#[test]
fn destination_cue_waits_for_a_turn_cue_about_to_come_due() {
    // The turn cue comes due 130 m before the turn; the 550 m destination stage 30 m earlier, too close to finish
    // before it.
    let route = build(&[leg(0.0, 600.0), turn(90.0, 390.0)]);
    let said = drive(&route, &book_ms(1_300, &[]), at(14.5));
    let around_turn: Vec<(Event, Option<u32>)> =
        said.iter().filter(|(a, _)| (400.0..620.0).contains(a)).map(|(_, s)| (s.event, s.at_m)).collect();
    assert_eq!(around_turn, [(Event::TurnLeft, None), (Event::Destination, Some(550))]);
}

#[test]
fn the_cue_at_a_turn_starts_9_s_ahead_however_short_its_words() {
    // GTA 6 runs spoke a bare 0.97 s "turn right" 1.7 to 1.9 s before the turn.
    let route = build(&[leg(0.0, 1_400.0), turn(-90.0, 200.0)]);
    let mut voice = book(&[phrase::SOON]);
    voice.insert(phrase::TURN_RIGHT, 966);
    for speed in [12.0, 18.6] {
        let said = drive(&route, &voice, at(speed));
        let (_, at_turn) = said.iter().find(|(_, s)| s.event == Event::TurnRight && s.at_m.is_none()).unwrap();
        let lead_s = at_turn.remaining_m.unwrap() / speed;
        assert!((8.89..=9.0).contains(&lead_s), "{speed} m/s: {lead_s:.2} s");
    }
}

#[test]
fn a_turn_the_game_lists_gets_no_sharp_curve_cue() {
    let mut route = build(&[leg(0.0, 600.0), leg(-90.0, 300.0)]);
    let curves = |r: &Route| drive(r, &book(&[]), CITY).iter().filter(|(_, s)| s.event == Event::SharpCurve).count();
    assert_eq!(curves(&route), 1);
    route.turns = Some(vec![given(30, TurnKind::Turn, Side::Right)]);
    assert_eq!(curves(&route), 0);
}

/// A route straight north to (0, 200), with the car standing at its start for `ms` ms facing south, in a voice
/// whose start cue is `start_ms` long: the times since the drive began and events said.
fn facing_away(start_ms: u32, ms: u32) -> Vec<(u32, Event)> {
    let route = Route {
        dest: [0.0, 200.0, 0.0],
        points: vec![[0.0, 0.0, 0.0], [0.0, 20.0, 0.0], [0.0, 200.0, 0.0]],
        roads: vec![RoadPoint::default(); 3],
        ..Route::default()
    };
    let mut voice = book_ms(1_000, &[]);
    voice.insert(phrase::START, start_ms);
    let mut guide = Guide::new(voice, limits());
    let mut said = Vec::new();
    for t in (0..ms).step_by(TICK_MS as usize) {
        let snap = Snapshot {
            time_ms: 1_000 + t,
            driving: true,
            pos: [0.0, 0.0, 0.0],
            heading_deg: 180.0,
            speed: 5.0,
            route: RouteState::Ready(route.clone()),
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| (t, s.event)));
    }
    said
}

#[test]
fn a_wrong_way_warning_cuts_a_long_start_cue() {
    // From a GTA 6 run: a 13.2 s start cue played on while the car drove away from the route, and its U-turn
    // cue went stale.
    let said = facing_away(13_200, 10_000);
    assert_eq!(said[0], (0, Event::Start));
    assert!(said.iter().any(|&(t, e)| e == Event::UTurn && t < 3_000), "{said:?}");
}

/// `route`, whose first leg runs north along x = 0, as the game shows it from `start` on that leg.
fn shown_from(route: &Route, start: V3) -> Route {
    let rest = route.points.iter().position(|p| p[0] < -1.0 || p[1] > start[1]).unwrap();
    let mut r = trimmed(route, rest);
    r.points.insert(0, start);
    r.roads.insert(0, RoadPoint::default());
    r
}

/// What the guide said, by time, while `frame(time, said so far)` gave the car's place, heading, speed and route.
fn ride(
    voice: Phrasebook,
    ms: u32,
    mut frame: impl FnMut(u32, &[(u32, Say)]) -> (V3, f32, f32, Route),
) -> Vec<(u32, Say)> {
    let mut guide = Guide::new(voice, limits());
    let mut said = Vec::new();
    for t in (0..ms).step_by(TICK_MS as usize) {
        let (pos, heading_deg, speed, route) = frame(t, &said);
        let snap = Snapshot {
            time_ms: 1_000 + t,
            driving: true,
            pos,
            heading_deg,
            speed,
            route: RouteState::Ready(route),
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| (t, s)));
    }
    said
}

/// The cues of `event` said in `times`, with their stages.
fn said_in(said: &[(u32, Say)], event: Event, times: std::ops::Range<u32>) -> Vec<(u32, Option<u32>)> {
    said.iter().filter(|(t, s)| s.event == event && times.contains(t)).map(|(t, s)| (*t, s.at_m)).collect()
}

#[test]
fn a_route_starting_behind_a_car_driving_away_gets_its_turn_cues_once_the_car_turns_back() {
    // From GTA 6 runs: the game rerouted a car driving away from its route from a node 9 m behind it every few
    // seconds, and the guide counted down the route's next maneuver, "300m 앞", while the distance to it grew.
    let route = build(&[leg(0.0, 300.0), turn(90.0, 300.0)]);
    let (mut y, mut start) = (20.0f32, 29.0f32);
    let said = ride(book(&[]), 65_000, |t, _| {
        let away = t < 9_000;
        if away && t % 3_000 == 0 {
            start = y + 9.0;
        }
        let frame = match away {
            true => ([0.0, y, 0.0], 180.0, 6.0, shown_from(&route, [0.0, start, 0.0])),
            false => ([0.0, y, 0.0], 0.0, 6.0, shown_from(&route, [0.0, y, 0.0])),
        };
        y = (y + if away { -0.6 } else { 0.6 }).min(295.0);
        frame
    });
    assert_eq!(said_in(&said, Event::TurnLeft, 0..9_000), [], "{said:?}");
    assert!(said_in(&said, Event::TurnLeft, 9_000..65_000).iter().any(|c| c.1.is_none()), "{said:?}");
}

/// A car that drives north on `route` from the origin at 12 m/s, south from when `turns(time, said so far)` first
/// holds for 10 s, then north again, shown the route from where it is: what the guide said in `voice`.
fn turning_around(
    voice: Phrasebook,
    route: &Route,
    mut turns: impl FnMut(u32, &[(u32, Say)]) -> bool,
) -> (Vec<(u32, Say)>, u32) {
    let (mut y, mut away_from) = (0.0f32, None);
    let said = ride(voice, 60_000, |t, said| {
        if away_from.is_none() && turns(t, said) {
            away_from = Some(t);
        }
        let away = away_from.is_some_and(|a| t < a + 10_000);
        let frame = ([0.0, y, 0.0], if away { 180.0 } else { 0.0 }, 12.0, shown_from(route, [0.0, y, 0.0]));
        y = (y + if away { -1.2 } else { 1.2 }).min(395.0);
        frame
    });
    (said, away_from.expect("the car turned around"))
}

#[test]
fn a_turn_cue_waiting_when_the_car_turns_around_is_said_once_it_turns_back() {
    // "300m 앞 좌회전" waited for the long "500m 앞" cue when the car turned around; turning away consumed it for good.
    let route = build(&[leg(0.0, 400.0), turn(90.0, 300.0)]);
    let mut voice = book_ms(1_000, &[]);
    voice.insert(phrase::TURN_LEFT, 8_000);
    let (said, away) = turning_around(voice, &route, |t, _| t >= 7_000);
    assert_eq!(said_in(&said, Event::TurnLeft, 0..away), [(0, Some(550))], "{said:?}");
    assert_eq!(said_in(&said, Event::TurnLeft, away..away + 10_000), [], "{said:?}");
    assert_ne!(said_in(&said, Event::UTurn, away..away + 10_000), [], "{said:?}");
    let back = said_in(&said, Event::TurnLeft, away + 10_000..60_000);
    assert_eq!(back.first().map(|c| c.1), Some(Some(330)), "{said:?}");
}

#[test]
fn no_turn_cue_while_the_car_starts_driving_against_the_route() {
    // From a GTA 6 run: a turn cue waiting for the speaker as the car turned around was said a moment later, while
    // the car drove away from the turn.
    let route = build(&[leg(0.0, 400.0), turn(90.0, 300.0)]);
    for cue_ms in [1_000, 2_000, 3_000, 4_000] {
        for turn_at in (2_000..20_000).step_by(TICK_MS as usize) {
            let mut voice = book_ms(1_000, &[]);
            voice.insert(phrase::TURN_LEFT, cue_ms);
            let (said, away) = turning_around(voice, &route, |t, _| t >= turn_at);
            let early = said_in(&said, Event::TurnLeft, away + TICK_MS..away + 2_000);
            assert_eq!(early, [], "{cue_ms} ms cue, turned around at {turn_at} ms: {said:?}");
        }
    }
}

#[test]
fn a_car_that_backed_away_and_creeps_back_to_the_turn_hears_its_turn_cue() {
    // Out of a parking space: away from the route at 3 m/s, a stop, then forward to the turn at walking pace.
    let route = build(&[leg(0.0, 40.0), turn(90.0, 300.0)]);
    let mut y = 10.0f32;
    let said = ride(book(&[]), 50_000, |t, _| {
        let (heading, speed, step) = match t {
            0..3_000 => (180.0, 3.0, -0.3),
            3_000..4_000 => (0.0, 0.0, 0.0),
            _ => (0.0, 1.0, 0.1),
        };
        let frame = ([0.0, y, 0.0], heading, speed, shown_from(&route, [0.0, y, 0.0]));
        y = (y + step).min(39.5);
        frame
    });
    assert_ne!(said_in(&said, Event::TurnLeft, 4_000..50_000), [], "{said:?}");
}

#[test]
fn a_route_drawn_from_a_node_just_behind_and_beside_the_car_gets_its_turn_cues() {
    // The game may start the route at a junction node 2 m behind and beside the car, its first stretch leading
    // across to the road ahead: the car is on the road the route follows, and heads along it.
    let route = build(&[leg(0.0, 400.0), turn(90.0, 300.0)]);
    let mut y = 0.0f32;
    let said = ride(book(&[]), 33_000, |_, _| {
        let car = [0.0, y, 0.0];
        let mut shown = shown_from(&route, [0.0, y + 10.0, 0.0]);
        shown.points.splice(0..1, [[1.5, y - 1.5, 0.0], [3.0, y - 1.0, 0.0]]);
        shown.roads.insert(0, RoadPoint::default());
        y += 1.2;
        (car, 0.0, 12.0, shown)
    });
    assert!(said_in(&said, Event::TurnLeft, 0..33_000).iter().any(|c| c.1.is_none()), "{said:?}");
}

#[test]
fn a_heading_misread_for_under_2_s_does_not_move_a_turn_cue() {
    // Near a junction the game's heading may read the other way for a moment; the car keeps driving to the turn.
    let route = build(&[leg(0.0, 400.0), turn(90.0, 300.0)]);
    let at_turn = |misread: std::ops::Range<u32>| {
        let mut y = 0.0f32;
        let said = ride(book(&[]), 33_000, |t, _| {
            let frame = (
                [0.0, y, 0.0],
                if misread.contains(&t) { 180.0 } else { 0.0 },
                12.0,
                shown_from(&route, [0.0, y, 0.0]),
            );
            y += 1.2;
            frame
        });
        said_in(&said, Event::TurnLeft, 0..33_000).into_iter().filter(|c| c.1.is_none()).collect::<Vec<_>>()
    };
    let steady = at_turn(0..0);
    assert_eq!(steady.len(), 1, "{steady:?}");
    // From 115 m before the turn, just before its cue at the junction comes due 9 s ahead.
    assert_eq!(at_turn(23_700..25_200), steady);
}

fn reroute_fixture(points: &[[f32; 3]], turns: &[(usize, TurnKind, Side)], dest: V3) -> Route {
    Route {
        dest,
        points: points.to_vec(),
        roads: vec![RoadPoint::default(); points.len()],
        turns: Some(turns.iter().map(|&(index, kind, side)| GivenTurn { index, kind, side }).collect()),
        ..Route::default()
    }
}

fn recompute_between(old: Route, new: Route, pos: V3) -> Vec<Event> {
    recompute_between_driving(old, new, pos, 0.0, 0.0)
}

fn recompute_between_driving(old: Route, new: Route, pos: V3, heading_deg: f32, speed: f32) -> Vec<Event> {
    let mut guide = Guide::new(book(&[]), limits());
    let mut said = Vec::new();
    for i in 0..120 {
        let route = if i < 20 { old.clone() } else { new.clone() };
        let snap = Snapshot {
            time_ms: 1_000 + i * TICK_MS,
            driving: true,
            pos,
            heading_deg,
            speed,
            route: RouteState::Ready(route),
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| s.event));
    }
    said
}

#[test]
fn a_real_short_uturn_rejoin_is_announced() {
    // GTA 6 c3-right-turns-ds-t1, ROUTE lines 4616 and 4642: the rejoin stays 20.48 m from the old line,
    // but the game adds a U-turn at (-176.96, 1873.88).
    let old = reroute_fixture(
        &[
            [-164.08, 1889.80, 1.89],
            [-160.96, 1894.28, 1.93],
            [-147.32, 1913.83, 2.01],
            [-133.55, 1933.26, 1.84],
            [-129.81, 1938.33, 1.83],
            [-125.75, 1943.87, 1.81],
            [-121.70, 1949.41, 1.79],
            [-117.33, 1955.41, 1.76],
            [-108.87, 1967.19, 1.52],
            [-100.61, 1979.11, 1.24],
        ],
        &[],
        [-7.60, 2301.20, 2.00],
    );
    let new = reroute_fixture(
        &[
            [-168.84, 1891.55, 1.99],
            [-173.13, 1885.06, 1.84],
            [-176.96, 1873.88, 1.67],
            [-167.21, 1885.30, 1.85],
            [-164.08, 1889.80, 1.89],
            [-160.96, 1894.28, 1.93],
            [-147.32, 1913.83, 2.01],
            [-133.55, 1933.26, 1.84],
            [-129.81, 1938.33, 1.83],
            [-125.75, 1943.87, 1.81],
            [-121.70, 1949.41, 1.79],
            [-117.33, 1955.41, 1.76],
            [-108.87, 1967.19, 1.52],
            [-100.61, 1979.11, 1.24],
        ],
        &[(2, TurnKind::UTurn, Side::Left)],
        [-7.60, 2301.20, 2.00],
    );
    let said = recompute_between(old, new, [-179.63, 1893.36, 2.28]);
    assert!(said.contains(&Event::Recompute), "{said:?}");
}

#[test]
fn a_real_short_detour_with_an_added_turn_is_announced() {
    // GTA 6 c2b-sharp-right-p1, ROUTE lines 5009 and 5016: the game adds a right at (-566.92, 1137.82)
    // before the existing right, only a short distance from the old line.
    let old = reroute_fixture(
        &[
            [-566.18, 1143.31, 0.77],
            [-559.08, 1135.55, 0.81],
            [-556.85, 1133.28, 0.83],
            [-551.35, 1127.59, 0.91],
            [-537.72, 1121.01, 0.95],
            [-524.24, 1125.61, 0.87],
            [-517.10, 1134.21, 0.79],
            [-510.60, 1141.15, 0.74],
        ],
        &[(4, TurnKind::Turn, Side::Right)],
        [-361.50, 1274.70, 1.90],
    );
    let new = reroute_fixture(
        &[
            [-579.35, 1127.36, 0.75],
            [-573.96, 1132.77, 0.79],
            [-566.92, 1137.82, 0.83],
            [-559.08, 1135.55, 0.81],
            [-556.85, 1133.28, 0.83],
            [-551.35, 1127.59, 0.91],
            [-537.72, 1121.01, 0.95],
            [-524.24, 1125.61, 0.87],
        ],
        &[(2, TurnKind::Turn, Side::Right), (6, TurnKind::Turn, Side::Right)],
        [-361.50, 1274.70, 1.90],
    );
    let said = recompute_between(old, new, [-580.07, 1133.23, 1.30]);
    assert!(said.contains(&Event::Recompute), "{said:?}");
}

#[test]
fn a_real_same_roads_redraw_is_silent() {
    // GTA 6 rail-sr120-north-m2, ROUTE lines 1119 and 1133: the game moves the first two nodes onto the
    // car's side of the road; every upcoming maneuver and the road it follows stay the same.
    let old = reroute_fixture(
        &[
            [101.91, 3968.17, 3.48],
            [136.14, 3982.57, 3.59],
            [170.51, 3996.66, 3.89],
            [179.80, 4000.15, 4.07],
            [183.62, 4001.53, 4.14],
            [193.91, 4009.15, 4.27],
            [194.38, 4021.94, 4.10],
            [192.58, 4028.81, 3.96],
        ],
        &[(5, TurnKind::Turn, Side::Right)],
        [29.00, 4458.20, 2.80],
    );
    let new = reroute_fixture(
        &[
            [103.42, 3963.13, 3.52],
            [136.66, 3980.51, 3.57],
            [170.51, 3996.66, 3.89],
            [179.80, 4000.15, 4.07],
            [183.62, 4001.53, 4.14],
            [193.91, 4009.15, 4.27],
            [194.38, 4021.94, 4.10],
            [192.58, 4028.81, 3.96],
        ],
        &[(5, TurnKind::Turn, Side::Right)],
        [29.00, 4458.20, 2.80],
    );
    let said = recompute_between(old, new, [131.85, 3968.41, 4.17]);
    assert!(!said.contains(&Event::Recompute), "{said:?}");
}

#[test]
fn reroute_news_that_a_turn_would_cut_waits_for_the_turn_and_is_heard_whole() {
    // The car, beside its lane at 12 m/s, is rerouted 120 m before a junction. The new route's 8 s cue at the
    // junction must start 108 m before it to end a second ahead, so it comes due 1 s into the 4 s news and cannot
    // wait for its end.
    let right = build(&[leg(0.0, 600.0), turn(-90.0, 300.0)]);
    let left = Route { dest: right.dest, ..build(&[leg(0.0, 600.0), turn(90.0, 300.0)]) };
    let mut y = 0.0f32;
    let said = ride(book_ms(4_000, &[]), 56_000, |_, _| {
        let car = [8.5, y, 0.0];
        let shown = trimmed(if y < 480.0 { &right } else { &left }, (y / STEP_M) as usize);
        y += 12.0 * TICK_MS as f32 / 1000.0;
        (car, 0.0, 12.0, shown)
    });
    let brief: Vec<_> = said.iter().map(|(t, s)| (*t, s.event, s.at_m, s.duration_ms)).collect();
    let news = said.iter().position(|(_, s)| s.event == Event::Recompute).unwrap_or_else(|| panic!("{brief:?}"));
    let (at, s) = said[news];
    assert!(said.get(news + 1).is_none_or(|(next, _)| *next >= at + s.duration_ms), "the news was cut: {said:?}");
    let at_junction = said.iter().find(|(_, s)| s.event == Event::TurnLeft && s.at_m.is_none());
    assert!(at_junction.is_some_and(|(t, _)| *t < 50_000 && *t + 1_000 < 600 * 1_000 / 12), "{said:?}");
}

#[test]
fn redrawing_a_bridge_beside_itself_is_silent_though_the_route_later_passes_beneath_it() {
    // c1-highway-a-run1 gt 533580: the game moved a route 4 m sideways on its own road; the route's later stretch
    // ran 1 m from the new points but 20 m below them, and was taken for their road.
    let bridge: Vec<V3> = (0..=15).map(|i| [i as f32 * 20.0, 0.0, 20.0]).collect();
    let below: Vec<V3> =
        [[300.0, -60.0, 8.0]].into_iter().chain((0..=16).map(|i| [300.0 - i as f32 * 20.0, 5.0, 0.0])).collect();
    let old = reroute_fixture(&[bridge.clone(), below.clone()].concat(), &[], [-30.0, 5.0, 0.0]);
    let moved: Vec<V3> = bridge.iter().map(|p| [p[0], p[1] + 4.0, p[2]]).collect();
    let new = reroute_fixture(&[moved, below].concat(), &[], [-30.0, 5.0, 0.0]);
    let said = recompute_between_driving(old, new, [40.0, 2.0, 20.5], -90.0, 12.0);
    assert!(!said.contains(&Event::Recompute), "{said:?}");
}

#[test]
fn reroute_news_waits_for_the_wrong_way_warning_already_counting() {
    // c4b-uturn-h1 gt 80879: the car had driven against its route for a while when a new route came; the news
    // started and the U-turn warning cut it 0.9 s in. Here the car turns round at 8.5 s, once the speaker is free,
    // and the route changes at 9 s, a second and a half before the warning comes due.
    let north = build(&[leg(0.0, 1_000.0), turn(-90.0, 200.0)]);
    let rerouted = Route { dest: north.dest, ..build(&[leg(0.0, 1_000.0), turn(90.0, 200.0)]) };
    let mut y = 200.0f32;
    let said = ride(book_ms(4_000, &[]), 24_000, |t, _| {
        let car = [0.0, y, 0.0];
        let shown = trimmed(if t < 9_000 { &north } else { &rerouted }, (y / STEP_M) as usize);
        let heading = if t < 8_500 { 0.0 } else { 180.0 };
        y += if t < 8_500 { 0.8 } else { -0.8 };
        (car, heading, 8.0, shown)
    });
    // The warning, the more urgent, takes the waiting news's place.
    let brief: Vec<_> = said.iter().map(|(t, s)| (*t, s.event, s.duration_ms)).collect();
    for (i, (at, s)) in said.iter().enumerate().filter(|(_, (_, s))| s.event == Event::Recompute) {
        assert!(said.get(i + 1).is_none_or(|(next, _)| *next >= at + s.duration_ms), "the news was cut: {brief:?}");
    }
    assert!(said.iter().any(|(t, s)| s.event == Event::UTurn && *t < 11_000), "{brief:?}");
}

#[test]
fn a_replacement_around_the_block_is_a_reroute_though_the_car_is_still_on_the_old_road() {
    // GTA 6 c3-right-turns-run1, ROUTE lines 3398 and 3401 (gt 209402): the car stood 4.7 m from its northbound
    // route when the game replaced it with one that turns off east and comes back three turns later, 136 m longer.
    let old = reroute_fixture(
        &[
            [-425.17, 1351.28, 2.08],
            [-422.67, 1367.15, 2.11],
            [-420.12, 1383.00, 1.90],
            [-415.66, 1400.50, 1.88],
            [-413.37, 1408.86, 1.86],
            [-411.72, 1415.09, 1.85],
            [-410.15, 1421.34, 1.86],
            [-407.35, 1432.58, 1.88],
            [-405.54, 1439.39, 1.89],
            [-400.28, 1458.07, 1.91],
            [-399.15, 1461.60, 1.89],
            [-396.74, 1468.58, 1.89],
            [-394.96, 1473.95, 1.94],
            [-392.39, 1480.95, 1.90],
            [-387.09, 1494.14, 2.06],
            [-381.23, 1507.09, 2.05],
            [-377.88, 1514.23, 1.93],
            [-373.83, 1523.00, 1.90],
            [-369.26, 1531.70, 1.90],
            [-364.77, 1540.44, 1.87],
            [-362.58, 1545.50, 1.85],
            [-360.95, 1549.58, 1.83],
            [-359.42, 1553.71, 1.81],
            [-353.22, 1563.14, 1.76],
            [-345.68, 1571.69, 1.65],
            [-341.84, 1577.10, 1.56],
            [-338.27, 1583.20, 1.40],
            [-334.65, 1589.42, 1.49],
            [-331.02, 1595.64, 1.57],
            [-322.17, 1613.19, 1.51],
            [-313.50, 1630.84, 1.44],
        ],
        &[],
        [-7.60, 2301.20, 2.00],
    );
    let new = reroute_fixture(
        &[
            [-430.95, 1363.17, 2.07],
            [-411.25, 1364.85, 1.88],
            [-395.26, 1360.63, 1.81],
            [-385.32, 1358.01, 1.77],
            [-375.40, 1355.37, 1.58],
            [-365.54, 1352.63, 1.46],
            [-354.67, 1349.47, 1.41],
            [-342.54, 1349.76, 1.47],
            [-336.07, 1360.03, 1.54],
            [-332.94, 1371.55, 1.51],
            [-330.47, 1381.06, 1.63],
            [-328.89, 1387.17, 1.68],
            [-327.60, 1391.61, 1.71],
            [-326.32, 1396.01, 1.78],
            [-323.81, 1405.45, 1.89],
            [-321.80, 1413.13, 1.90],
            [-319.79, 1420.78, 1.90],
            [-318.04, 1427.16, 1.89],
            [-316.28, 1433.55, 1.88],
            [-313.91, 1442.68, 1.91],
            [-311.53, 1451.80, 1.95],
            [-311.97, 1466.47, 2.02],
            [-324.04, 1474.68, 1.84],
            [-325.56, 1475.14, 1.86],
            [-331.03, 1476.69, 1.86],
            [-336.52, 1478.27, 1.92],
            [-341.38, 1479.73, 1.92],
            [-349.03, 1482.21, 1.93],
            [-356.60, 1484.85, 1.90],
            [-363.39, 1487.26, 1.88],
            [-372.70, 1490.87, 1.91],
            [-381.51, 1496.81, 2.04],
            [-381.23, 1507.09, 2.05],
            [-377.88, 1514.23, 1.93],
            [-373.83, 1523.00, 1.90],
            [-369.26, 1531.70, 1.90],
            [-364.77, 1540.44, 1.87],
        ],
        &[(7, TurnKind::Turn, Side::Left), (21, TurnKind::Turn, Side::Left), (31, TurnKind::Turn, Side::Right)],
        [-7.60, 2301.20, 2.00],
    );
    let said = recompute_between_driving(old, new, [-418.86, 1361.20, 2.46], -43.9, 1.54);
    assert!(said.contains(&Event::Recompute), "{said:?}");
}

#[test]
fn a_short_same_road_approach_rejoin_is_silent() {
    // GTA 6 c5-highway-b-s3, ROUTE lines 4335 and 4413: the replacement prepends a right-turn entry and rejoins
    // the same road in its original direction. The next 29 points and every later maneuver are unchanged.
    let old = reroute_fixture(
        &[
            [-1942.23, 378.72, 2.25],
            [-1931.93, 379.73, 2.29],
            [-1927.18, 380.40, 2.32],
            [-1920.48, 381.30, 2.40],
            [-1912.58, 381.92, 2.39],
            [-1908.00, 382.27, 2.40],
            [-1903.38, 382.65, 2.40],
            [-1889.09, 383.95, 2.40],
            [-1874.80, 385.26, 2.41],
            [-1861.86, 386.46, 2.46],
            [-1846.28, 387.69, 2.58],
            [-1836.28, 388.58, 2.65],
            [-1826.04, 387.42, 2.64],
            [-1820.80, 378.97, 2.47],
            [-1820.11, 373.79, 2.40],
            [-1819.38, 368.55, 2.39],
            [-1818.27, 362.25, 2.39],
            [-1817.19, 356.19, 2.38],
            [-1816.01, 350.15, 2.35],
            [-1814.75, 345.09, 2.33],
            [-1813.54, 339.94, 2.34],
            [-1811.90, 334.13, 2.34],
            [-1809.83, 326.93, 2.35],
            [-1807.57, 319.80, 2.35],
            [-1805.75, 315.03, 2.33],
            [-1802.21, 305.91, 2.32],
            [-1798.41, 296.87, 2.38],
            [-1792.67, 285.16, 2.36],
            [-1787.66, 274.42, 2.35],
            [-1783.36, 266.83, 2.37],
            [-1777.74, 257.90, 2.41],
        ],
        &[(12, TurnKind::Turn, Side::Right)],
        [-1776.00, 259.20, 2.40],
    );
    let new = reroute_fixture(
        &[
            [-1941.43, 373.04, 2.22],
            [-1941.72, 375.39, 2.14],
            [-1937.68, 378.84, 2.19],
            [-1931.93, 379.73, 2.29],
            [-1927.18, 380.40, 2.32],
            [-1920.48, 381.30, 2.40],
            [-1912.58, 381.92, 2.39],
            [-1908.00, 382.27, 2.40],
            [-1903.38, 382.65, 2.40],
            [-1889.09, 383.95, 2.40],
            [-1874.80, 385.26, 2.41],
            [-1861.86, 386.46, 2.46],
            [-1846.28, 387.69, 2.58],
            [-1836.28, 388.58, 2.65],
            [-1826.04, 387.42, 2.64],
            [-1820.80, 378.97, 2.47],
            [-1820.11, 373.79, 2.40],
            [-1819.38, 368.55, 2.39],
            [-1818.27, 362.25, 2.39],
            [-1817.19, 356.19, 2.38],
            [-1816.01, 350.15, 2.35],
            [-1814.75, 345.09, 2.33],
            [-1813.54, 339.94, 2.34],
            [-1811.90, 334.13, 2.34],
            [-1809.83, 326.93, 2.35],
            [-1807.57, 319.80, 2.35],
            [-1805.75, 315.03, 2.33],
            [-1802.21, 305.91, 2.32],
            [-1798.41, 296.87, 2.38],
            [-1792.67, 285.16, 2.36],
            [-1787.66, 274.42, 2.35],
            [-1783.36, 266.83, 2.37],
            [-1777.83, 258.05, 2.41],
        ],
        &[(2, TurnKind::Turn, Side::Right), (14, TurnKind::Turn, Side::Right)],
        [-1776.00, 259.20, 2.40],
    );
    let said = recompute_between_driving(old, new, [-1938.85, 364.52, 2.94], -120.9, 2.63);
    assert!(!said.contains(&Event::Recompute), "{said:?}");
}

#[test]
fn another_road_with_the_same_shape_is_announced() {
    let mut old = build(&[leg(0.0, 500.0)]);
    let mut new = old.clone();
    new.points.iter_mut().for_each(|p| p[0] += 20.0);
    new.roads.iter_mut().for_each(|r| r.fast = true);
    old.roads.iter_mut().for_each(|r| r.fast = false);
    let said = recompute_between(old, new, [10.0, 100.0, 0.0]);
    assert!(said.contains(&Event::Recompute), "{said:?}");
}

#[test]
fn a_real_reversed_route_is_announced() {
    // GTA 6 c5-highway-b-g1, ROUTE lines 3038 and 3053: the old route heads west with a U-turn at its
    // first node; the replacement heads east and replaces it with a keep-left 500 m ahead.
    let old = reroute_fixture(
        &[
            [-464.79, 608.95, 12.73],
            [-470.93, 614.52, 12.77],
            [-481.31, 614.08, 13.12],
            [-491.52, 613.79, 13.54],
            [-503.75, 613.10, 14.22],
            [-518.79, 612.14, 15.14],
            [-534.79, 611.30, 16.12],
            [-554.50, 610.28, 17.51],
            [-568.02, 609.85, 18.47],
            [-583.17, 609.34, 19.44],
        ],
        &[(0, TurnKind::UTurn, Side::Left)],
        [-1_776.00, 259.20, 2.40],
    );
    let new = reroute_fixture(
        &[
            [-449.92, 604.87, 12.56],
            [-437.97, 605.21, 12.34],
            [-425.98, 605.42, 12.08],
            [-411.37, 605.29, 11.81],
            [-392.09, 604.08, 11.55],
            [-381.31, 603.19, 11.52],
            [-369.88, 601.75, 11.55],
            [-358.96, 599.69, 11.64],
            [-345.93, 596.34, 11.67],
            [-336.71, 593.86, 11.69],
            [-323.97, 589.66, 11.71],
            [-301.17, 582.67, 11.96],
            [-277.88, 576.31, 12.35],
            [-260.98, 571.76, 12.87],
            [-244.06, 567.34, 13.77],
            [-231.82, 564.20, 14.44],
            [-215.22, 560.10, 15.41],
            [-197.54, 556.13, 16.44],
            [-180.72, 552.65, 17.42],
            [-161.71, 549.35, 18.49],
            [-140.29, 546.03, 19.62],
            [-122.32, 543.48, 20.42],
            [-101.77, 541.04, 21.09],
            [-80.27, 539.11, 21.43],
            [-57.65, 537.65, 21.42],
            [-36.38, 536.72, 21.20],
            [-15.79, 536.08, 20.86],
            [5.32, 535.59, 20.30],
            [19.50, 535.29, 19.69],
            [28.30, 534.59, 19.25],
            [36.71, 533.77, 18.82],
            [43.30, 532.98, 18.50],
            [49.88, 531.77, 18.19],
            [57.08, 529.59, 17.86],
            [62.33, 527.43, 17.61],
            [69.99, 523.62, 17.21],
            [76.46, 517.72, 16.81],
            [82.81, 511.66, 16.32],
        ],
        &[(39, TurnKind::Keep, Side::Left)],
        [-1_776.00, 259.20, 2.40],
    );
    let said = recompute_between(old, new, [-440.47, 605.48, 12.97]);
    assert!(said.contains(&Event::Recompute), "{said:?}");
}

#[test]
fn a_route_the_game_moves_onto_the_next_lane_is_no_reroute() {
    // From a GTA 6 run: on a highway the game moved the route's first points 2 to 3 m and the guide said
    // "경로를 재탐색합니다" with the car still on it.
    let route = build(&[leg(0.0, 1_000.0), turn(90.0, 300.0)]);
    let mut next_lane = route.clone();
    next_lane.points.iter_mut().for_each(|p| p[0] += 3.0);
    let mut guide = Guide::new(book(&[]), limits());
    let mut said = Vec::new();
    let mut along = 0.0f32;
    for t in (0..30_000).step_by(TICK_MS as usize) {
        let k = (along / STEP_M) as usize;
        let shown = if t < 15_000 { &route } else { &next_lane };
        let ahead = Route { points: shown.points[k..].to_vec(), roads: shown.roads[k..].to_vec(), ..shown.clone() };
        let snap = Snapshot {
            time_ms: 1_000 + t,
            driving: true,
            pos: [0.0, along, 0.0],
            heading_deg: 0.0,
            speed: 12.0,
            route: RouteState::Ready(ahead),
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| s.event));
        along += 12.0 * TICK_MS as f32 / 1000.0;
    }
    assert!(!said.contains(&Event::Recompute), "{said:?}");
}

#[test]
fn a_turn_announced_before_a_detour_is_announced_again_after_the_reroute() {
    // From a GTA 6 run: past the cue of a turn the car left the route, the game rerouted it back, and the turn
    // got no cue on the way back to it. A second turn follows closely, so "이어서" names it.
    let route = build(&[leg(0.0, 400.0), turn(90.0, 60.0), turn(0.0, 300.0)]);
    let back = 17;
    let mut detour = trimmed(&route, back);
    detour.points.splice(0..0, [[50.0, 330.0, 0.0], [45.0, 335.0, 0.0]]);
    detour.roads.splice(0..0, [RoadPoint::default(); 2]);
    let mut guide = Guide::new(book(&[]), limits());
    let mut said = Vec::new();
    let mut along = 0.0f32;
    for t in (0..60_000).step_by(TICK_MS as usize) {
        let off = (30_000..33_000).contains(&t);
        let (pos, shown) = match off {
            true => ([50.0, 330.0, 0.0], detour.clone()),
            false => ([0.0, along, 0.0], trimmed(&route, (along / STEP_M) as usize)),
        };
        let snap = Snapshot {
            time_ms: 1_000 + t,
            driving: true,
            pos,
            heading_deg: 0.0,
            speed: 12.0,
            route: RouteState::Ready(shown),
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| (t, s.event, s.at_m, s.then.map(|n| n.event))));
        if !off && along < 330.0 || t >= 33_000 {
            along += 12.0 * TICK_MS as f32 / 1000.0;
        }
    }
    assert!(said.iter().any(|s| s.1 == Event::Recompute), "{said:?}");
    let at_turn = |s: &&(u32, Event, Option<u32>, Option<Event>)| {
        s.1 == Event::TurnLeft && s.2.is_none() && s.3 == Some(Event::TurnRight)
    };
    assert!(said.iter().filter(at_turn).any(|s| s.0 < 30_000), "{said:?}");
    assert!(said.iter().filter(at_turn).any(|s| s.0 >= 30_000), "{said:?}");
}

#[test]
fn a_turn_cue_is_not_repeated_when_the_game_recalculates_the_same_road() {
    // The game may return the road with its first points moved onto the next lane.
    let route = build(&[leg(0.0, 400.0), turn(90.0, 300.0)]);
    let mut guide = Guide::new(book(&[]), limits());
    let mut said = Vec::new();
    let mut along = 0.0f32;
    for t in (0..40_000).step_by(TICK_MS as usize) {
        let mut ahead = trimmed(&route, (along / STEP_M) as usize);
        if t >= 27_000 {
            ahead.points[1..3].iter_mut().for_each(|p| p[0] += 3.0);
        }
        let shown = match t {
            26_000..27_000 => RouteState::Calculating { dest: route.dest },
            _ => RouteState::Ready(ahead),
        };
        let snap = Snapshot {
            time_ms: 1_000 + t,
            driving: true,
            pos: [0.0, along, 0.0],
            heading_deg: 0.0,
            speed: 12.0,
            route: shown,
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| (t, s.event, s.at_m)));
        along = (along + 12.0 * TICK_MS as f32 / 1000.0).min(330.0);
    }
    let turn_cues = said.iter().filter(|s| s.1 == Event::TurnLeft && s.2.is_none()).count();
    assert_eq!(turn_cues, 1, "{said:?}");
}

#[test]
fn resnapping_a_standing_car_to_lanes_or_the_wrong_side_is_not_a_departure() {
    // From GTA 6 runs: the car stood off its route while the game moved the first points toward it, then drew the
    // route along the node line of another lane of the same road, 7.6 m over (c1-highway-a-run1, gt 128142).
    // Neither redraw changes where the route leads.
    let route = build(&[leg(0.0, 1_000.0), turn(90.0, 300.0)]);
    let mut lane = route.clone();
    lane.points.iter_mut().for_each(|p| p[0] += 7.6);
    let (road_12, road_27) = (lane.clone(), lane);
    let mut guide = Guide::new(book(&[]), limits());
    let mut said = Vec::new();
    let mut along = 0.0f32;
    for t in (0..45_000).step_by(TICK_MS as usize) {
        let k = (along / STEP_M) as usize;
        let (x, speed, shown) = match t {
            ..10_000 => (0.0, 12.0, trimmed(&route, k)),
            10_000..12_000 => (12.0, 0.0, trimmed(&route, k)),
            12_000..22_000 => {
                let mut resnapped = trimmed(&route, k);
                resnapped.points[..2].iter_mut().for_each(|p| p[0] += 4.0);
                (12.0, 0.0, resnapped)
            }
            22_000..25_000 => (12.0, 0.0, trimmed(&road_12, k)),
            25_000..32_000 => (12.0, 12.0, trimmed(&road_12, k)),
            32_000..34_000 => (27.0, 12.0, trimmed(&road_12, k)),
            _ => (27.0, 12.0, trimmed(&road_27, k)),
        };
        let snap = Snapshot {
            time_ms: 1_000 + t,
            driving: true,
            pos: [x, along, 0.0],
            heading_deg: 0.0,
            speed,
            route: RouteState::Ready(shown),
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| (t, s.event)));
        along += speed * TICK_MS as f32 / 1000.0;
    }
    assert!(!said.iter().any(|s| s.1 == Event::Recompute), "{said:?}");
}

#[test]
fn a_calculation_waits_for_the_replacement_route_before_announcing_a_reroute() {
    let route = build(&[leg(0.0, 1_000.0), turn(90.0, 300.0)]);
    let mut replacement = route.clone();
    replacement.points.iter_mut().for_each(|p| p[0] += 30.0);
    replacement.turns =
        Some(vec![GivenTurn { index: replacement.points.len() - 2, kind: TurnKind::Turn, side: Side::Right }]);
    let mut guide = Guide::new(book(&[]), limits());
    let mut said = Vec::new();
    for t in (0..20_000).step_by(TICK_MS as usize) {
        let shown = match t {
            10_000..12_000 | 13_000..15_000 => RouteState::Calculating { dest: route.dest },
            12_000..13_000 => RouteState::Ready(replacement.clone()),
            _ => RouteState::Ready(route.clone()),
        };
        let snap = Snapshot {
            time_ms: 1_000 + t,
            driving: true,
            pos: [30.0, 0.0, 0.0],
            heading_deg: 0.0,
            speed: 0.0,
            route: shown,
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| (t, s.event)));
    }
    assert!(said.iter().filter(|(t, e)| *t < 12_000 && *e == Event::Recompute).count() == 0, "{said:?}");
    assert!(said.iter().any(|(t, e)| *t == 12_000 && *e == Event::Recompute), "{said:?}");
}

#[test]
fn a_turn_cue_cuts_a_long_recompute_cue() {
    // From a GTA 6 run: a 9.9 s recompute cue played to its end while three left-turn cues went late.
    let route = build(&[leg(0.0, 120.0), turn(90.0, 300.0)]);
    let mut aside = route.clone();
    aside.points[..route.points.len() - 1].iter_mut().for_each(|p| p[0] += 30.0);
    let mut voice = book(&[]);
    voice.insert(phrase::RECOMPUTE, 9_900);
    let mut guide = Guide::new(voice, limits());
    let mut said = Vec::new();
    let mut along = 0.0f32;
    for t in (0..14_000).step_by(TICK_MS as usize) {
        let speed = if t < 2_000 { 0.0 } else { 12.0 };
        let k = (along / STEP_M) as usize;
        let shown = if t < 2_000 { &aside } else { &route };
        let ahead = Route { points: shown.points[k..].to_vec(), roads: shown.roads[k..].to_vec(), ..shown.clone() };
        let snap = Snapshot {
            time_ms: 1_000 + t,
            driving: true,
            pos: [0.0, along, 0.0],
            heading_deg: 0.0,
            speed,
            route: RouteState::Ready(ahead),
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| (t, s.event, s.at_m)));
        along += speed * TICK_MS as f32 / 1000.0;
    }
    let recompute = said.iter().find(|s| s.1 == Event::Recompute).expect("recompute cue").0;
    let turn = said.iter().find(|s| s.1 == Event::TurnLeft && s.2.is_none()).expect("turn cue").0;
    assert!(turn < recompute + 9_900, "{said:?}");
}

#[test]
fn start_cue_survives_a_wrong_way_warning_the_voice_cannot_say() {
    let route = Route {
        dest: [-100.0, 20.0, 0.0],
        points: vec![[0.0, 0.0, 0.0], [0.0, 20.0, 0.0], [-100.0, 20.0, 0.0]],
        roads: vec![RoadPoint::default(), RoadPoint { junction: true, ..RoadPoint::default() }, RoadPoint::default()],
        ..Route::default()
    };
    let mut voice = book_ms(1_000, &[phrase::U_TURN]);
    voice.insert(phrase::TURN_LEFT, 2_000);
    let mut guide = Guide::new(voice, limits());
    let mut said = Vec::new();
    for time_ms in (1_000..6_000).step_by(TICK_MS as usize) {
        // The turn's cue, said while the car still faces along the route, holds the start cue until the wrong-way
        // warning.
        let snap = Snapshot {
            time_ms,
            driving: true,
            pos: [0.0, 0.0, 0.0],
            heading_deg: if time_ms == 1_000 { 0.0 } else { 180.0 },
            speed: 5.0,
            route: RouteState::Ready(route.clone()),
            weather: Weather::Clear,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| s.event));
    }
    assert_eq!(said, [Event::TurnLeft, Event::Start]);
}

/// What the guide said while a car drove north from the start of `route` at `speed(ms)`, in `weather`, with the
/// route shown from `route_from_ms`, until it reached the first turn 340 m on.
fn drive_off(voice: Phrasebook, weather: Weather, route_from_ms: u32, speed: impl Fn(u32) -> f32) -> Vec<(u32, Say)> {
    let route = build(&[leg(0.0, 340.0), turn(90.0, 600.0)]);
    let mut guide = Guide::new(voice, limits());
    let mut said = Vec::new();
    let mut along = 0.0f32;
    for t in (0..60_000).step_by(TICK_MS as usize) {
        let shown = match t < route_from_ms {
            true => RouteState::None,
            false => RouteState::Ready(trimmed(&route, (along / STEP_M) as usize)),
        };
        let snap = Snapshot {
            time_ms: 1_000 + t,
            driving: true,
            pos: [0.0, along, 0.0],
            heading_deg: 0.0,
            speed: speed(t),
            route: shown,
            weather,
            limit: SpeedLimit::City,
        };
        said.extend(guide.step(&snap).say.map(|s| (t, s)));
        along += speed(t) * TICK_MS as f32 / 1000.0;
        if along > 340.0 {
            break;
        }
    }
    said
}

fn stage_said(said: &[(u32, Say)], event: Event, at_m: u32) -> bool {
    said.iter().any(|(_, s)| s.event == event && s.at_m == Some(at_m))
}

#[test]
fn a_long_greeting_leaves_the_first_turns_stage_cue_when_the_car_moves_off() {
    // GTA 6: an 11 s greeting while the car stood 320 m before the first turn ran the car under 300 m once it
    // moved off, and the "300m 앞" cue was dropped.
    let mut voice = book(&[]);
    voice.insert(phrase::START, 11_000);
    let said = drive_off(voice, Weather::Clear, 0, |t| if t < 4_000 { 0.0 } else { 9.0 });
    assert!(
        stage_said(&said, Event::TurnLeft, 330),
        "{:?}",
        said.iter().map(|s| (s.0, s.1.event, s.1.at_m)).collect::<Vec<_>>()
    );
}

#[test]
fn a_greeting_after_the_rain_warning_waits_for_the_first_turns_stage_cue() {
    // GTA 6 hurricane: the rain warning played as the route came, then the greeting took the speaker from the
    // "300m 앞" cue until the car was under 300 m.
    let mut voice = book(&[]);
    voice.insert(phrase::SLIPPERY_ROAD, 5_000);
    voice.insert(phrase::START, 9_000);
    let said = drive_off(voice, Weather::Rain, 2_000, |t| if t < 2_000 { 0.0 } else { 3.5 });
    let order: Vec<_> = said.iter().map(|s| (s.0, s.1.event, s.1.at_m)).collect();
    assert!(stage_said(&said, Event::TurnLeft, 330), "{order:?}");
    assert!(said.iter().any(|(_, s)| s.event == Event::Start), "{order:?}");
    for w in said.windows(2) {
        assert!(w[1].0 >= w[0].0 + w[0].1.duration_ms, "{:?} cut short: {order:?}", w[0].1.event);
    }
}

#[test]
fn a_turns_stage_cue_cuts_a_long_rain_warning_while_a_greeting_waits() {
    // The greeting ranks ahead of the stage cue; were only it asked whether to cut the rain warning, the
    // "300m 앞" cue would wait behind the warning until it was late.
    let mut voice = book(&[]);
    voice.insert(phrase::SLIPPERY_ROAD, 20_000);
    voice.insert(phrase::START, 9_000);
    let said = drive_off(voice, Weather::Rain, 2_000, |_| 9.0);
    let order: Vec<_> = said.iter().map(|s| (s.0, s.1.event, s.1.at_m)).collect();
    assert!(stage_said(&said, Event::TurnLeft, 330), "{order:?}");
    assert!(said.iter().any(|(_, s)| s.event == Event::Start), "{order:?}");
}

#[test]
fn a_short_greeting_does_not_take_the_place_of_the_stage_cue_that_cuts_the_rain_warning() {
    // The rain warning is cut only so the "300m 앞" cue is not late; a greeting ranked ahead of that cue that
    // would fit before it must not be what plays in its place.
    let mut voice = book(&[]);
    voice.insert(phrase::SLIPPERY_ROAD, 20_000);
    voice.insert(phrase::START, 1_000);
    let said = drive_off(voice, Weather::Rain, 2_000, |_| 9.0);
    let order: Vec<_> = said.iter().map(|s| (s.0, s.1.event, s.1.at_m)).collect();
    let rain = said.iter().position(|(_, s)| s.event == Event::Rain).expect("the rain warning plays");
    let after = said.get(rain + 1).map(|(_, s)| (s.event, s.at_m));
    assert_eq!(after, Some((Event::TurnLeft, Some(330))), "{order:?}");
    assert!(said.iter().any(|(_, s)| s.event == Event::Start), "{order:?}");
}

fn drive_with_config(route: &Route, book: &Phrasebook, d: Drive, config: GuideConfig) -> Vec<(f32, Say)> {
    let p = &route.points;
    let mut cum = vec![0.0];
    for w in p.windows(2) {
        cum.push(cum.last().unwrap() + ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt());
    }
    let total = *cum.last().unwrap();
    let mut guide = Guide::with_config(book.clone(), config);
    let mut said = Vec::new();
    let (mut along, mut time) = (0.0f32, 1_000u32);
    while along <= total + 30.0 {
        let a = along.min(total);
        let k = cum.partition_point(|&c| c <= a).clamp(1, p.len() - 1) - 1;
        let t = (a - cum[k]) / (cum[k + 1] - cum[k]);
        let pos: V3 = [p[k][0] + (p[k + 1][0] - p[k][0]) * t, p[k][1] + (p[k + 1][1] - p[k][1]) * t, p[k][2]];
        let heading_deg = (-(p[k + 1][0] - p[k][0])).atan2(p[k + 1][1] - p[k][1]).to_degrees();
        let snap = Snapshot {
            time_ms: time,
            driving: true,
            pos,
            heading_deg,
            speed: d.speed,
            route: if a < total { RouteState::Ready(trimmed(route, k)) } else { RouteState::None },
            weather: d.weather_after.filter(|&(_, m)| a >= m).map_or(Weather::Clear, |(w, _)| w),
            limit: d.limit,
        };
        if let Some(s) = guide.step(&snap).say {
            said.push((a, s));
        }
        along += d.speed * TICK_MS as f32 / 1000.0;
        time += TICK_MS;
    }
    said
}

#[test]
fn custom_stages_fire_longer_distance_cues_without_overstating_remaining() {
    const LARGE_FAST: &[(u32, Stage)] =
        &[(2_100, Stage::Far), (1_100, Stage::Middle), (650, Stage::Near), (330, Stage::Near)];
    const LARGE_CITY: &[(u32, Stage)] = &[(1_100, Stage::Far), (550, Stage::Middle), (330, Stage::Near)];
    let config = GuideConfig {
        limits: limits(),
        stages: Stages {
            fast: LARGE_FAST,
            city: LARGE_CITY,
            context: &[(550, Stage::Near)],
            curve: &[(330, Stage::Near)],
        },
        camera_mode: CameraMode::ExplicitOnly,
    };
    let route = build(&[fast(leg(0.0, 2_500.0)), turn(90.0, 400.0)]);
    let said: Vec<Say> = drive_with_config(&route, &book(&[]), CITY, config).into_iter().map(|(_, s)| s).collect();
    let turn_stages: Vec<Option<u32>> = said.iter().filter(|s| s.event == Event::ExitLeft).map(|s| s.at_m).collect();
    assert_eq!(turn_stages, [Some(2_100), Some(1_100), Some(650), Some(330), None]);
    for s in &said {
        if let (Some(named), Some(rem)) = (s.utterance.distance_m(), s.remaining_m) {
            assert!(named as f32 <= rem + 1.0, "said {named}m with {rem:.1}m left");
        }
    }
}

#[test]
fn explicit_camera_mode_ignores_synthetic_signal_cells_and_announces_real_cameras() {
    // -60,-60 lies outside Crime and Consequence camera cells; ExplicitOnly announces it anyway.
    let route = signalled_route(-60.0);
    assert!(!has_camera(route.signals[0].at));
    assert!(!drive(&route, &book(&[]), CITY).iter().any(|(_, s)| s.event == Event::RedLightCamera));

    let config = GuideConfig { limits: limits(), stages: Stages::GTA4, camera_mode: CameraMode::ExplicitOnly };
    let said = drive_with_config(&route, &book(&[]), CITY, config);
    let cams: Vec<V3> =
        said.iter().filter(|(_, s)| s.event == Event::RedLightCamera).map(|(_, s)| s.node.unwrap()).collect();
    assert_eq!(cams, [route.signals[0].at]);
}

#[test]
fn custom_freeways_extend_highway_rule_without_breaking_street_type_exclusions() {
    let custom = ["Vice Beach Causeway", "I-97"];
    assert!(is_highway_with("Vice Beach Causeway", &custom));
    assert!(is_highway_with("I-97", &custom));
    assert!(is_highway_with("Leonida Expressway", &custom));
    assert!(!is_highway_with("Expressway Street North", &custom));
    assert!(!is_highway_with("Bridge Lane", &custom));
    assert!(!is_highway_with("Union Drive East", &custom));
}
