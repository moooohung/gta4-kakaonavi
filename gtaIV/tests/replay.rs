//! Replays route snapshots recorded in game (`tests/data`, AI-driven runs) through the guide in voices of
//! each phrase coverage the app's voices have, and checks the composed cues against the car's actual turns,
//! the curves it drove and how each run ended. The voices are phrasebooks read from the app's archives
//! (`tests/data/voices/<voice id>.tsv`: phrase id, longest take in ms), so no audio is needed.

use navpack::{Event, effect, phrase};
use pqpnavi::replay::{Said, Session, evaluate};
use pqpnavi_core::guide::{DEFAULT_HIGHWAY_SPEED_LIMIT_KMH, DEFAULT_SPEED_LIMIT_KMH, Limits, Phrasebook, V3, dist2d};
use std::path::Path;

/// 여성 (every phrase), 뽀로로 (alternate takes, long greetings) and `SPARSE`. Every shipped voice has every
/// phrase the composition uses, so the sparse voice is 여성 without some of them.
const VOICES: [&str; 3] = ["snd_default_woman_kor", "20150514-00033", SPARSE];
const SPARSE: &str = "sparse";
/// No "잠시 후", "전방에", "직진입니다", tunnel, speed-limit, red-light camera, toll or lane phrase.
const SPARSE_MISSING: [u16; 9] = [
    phrase::SOON,
    200,
    phrase::STRAIGHT,
    phrase::ENTER_TUNNEL,
    phrase::CHECK_SPEED_LIMIT,
    phrase::RED_LIGHT_CAMERA,
    phrase::TOLL,
    phrase::LEFT_LANES,
    phrase::RIGHT_LANES,
];

fn load(root: &Path, id: &str) -> Phrasebook {
    if id == SPARSE {
        let mut voice = load(root, "snd_default_woman_kor");
        SPARSE_MISSING.iter().for_each(|p| _ = voice.remove(p));
        return voice;
    }
    let mut voice: Phrasebook = std::fs::read_to_string(root.join("tests/data/voices").join(format!("{id}.tsv")))
        .unwrap()
        .lines()
        .filter_map(|l| {
            let (id, ms) = l.split_once('\t')?;
            Some((id.parse().ok()?, ms.parse().ok()?))
        })
        .collect();
    // The shared effects (the app's snd_0, snd_3 and snd_5).
    voice.extend([(effect::ALARM, 760), (effect::START, 1540), (effect::LAST_STAGE, 630)]);
    voice
}

fn sessions(root: &Path) -> Vec<Session> {
    let mut paths: Vec<_> = std::fs::read_dir(root.join("tests/data"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "log"))
        .collect();
    paths.sort();
    paths.iter().map(|p| Session::parse(&std::fs::read_to_string(p).unwrap())).collect()
}

#[test]
fn cues_match_the_turns_the_car_took_in_every_voice() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sessions = sessions(root);
    assert!(!sessions.is_empty());
    let mut failures = Vec::new();
    let mut checked = 0;
    for id in VOICES {
        let voice = load(root, id);
        for (i, session) in sessions.iter().enumerate() {
            let (said, _) = session.replay(&voice);
            let report = evaluate(session, &|_| &voice, &said);
            println!("#### {id} session {i}");
            for line in &report.lines {
                println!("{line}");
            }
            checked += report.turns_checked;
            failures.extend(report.failures.into_iter().map(|f| format!("{id} session {i}: {f}")));
        }
    }
    assert!(checked > 0, "no announced junction was driven through");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn all_said(root: &Path, id: &str) -> Vec<Said> {
    let voice = load(root, id);
    sessions(root).iter().flat_map(|s| s.replay(&voice).0).collect()
}

#[test]
fn the_reroute_news_waits_out_a_turn_it_would_make_late_and_is_heard_whole() {
    // Session 1796119728 run 1, ROUTE line 3357: the replacement was ready with its right turn 66 m away, too close
    // for the turn cue to wait for the reroute news. Saying the news first had the turn cut it 16 ms in.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let session = Session::parse(&std::fs::read_to_string(root.join("tests/data/session-1796119728.log")).unwrap());
    let (said, _) = session.replay(&load(root, "snd_default_woman_kor"));
    let after_ready: Vec<_> =
        said.iter().filter(|s| s.run == 1 && s.time_ms >= 3_109_106).take(3).map(|s| (s.time_ms, s.say)).collect();
    let [(turn_at, turn), (news_at, news), (next_at, _)] = after_ready[..] else { panic!("{after_ready:?}") };
    assert_eq!((turn_at, turn.event), (3_109_122, Event::TurnRight));
    assert_eq!(news.event, Event::Recompute);
    assert!(news_at >= turn_at + turn.duration_ms, "the news cut the turn: {after_ready:?}");
    assert!(next_at >= news_at + news.duration_ms, "the news was cut: {after_ready:?}");
}

#[test]
fn a_replacement_that_only_drops_the_passed_point_says_no_reroute() {
    // Session 1796222093 run 5, ROUTE line 27483: the car stood 7.1 m off a route whose replacement only dropped
    // its first, passed point and kept the same 21 points on.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let session = Session::parse(&std::fs::read_to_string(root.join("tests/data/session-1796222093.log")).unwrap());
    for id in VOICES {
        let (said, _) = session.replay(&load(root, id));
        let rerouted: Vec<_> = said
            .iter()
            .filter(|s| s.run == 5 && (3_771_000..3_790_000).contains(&s.time_ms) && s.say.event == Event::Recompute)
            .map(|s| s.time_ms)
            .collect();
        assert!(rerouted.is_empty(), "{id}: {rerouted:?}");
    }
}

#[test]
fn every_completed_run_gets_its_start_greeting() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for id in VOICES {
        let voice = load(root, id);
        for (i, session) in sessions(root).iter().enumerate() {
            let (said, _) = session.replay(&voice);
            for run in session.ends.iter().filter(|e| e.reason == "arrived").map(|e| e.run) {
                assert!(said.iter().any(|s| s.run == run && s.say.event == Event::Start), "{id} session {i} run {run}");
            }
        }
    }
}

#[test]
fn every_phrase_spoken_is_one_the_voice_has() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for id in VOICES {
        let voice = load(root, id);
        for s in all_said(root, id) {
            assert!(s.say.utterance.ids().iter().all(|p| voice.contains_key(p)), "{id}: {:?}", s.say);
        }
    }
}

#[test]
fn korean_voice_composes_distance_and_soon() {
    let said = all_said(Path::new(env!("CARGO_MANIFEST_DIR")), "snd_default_woman_kor");
    let turns: Vec<&[u16]> =
        said.iter().filter(|s| s.say.event == Event::TurnLeft).map(|s| s.say.utterance.ids()).collect();
    assert!(turns.contains(&[effect::LAST_STAGE, phrase::SOON, phrase::TURN_LEFT].as_slice()), "{turns:?}");
    let staged = |t: &&[u16]| phrase::DISTANCES.iter().any(|d| d.1 == t[0]) && t[1] == phrase::TURN_LEFT;
    assert!(turns.iter().any(staged), "{turns:?}");
    // A close next maneuver ends the first one's cue: "이어서" then that maneuver.
    let chained = |t: &&[u16]| t.windows(2).any(|w| w[0] == phrase::AND_THEN && w[1] >= phrase::TURN_LEFT);
    assert!(turns.iter().any(chained), "{turns:?}");
    let starts: Vec<&[u16]> =
        said.iter().filter(|s| s.say.event == Event::Start).map(|s| s.say.utterance.ids()).collect();
    assert!(!starts.is_empty() && starts.iter().all(|s| *s == [effect::START, phrase::START]), "{starts:?}");
}

#[test]
fn sparse_voice_says_bare_maneuvers_at_the_turn_and_skips_what_it_cannot_say() {
    let said = all_said(Path::new(env!("CARGO_MANIFEST_DIR")), SPARSE);
    assert!(said.iter().all(|s| s.say.event != Event::Tunnel));
    let at_turn: Vec<&[u16]> = said
        .iter()
        .filter(|s| s.say.event == Event::TurnLeft && s.say.at_m.is_none())
        .map(|s| s.say.utterance.ids())
        .collect();
    let own = |t: &&[u16]| t.iter().take_while(|&&p| p != phrase::AND_THEN).copied().collect::<Vec<u16>>();
    assert!(
        !at_turn.is_empty() && at_turn.iter().all(|t| own(t).ends_with(&[phrase::TURN_LEFT]) && own(t).len() <= 2),
        "{at_turn:?}"
    );
    assert!(said.iter().filter(|s| s.say.at_m.is_some()).all(|s| s.say.utterance.distance_m().is_some()));
}

/// The fork phrases the recorded drives' road data proves, each with the crossing it is said for:
/// - "왼쪽 직진입니다" at Munsee Ave (session-1796193929, a crossing of two nodes 11 m apart from 999.0,102.5): a
///   road splits off 55° to the right and the route carries on at 2°.
/// - "왼쪽 지하차도로 진입하세요" at 1128.4,-335.2 (sessions 1796112557 and 1796113736, run 4): the route bends 30°
///   left there, and its branch dips from 17.2 m to 8.8 m under a road at 19.5 m 110 m on, with no junction
///   between. Run 1 drives the same crossing the other way and stays level, so it gets no fork phrase.
/// - "왼쪽 고가도로 옆길입니다" at 1487.8,-326.8 (session-1796222093 run 5): the route keeps left on a level road
///   (the car stays at 13.8 m), while the other branch, farther right, climbs from 13.4 m to 25.7 m over a road at
///   13.5 m.
/// - "오른쪽 고가도로로 진입하세요" at 1754.4,884.6 and 2251.5,573.4 (session-1796222093 runs 2 and 4): the route's
///   branch climbs over a road, and the car with it (to 22 m and 12 m).
/// - "오른쪽 지하차도로 진입하세요" at 2070.0,287.5 (session-1796222093 run 2): the route's branch dips under a road,
///   and the car from 18.9 m to 11 m.
const FORKS: [(u16, [f32; 2]); 6] = [
    (333, [999.0, 102.5]),
    (350, [1128.4, -335.2]),
    (347, [1487.8, -326.8]),
    (348, [1754.4, 884.6]),
    (348, [2251.5, 573.4]),
    (352, [2070.0, 287.5]),
];

#[test]
fn fork_phrases_are_said_where_the_roads_prove_the_fork_and_nowhere_else() {
    let said = all_said(Path::new(env!("CARGO_MANIFEST_DIR")), "snd_default_woman_kor");
    // The roads beside or into a tunnel, overpass or underpass, and the branches kept straight on.
    let fork = |p: &&u16| matches!(**p, 309 | 311 | 333 | 334 | 341..=353);
    let mut heard = Vec::new();
    for s in &said {
        let phrases: Vec<u16> = s.say.utterance.phrases().collect();
        // The words after "이어서" name the next maneuver, at its own place.
        let split = phrases.iter().position(|&p| p == phrase::AND_THEN).unwrap_or(phrases.len());
        let (own, then) = phrases.split_at(split);
        for (words, node) in [(own, s.say.node), (then, s.say.then.map(|t| t.node))] {
            heard.extend(words.iter().filter(fork).map(|&p| (p, node.unwrap())));
        }
    }
    for &(p, node) in &heard {
        let place = FORKS.iter().find(|(want, at)| *want == p && (at[0] - node[0]).hypot(at[1] - node[1]) < 12.0);
        assert!(place.is_some(), "phrase {p} said for {node:?}");
    }
    for (p, at) in FORKS {
        assert!(heard.iter().any(|h| h.0 == p), "phrase {p} not said for {at:?}");
    }
}

#[test]
fn a_street_level_beneath_an_elevated_road_is_no_underpass() {
    // Session 1796112557 run 1 drives level under the road 38 m above 1128.4,-335.2, its route starting less than
    // 120 m before the crossing as the GPS redraws it from the car.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let session = Session::parse(&std::fs::read_to_string(root.join("tests/data/session-1796112557.log")).unwrap());
    let (said, dropped) = session.replay(&load(root, "snd_default_woman_kor"));
    let under: Vec<[f32; 3]> = said
        .iter()
        .chain(&dropped)
        .filter(|s| s.run == 1 && s.say.event == Event::Underpass)
        .filter_map(|s| s.say.node.filter(|n| (n[0] - 1128.4).hypot(n[1] + 335.2) < 30.0))
        .collect();
    assert!(under.is_empty(), "{under:?}");
}

#[test]
fn road_data_cues_are_said_by_voices_with_their_phrases_only() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // The drive with road data was recorded with a 50 km/h city limit in PqpNavi.ini.
    let limits = Limits::from_kmh(50, 110);
    let cues = |id| {
        let voice = load(root, id);
        sessions(root)
            .iter()
            .flat_map(|s| s.replay_with(&voice, limits).0)
            .filter(|s| {
                matches!(
                    s.say.event,
                    Event::RedLightCamera | Event::Toll | Event::LaneLeft | Event::LaneRight | Event::Speeding
                )
            })
            .map(|s| (s.say.event, *s.say.utterance.ids().last().unwrap()))
            .collect::<Vec<_>>()
    };
    let korean = cues("snd_default_woman_kor");
    let expected = [
        (Event::RedLightCamera, phrase::RED_LIGHT_CAMERA),
        (Event::Toll, phrase::TOLL),
        (Event::Speeding, phrase::CHECK_SPEED_LIMIT),
    ];
    for cue in expected {
        assert!(korean.contains(&cue), "{cue:?} not in {korean:?}");
    }
    assert!(
        korean.contains(&(Event::LaneLeft, phrase::LEFT_LANES))
            || korean.contains(&(Event::LaneRight, phrase::RIGHT_LANES)),
        "{korean:?}"
    );
    assert_eq!(cues(SPARSE), []);
}

/// A car within this of a junction's node drove through the junction.
const THROUGH_M: f32 = 20.0;

#[test]
fn every_red_light_camera_the_car_drives_through_chimes_once_there() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut through_cameras = 0;
    // 뽀로로 at the default limits passes a camera while the toll cue after it holds the speaker.
    let default = Limits::from_kmh(DEFAULT_SPEED_LIMIT_KMH, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH);
    let drives = [("snd_default_woman_kor", Limits::from_kmh(50, 110)), ("20150514-00033", default)];
    let sessions = sessions(root);
    for (id, limits) in drives {
        let voice = load(root, id);
        for (i, session) in sessions.iter().enumerate() {
            let (said, dropped) = session.replay_with(&voice, limits);
            let warnings = || said.iter().chain(&dropped).filter(|s| s.say.event == Event::RedLightCamera);
            let mut cameras: Vec<(u32, V3)> = warnings().filter_map(|s| Some((s.run, s.say.node?))).collect();
            cameras.dedup();
            for &(run, node) in &cameras {
                let through = session.ticks.iter().any(|t| t.run == run && dist2d(t.snap.pos, node) < THROUGH_M);
                let at = |s: &&Said| s.run == run && s.say.event == Event::Alarm && s.say.node == Some(node);
                let chimes: Vec<&Said> = said.iter().filter(at).collect();
                // A chime the speaker never frees up for is dropped only on the car's last step within 100 m.
                let given_up = dropped.iter().filter(at).all(|d| d.say.remaining_m.is_some_and(|r| r <= -90.0));
                let heard = chimes.len() + dropped.iter().filter(at).count();
                assert!(given_up && heard == usize::from(through), "{id} session {i} run {run} camera {node:?}");
                for c in chimes {
                    assert_eq!(c.say.utterance.ids(), [effect::ALARM]);
                    assert!(c.say.remaining_m.is_some_and(|r| r <= 0.0 && r > -100.0), "{:?}", c.say);
                }
                through_cameras += usize::from(through);
            }
            for c in said.iter().filter(|s| s.say.event == Event::Alarm) {
                assert!(cameras.iter().any(|&(run, node)| c.run == run && c.say.node == Some(node)), "{:?}", c.say);
            }
        }
    }
    assert!(through_cameras > 0);
}

#[test]
fn the_last_stage_chime_opens_only_cues_at_the_routes_guide_points_and_not_the_arrival() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut safety_soon = 0;
    for id in VOICES {
        for s in all_said(root, id) {
            let ids = s.say.utterance.ids();
            let safety = matches!(
                s.say.event,
                Event::RedLightCamera
                    | Event::RailCrossing
                    | Event::SteepGrade
                    | Event::RestArea
                    | Event::LastRestArea
                    | Event::AlternativeRoute
            );
            assert!(!(safety && ids.contains(&effect::LAST_STAGE)), "{id}: {:?}", s.say);
            safety_soon += usize::from(safety && ids.contains(&phrase::SOON));
            if s.say.event == Event::Arrive {
                assert!(ids.iter().all(|&p| p < effect::EFFECT_BASE), "{id}: {:?}", s.say);
            }
        }
    }
    assert!(safety_soon > 0);
}

#[test]
fn speeding_warning_is_said_only_by_voices_with_the_speed_limit_phrase() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // The test drives ran at about 58 km/h; a 40 km/h limit makes them speed.
    let slow = Limits::from_kmh(40, 60);
    let warnings = |id| {
        let voice = load(root, id);
        sessions(root)
            .iter()
            .flat_map(|s| s.replay_with(&voice, slow).0)
            .filter(|s| s.say.event == Event::Speeding)
            .map(|s| s.say.utterance.ids().to_vec())
            .collect::<Vec<_>>()
    };
    let korean = warnings("snd_default_woman_kor");
    assert!(!korean.is_empty() && korean.iter().all(|w| *w == [phrase::CHECK_SPEED_LIMIT]), "{korean:?}");
    assert!(warnings(SPARSE).is_empty());
}
