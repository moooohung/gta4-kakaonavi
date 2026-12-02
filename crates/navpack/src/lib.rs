//! PqpNavi voices: the KakaoNavi app's voice archives, and how guidance is composed from their phrases.
//!
//! A voice is one `.dlc` archive from the app: a big-endian u16 entry count, then one 10-byte entry per phrase
//! (u16 phrase id, u32 offset, u32 size), then the MP3 data. Every voice uses the same phrase ids; id 0 is a
//! stray file the app's packer swept in. In character voices, ids 10000, 20000 and 30000 above a phrase are
//! other takes of it.
//!
//! Guidance is composed the way the app composes it: `[attention] [distance] [location] [side] maneuver [lane]
//! [이어서 [location] [side] maneuver]`, each part one phrase, in the take the cue's stage picks. A voice that
//! lacks a take says the phrase's own; a voice that lacks a phrase gets a substitute from the same voice or loses
//! an optional part; a cue whose maneuver phrase is missing is not said.

use std::collections::HashMap;

macro_rules! events {
    ($($(#[$doc:meta])* $variant:ident = $name:literal,)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Event {
            $($(#[$doc])* $variant,)*
        }

        impl Event {
            pub const ALL: &[Event] = &[$(Event::$variant,)*];

            /// The event's name in logs.
            pub fn name(self) -> &'static str {
                match self {
                    $(Event::$variant => $name,)*
                }
            }

            pub fn from_name(name: &str) -> Option<Event> {
                Event::ALL.iter().copied().find(|e| e.name() == name)
            }
        }
    };
}

events! {
    /// A route was set.
    Start = "start",
    /// The car moved off for the first time without a route (KakaoNavi's 안전운전).
    SafeStart = "safe_start",
    /// Distance stages to the destination.
    Destination = "destination",
    Arrive = "arrive",
    /// The car left the route; a new one is calculated.
    Recompute = "recompute",
    TurnLeft = "turn_left",
    TurnRight = "turn_right",
    KeepLeft = "keep_left",
    KeepRight = "keep_right",
    /// The route turns back, or the car drives against it.
    UTurn = "u_turn",
    /// Leaving a highway to the left or right.
    ExitLeft = "exit_left",
    ExitRight = "exit_right",
    /// Joining a highway.
    HighwayEnter = "highway_enter",
    /// Leaving one highway for another at a junction, on the road to the left or right ("분기점에서").
    HighwayChangeLeft = "highway_change_left",
    HighwayChangeRight = "highway_change_right",
    /// Joining an urban expressway (도시고속도로), and leaving one to the left or right.
    CitywayEnter = "cityway_enter",
    CitywayExitLeft = "cityway_exit_left",
    CitywayExitRight = "cityway_exit_right",
    /// Leaving a rotary or a roundabout by the exit at the clock hour of the cue's detail.
    Rotary = "rotary",
    Roundabout = "roundabout",
    /// Leaving a junction of many roads by the road at the clock hour of the cue's detail.
    Direction = "direction",
    /// Keeping straight on the left or right branch where the road forks.
    StraightLeft = "straight_left",
    StraightRight = "straight_right",
    /// A road that splits in two and joins again.
    JoinAfterBranch = "join_after_branch",
    /// A left turn without its own signal (비보호 좌회전).
    UnprotectedLeft = "unprotected_left",
    /// Another route the game shows leaves this one ahead.
    AlternativeRoute = "alternative_route",
    /// The guide has the car's position for the first time.
    GpsConnected = "gps_connected",
    /// After a maneuver (or the start) when the next instruction is far away.
    ContinueStraight = "continue_straight",
    SharpCurve = "sharp_curve",
    /// The route runs under water, or takes a road into or beside a tunnel where the road forks.
    Tunnel = "tunnel",
    /// The route climbs over another road, or takes a road onto or beside an overpass where the road forks.
    Overpass = "overpass",
    /// The route dips under another road, or takes a road into or beside an underpass where the road forks.
    Underpass = "underpass",
    /// The route climbs or comes down steeply ahead.
    SteepGrade = "steep_grade",
    /// Fog set in while driving.
    Fog = "fog",
    /// Rain set in while driving, so the road is slippery.
    Rain = "rain",
    /// The car is above the speed limit for its road.
    Speeding = "speeding",
    /// A signal-controlled junction ahead has a red-light camera.
    RedLightCamera = "red_light_camera",
    /// The route passes a toll booth ahead; at the booth, its fare where the route knows it.
    Toll = "toll",
    /// The route crosses a railway at the level of the road.
    RailCrossing = "rail_crossing",
    /// The route passes a rest area, or the last one before the destination.
    RestArea = "rest_area",
    LastRestArea = "last_rest_area",
    /// The road narrows ahead.
    RoadNarrows = "road_narrows",
    /// A climbing lane begins ahead.
    ClimbingLane = "climbing_lane",
    /// It rains, and the road ahead floods in rain.
    FloodProne = "flood_prone",
    /// The next maneuver, to the left or right, is taken from those lanes.
    LaneLeft = "lane_left",
    LaneRight = "lane_right",
    /// The car reaches a red-light camera: the app's chime alone.
    Alarm = "alarm",
}

/// Phrase ids shared by every voice.
pub mod phrase {
    pub const AND_THEN: u16 = 100;
    /// "잠시 후".
    pub const SOON: u16 = 101;
    /// "300m 앞" to "900m 앞" are 102 to 108 in steps of 100 m; then "1km 앞" and "2km 앞".
    pub const DISTANCES: [(u32, u16); 9] =
        [(2000, 110), (1000, 109), (900, 108), (800, 107), (700, 106), (600, 105), (500, 104), (400, 103), (300, 102)];
    pub const LEFT_SIDE: u16 = 201;
    pub const RIGHT_SIDE: u16 = 202;
    /// "분기점에서", "로터리에서", "회전교차로에서".
    pub const AT_JUNCTION: u16 = 203;
    pub const AT_ROTARY: u16 = 204;
    pub const AT_ROUNDABOUT: u16 = 205;
    pub const TURN_LEFT: u16 = 300;
    pub const TURN_RIGHT: u16 = 301;
    pub const U_TURN: u16 = 302;
    pub const LEFT_ROAD: u16 = 303;
    pub const RIGHT_ROAD: u16 = 304;
    pub const HIGHWAY_ENTRANCE: u16 = 305;
    pub const HIGHWAY_EXIT: u16 = 306;
    pub const CITYWAY_ENTRANCE: u16 = 307;
    pub const CITYWAY_EXIT: u16 = 308;
    /// "고가도로 옆길입니다".
    pub const BESIDE_OVERPASS: u16 = 309;
    pub const ENTER_OVERPASS: u16 = 310;
    /// "지하차도 옆길입니다".
    pub const BESIDE_UNDERPASS: u16 = 311;
    pub const ENTER_UNDERPASS: u16 = 312;
    pub const STRAIGHT_TO_NEXT: u16 = 313;
    pub const NEAR_DESTINATION: u16 = 314;
    /// "1시 방향입니다" to "12시 방향입니다": hour `h` is `CLOCK[h - 1]`.
    pub const CLOCK: [u16; 12] = [321, 322, 323, 324, 325, 326, 327, 328, 329, 330, 331, 332];
    /// "왼쪽 직진입니다", "오른쪽 직진입니다".
    pub const LEFT_STRAIGHT: u16 = 333;
    pub const RIGHT_STRAIGHT: u16 = 334;
    /// "양쪽으로 갈라진 후 다시 만나는 도로입니다".
    pub const JOIN_AFTER_BRANCH: u16 = 337;
    pub const STRAIGHT: u16 = 338;
    /// "비보호 좌회전입니다".
    pub const UNPROTECTED_LEFT: u16 = 339;
    pub const ENTER_TUNNEL: u16 = 340;
    /// "터널 옆길입니다".
    pub const BESIDE_TUNNEL: u16 = 341;
    /// The roads of a fork before a tunnel, overpass or underpass, in the order into the left one, beside it on
    /// the left, into the right one, beside it on the right: "왼쪽 터널로 진입하세요", "왼쪽 터널 옆길입니다", ...
    pub const TUNNEL_FORK: [u16; 4] = [342, 343, 344, 345];
    pub const OVERPASS_FORK: [u16; 4] = [346, 347, 348, 349];
    pub const UNDERPASS_FORK: [u16; 4] = [350, 351, 352, 353];
    pub const TOLL: u16 = 400;
    /// "요금은", then the fare's digits, then "원입니다".
    pub const FARE: u16 = 401;
    pub const WON: u16 = 402;
    /// The phrase of digit `d` (1 to 9) of the tens, hundreds, thousands and ten-thousands of a fare:
    /// `FARE_DIGITS[place][d - 1]`, "10" to "9만".
    pub const FARE_DIGITS: [[u16; 9]; 4] = [
        [411, 412, 413, 414, 415, 416, 417, 418, 419],
        [421, 422, 423, 424, 425, 426, 427, 428, 429],
        [431, 432, 433, 434, 435, 436, 437, 438, 439],
        [441, 442, 443, 444, 445, 446, 447, 448, 449],
    ];
    /// "대안경로 분기점이 있습니다".
    pub const ALTERNATIVE_ROUTE: u16 = 700;
    /// A character voice's call for attention ("얘들아!"), first in a place's first stage cue.
    pub const ATTENTION: u16 = 800;
    /// "철도 건널목이 있습니다. 일시정지 이후 통과하세요".
    pub const RAIL_CROSSING: u16 = 1010;
    /// "도로폭이 좁아집니다", "오르막 차로 구간입니다", "상습도로 침수 구간입니다".
    pub const ROAD_NARROWS: u16 = 1012;
    pub const CLIMBING_LANE: u16 = 1017;
    pub const FLOODING: u16 = 1040;
    /// "경로상 마지막 휴게소입니다" and "휴게소가 있습니다".
    pub const LAST_REST_AREA: u16 = 9005;
    pub const REST_AREA: u16 = 9006;
    pub const START: u16 = 900;
    pub const ARRIVE: u16 = 901;
    pub const RECOMPUTE: u16 = 902;
    /// "GPS가 연결되었습니다".
    pub const GPS_CONNECTED: u16 = 906;
    pub const CHECK_SPEED_LIMIT: u16 = 907;
    pub const SHARP_CURVE: u16 = 1001;
    /// "급경사 구간입니다. 안전 운행하세요".
    pub const STEEP_GRADE: u16 = 1013;
    /// "안전운전을 시작합니다".
    pub const SAFE_DRIVING: u16 = 9001;
    pub const FOG: u16 = 1003;
    /// "미끄러운 도로입니다. 서행하세요".
    pub const SLIPPERY_ROAD: u16 = 1005;
    /// Same line as `FOG`, recorded again.
    pub const FOG_AGAIN: u16 = 1031;
    pub const RED_LIGHT_CAMERA: u16 = 1090;
    pub const LEFT_LANES: u16 = 2101;
    pub const RIGHT_LANES: u16 = 2102;
    /// "첫 번째 출구입니다", "두 번째 출구입니다".
    pub const EXITS: [u16; 2] = [2104, 2105];
    /// Same line as `STRAIGHT`, recorded for lane guidance; every voice has it.
    pub const STRAIGHT_LANE: u16 = 2106;
    /// "첫 번째 오른쪽 도로입니다" to "두 번째 왼쪽 도로입니다".
    pub const RIGHT_ROADS: [u16; 2] = [2107, 2108];
    pub const LEFT_ROADS: [u16; 2] = [2109, 2110];
    /// "1차로로 주행하세요" to "10차로로 주행하세요": lane `n`, counted from the left, is `LANE_NUMBERS[n - 1]`.
    pub const LANE_NUMBERS: [u16; 10] = [2200, 2201, 2202, 2203, 2204, 2205, 2206, 2207, 2208, 2209];
    /// Other takes of phrase `id` are `id + TAKE_STEP`, `id + 2 * TAKE_STEP`, ...
    pub const TAKE_STEP: u16 = 10000;

    /// The app says these in a random take: its location words, "이어서", the call for attention, the phrases said
    /// alone and the safety warnings. Every other phrase is said in the take its stage picks.
    pub fn random_take(id: u16) -> bool {
        matches!(id, AND_THEN | AT_JUNCTION..=AT_ROUNDABOUT | ATTENTION | 900..=912 | 1000..=1999 | 9000..=9999)
    }

    /// Every phrase `compose` can use.
    pub const COMPOSED: &[u16] = &[
        AND_THEN,
        SOON,
        102,
        103,
        104,
        105,
        106,
        107,
        108,
        109,
        110,
        LEFT_SIDE,
        RIGHT_SIDE,
        AT_JUNCTION,
        AT_ROTARY,
        AT_ROUNDABOUT,
        TURN_LEFT,
        TURN_RIGHT,
        U_TURN,
        LEFT_ROAD,
        RIGHT_ROAD,
        HIGHWAY_ENTRANCE,
        HIGHWAY_EXIT,
        CITYWAY_ENTRANCE,
        CITYWAY_EXIT,
        BESIDE_OVERPASS,
        ENTER_OVERPASS,
        BESIDE_UNDERPASS,
        ENTER_UNDERPASS,
        STRAIGHT_TO_NEXT,
        NEAR_DESTINATION,
        321,
        322,
        323,
        324,
        325,
        326,
        327,
        328,
        329,
        330,
        331,
        332,
        LEFT_STRAIGHT,
        RIGHT_STRAIGHT,
        JOIN_AFTER_BRANCH,
        STRAIGHT,
        UNPROTECTED_LEFT,
        ENTER_TUNNEL,
        BESIDE_TUNNEL,
        342,
        343,
        344,
        345,
        346,
        347,
        348,
        349,
        350,
        351,
        352,
        353,
        TOLL,
        FARE,
        WON,
        411,
        412,
        413,
        414,
        415,
        416,
        417,
        418,
        419,
        421,
        422,
        423,
        424,
        425,
        426,
        427,
        428,
        429,
        431,
        432,
        433,
        434,
        435,
        436,
        437,
        438,
        439,
        441,
        442,
        443,
        444,
        445,
        446,
        447,
        448,
        449,
        ALTERNATIVE_ROUTE,
        ATTENTION,
        RAIL_CROSSING,
        ROAD_NARROWS,
        CLIMBING_LANE,
        FLOODING,
        LAST_REST_AREA,
        REST_AREA,
        START,
        ARRIVE,
        RECOMPUTE,
        GPS_CONNECTED,
        CHECK_SPEED_LIMIT,
        SHARP_CURVE,
        STEEP_GRADE,
        FOG,
        FOG_AGAIN,
        SLIPPERY_ROAD,
        RED_LIGHT_CAMERA,
        LEFT_LANES,
        RIGHT_LANES,
        2104,
        2105,
        STRAIGHT_LANE,
        2107,
        2108,
        2109,
        2110,
        2200,
        2201,
        2202,
        2203,
        2204,
        2205,
        2206,
        2207,
        2208,
        2209,
        SAFE_DRIVING,
    ];
}

/// Sound effects the app plays with its voice. They are shared by every voice and
/// ship with the mod's voice data as `effects/<name>.mp3`; in an utterance, effect `i` of `EFFECTS` is the id
/// `EFFECT_BASE + i`, above every phrase id and take.
pub mod effect {
    pub const EFFECT_BASE: u16 = 0xF000;
    pub const EFFECTS: &[&str] = &["snd_0", "snd_3", "snd_5"];
    /// The chime the app plays alone where the car reaches a camera or a via point.
    pub const ALARM: u16 = EFFECT_BASE;
    /// Before "시작" and "안전운전을 시작합니다".
    pub const START: u16 = EFFECT_BASE + 1;
    /// Before the last stage of a guide point of the route ahead, the one said with "잠시 후".
    pub const LAST_STAGE: u16 = EFFECT_BASE + 2;

    pub fn id(name: &str) -> Option<u16> {
        EFFECTS.iter().position(|e| *e == name).map(|i| EFFECT_BASE + i as u16)
    }

    pub fn name(id: u16) -> Option<&'static str> {
        id.checked_sub(EFFECT_BASE).and_then(|i| EFFECTS.get(i as usize).copied())
    }
}

/// A distance stage among a place's stages, as the app counts them: its first warning, the one between, and the
/// last before the cue at the place. Each says the phrases of the cue in takes of its own.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Stage {
    Far,
    Middle,
    Near,
}

/// When a cue is said: at a distance stage before its place (with the route distance left), or right before it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    Stage(Stage, f32),
    Now,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Side {
    Left,
    Right,
}

/// The road a route takes where the road forks before a tunnel, overpass or underpass.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Fork {
    /// The road on this side goes into the tunnel or underpass, or onto the overpass.
    Into(Side),
    /// The road on this side runs beside it.
    Beside(Side),
}

/// A clock hour, 1 to 12, of the road a car leaves a rotary, a roundabout or a junction of many roads by, seen from
/// the road it comes in on: 12 straight on, 3 to the right, 9 to the left.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Clock(u8);

impl Clock {
    pub fn new(hour: u8) -> Option<Clock> {
        (1..=12).contains(&hour).then_some(Clock(hour))
    }

    /// The hour of a road bending `deg` degrees from the way in, positive to the left.
    pub fn from_turn_deg(deg: f32) -> Clock {
        let hour = (-deg / 30.0).round().rem_euclid(12.0) as u8;
        Clock(if hour == 0 { 12 } else { hour })
    }

    pub fn hour(self) -> u8 {
        self.0
    }
}

/// What a cue tells beyond its event, where the route knows it; a detail a cue cannot say leaves it as it is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Detail {
    #[default]
    None,
    /// A tunnel, overpass or underpass cue where the road forks before it.
    Fork(Fork),
    /// A toll cue's fare in won, said at the booth.
    Fare(u32),
    /// The exit of a rotary, roundabout or junction of many roads.
    Clock(Clock),
}

/// The lane record the route names for a maneuver, said after it in its distance stages.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Lane {
    /// The lane to drive in, counted from the left from 1.
    Number(u8),
    /// The first or second exit (1 or 2).
    Exit(u8),
    /// The first or second road (1 or 2) on that side.
    Road(Side, u8),
}

/// What a cue is about: its event and detail, the lane the route names for it, and the maneuver right after it,
/// which the cue names too ("이어서").
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Cue {
    pub event: Event,
    pub detail: Detail,
    pub lane: Option<Lane>,
    pub then: Option<(Event, Detail)>,
}

impl From<Event> for Cue {
    fn from(event: Event) -> Cue {
        Cue { event, detail: Detail::None, lane: None, then: None }
    }
}

/// The clips of one utterance in playing order: phrase ids of the voice (in the take said), and effect ids (see
/// `effect`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Utterance {
    ids: [u16; Utterance::MAX],
    len: u8,
}

impl Utterance {
    /// An effect or the call for attention, a distance, a location, a side, a maneuver and a lane, then "이어서"
    /// with a location, a side and a maneuver; or a fare of four digits.
    pub const MAX: usize = 10;

    fn push(&mut self, id: u16) {
        self.ids[self.len as usize] = id;
        self.len += 1;
    }

    pub fn ids(&self) -> &[u16] {
        &self.ids[..self.len as usize]
    }

    /// An utterance of (at most `MAX` of) `ids`, as logged.
    pub fn from_ids(ids: &[u16]) -> Utterance {
        let mut u = Utterance::default();
        ids.iter().take(Utterance::MAX).for_each(|&id| u.push(id));
        u
    }

    /// The lead effect and the rest, if the utterance starts with an effect.
    pub fn split_effect(&self) -> Option<(u16, Utterance)> {
        let (&fx, rest) = self.ids().split_first()?;
        (fx >= effect::EFFECT_BASE).then(|| (fx, Utterance::from_ids(rest)))
    }

    /// The phrases of the utterance, each as its own id whatever take it is said in; effects as they are.
    pub fn phrases(&self) -> impl Iterator<Item = u16> + '_ {
        self.ids().iter().map(|&id| if id < effect::EFFECT_BASE { id % phrase::TAKE_STEP } else { id })
    }

    /// The distance in metres the utterance names, if it names one.
    pub fn distance_m(&self) -> Option<u32> {
        self.phrases().find_map(|id| phrase::DISTANCES.iter().find(|d| d.1 == id).map(|d| d.0))
    }
}

/// The first phrase of `ids` the voice has.
fn first(has: &impl Fn(u16) -> bool, ids: &[u16]) -> Option<u16> {
    ids.iter().copied().find(|&id| has(id))
}

/// Phrase `id` in the take `offset` above it where the voice has that take, else its own, as the app falls back.
fn take(has: &impl Fn(u16) -> bool, id: u16, offset: u16) -> u16 {
    Some(id + offset).filter(|&t| offset > 0 && !phrase::random_take(id) && has(t)).unwrap_or(id)
}

/// The take offsets of the side and the maneuver phrase of a cue said `when` (the app's per-stage takes).
fn offsets(when: When) -> (u16, u16) {
    let step = phrase::TAKE_STEP;
    match when {
        When::Now => (step, step),
        When::Stage(Stage::Near, _) => (step, 2 * step),
        When::Stage(Stage::Middle, _) => (0, 3 * step),
        When::Stage(Stage::Far, _) => (0, 0),
    }
}

/// The distance phrase for a `stage` cue `remaining` metres before its place: the longest distance the voice can
/// say that is not longer than what is left (the last stage in its second take), else "잠시 후".
fn distance(has: &impl Fn(u16) -> bool, stage: Stage, remaining: f32) -> Option<u16> {
    let offset = if stage == Stage::Near { phrase::TAKE_STEP } else { 0 };
    phrase::DISTANCES
        .iter()
        .find(|&&(m, id)| m as f32 <= remaining && has(id))
        .map(|&(_, id)| take(has, id, offset))
        .or_else(|| first(has, &[phrase::SOON]))
}

/// The phrase of a tunnel, overpass or underpass cue: the road of the fork before it the route takes (`forks`
/// in the order of `phrase::TUNNEL_FORK`), else plainly entering it (`enter`), or the plain road beside it
/// (`beside`) where the voice has one.
fn structure(has: &impl Fn(u16) -> bool, detail: Detail, enter: u16, beside: u16, forks: [u16; 4]) -> Option<u16> {
    let (fork, fallback) = match detail {
        Detail::Fork(Fork::Into(Side::Left)) => (forks[0], enter),
        Detail::Fork(Fork::Beside(Side::Left)) => (forks[1], beside),
        Detail::Fork(Fork::Into(Side::Right)) => (forks[2], enter),
        Detail::Fork(Fork::Beside(Side::Right)) => (forks[3], beside),
        _ => return first(has, &[enter]),
    };
    first(has, &[fork, fallback])
}

/// The phrases of a place on the route: a location word, a side and the maneuver.
struct Place {
    location: Option<u16>,
    side: Option<u16>,
    action: u16,
}

/// The phrases of the place of `event` with `detail`; None when the voice lacks its maneuver phrase.
fn place(has: &impl Fn(u16) -> bool, event: Event, detail: Detail) -> Option<Place> {
    use phrase::*;
    let one = |id| first(has, &[id]);
    let clock = |hours: std::ops::RangeInclusive<u8>| match detail {
        Detail::Clock(c) if hours.contains(&c.hour()) => first(has, &[CLOCK[c.hour() as usize - 1]]),
        _ => None,
    };
    let (location, side, action) = match event {
        Event::TurnLeft => (None, None, one(TURN_LEFT)),
        Event::TurnRight => (None, None, one(TURN_RIGHT)),
        Event::UTurn => (None, None, one(U_TURN)),
        Event::KeepLeft => (None, None, one(LEFT_ROAD)),
        Event::KeepRight => (None, None, one(RIGHT_ROAD)),
        Event::HighwayEnter => (None, None, one(HIGHWAY_ENTRANCE)),
        Event::ExitLeft => (None, one(LEFT_SIDE), one(HIGHWAY_EXIT)),
        Event::ExitRight => (None, one(RIGHT_SIDE), one(HIGHWAY_EXIT)),
        Event::HighwayChangeLeft => (one(AT_JUNCTION), None, one(LEFT_ROAD)),
        Event::HighwayChangeRight => (one(AT_JUNCTION), None, one(RIGHT_ROAD)),
        Event::CitywayEnter => (None, None, one(CITYWAY_ENTRANCE)),
        Event::CitywayExitLeft => (None, one(LEFT_SIDE), one(CITYWAY_EXIT)),
        Event::CitywayExitRight => (None, one(RIGHT_SIDE), one(CITYWAY_EXIT)),
        Event::Rotary => (one(AT_ROTARY), None, clock(1..=12)),
        Event::Roundabout => (one(AT_ROUNDABOUT), None, clock(1..=12)),
        // A junction's road straight on has no phrase of its own.
        Event::Direction => (None, None, clock(1..=11)),
        Event::StraightLeft => (None, None, one(LEFT_STRAIGHT)),
        Event::StraightRight => (None, None, one(RIGHT_STRAIGHT)),
        Event::JoinAfterBranch => (None, None, one(JOIN_AFTER_BRANCH)),
        Event::UnprotectedLeft => (None, None, one(UNPROTECTED_LEFT)),
        Event::Overpass => (None, None, structure(has, detail, ENTER_OVERPASS, BESIDE_OVERPASS, OVERPASS_FORK)),
        Event::Underpass => (None, None, structure(has, detail, ENTER_UNDERPASS, BESIDE_UNDERPASS, UNDERPASS_FORK)),
        Event::Tunnel => (None, None, structure(has, detail, ENTER_TUNNEL, BESIDE_TUNNEL, TUNNEL_FORK)),
        Event::SteepGrade => (None, None, one(STEEP_GRADE)),
        Event::RedLightCamera => (None, None, one(RED_LIGHT_CAMERA)),
        Event::Toll => (None, None, one(TOLL)),
        Event::RailCrossing => (None, None, one(RAIL_CROSSING)),
        Event::RestArea => (None, None, one(REST_AREA)),
        Event::LastRestArea => (None, None, one(LAST_REST_AREA)),
        Event::AlternativeRoute => (None, None, one(ALTERNATIVE_ROUTE)),
        Event::Destination => (None, None, one(NEAR_DESTINATION)),
        _ => return None,
    };
    Some(Place { location, side, action: action? })
}

/// The single phrase of a cue that is not about a place ahead, or about one it names alone.
fn notice(has: &impl Fn(u16) -> bool, event: Event) -> Option<u16> {
    use phrase::*;
    match event {
        Event::Start => first(has, &[START]),
        Event::SafeStart => first(has, &[SAFE_DRIVING]),
        Event::Arrive => first(has, &[ARRIVE]),
        Event::Recompute => first(has, &[RECOMPUTE]),
        Event::GpsConnected => first(has, &[GPS_CONNECTED]),
        Event::Speeding => first(has, &[CHECK_SPEED_LIMIT]),
        Event::SharpCurve => first(has, &[SHARP_CURVE]),
        Event::RoadNarrows => first(has, &[ROAD_NARROWS]),
        Event::ClimbingLane => first(has, &[CLIMBING_LANE]),
        Event::FloodProne => first(has, &[FLOODING]),
        Event::Fog => first(has, &[FOG, FOG_AGAIN]),
        Event::Rain => first(has, &[SLIPPERY_ROAD]),
        Event::LaneLeft => first(has, &[LEFT_LANES]),
        Event::LaneRight => first(has, &[RIGHT_LANES]),
        Event::ContinueStraight => first(has, &[STRAIGHT_TO_NEXT, STRAIGHT, STRAIGHT_LANE]),
        _ => None,
    }
}

/// The phrase of a lane record.
fn lane(has: &impl Fn(u16) -> bool, lane: Lane) -> Option<u16> {
    let nth = |ids: &[u16], n: u8| n.checked_sub(1).and_then(|i| ids.get(i as usize)).copied();
    let id = match lane {
        Lane::Number(n) => nth(&phrase::LANE_NUMBERS, n),
        Lane::Exit(n) => nth(&phrase::EXITS, n),
        Lane::Road(Side::Right, n) => nth(&phrase::RIGHT_ROADS, n),
        Lane::Road(Side::Left, n) => nth(&phrase::LEFT_ROADS, n),
    };
    id.filter(|&id| has(id))
}

/// "요금은 2500원입니다": a phrase for each non-zero digit of `won` from its tens to its ten-thousands. None when
/// it has other digits, too many to fit an utterance, or a phrase the voice lacks.
fn fare(has: &impl Fn(u16) -> bool, won: u32) -> Option<Utterance> {
    if !won.is_multiple_of(10) || won >= 100_000 {
        return None;
    }
    let digits: Vec<u16> = (0..phrase::FARE_DIGITS.len())
        .rev()
        .filter_map(|place| {
            let d = won / 10u32.pow(place as u32 + 1) % 10;
            (d > 0).then(|| phrase::FARE_DIGITS[place][d as usize - 1])
        })
        .collect();
    if digits.is_empty() || digits.len() > Utterance::MAX - 2 {
        return None;
    }
    let ids: Vec<u16> = [phrase::FARE].into_iter().chain(digits).chain([phrase::WON]).collect();
    ids.iter().all(|&id| has(id)).then(|| Utterance::from_ids(&ids))
}

/// The utterance for `cue` said `when`, from the phrases (and effects, and takes) the voice `has`; None when the
/// voice cannot say it. A stage cue must name a distance that is not longer than the distance left. The lane is
/// said in stage cues only; a lane or a following maneuver the voice cannot say is left out.
pub fn compose(cue: impl Into<Cue>, when: When, has: impl Fn(u16) -> bool) -> Option<Utterance> {
    let cue = cue.into();
    if let (Event::Toll, When::Now, Detail::Fare(won)) = (cue.event, when, cue.detail) {
        return fare(&has, won);
    }
    if cue.event == Event::Alarm {
        return has(effect::ALARM).then(|| Utterance::from_ids(&[effect::ALARM]));
    }
    let mut u = Utterance::default();
    if let Some(id) = notice(&has, cue.event) {
        if matches!(cue.event, Event::Start | Event::SafeStart) && has(effect::START) {
            u.push(effect::START);
        }
        u.push(id);
        return Some(u);
    }
    let at = place(&has, cue.event, cue.detail)?;
    let lead = match when {
        When::Stage(stage, remaining) => Some(distance(&has, stage, remaining)?),
        When::Now => first(&has, &[phrase::SOON]),
    };
    // The app's safety objects, highway services and other routes are no guide points of the route.
    let guide_point = !matches!(
        cue.event,
        Event::RedLightCamera
            | Event::RailCrossing
            | Event::SteepGrade
            | Event::RestArea
            | Event::LastRestArea
            | Event::AlternativeRoute
    );
    if guide_point && (when == When::Now || lead == Some(phrase::SOON)) && has(effect::LAST_STAGE) {
        u.push(effect::LAST_STAGE);
    }
    // The app calls for attention in the first warning of a maneuver or the destination, not of another route.
    let first_warning = matches!(when, When::Stage(Stage::Far, _)) && lead != Some(phrase::SOON);
    if first_warning && cue.event != Event::AlternativeRoute && has(phrase::ATTENTION) {
        u.push(phrase::ATTENTION);
    }
    let (side_offset, action_offset) = offsets(when);
    let words = [lead, at.location, at.side.map(|id| take(&has, id, side_offset))];
    words.into_iter().flatten().for_each(|id| u.push(id));
    u.push(take(&has, at.action, action_offset));
    if let (When::Stage(..), Some(id)) = (when, cue.lane.and_then(|l| lane(&has, l))) {
        u.push(id);
    }
    let then = cue.then.filter(|_| has(phrase::AND_THEN)).and_then(|(event, detail)| place(&has, event, detail));
    if let Some(next) = then {
        u.push(phrase::AND_THEN);
        [next.location, next.side, Some(next.action)].into_iter().flatten().for_each(|id| u.push(id));
    }
    Some(u)
}

#[derive(Debug)]
pub enum ArchiveError {
    Truncated,
    OutOfBounds(u16),
    NotMp3(u16),
}

impl std::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ArchiveError::Truncated => write!(f, "entry table runs past the end"),
            ArchiveError::OutOfBounds(id) => write!(f, "phrase {id} lies outside the archive"),
            ArchiveError::NotMp3(id) => write!(f, "phrase {id} is not MPEG audio"),
        }
    }
}

/// A voice archive held in memory, with the MP3 of each phrase and its length.
pub struct Archive {
    bytes: Vec<u8>,
    entries: HashMap<u16, (usize, usize, u32)>,
}

impl Archive {
    pub fn parse(bytes: Vec<u8>) -> Result<Archive, ArchiveError> {
        let be16 = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
        let be32 = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
        let count = be16(0).ok_or(ArchiveError::Truncated)? as usize;
        let table_end = 2 + count * 10;
        let mut entries = HashMap::new();
        for entry in 0..count {
            let at = 2 + entry * 10;
            let (Some(id), Some(offset), Some(size)) = (be16(at), be32(at + 2), be32(at + 6)) else {
                return Err(ArchiveError::Truncated);
            };
            if id == 0 {
                continue;
            }
            let audio = bytes
                .get(offset..offset + size)
                .filter(|_| offset >= table_end)
                .ok_or(ArchiveError::OutOfBounds(id))?;
            let duration_ms = mp3_duration_ms(audio).ok_or(ArchiveError::NotMp3(id))?;
            entries.insert(id, (offset, size, duration_ms));
        }
        Ok(Archive { bytes, entries })
    }

    /// The MP3 of phrase `id` (one take).
    pub fn mp3(&self, id: u16) -> Option<&[u8]> {
        self.entries.get(&id).map(|&(offset, size, _)| &self.bytes[offset..offset + size])
    }

    /// The takes of phrase `id` the archive holds: `id` itself and its other takes.
    pub fn takes(&self, id: u16) -> Vec<u16> {
        (0..4u16)
            .filter_map(|k| id.checked_add(k * phrase::TAKE_STEP))
            .filter(|t| self.entries.contains_key(t))
            .collect()
    }

    /// Every phrase and take the archive holds, with its length; a phrase's own id (below `TAKE_STEP`) stands for
    /// it in any take, with the length of its longest.
    pub fn phrasebook(&self) -> HashMap<u16, u32> {
        let mut book = HashMap::new();
        for (&id, &(_, _, ms)) in &self.entries {
            let len = book.entry(id % phrase::TAKE_STEP).or_insert(0);
            *len = (*len).max(ms);
            if id >= phrase::TAKE_STEP {
                book.insert(id, ms);
            }
        }
        book
    }
}

/// Length of MPEG audio (layer III) from its frame headers, without decoding; None when no frame is found.
pub fn mp3_duration_ms(data: &[u8]) -> Option<u32> {
    const BITRATES_V1: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const BITRATES_V2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    const RATES_V1: [u32; 3] = [44100, 48000, 32000];
    let mut at = 0;
    if data.starts_with(b"ID3") && data.len() >= 10 {
        let size = data[6..10].iter().fold(0usize, |s, &b| s << 7 | (b & 0x7f) as usize);
        at = 10 + size + if data[5] & 0x10 != 0 { 10 } else { 0 };
    }
    let (mut samples, mut rate) = (0u64, 0u32);
    while at + 4 <= data.len() {
        let h = &data[at..at + 4];
        let version = (h[1] >> 3) & 3;
        let (bitrate_index, rate_index) = ((h[2] >> 4) as usize, ((h[2] >> 2) & 3) as usize);
        let frame = (h[0] == 0xff && h[1] & 0xe0 == 0xe0 && version != 1 && (h[1] >> 1) & 3 == 1)
            .then_some(())
            .filter(|_| (1..15).contains(&bitrate_index) && rate_index < 3);
        if frame.is_none() {
            at += 1;
            continue;
        }
        let mpeg1 = version == 3;
        let sr = RATES_V1[rate_index]
            >> if mpeg1 {
                0
            } else if version == 2 {
                1
            } else {
                2
            };
        let kbps = if mpeg1 { BITRATES_V1[bitrate_index] } else { BITRATES_V2[bitrate_index] };
        let (per_frame, coefficient) = if mpeg1 { (1152, 144) } else { (576, 72) };
        let len = (coefficient * kbps * 1000 / sr) as usize + ((h[2] >> 1) & 1) as usize;
        samples += per_frame;
        rate = sr;
        at += len.max(1);
    }
    (rate > 0).then(|| (samples * 1000 / rate as u64) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice of the four default ones: every phrase from 100 to 2209 but `missing`, one take each, no effects.
    fn voice(missing: &[u16]) -> impl Fn(u16) -> bool {
        let missing = missing.to_vec();
        move |id| !missing.contains(&id) && (100..2210).contains(&id)
    }

    /// A character voice: the phrases of `voice(missing)` in four takes each, but the takes `missing_takes`.
    fn character(missing: &[u16], missing_takes: &[u16]) -> impl Fn(u16) -> bool {
        let (base, missing_takes) = (voice(missing), missing_takes.to_vec());
        move |id| id < 4 * phrase::TAKE_STEP && base(id % phrase::TAKE_STEP) && !missing_takes.contains(&id)
    }

    fn ids(cue: impl Into<Cue>, when: When, has: impl Fn(u16) -> bool) -> Option<Vec<u16>> {
        compose(cue, when, has).map(|u| u.ids().to_vec())
    }

    fn with(event: Event, detail: Detail) -> Cue {
        Cue { detail, ..event.into() }
    }

    fn far(m: f32) -> When {
        When::Stage(Stage::Far, m)
    }

    fn middle(m: f32) -> When {
        When::Stage(Stage::Middle, m)
    }

    fn near(m: f32) -> When {
        When::Stage(Stage::Near, m)
    }

    fn clock(hour: u8) -> Detail {
        Detail::Clock(Clock::new(hour).unwrap())
    }

    #[test]
    fn stage_names_the_longest_distance_not_beyond_what_is_left() {
        assert_eq!(ids(Event::TurnLeft, middle(1_080.0), voice(&[])), Some(vec![109, 300]));
        assert_eq!(ids(Event::TurnLeft, middle(560.0), voice(&[])), Some(vec![104, 300]));
        assert_eq!(ids(Event::TurnLeft, near(299.0), voice(&[])), Some(vec![101, 300]));
        assert_eq!(ids(Event::TurnLeft, middle(560.0), voice(&[104])), Some(vec![103, 300]));
    }

    #[test]
    fn effect_ids_sit_above_every_phrase_and_take() {
        let ids: Vec<u16> = effect::EFFECTS.iter().map(|e| effect::id(e).unwrap()).collect();
        assert!(ids.iter().all(|&id| id >= 4 * phrase::TAKE_STEP && effect::name(id).is_some()));
        assert_eq!(effect::id("snd_5"), Some(effect::LAST_STAGE));
    }

    #[test]
    fn effects_play_where_the_app_plays_them() {
        let has = |id: u16| !(phrase::TAKE_STEP..effect::EFFECT_BASE).contains(&id);
        assert_eq!(ids(Event::Start, When::Now, has), Some(vec![effect::START, 900]));
        assert_eq!(ids(Event::SafeStart, When::Now, has), Some(vec![effect::START, 9001]));
        assert_eq!(ids(Event::Arrive, When::Now, has), Some(vec![901]));
        assert_eq!(ids(Event::Alarm, When::Now, has), Some(vec![effect::ALARM]));
        assert_eq!(ids(Event::Alarm, When::Now, |id| id != effect::ALARM), None);
        // The chime of the last stage opens the cues at the route's guide points only.
        assert_eq!(ids(Event::TurnLeft, When::Now, has), Some(vec![effect::LAST_STAGE, 101, 300]));
        assert_eq!(ids(Event::TurnLeft, near(250.0), has), Some(vec![effect::LAST_STAGE, 101, 300]));
        assert_eq!(ids(Event::TurnLeft, near(350.0), has), Some(vec![102, 300]));
        assert_eq!(ids(Event::Toll, near(250.0), has), Some(vec![effect::LAST_STAGE, 101, phrase::TOLL]));
        assert_eq!(ids(Event::Tunnel, When::Now, has), Some(vec![effect::LAST_STAGE, 101, phrase::ENTER_TUNNEL]));
        assert_eq!(ids(Event::Destination, near(250.0), has), Some(vec![effect::LAST_STAGE, 101, 314]));
        assert_eq!(ids(Event::RedLightCamera, near(250.0), has), Some(vec![101, phrase::RED_LIGHT_CAMERA]));
        assert_eq!(ids(Event::RailCrossing, near(250.0), has), Some(vec![101, phrase::RAIL_CROSSING]));
        assert_eq!(ids(Event::SteepGrade, near(250.0), has), Some(vec![101, phrase::STEEP_GRADE]));
        assert_eq!(ids(Event::RestArea, near(250.0), has), Some(vec![101, phrase::REST_AREA]));
        assert_eq!(ids(Event::Recompute, When::Now, has), Some(vec![902]));
        assert_eq!(ids(Event::SharpCurve, When::Now, has), Some(vec![1001]));
    }

    #[test]
    fn each_stage_says_its_side_maneuver_and_distance_in_the_apps_take() {
        let exit = |when| ids(Event::ExitRight, when, character(&[], &[]));
        assert_eq!(exit(far(2_100.0)), Some(vec![800, 110, 202, 306]));
        assert_eq!(exit(middle(1_100.0)), Some(vec![109, 202, 30306]));
        assert_eq!(exit(near(650.0)), Some(vec![10105, 10202, 20306]));
        assert_eq!(exit(When::Now), Some(vec![101, 10202, 10306]));
        // Phrases the app says in a random take are left to the speaker.
        assert_eq!(ids(Event::RailCrossing, near(350.0), character(&[], &[])), Some(vec![10102, 1010]));
        let chained = Cue { then: Some((Event::TurnLeft, Detail::None)), ..Event::TurnRight.into() };
        assert_eq!(ids(chained, When::Now, character(&[], &[])), Some(vec![101, 10301, 100, 300]));
    }

    #[test]
    fn a_take_the_voice_lacks_is_said_in_the_phrase_s_own() {
        let voice = character(&[], &[30306, 10105, 10202]);
        assert_eq!(ids(Event::ExitRight, middle(1_100.0), &voice), Some(vec![109, 202, 306]));
        assert_eq!(ids(Event::ExitRight, near(650.0), &voice), Some(vec![105, 202, 20306]));
    }

    #[test]
    fn the_call_for_attention_opens_the_first_warning_of_a_voice_that_has_it() {
        assert_eq!(ids(Event::TurnLeft, far(1_100.0), voice(&[])), Some(vec![800, 109, 300]));
        assert_eq!(ids(Event::TurnLeft, far(1_100.0), voice(&[800])), Some(vec![109, 300]));
        assert_eq!(ids(Event::TurnLeft, middle(1_100.0), voice(&[])), Some(vec![109, 300]));
        assert_eq!(ids(Event::Destination, far(1_100.0), voice(&[])), Some(vec![800, 109, 314]));
        // Not for a first warning said too late to name a distance, nor for another route's branch.
        assert_eq!(ids(Event::TurnLeft, far(250.0), voice(&[])), Some(vec![101, 300]));
        assert_eq!(ids(Event::AlternativeRoute, far(2_100.0), voice(&[])), Some(vec![110, 700]));
    }

    #[test]
    fn a_close_next_maneuver_ends_every_cue_of_the_first_with_and_then() {
        let then = |event, detail| Cue { then: Some((event, detail)), ..Event::TurnLeft.into() };
        let right = then(Event::TurnRight, Detail::None);
        assert_eq!(ids(right, When::Now, voice(&[])), Some(vec![101, 300, 100, 301]));
        assert_eq!(ids(right, far(1_100.0), voice(&[])), Some(vec![800, 109, 300, 100, 301]));
        assert_eq!(
            ids(then(Event::ExitLeft, Detail::None), near(400.0), voice(&[])),
            Some(vec![103, 300, 100, 201, 306])
        );
        assert_eq!(ids(then(Event::Rotary, clock(3)), When::Now, voice(&[])), Some(vec![101, 300, 100, 204, 323]));
        // A chain the voice cannot say is left out; the first maneuver is said as it is.
        assert_eq!(ids(right, When::Now, voice(&[100])), Some(vec![101, 300]));
        assert_eq!(ids(then(Event::Direction, clock(12)), When::Now, voice(&[])), Some(vec![101, 300]));
    }

    #[test]
    fn a_lane_record_follows_the_maneuver_in_stage_cues_only() {
        let lane = |l, when| ids(Cue { lane: Some(l), ..Event::TurnRight.into() }, when, voice(&[]));
        assert_eq!(lane(Lane::Number(3), near(350.0)), Some(vec![102, 301, 2202]));
        assert_eq!(lane(Lane::Number(6), middle(550.0)), Some(vec![104, 301, 2205]));
        assert_eq!(lane(Lane::Exit(1), near(350.0)), Some(vec![102, 301, 2104]));
        assert_eq!(lane(Lane::Exit(2), near(350.0)), Some(vec![102, 301, 2105]));
        assert_eq!(lane(Lane::Road(Side::Right, 1), near(350.0)), Some(vec![102, 301, 2107]));
        assert_eq!(lane(Lane::Road(Side::Right, 2), near(350.0)), Some(vec![102, 301, 2108]));
        assert_eq!(lane(Lane::Road(Side::Left, 1), near(350.0)), Some(vec![102, 301, 2109]));
        assert_eq!(lane(Lane::Road(Side::Left, 2), near(350.0)), Some(vec![102, 301, 2110]));
        assert_eq!(lane(Lane::Number(3), When::Now), Some(vec![101, 301]));
        for unsayable in [Lane::Number(0), Lane::Number(11), Lane::Exit(3), Lane::Road(Side::Left, 0)] {
            assert_eq!(lane(unsayable, near(350.0)), Some(vec![102, 301]), "{unsayable:?}");
        }
    }

    #[test]
    fn junction_kinds_get_their_location_word_and_maneuver() {
        let at = |cue: Cue, missing: &[u16]| ids(cue, near(350.0), voice(missing));
        assert_eq!(at(Event::HighwayChangeLeft.into(), &[]), Some(vec![102, 203, 303]));
        assert_eq!(at(Event::HighwayChangeRight.into(), &[203]), Some(vec![102, 304]));
        assert_eq!(at(Event::CitywayEnter.into(), &[]), Some(vec![102, 307]));
        assert_eq!(at(Event::CitywayExitLeft.into(), &[]), Some(vec![102, 201, 308]));
        assert_eq!(at(Event::CitywayExitRight.into(), &[]), Some(vec![102, 202, 308]));
        assert_eq!(at(with(Event::Rotary, clock(3)), &[]), Some(vec![102, 204, 323]));
        assert_eq!(at(with(Event::Roundabout, clock(12)), &[]), Some(vec![102, 205, 332]));
        assert_eq!(at(with(Event::Direction, clock(1)), &[]), Some(vec![102, 321]));
        assert_eq!(at(with(Event::Direction, clock(11)), &[]), Some(vec![102, 331]));
        assert_eq!(at(with(Event::Direction, clock(12)), &[]), None);
        assert_eq!(at(Event::Rotary.into(), &[]), None);
        assert_eq!(at(Event::StraightLeft.into(), &[]), Some(vec![102, 333]));
        assert_eq!(at(Event::StraightRight.into(), &[]), Some(vec![102, 334]));
        assert_eq!(at(Event::JoinAfterBranch.into(), &[]), Some(vec![102, 337]));
        assert_eq!(at(Event::UnprotectedLeft.into(), &[]), Some(vec![102, 339]));
        assert_eq!(at(Event::UnprotectedLeft.into(), &[339]), None);
    }

    #[test]
    fn clock_hours_count_from_straight_on_clockwise() {
        let hour = |deg| Clock::from_turn_deg(deg).hour();
        assert_eq!([hour(0.0), hour(-90.0), hour(90.0), hour(180.0), hour(-31.0), hour(14.0)], [12, 3, 9, 6, 1, 12]);
        assert_eq!((Clock::new(0), Clock::new(13)), (None, None));
    }

    #[test]
    fn single_phrase_cues_say_their_phrase_alone() {
        for (event, id) in [
            (Event::GpsConnected, 906),
            (Event::RoadNarrows, 1012),
            (Event::ClimbingLane, 1017),
            (Event::FloodProne, 1040),
            (Event::LaneLeft, 2101),
            (Event::LaneRight, 2102),
        ] {
            assert_eq!(ids(event, When::Now, voice(&[])), Some(vec![id]), "{event:?}");
            assert_eq!(ids(event, When::Now, voice(&[id])), None, "{event:?}");
        }
    }

    /// The cues that tell everything compose can say: every event, with the details, lanes and following
    /// maneuvers it can carry.
    fn cues() -> Vec<Cue> {
        let forks = [Side::Left, Side::Right].into_iter().flat_map(|s| [Fork::Into(s), Fork::Beside(s)]);
        let fares = (1..=4).flat_map(|place| (1..=9).map(move |d| d * 10u32.pow(place))).chain([0, 2_500, 12_500]);
        let lanes = (0..=11)
            .flat_map(|n| [Lane::Number(n), Lane::Exit(n), Lane::Road(Side::Left, n), Lane::Road(Side::Right, n)]);
        let mut out: Vec<Cue> = Event::ALL.iter().map(|&e| e.into()).collect();
        for structure in [Event::Tunnel, Event::Overpass, Event::Underpass] {
            out.extend(forks.clone().map(|f| with(structure, Detail::Fork(f))));
        }
        out.extend(fares.map(|won| with(Event::Toll, Detail::Fare(won))));
        for kind in [Event::Rotary, Event::Roundabout, Event::Direction] {
            out.extend((1..=12).map(|h| with(kind, clock(h))));
        }
        out.extend(lanes.map(|l| Cue { lane: Some(l), ..Event::TurnLeft.into() }));
        let thens: Vec<(Event, Detail)> = out.iter().map(|c| (c.event, c.detail)).collect();
        out.extend(thens.into_iter().map(|t| Cue { then: Some(t), ..Event::TurnLeft.into() }));
        out
    }

    fn whens() -> Vec<When> {
        let ms = [150, 250].into_iter().chain(phrase::DISTANCES.iter().map(|&(m, _)| m));
        let staged = [Stage::Far, Stage::Middle, Stage::Near]
            .into_iter()
            .flat_map(|s| ms.clone().map(move |m| When::Stage(s, m as f32)));
        [When::Now].into_iter().chain(staged).collect()
    }

    #[test]
    fn composed_lists_every_phrase_compose_uses() {
        let listed = |id: u16| {
            id >= effect::EFFECT_BASE
                || (id < 4 * phrase::TAKE_STEP && phrase::COMPOSED.contains(&(id % phrase::TAKE_STEP)))
        };
        let (cues, whens) = (cues(), whens());
        for &cue in &cues {
            for &when in &whens {
                assert_eq!(compose(cue, when, listed), compose(cue, when, |_| true), "{cue:?} {when:?}");
            }
        }
        // Fallback phrases show up once the voice lacks the one or two phrases they stand in for.
        let mut unused: Vec<u16> = phrase::COMPOSED.to_vec();
        let phrases = |lacking: &[u16], cue: Cue, when: When| -> Vec<u16> {
            compose(cue, when, |id| listed(id) && !lacking.contains(&(id % phrase::TAKE_STEP)))
                .map_or(Vec::new(), |u| u.phrases().collect())
        };
        for &cue in &cues {
            for &when in &whens {
                let said = phrases(&[], cue, when);
                for &a in &said {
                    let without_a = phrases(&[a], cue, when);
                    for &b in &without_a {
                        unused.retain(|id| !phrases(&[a, b], cue, when).contains(id));
                    }
                    unused.retain(|id| !without_a.contains(id));
                }
                unused.retain(|id| !said.contains(id));
            }
        }
        assert_eq!(unused, [], "phrases never composed");
    }

    #[test]
    fn the_phrases_of_an_utterance_name_its_distance_in_any_take() {
        let u = compose(Event::ExitRight, near(650.0), character(&[], &[])).unwrap();
        assert_eq!(u.phrases().collect::<Vec<_>>(), [105, 202, 306]);
        assert_eq!(u.distance_m(), Some(600));
    }

    #[test]
    fn fork_cue_names_the_road_the_route_takes_and_falls_back_within_the_voice() {
        let fork = |event, f, missing: &[u16]| ids(with(event, Detail::Fork(f)), near(320.0), voice(missing));
        assert_eq!(fork(Event::Tunnel, Fork::Into(Side::Left), &[]), Some(vec![102, 342]));
        assert_eq!(fork(Event::Tunnel, Fork::Beside(Side::Right), &[]), Some(vec![102, 345]));
        assert_eq!(fork(Event::Overpass, Fork::Into(Side::Right), &[]), Some(vec![102, 348]));
        assert_eq!(fork(Event::Overpass, Fork::Beside(Side::Left), &[]), Some(vec![102, 347]));
        assert_eq!(fork(Event::Underpass, Fork::Into(Side::Left), &[]), Some(vec![102, 350]));
        assert_eq!(fork(Event::Underpass, Fork::Beside(Side::Right), &[]), Some(vec![102, 353]));
        assert_eq!(fork(Event::Tunnel, Fork::Into(Side::Right), &[344]), Some(vec![102, phrase::ENTER_TUNNEL]));
        assert_eq!(fork(Event::Tunnel, Fork::Beside(Side::Left), &[343]), Some(vec![102, phrase::BESIDE_TUNNEL]));
        assert_eq!(fork(Event::Overpass, Fork::Beside(Side::Left), &[347]), Some(vec![102, phrase::BESIDE_OVERPASS]));
        assert_eq!(
            fork(Event::Underpass, Fork::Beside(Side::Right), &[353]),
            Some(vec![102, phrase::BESIDE_UNDERPASS])
        );
        assert_eq!(fork(Event::Underpass, Fork::Beside(Side::Left), &[351, 311]), None);
        assert_eq!(fork(Event::Tunnel, Fork::Into(Side::Left), &[342, 340]), None);
        assert_eq!(ids(Event::Overpass, When::Now, voice(&[])), Some(vec![101, 310]));
    }

    #[test]
    fn toll_fare_is_said_at_the_booth_digit_by_digit_within_one_utterance() {
        let toll = |when, won, missing: &[u16]| ids(with(Event::Toll, Detail::Fare(won)), when, voice(missing));
        assert_eq!(toll(When::Now, 2_500, &[]), Some(vec![401, 432, 425, 402]));
        assert_eq!(toll(When::Now, 1_000, &[]), Some(vec![401, 431, 402]));
        assert_eq!(toll(When::Now, 50_000, &[]), Some(vec![401, 445, 402]));
        assert_eq!(toll(When::Now, 990, &[]), Some(vec![401, 429, 419, 402]));
        assert_eq!(toll(When::Now, 12_500, &[]), Some(vec![401, 441, 432, 425, 402]));
        assert_eq!(toll(near(320.0), 2_500, &[]), Some(vec![102, phrase::TOLL]));
        assert_eq!(toll(When::Now, 2_505, &[]), None);
        assert_eq!(toll(When::Now, 100_000, &[]), None);
        assert_eq!(toll(When::Now, 0, &[]), None);
        assert_eq!(toll(When::Now, 2_500, &[425]), None);
    }

    #[test]
    fn rail_crossing_rest_areas_and_another_route_are_said_with_their_distance() {
        assert_eq!(ids(Event::RailCrossing, near(320.0), voice(&[])), Some(vec![102, 1010]));
        assert_eq!(ids(Event::RestArea, near(320.0), |id| id < phrase::TAKE_STEP && id != 101), Some(vec![102, 9006]));
        assert_eq!(
            ids(Event::LastRestArea, near(320.0), |id| id < phrase::TAKE_STEP && id != 101),
            Some(vec![102, 9005])
        );
        assert_eq!(ids(Event::RestArea, near(320.0), |id| id < phrase::TAKE_STEP && id != 9006), None);
        assert_eq!(ids(Event::AlternativeRoute, far(1_100.0), voice(&[])), Some(vec![109, 700]));
    }

    #[test]
    fn split_effect_separates_the_lead_effect_only() {
        let u = compose(Event::TurnLeft, When::Now, |_| true).unwrap();
        assert_eq!(
            u.split_effect().map(|(fx, w)| (fx, w.ids().to_vec())),
            Some((effect::LAST_STAGE, vec![101, 10300]))
        );
        assert_eq!(Utterance::from_ids(&[101, 300]).split_effect(), None);
    }

    #[test]
    fn missing_effect_leaves_the_voice_alone() {
        let no_fx = |id: u16| id < phrase::TAKE_STEP;
        assert_eq!(compose(Event::Start, When::Now, no_fx).unwrap().ids(), [900]);
        assert_eq!(compose(Event::TurnLeft, When::Now, no_fx).unwrap().ids(), [101, 300]);
    }

    #[test]
    fn exit_names_its_side_unless_the_voice_lacks_it() {
        assert_eq!(ids(Event::ExitRight, near(320.0), voice(&[])), Some(vec![102, 202, 306]));
        assert_eq!(ids(Event::ExitLeft, When::Now, voice(&[201])), Some(vec![101, 306]));
    }

    #[test]
    fn voice_without_soon_says_the_maneuver_alone_at_the_turn_and_skips_short_stages() {
        let sparse = voice(&[101, 200, 338, 340]);
        assert_eq!(ids(Event::TurnRight, When::Now, &sparse), Some(vec![301]));
        assert_eq!(ids(Event::TurnRight, near(250.0), &sparse), None);
        assert_eq!(ids(Event::TurnRight, near(350.0), &sparse), Some(vec![102, 301]));
    }

    #[test]
    fn missing_maneuver_phrase_drops_the_cue() {
        assert_eq!(ids(Event::Tunnel, far(400.0), voice(&[340])), None);
        let chained = Cue { then: Some((Event::TurnRight, Detail::None)), ..Event::TurnLeft.into() };
        assert_eq!(ids(chained, When::Now, voice(&[300])), None);
    }

    #[test]
    fn straight_on_falls_back_within_the_voice() {
        assert_eq!(ids(Event::ContinueStraight, When::Now, voice(&[])), Some(vec![313]));
        assert_eq!(ids(Event::ContinueStraight, When::Now, voice(&[313])), Some(vec![338]));
        assert_eq!(ids(Event::ContinueStraight, When::Now, voice(&[313, 338])), Some(vec![2106]));
        assert_eq!(ids(Event::Fog, When::Now, voice(&[1003])), Some(vec![1031]));
    }

    fn frame_header() -> [u8; 4] {
        // MPEG-1 layer III, 128 kbps, 44.1 kHz, no padding: 417-byte frames of 1152 samples.
        [0xff, 0xfb, 0x90, 0x00]
    }

    #[test]
    fn duration_counts_frames_after_an_id3_tag() {
        let mut mp3 = b"ID3\x03\x00\x00\x00\x00\x00\x05abcde".to_vec();
        for _ in 0..100 {
            mp3.extend(frame_header());
            mp3.extend([0u8; 413]);
        }
        assert_eq!(mp3_duration_ms(&mp3), Some((100 * 1152 * 1000 / 44100) as u32));
    }

    #[test]
    fn archive_lists_phrases_and_takes() {
        let frame: Vec<u8> = frame_header().into_iter().chain([0u8; 413]).collect();
        let ids = [300u16, 10300, 0, 901];
        let mut bytes = (ids.len() as u16).to_be_bytes().to_vec();
        let data_at = 2 + ids.len() * 10;
        for (i, id) in ids.iter().enumerate() {
            bytes.extend(id.to_be_bytes());
            bytes.extend(((data_at + i * frame.len()) as u32).to_be_bytes());
            bytes.extend((frame.len() as u32).to_be_bytes());
        }
        for _ in ids {
            bytes.extend(&frame);
        }
        let archive = Archive::parse(bytes).unwrap();
        assert_eq!(archive.takes(300), [300, 10300]);
        assert_eq!(archive.takes(901), [901]);
        assert_eq!(archive.mp3(10300).map(<[u8]>::len), Some(417));
        let book = archive.phrasebook();
        assert_eq!((book.len(), book.get(&300), book.get(&10300)), (3, Some(&26), Some(&26)));
    }
}
