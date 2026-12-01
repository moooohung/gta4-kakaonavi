//! Drives a car along made-up routes through the guide and checks what it says, phrase by phrase: compound
//! turns, the straight-on cue, the distance stages, the road-context, fog and speeding cues, and how a voice
//! that lacks phrases still speaks.

use navpack::{Event, effect, phrase};
use pqpnavi::guide::{Crossing, Guide, Limits, Phrasebook, RoadPoint, Route, RouteState, Say, Snapshot, V3};

const STEP_M: f32 = 20.0;
const TICK_MS: u32 = 100;
const PHRASE_MS: u32 = 800;

/// A voice with every phrase the guide uses except `missing`, each `ms` long.
fn book_ms(ms: u32, missing: &[u16]) -> Phrasebook {
    (100..=110)
        .chain(200..=203)
        .chain(300..=340)
        .chain(900..=907)
        .chain([1001, 1003, 2106])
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
    foggy_after_m: Option<f32>,
}

const CITY: Drive = Drive { speed: 12.0, foggy_after_m: None };

fn limits() -> Limits {
    Limits::from_kmh(80, 110)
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
        let trimmed = Route {
            dest: route.dest,
            points: p[k..].to_vec(),
            roads: route.roads[k..].to_vec(),
            crossings: route
                .crossings
                .iter()
                .filter(|c| c.seg >= k)
                .map(|c| Crossing { seg: c.seg - k, ..*c })
                .collect(),
        };
        let snap = Snapshot {
            time_ms: time,
            driving: true,
            pos,
            heading_deg,
            speed: d.speed,
            route: if a < total { RouteState::Ready(trimmed) } else { RouteState::None },
            foggy: d.foggy_after_m.is_some_and(|m| a >= m),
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
    let said = drive(&route, &book(&[]), Drive { speed: 20.0, foggy_after_m: None });
    assert_eq!(phrases(&said, Event::TurnRight), [vec![104, 301], vec![102, 301], vec![101, 301]]);
}

#[test]
fn turn_on_a_fast_road_gets_the_fast_stages() {
    let route = build(&[fast(leg(0.0, 1_600.0)), fast(turn(-90.0, 200.0))]);
    let said = drive(&route, &book(&[]), Drive { speed: 25.0, foggy_after_m: None });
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
    // The route appears 390 m before the turn: the 550 m stage could only say "300m 앞", which the 330 m
    // stage says moments later.
    let route = build(&[leg(0.0, 390.0), turn(90.0, 300.0)]);
    let said = drive(&route, &book(&[]), CITY);
    assert_eq!(phrases(&said, Event::TurnLeft), [vec![102, 300], vec![101, 300]]);
}

#[test]
fn close_second_turn_is_announced_with_and_then() {
    let route = build(&[leg(0.0, 600.0), turn(90.0, 60.0), turn(0.0, 400.0)]);
    let said = drive(&route, &book(&[]), CITY);
    let e = events(&said);
    let i = e.iter().position(|&x| x == (Event::AndThenTurnRight, None)).expect("no and-then cue");
    assert_eq!(e[i - 1].0, Event::TurnLeft, "{e:?}");
    assert_eq!(said[i].1.utterance.ids(), [100, 301]);
    assert!(said[i].0 < 600.0, "and-then cue after the first turn: {e:?}");
}

#[test]
fn close_second_turn_without_and_then_gets_its_own_cue_before_the_first() {
    let route = build(&[leg(0.0, 600.0), turn(90.0, 60.0), turn(0.0, 400.0)]);
    let said = drive(&route, &book(&[phrase::AND_THEN]), CITY);
    assert!(
        said_before(&said, Event::TurnLeft, 600.0) && said_before(&said, Event::TurnRight, 660.0),
        "{:?}",
        events(&said)
    );
    assert!(!said.iter().any(|(_, s)| s.event.and_then_of().is_some()));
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
    let said = drive(&route, &book(&[]), Drive { speed: 25.0, foggy_after_m: None });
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

fn grade_separated(route_z: f32, other_z: f32) -> Route {
    let ramp = |z| Leg { z, ..leg(0.0, 100.0) };
    let mut route = build(&[leg(0.0, 400.0), ramp(route_z * 0.5), ramp(route_z), ramp(route_z * 0.5), leg(0.0, 400.0)]);
    let seg = route.points.iter().position(|p| p[1] >= 650.0).unwrap();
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
fn fog_setting_in_is_announced_once() {
    let route = build(&[leg(0.0, 1_500.0)]);
    let said = drive(&route, &book(&[]), Drive { speed: 12.0, foggy_after_m: Some(300.0) });
    let fog: Vec<f32> = said.iter().filter(|(_, s)| s.event == Event::Fog).map(|(a, _)| *a).collect();
    assert_eq!(fog.len(), 1, "{fog:?}");
    assert!(fog[0] >= 300.0);
}

#[test]
fn speeding_is_announced_above_the_road_limit_only() {
    let speeding = |route: &Route, speed| {
        drive(route, &book(&[]), Drive { speed, foggy_after_m: None }).iter().any(|(_, s)| s.event == Event::Speeding)
    };
    let city = build(&[leg(0.0, 1_500.0)]);
    assert!(speeding(&city, 30.0));
    assert!(!speeding(&city, 20.0));
    assert!(!speeding(&build(&[fast(leg(0.0, 1_500.0))]), 28.0));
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
            foggy: false,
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
fn greeting_is_cut_only_when_its_audio_would_make_the_turn_cue_late() {
    // The 550 m cue is late below 385 m (70 % of its stage). At 10 m/s a 10 s greeting covers 100 m, and the
    // pause after it 2.5 m more: from 486 m only that pause would make the cue late, from 484 m the audio does.
    let next = |remaining_m| greeting_drive(remaining_m, 10_000, |_| 10.0)[1];
    let (t, ..) = next(486.0);
    assert!(t >= 10_000, "{t}");
    let (t, event, at_m) = next(484.0);
    assert!(t < 10_000, "{t}");
    assert_eq!((event, at_m), (Event::TurnRight, Some(550)));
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
    // The 550 m destination stage comes due 60 m before the turn, too close to finish before its turn cue.
    let route = build(&[leg(0.0, 600.0), turn(90.0, 490.0)]);
    let said = drive(&route, &book_ms(1_300, &[]), Drive { speed: 14.5, foggy_after_m: None });
    let around_turn: Vec<(Event, Option<u32>)> =
        said.iter().filter(|(a, _)| (500.0..620.0).contains(a)).map(|(_, s)| (s.event, s.at_m)).collect();
    assert_eq!(around_turn, [(Event::TurnLeft, None), (Event::Destination, Some(550))]);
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
        let snap = Snapshot {
            time_ms,
            driving: true,
            pos: [0.0, 0.0, 0.0],
            heading_deg: 180.0,
            speed: 5.0,
            route: RouteState::Ready(route.clone()),
            foggy: false,
        };
        said.extend(guide.step(&snap).say.map(|s| s.event));
    }
    assert_eq!(said, [Event::TurnLeft, Event::Start]);
}
