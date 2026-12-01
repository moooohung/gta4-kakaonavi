//! PqpNavi voices: the KakaoNavi app's voice archives, and how guidance is composed from their phrases.
//!
//! A voice is one `.dlc` archive from the app: a big-endian u16 entry count, then one 10-byte entry per phrase
//! (u16 phrase id, u32 offset, u32 size), then the MP3 data. Every voice uses the same phrase ids; id 0 is a
//! stray file the app's packer swept in. In character voices, ids 10000, 20000 and 30000 above a phrase are
//! other takes of it.
//!
//! Guidance is composed the way the app composes it: `[이어서] [distance] [location] maneuver`, each part one
//! phrase. A voice that lacks a phrase gets a substitute from the same voice or loses an optional part; a cue
//! whose maneuver phrase is missing is not said.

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
    /// Said right after a maneuver cue when the next maneuver follows closely ("이어서").
    AndThenTurnLeft = "and_then_turn_left",
    AndThenTurnRight = "and_then_turn_right",
    AndThenKeepLeft = "and_then_keep_left",
    AndThenKeepRight = "and_then_keep_right",
    AndThenUTurn = "and_then_u_turn",
    AndThenExitLeft = "and_then_exit_left",
    AndThenExitRight = "and_then_exit_right",
    AndThenHighwayEnter = "and_then_highway_enter",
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
    /// The next maneuver, to the left or right, is taken from those lanes, or from the lane the route names.
    LaneLeft = "lane_left",
    LaneRight = "lane_right",
}

impl Event {
    /// The maneuver an "이어서" event announces.
    pub fn and_then_of(self) -> Option<Event> {
        Some(match self {
            Event::AndThenTurnLeft => Event::TurnLeft,
            Event::AndThenTurnRight => Event::TurnRight,
            Event::AndThenKeepLeft => Event::KeepLeft,
            Event::AndThenKeepRight => Event::KeepRight,
            Event::AndThenUTurn => Event::UTurn,
            Event::AndThenExitLeft => Event::ExitLeft,
            Event::AndThenExitRight => Event::ExitRight,
            Event::AndThenHighwayEnter => Event::HighwayEnter,
            _ => return None,
        })
    }

    /// The "이어서" event for a maneuver.
    pub fn and_then(self) -> Option<Event> {
        Event::ALL.iter().copied().find(|e| e.and_then_of() == Some(self))
    }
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
    pub const TURN_LEFT: u16 = 300;
    pub const TURN_RIGHT: u16 = 301;
    pub const U_TURN: u16 = 302;
    pub const LEFT_ROAD: u16 = 303;
    pub const RIGHT_ROAD: u16 = 304;
    pub const HIGHWAY_ENTRANCE: u16 = 305;
    pub const HIGHWAY_EXIT: u16 = 306;
    pub const ENTER_OVERPASS: u16 = 310;
    pub const ENTER_UNDERPASS: u16 = 312;
    pub const STRAIGHT_TO_NEXT: u16 = 313;
    pub const NEAR_DESTINATION: u16 = 314;
    pub const STRAIGHT: u16 = 338;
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
    /// "철도 건널목이 있습니다. 일시정지 이후 통과하세요".
    pub const RAIL_CROSSING: u16 = 1010;
    /// "경로상 마지막 휴게소입니다" and "휴게소가 있습니다".
    pub const LAST_REST_AREA: u16 = 9005;
    pub const REST_AREA: u16 = 9006;
    pub const START: u16 = 900;
    pub const ARRIVE: u16 = 901;
    pub const RECOMPUTE: u16 = 902;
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
    /// Same line as `STRAIGHT`, recorded for lane guidance; every voice has it.
    pub const STRAIGHT_LANE: u16 = 2106;
    /// "1차로로 주행하세요" to "10차로로 주행하세요": lane `n`, counted from the left, is `LANE_NUMBERS[n - 1]`.
    pub const LANE_NUMBERS: [u16; 10] = [2200, 2201, 2202, 2203, 2204, 2205, 2206, 2207, 2208, 2209];
    /// Other takes of phrase `id` are `id + TAKE_STEP`, `id + 2 * TAKE_STEP`, ...
    pub const TAKE_STEP: u16 = 10000;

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
        TURN_LEFT,
        TURN_RIGHT,
        U_TURN,
        LEFT_ROAD,
        RIGHT_ROAD,
        HIGHWAY_ENTRANCE,
        HIGHWAY_EXIT,
        ENTER_OVERPASS,
        ENTER_UNDERPASS,
        STRAIGHT_TO_NEXT,
        NEAR_DESTINATION,
        STRAIGHT,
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
        RAIL_CROSSING,
        LAST_REST_AREA,
        REST_AREA,
        START,
        ARRIVE,
        RECOMPUTE,
        CHECK_SPEED_LIMIT,
        SHARP_CURVE,
        STEEP_GRADE,
        FOG,
        FOG_AGAIN,
        SLIPPERY_ROAD,
        RED_LIGHT_CAMERA,
        LEFT_LANES,
        RIGHT_LANES,
        STRAIGHT_LANE,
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

/// Sound effects the app plays right before its voice (from its `res/raw`). They are shared by every voice and
/// ship with the mod's voice data as `effects/<name>.mp3`; in an utterance, effect `i` of `EFFECTS` is the id
/// `EFFECT_BASE + i`, above every phrase id and take.
pub mod effect {
    pub const EFFECT_BASE: u16 = 0xF000;
    pub const EFFECTS: &[&str] = &["snd_0", "snd_3", "snd_5"];
    /// Before "도착" at the destination.
    pub const ARRIVE: u16 = EFFECT_BASE;
    /// Before "시작".
    pub const START: u16 = EFFECT_BASE + 1;
    /// Before the last stage of a place ahead, the one said with "잠시 후".
    pub const LAST_STAGE: u16 = EFFECT_BASE + 2;

    pub fn id(name: &str) -> Option<u16> {
        EFFECTS.iter().position(|e| *e == name).map(|i| EFFECT_BASE + i as u16)
    }

    pub fn name(id: u16) -> Option<&'static str> {
        id.checked_sub(EFFECT_BASE).and_then(|i| EFFECTS.get(i as usize).copied())
    }
}

/// When a cue is said: at a distance stage before its place (with the route distance left), or right before it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    Stage(f32),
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

/// What a cue tells beyond its event, where the route knows it; a detail a cue cannot say leaves it as it is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Detail {
    #[default]
    None,
    /// A lane cue's lane, counted from the left from 1.
    Lane(u8),
    /// A tunnel, overpass or underpass cue where the road forks before it.
    Fork(Fork),
    /// A toll cue's fare in won, said at the booth.
    Fare(u32),
}

/// The clips of one utterance in playing order: phrase ids of the voice, and effect ids (see `effect`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Utterance {
    ids: [u16; Utterance::MAX],
    len: u8,
}

impl Utterance {
    /// An effect, then at most a distance, a location and a maneuver.
    pub const MAX: usize = 4;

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

    /// The distance in metres the utterance names, if it names one.
    pub fn distance_m(&self) -> Option<u32> {
        self.ids().iter().find_map(|id| phrase::DISTANCES.iter().find(|d| d.1 == *id).map(|d| d.0))
    }
}

/// The first phrase of `ids` the voice has.
fn first(has: &impl Fn(u16) -> bool, ids: &[u16]) -> Option<u16> {
    ids.iter().copied().find(|&id| has(id))
}

/// The distance phrase for `remaining` metres: the longest distance the voice can say that is not longer than
/// what is left, else "잠시 후".
fn distance(has: &impl Fn(u16) -> bool, remaining: f32) -> Option<u16> {
    phrase::DISTANCES
        .iter()
        .find(|&&(m, id)| m as f32 <= remaining && has(id))
        .map(|&(_, id)| id)
        .or_else(|| first(has, &[phrase::SOON]))
}

/// The phrase of a tunnel, overpass or underpass cue: the road of the fork before it the route takes (`forks`
/// in the order of `phrase::TUNNEL_FORK`), else plainly entering it (`enter`), or the plain road beside it
/// (`beside`) where the voice has one.
fn structure(has: &impl Fn(u16) -> bool, detail: Detail, enter: u16, beside: &[u16], forks: [u16; 4]) -> Option<u16> {
    let (fork, fallback) = match detail {
        Detail::Fork(Fork::Into(Side::Left)) => (forks[0], &[enter][..]),
        Detail::Fork(Fork::Beside(Side::Left)) => (forks[1], beside),
        Detail::Fork(Fork::Into(Side::Right)) => (forks[2], &[enter][..]),
        Detail::Fork(Fork::Beside(Side::Right)) => (forks[3], beside),
        _ => return first(has, &[enter]),
    };
    first(has, &[fork]).or_else(|| first(has, fallback))
}

/// The location and maneuver phrases of a place on the route.
fn maneuver(has: &impl Fn(u16) -> bool, event: Event, detail: Detail) -> Option<(Option<u16>, u16)> {
    use phrase::*;
    let side = |id| first(has, &[id]);
    Some(match event {
        Event::TurnLeft => (None, first(has, &[TURN_LEFT])?),
        Event::TurnRight => (None, first(has, &[TURN_RIGHT])?),
        Event::UTurn => (None, first(has, &[U_TURN])?),
        Event::KeepLeft => (None, first(has, &[LEFT_ROAD])?),
        Event::KeepRight => (None, first(has, &[RIGHT_ROAD])?),
        Event::HighwayEnter => (None, first(has, &[HIGHWAY_ENTRANCE])?),
        Event::ExitLeft => (side(LEFT_SIDE), first(has, &[HIGHWAY_EXIT])?),
        Event::ExitRight => (side(RIGHT_SIDE), first(has, &[HIGHWAY_EXIT])?),
        Event::Overpass => (None, structure(has, detail, ENTER_OVERPASS, &[], OVERPASS_FORK)?),
        Event::Underpass => (None, structure(has, detail, ENTER_UNDERPASS, &[], UNDERPASS_FORK)?),
        Event::Tunnel => (None, structure(has, detail, ENTER_TUNNEL, &[BESIDE_TUNNEL], TUNNEL_FORK)?),
        Event::SteepGrade => (None, first(has, &[STEEP_GRADE])?),
        Event::RedLightCamera => (None, first(has, &[RED_LIGHT_CAMERA])?),
        Event::Toll => (None, first(has, &[TOLL])?),
        Event::RailCrossing => (None, first(has, &[RAIL_CROSSING])?),
        Event::RestArea => (None, first(has, &[REST_AREA])?),
        Event::LastRestArea => (None, first(has, &[LAST_REST_AREA])?),
        Event::Destination => (None, first(has, &[NEAR_DESTINATION])?),
        _ => return None,
    })
}

/// The single phrase of a cue that is not about a place ahead.
fn notice(has: &impl Fn(u16) -> bool, event: Event, detail: Detail) -> Option<u16> {
    use phrase::*;
    // A numbered lane the voice cannot say gets no cue: the maneuver's side may not be the lane's.
    let lane = |side| match detail {
        Detail::Lane(n) => n.checked_sub(1).and_then(|i| LANE_NUMBERS.get(i as usize)).copied().filter(|&id| has(id)),
        _ => first(has, &[side]),
    };
    match event {
        Event::Start => first(has, &[START]),
        Event::SafeStart => first(has, &[SAFE_DRIVING]),
        Event::Arrive => first(has, &[ARRIVE]),
        Event::Recompute => first(has, &[RECOMPUTE]),
        Event::Speeding => first(has, &[CHECK_SPEED_LIMIT]),
        Event::SharpCurve => first(has, &[SHARP_CURVE]),
        Event::Fog => first(has, &[FOG, FOG_AGAIN]),
        Event::Rain => first(has, &[SLIPPERY_ROAD]),
        Event::LaneLeft => lane(LEFT_LANES),
        Event::LaneRight => lane(RIGHT_LANES),
        Event::ContinueStraight => first(has, &[STRAIGHT_TO_NEXT, STRAIGHT, STRAIGHT_LANE]),
        _ => None,
    }
}

/// The utterance for `event` said `when`, from the phrases (and effects) the voice `has`; None when the voice
/// cannot say it. A stage cue must name a distance that is not longer than the distance left.
pub fn compose(event: Event, when: When, has: impl Fn(u16) -> bool) -> Option<Utterance> {
    compose_with(event, when, Detail::None, has)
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

/// The utterance for `event` said `when` with `detail`, as `compose`.
pub fn compose_with(event: Event, when: When, detail: Detail, has: impl Fn(u16) -> bool) -> Option<Utterance> {
    if let (Event::Toll, When::Now, Detail::Fare(won)) = (event, when, detail) {
        return fare(&has, won);
    }
    let mut u = Utterance::default();
    if let Some(id) = notice(&has, event, detail) {
        let lead = match event {
            Event::Start | Event::SafeStart => Some(effect::START),
            Event::Arrive => Some(effect::ARRIVE),
            _ => None,
        };
        if let Some(fx) = lead.filter(|&fx| has(fx)) {
            u.push(fx);
        }
        u.push(id);
        return Some(u);
    }
    if let Some(next) = event.and_then_of() {
        let (location, action) = maneuver(&has, next, Detail::None)?;
        u.push(first(&has, &[phrase::AND_THEN])?);
        if let Some(id) = location {
            u.push(id);
        }
        u.push(action);
        return Some(u);
    }
    let (location, action) = maneuver(&has, event, detail)?;
    let lead = match when {
        When::Stage(remaining) => Some(distance(&has, remaining)?),
        When::Now => first(&has, &[phrase::SOON]),
    };
    if (when == When::Now || lead == Some(phrase::SOON)) && has(effect::LAST_STAGE) {
        u.push(effect::LAST_STAGE);
    }
    if let Some(id) = lead {
        u.push(id);
    }
    if let Some(id) = location {
        u.push(id);
    }
    u.push(action);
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

    /// The phrases (below `TAKE_STEP`) and the length of their longest take.
    pub fn phrasebook(&self) -> HashMap<u16, u32> {
        let mut book = HashMap::new();
        for (&id, &(_, _, ms)) in &self.entries {
            let len = book.entry(id % phrase::TAKE_STEP).or_insert(0);
            *len = (*len).max(ms);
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

    fn voice(missing: &[u16]) -> impl Fn(u16) -> bool {
        let missing = missing.to_vec();
        move |id| !missing.contains(&id) && (100..2210).contains(&id)
    }

    fn ids(event: Event, when: When, has: impl Fn(u16) -> bool) -> Option<Vec<u16>> {
        compose(event, when, has).map(|u| u.ids().to_vec())
    }

    fn ids_with(event: Event, when: When, detail: Detail, has: impl Fn(u16) -> bool) -> Option<Vec<u16>> {
        compose_with(event, when, detail, has).map(|u| u.ids().to_vec())
    }

    #[test]
    fn stage_names_the_longest_distance_not_beyond_what_is_left() {
        assert_eq!(ids(Event::TurnLeft, When::Stage(1_080.0), voice(&[])), Some(vec![109, 300]));
        assert_eq!(ids(Event::TurnLeft, When::Stage(560.0), voice(&[])), Some(vec![104, 300]));
        assert_eq!(ids(Event::TurnLeft, When::Stage(299.0), voice(&[])), Some(vec![101, 300]));
        assert_eq!(ids(Event::TurnLeft, When::Stage(560.0), voice(&[104])), Some(vec![103, 300]));
    }

    #[test]
    fn effect_ids_sit_above_every_phrase_and_take() {
        let ids: Vec<u16> = effect::EFFECTS.iter().map(|e| effect::id(e).unwrap()).collect();
        assert!(ids.iter().all(|&id| id >= 4 * phrase::TAKE_STEP && effect::name(id).is_some()));
        assert_eq!(effect::id("snd_5"), Some(effect::LAST_STAGE));
    }

    #[test]
    fn effects_lead_start_arrival_and_the_last_stage_only() {
        let fx = |e: Event, w: When| compose(e, w, |_| true).map(|u| u.ids().to_vec());
        assert_eq!(fx(Event::Start, When::Now), Some(vec![effect::START, 900]));
        assert_eq!(fx(Event::SafeStart, When::Now), Some(vec![effect::START, 9001]));
        assert_eq!(fx(Event::Arrive, When::Now), Some(vec![effect::ARRIVE, 901]));
        assert_eq!(fx(Event::TurnLeft, When::Now), Some(vec![effect::LAST_STAGE, 101, 300]));
        assert_eq!(fx(Event::TurnLeft, When::Stage(250.0)), Some(vec![effect::LAST_STAGE, 101, 300]));
        assert_eq!(fx(Event::TurnLeft, When::Stage(350.0)), Some(vec![102, 300]));
        assert_eq!(fx(Event::Recompute, When::Now), Some(vec![902]));
        assert_eq!(fx(Event::SharpCurve, When::Now), Some(vec![1001]));
        assert_eq!(fx(Event::AndThenTurnLeft, When::Now), Some(vec![100, 300]));
    }

    /// Every detail a cue can carry.
    fn details() -> Vec<Detail> {
        let lanes = (0..=11).map(Detail::Lane);
        let forks = [Side::Left, Side::Right].into_iter().flat_map(|s| [Fork::Into(s), Fork::Beside(s)]);
        let fares = (1..=4).flat_map(|place| (1..=9).map(move |d| d * 10u32.pow(place))).chain([0, 2_500, 12_500]);
        [Detail::None]
            .into_iter()
            .chain(lanes)
            .chain(forks.map(Detail::Fork))
            .chain(fares.map(Detail::Fare))
            .collect()
    }

    #[test]
    fn composed_lists_every_phrase_compose_uses() {
        let listed = |id: u16| phrase::COMPOSED.contains(&id) || id >= effect::EFFECT_BASE;
        let whens = || {
            [When::Now, When::Stage(150.0), When::Stage(250.0)]
                .into_iter()
                .chain(phrase::DISTANCES.iter().map(|&(m, _)| When::Stage(m as f32)))
        };
        let details = details();
        let cues = || Event::ALL.iter().flat_map(|&e| details.iter().flat_map(move |&d| whens().map(move |w| (e, w, d))));
        for (event, when, detail) in cues() {
            assert_eq!(
                compose_with(event, when, detail, listed),
                compose_with(event, when, detail, |_| true),
                "{event:?} {when:?} {detail:?}"
            );
        }
        // Fallback phrases show up once the voice lacks the one or two phrases they stand in for.
        let all = phrase::COMPOSED;
        for &id in all {
            let used = all.iter().flat_map(|&a| all.iter().map(move |&b| (a, b))).any(|(a, b)| {
                cues().any(|(e, w, d)| compose_with(e, w, d, |x| x != a && x != b).is_some_and(|u| u.ids().contains(&id)))
            });
            assert!(used, "phrase {id} is never composed");
        }
    }

    #[test]
    fn lane_cue_names_the_lane_it_is_given_or_else_its_side() {
        let lane = |event, detail, has| ids_with(event, When::Now, detail, has);
        assert_eq!(lane(Event::LaneRight, Detail::Lane(3), voice(&[])), Some(vec![2202]));
        assert_eq!(lane(Event::LaneLeft, Detail::Lane(1), voice(&[])), Some(vec![2200]));
        assert_eq!(lane(Event::LaneLeft, Detail::Lane(10), voice(&[])), Some(vec![2209]));
        assert_eq!(lane(Event::LaneLeft, Detail::None, voice(&[])), Some(vec![phrase::LEFT_LANES]));
    }

    #[test]
    fn a_lane_number_the_voice_cannot_say_gets_no_lane_cue_not_the_side() {
        let lane = |event, detail, has| ids_with(event, When::Now, detail, has);
        assert_eq!(lane(Event::LaneRight, Detail::Lane(3), voice(&[2202])), None);
        assert_eq!(lane(Event::LaneRight, Detail::Lane(11), voice(&[])), None);
        assert_eq!(lane(Event::LaneLeft, Detail::Lane(0), voice(&[])), None);
    }

    #[test]
    fn fork_cue_names_the_road_the_route_takes_and_falls_back_within_the_voice() {
        let fork = |event, f, missing: &[u16]| ids_with(event, When::Stage(320.0), Detail::Fork(f), voice(missing));
        assert_eq!(fork(Event::Tunnel, Fork::Into(Side::Left), &[]), Some(vec![102, 342]));
        assert_eq!(fork(Event::Tunnel, Fork::Beside(Side::Right), &[]), Some(vec![102, 345]));
        assert_eq!(fork(Event::Overpass, Fork::Into(Side::Right), &[]), Some(vec![102, 348]));
        assert_eq!(fork(Event::Overpass, Fork::Beside(Side::Left), &[]), Some(vec![102, 347]));
        assert_eq!(fork(Event::Underpass, Fork::Into(Side::Left), &[]), Some(vec![102, 350]));
        assert_eq!(fork(Event::Underpass, Fork::Beside(Side::Right), &[]), Some(vec![102, 353]));
        assert_eq!(fork(Event::Tunnel, Fork::Into(Side::Right), &[344]), Some(vec![102, phrase::ENTER_TUNNEL]));
        assert_eq!(fork(Event::Tunnel, Fork::Beside(Side::Left), &[343]), Some(vec![102, phrase::BESIDE_TUNNEL]));
        assert_eq!(fork(Event::Underpass, Fork::Beside(Side::Left), &[351]), None);
        assert_eq!(fork(Event::Tunnel, Fork::Into(Side::Left), &[342, 340]), None);
        assert_eq!(ids_with(Event::Overpass, When::Now, Detail::None, voice(&[])), Some(vec![101, 310]));
    }

    #[test]
    fn toll_fare_is_said_at_the_booth_digit_by_digit_within_one_utterance() {
        let toll = |when, won, missing: &[u16]| ids_with(Event::Toll, when, Detail::Fare(won), voice(missing));
        assert_eq!(toll(When::Now, 2_500, &[]), Some(vec![401, 432, 425, 402]));
        assert_eq!(toll(When::Now, 1_000, &[]), Some(vec![401, 431, 402]));
        assert_eq!(toll(When::Now, 50_000, &[]), Some(vec![401, 445, 402]));
        assert_eq!(toll(When::Now, 990, &[]), Some(vec![401, 429, 419, 402]));
        assert_eq!(toll(When::Stage(320.0), 2_500, &[]), Some(vec![102, phrase::TOLL]));
        assert_eq!(toll(When::Now, 12_500, &[]), None);
        assert_eq!(toll(When::Now, 2_505, &[]), None);
        assert_eq!(toll(When::Now, 100_000, &[]), None);
        assert_eq!(toll(When::Now, 0, &[]), None);
        assert_eq!(toll(When::Now, 2_500, &[425]), None);
    }

    #[test]
    fn rail_crossing_and_rest_areas_are_said_with_their_distance() {
        assert_eq!(ids(Event::RailCrossing, When::Stage(320.0), voice(&[])), Some(vec![102, 1010]));
        assert_eq!(ids(Event::RestArea, When::Stage(320.0), |id| id != 101), Some(vec![102, 9006]));
        assert_eq!(ids(Event::LastRestArea, When::Stage(320.0), |id| id != 101), Some(vec![102, 9005]));
        assert_eq!(ids(Event::RestArea, When::Stage(320.0), |id| id != 9006), None);
    }

    #[test]
    fn chained_exit_keeps_its_side() {
        assert_eq!(ids(Event::AndThenExitLeft, When::Now, voice(&[])), Some(vec![100, 201, 306]));
        assert_eq!(ids(Event::AndThenExitRight, When::Now, voice(&[])), Some(vec![100, 202, 306]));
        assert_eq!(ids(Event::AndThenExitRight, When::Now, voice(&[202])), Some(vec![100, 306]));
    }

    #[test]
    fn split_effect_separates_the_lead_effect_only() {
        let u = compose(Event::TurnLeft, When::Now, |_| true).unwrap();
        assert_eq!(u.split_effect().map(|(fx, w)| (fx, w.ids().to_vec())), Some((effect::LAST_STAGE, vec![101, 300])));
        assert_eq!(Utterance::from_ids(&[101, 300]).split_effect(), None);
    }

    #[test]
    fn missing_effect_leaves_the_voice_alone() {
        let no_fx = |id: u16| id < effect::EFFECT_BASE;
        assert_eq!(compose(Event::Start, When::Now, no_fx).unwrap().ids(), [900]);
        assert_eq!(compose(Event::TurnLeft, When::Now, no_fx).unwrap().ids(), [101, 300]);
    }

    #[test]
    fn exit_names_its_side_unless_the_voice_lacks_it() {
        assert_eq!(ids(Event::ExitRight, When::Stage(320.0), voice(&[])), Some(vec![102, 202, 306]));
        assert_eq!(ids(Event::ExitLeft, When::Now, voice(&[201])), Some(vec![101, 306]));
    }

    #[test]
    fn voice_without_soon_says_the_maneuver_alone_at_the_turn_and_skips_short_stages() {
        let sparse = voice(&[101, 200, 338, 340]);
        assert_eq!(ids(Event::TurnRight, When::Now, &sparse), Some(vec![301]));
        assert_eq!(ids(Event::TurnRight, When::Stage(250.0), &sparse), None);
        assert_eq!(ids(Event::TurnRight, When::Stage(350.0), &sparse), Some(vec![102, 301]));
    }

    #[test]
    fn missing_maneuver_phrase_drops_the_cue() {
        assert_eq!(ids(Event::Tunnel, When::Stage(400.0), voice(&[340])), None);
        assert_eq!(ids(Event::AndThenTurnLeft, When::Now, voice(&[100])), None);
        assert_eq!(ids(Event::AndThenTurnLeft, When::Now, voice(&[])), Some(vec![100, 300]));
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
        assert_eq!((book.len(), book.get(&300)), (2, Some(&26)));
    }
}
