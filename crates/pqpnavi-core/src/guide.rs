//! PqpNavi guidance: a pure state machine that turns snapshots of a route polyline and the car into the voice
//! cues to speak. Plain data goes in and out, so recorded logs replay it exactly; nothing here knows the game.

pub use navpack::{Clock, Fork, Lane, Side, Stage};
use navpack::{Cue, Detail, Event, Utterance, When, compose};
use std::collections::{HashMap, HashSet};

pub type V3 = [f32; 3];

/// A bend smaller than this keeps to the road rather than taking a new way.
const KEEP_MIN_DEG: f32 = 25.0;
const TURN_MIN_DEG: f32 = 60.0;
const UTURN_MIN_DEG: f32 = 150.0;
/// Path length either side of a junction that sets its in and out directions, unless another junction is closer.
const DIRECTION_SPAN_M: f32 = 15.0;
/// A distance cue still fits while the remaining distance is at least this share of the distance it names.
const DISTANCE_CUE_FLOOR: f32 = 0.7;
/// The at-maneuver cue ends at least this long before the junction, and starts no closer than `AT_TURN_MIN_M`.
const AT_TURN_MARGIN_S: f32 = 1.0;
const AT_TURN_MIN_M: f32 = 15.0;
/// The at-maneuver cue starts at least this long before the junction, however short its words: KakaoNavi's last
/// stage, 150 m in the city and 250 m on fast roads, comes 9 s ahead at 60 and 100 km/h.
const AT_TURN_LEAD_S: f32 = 9.0;
const ARRIVE_M: f32 = 30.0;
/// A route that disappears this close to its destination was reached.
const ARRIVE_ON_CLEAR_M: f32 = 80.0;
const ANNOUNCE_STALE_MS: u32 = 6_000;
const GAP_MS: u32 = 250;
const SAME_DEST_M: f32 = 5.0;
/// How far ahead a replacement route can change what the driver must do.
const REROUTE_LOOK_M: f32 = 1_000.0;
/// A route point this close to another route's line lies on the same road: an undivided road of three lanes and a
/// parking lane each way is about 24 m from kerb to kerb around the node line between them.
const SAME_ROAD_M: f32 = 12.0;
/// Roads crossing above one another are at least this far apart in height: a bridge clears the road below by
/// about 5 m, its deck included.
const LEVEL_M: f32 = 5.0;
/// A car farther than this from its route has left the road the route follows: two 3.5 m highway lanes, so a
/// car in any lane of a three-lane road is nearer, wherever across it the game draws the route.
const LEFT_ROUTE_M: f32 = 7.0;
/// A car facing back along its route is more than this far from the route's direction.
const WRONG_WAY_DEG: f32 = 120.0;
const WRONG_WAY_MS: u32 = 2_000;
const WRONG_WAY_MIN_SPEED: f32 = 2.0;
/// The car's way is read from where it moved since the last snapshot once that is at least this far.
const MOTION_M: f32 = 0.1;
/// Route segments searched for the car, counted from the node it last passed.
const SEARCH_SEGMENTS: usize = 3;
/// Junctions this close along the route are one maneuver.
const SAME_TURN_M: f32 = 40.0;
/// Junction nodes this close along the route are one crossing (logged GPS routes put a crossing's nodes 7 to
/// 12 m apart).
const SAME_JUNCTION_M: f32 = 20.0;
/// A maneuver less than this after another is announced with it ("이어서"): KakaoNavi's distances after a
/// maneuver on a fast road and on any other.
const AND_THEN_FAST_M: f32 = 450.0;
const AND_THEN_M: f32 = 250.0;
/// Cues of one place start at least this far apart in time: KakaoNavi's closest city stages, 350 m and 150 m,
/// at 60 km/h.
const MIN_CUE_GAP_S: f32 = 12.0;
/// "다음 안내까지 직진" after a maneuver when the next instruction is farther than this.
const CONTINUE_M: f32 = 600.0;
/// Highway stretches shorter than this are fast ramps or connectors, not a highway to enter.
const HIGHWAY_MIN_M: f32 = 200.0;
/// A junction this close before a highway's start is the ramp the highway cue replaces.
const RAMP_M: f32 = 60.0;
/// The junction where the route leaves a highway lies at most this far before the highway ends.
const EXIT_SEARCH_M: f32 = 200.0;
const CURVE_SPAN_M: f32 = 20.0;
const SHARP_CURVE_DEG: f32 = 60.0;
const CURVE_CLEAR_M: f32 = 25.0;
const TUNNEL_MIN_M: f32 = 50.0;
/// Another road this much above or below the route at a crossing.
pub const GRADE_SEPARATION_M: f32 = 4.0;
/// The route climbs or dips this much around the crossing, so it is the route that goes over or under.
pub const RAMP_RISE_M: f32 = 3.0;
const RAMP_LOOK_M: f32 = 120.0;
/// Korea's slope warning signs (도로교통법 시행규칙 별표 6, signs 116 and 117) mark grades from 3 % on roads
/// designed for 100 km/h to 10 % on the slowest; a grade steep for any road is the last.
const STEEP_GRADE: f32 = 0.10;
/// A grade is measured over at least this much route, so a node's height rounding does not make one.
const GRADE_SPAN_M: f32 = 50.0;
/// Contexts of one kind closer than this are one.
pub const CONTEXT_MERGE_M: f32 = 150.0;
/// The speed (m/s, about 11 km/h) at which a car counts as moved off; getting in can nudge a car below it.
const MOVED_OFF_SPEED: f32 = 3.0;
const SPEEDING_MS: u32 = 5_000;
const SPEEDING_REPEAT_MS: u32 = 60_000;
/// Crime and Consequence's TrafficLaw.IsHighway: a street is a highway when a whole word of its name is one of
/// these, ignoring case.
const HIGHWAY_WORDS: [&str; 13] = [
    "Expy",
    "Expressway",
    "Skyway",
    "Bridge",
    "Tunnel",
    "Tpke",
    "Turnpike",
    "Hwy",
    "Highway",
    "Fwy",
    "Freeway",
    "Pkwy",
    "Parkway",
];
/// Liberty City's freeways (grandtheftwiki.com/Freeways_in_GTA_IV) by their names in the game's text. Union
/// Drive East and West have no highway word in their names.
const FREEWAYS: [&str; 6] = [
    "Algonquin - Dukes Expressway",
    "Broker - Dukes Expressway",
    "Northern Expressway",
    "Plumbers Skyway",
    "Union Drive East",
    "Union Drive West",
];
/// A name ending in one of these (before a compass point) is a street, whatever comes before: "Bridge Lane North".
const STREET_TYPES: [&str; 7] = ["Lane", "Street", "Avenue", "Road", "Place", "Way", "Boulevard"];
const COMPASS: [&str; 4] = ["North", "South", "East", "West"];
/// Crime and Consequence's TrafficLaw.HasCamera: the world is cut into cells this wide, and a hash of the cell
/// below this share of its range puts a red-light camera in every signal of the cell.
const CAMERA_CELL_M: f32 = 120.0;
const CAMERA_SHARE: f64 = 0.35;
/// The camera warning is for a car on its way to the junction, not one standing at it.
const MOVING_MIN_SPEED: f32 = 2.0;
/// The app chimes at a camera from the moment the car reaches it until the car is this far past it.
const CHIME_PAST_M: f32 = 100.0;
/// Lane guidance needs at least this many lanes in the route's direction before the maneuver.
const LANE_GUIDANCE_MIN_LANES: u8 = 2;
/// A weather's warning is said again only this long after the last one.
const WEATHER_REPEAT_MS: u32 = 600_000;
const OFF_ROUTE_M: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crossing {
    /// The route segment from point `seg` to `seg + 1` crosses another road at this fraction of its length.
    pub seg: usize,
    pub t: f32,
    /// Height of the other road there.
    pub z: f32,
}

/// What the guide knows of the road at a route point.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct RoadPoint {
    /// Roads meet here, so the route can turn.
    pub junction: bool,
    /// An expressway or highway.
    pub fast: bool,
    /// The fast road is an urban expressway (도시고속도로).
    pub urban: bool,
    pub tunnel: bool,
    /// Lanes in the route's direction on the road from the point before to this one; 0 when unknown.
    pub lanes: u8,
    /// The speed limit of the point's own street; None when its node is unread or unnamed.
    pub limit: Option<SpeedLimit>,
}

/// Something the route segment from point `seg` to `seg + 1` passes, at `at` (the segment is the straight line
/// between two GPS points, so `at` can lie off it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Landmark {
    pub seg: usize,
    pub at: V3,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Toll {
    pub site: Landmark,
    /// The fare in won, where the game states one.
    pub fare_won: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Route {
    pub dest: V3,
    pub points: Vec<V3>,
    /// The road at each point; points past its end are plain road.
    pub roads: Vec<RoadPoint>,
    pub crossings: Vec<Crossing>,
    /// Traffic lights or camera sites the route reaches.
    pub signals: Vec<Landmark>,
    /// Toll booth sites the route passes, each once.
    pub tolls: Vec<Toll>,
    /// Railway level crossings the route passes.
    pub rail_crossings: Vec<Landmark>,
    /// Rest areas the route passes on the way to its destination.
    pub rest_areas: Vec<Landmark>,
    /// The roads at the route's junction groups, where the map knows them.
    pub junctions: Junctions,
    /// The maneuvers the game itself lists, where it has such a list; they replace the turns read from the
    /// route's junctions and shape. An empty list means the game names no maneuver. Highway entries and exits
    /// still come from the route's fast stretches.
    pub turns: Option<Vec<GivenTurn>>,
    /// The lanes, exits or roads the game names for maneuvers, where it names them.
    pub lanes: Vec<GivenLane>,
    /// The maneuvers the game's map names at some points (a fork before a tunnel, a rotary, a junction where the
    /// route leaves one highway for another, ...). Each is the maneuver at its point, in place of the one read
    /// from the route's junctions or the game's turn list.
    pub given: Vec<GivenManeuver>,
    /// The points where another route the game shows leaves this one.
    pub alternatives: Vec<usize>,
    /// Stretches of road the game's map marks, each from its point on.
    pub zones: Vec<GivenZone>,
}

/// A stretch of road the map marks from route point `index` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GivenZone {
    pub index: usize,
    pub zone: Zone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// The road narrows: fewer lanes from here.
    Narrows,
    /// A climbing lane begins.
    ClimbingLane,
    /// The road floods in rain, such as an underpass below the sea.
    FloodsInRain,
}

impl Zone {
    fn event(self) -> Event {
        match self {
            Zone::Narrows => Event::RoadNarrows,
            Zone::ClimbingLane => Event::ClimbingLane,
            Zone::FloodsInRain => Event::FloodProne,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Structure {
    Tunnel,
    Overpass,
    Underpass,
}

impl Structure {
    fn event(self) -> Event {
        match self {
            Structure::Tunnel => Event::Tunnel,
            Structure::Overpass => Event::Overpass,
            Structure::Underpass => Event::Underpass,
        }
    }
}

/// A maneuver the game's map names at route point `index` or the junction group that holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GivenManeuver {
    pub index: usize,
    pub maneuver: Maneuver,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maneuver {
    /// The road the route takes where the road forks before a tunnel, overpass or underpass.
    Fork(Structure, Fork),
    /// The route leaves one highway for another, on the road to this side.
    HighwayChange(Side),
    /// The route leaves a rotary or a roundabout by the road at this hour.
    Rotary(Clock),
    Roundabout(Clock),
    /// The route leaves a junction of many roads by the road at this hour; straight on (12) is no cue.
    Direction(Clock),
    /// The route keeps straight on the branch on this side where the road forks.
    Straight(Side),
    /// The road splits in two and joins again.
    JoinAfterBranch,
    /// A left turn without its own signal.
    UnprotectedLeft,
}

impl Maneuver {
    fn cue(self) -> (Event, Detail) {
        let side = |s: Side, left, right| if s == Side::Left { left } else { right };
        match self {
            Maneuver::Fork(structure, fork) => (structure.event(), Detail::Fork(fork)),
            Maneuver::HighwayChange(s) => (side(s, Event::HighwayChangeLeft, Event::HighwayChangeRight), Detail::None),
            Maneuver::Rotary(c) => (Event::Rotary, Detail::Clock(c)),
            Maneuver::Roundabout(c) => (Event::Roundabout, Detail::Clock(c)),
            Maneuver::Direction(c) => (Event::Direction, Detail::Clock(c)),
            Maneuver::Straight(s) => (side(s, Event::StraightLeft, Event::StraightRight), Detail::None),
            Maneuver::JoinAfterBranch => (Event::JoinAfterBranch, Detail::None),
            Maneuver::UnprotectedLeft => (Event::UnprotectedLeft, Detail::None),
        }
    }
}

/// The lane, exit or road to take for the maneuver at route point `index` or at the junction group that holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GivenLane {
    pub index: usize,
    pub lane: Lane,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnKind {
    Turn,
    Keep,
    Exit,
    UTurn,
}

/// A maneuver at route point `index` from the game's own turn list. Indices past the route's points are
/// ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GivenTurn {
    pub index: usize,
    pub kind: TurnKind,
    pub side: Side,
}

impl GivenTurn {
    fn event(self) -> Event {
        let side = |left, right| if self.side == Side::Left { left } else { right };
        match self.kind {
            TurnKind::Turn => side(Event::TurnLeft, Event::TurnRight),
            TurnKind::Keep => side(Event::KeepLeft, Event::KeepRight),
            TurnKind::Exit => side(Event::ExitLeft, Event::ExitRight),
            TurnKind::UTurn => Event::UTurn,
        }
    }
}

/// A plan-view direction, kept as given so a logged one replays bit for bit; finite with a length.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PlanDirection([f32; 2]);

impl PlanDirection {
    fn new(v: [f32; 2]) -> Option<PlanDirection> {
        v[0].hypot(v[1]).is_normal().then_some(PlanDirection(v))
    }

    fn unit(self) -> [f32; 2] {
        let len = self.0[0].hypot(self.0[1]);
        [self.0[0] / len, self.0[1] / len]
    }
}

/// The roads at one crossing in plan view, each as its direction of travel over about `DIRECTION_SPAN_M`: the
/// road the route comes in on, the road it leaves on, and every other road a car can leave on.
#[derive(Clone, Debug, PartialEq)]
pub struct JunctionGeometry {
    approach: PlanDirection,
    selected: PlanDirection,
    alternatives: Vec<PlanDirection>,
}

impl JunctionGeometry {
    /// None when a direction is not finite or has no length.
    pub fn new(approach: [f32; 2], selected: [f32; 2], alternatives: Vec<[f32; 2]>) -> Option<JunctionGeometry> {
        Some(JunctionGeometry {
            approach: PlanDirection::new(approach)?,
            selected: PlanDirection::new(selected)?,
            alternatives: alternatives.into_iter().map(PlanDirection::new).collect::<Option<_>>()?,
        })
    }

    pub fn approach(&self) -> [f32; 2] {
        self.approach.0
    }

    pub fn selected(&self) -> [f32; 2] {
        self.selected.0
    }

    pub fn alternatives(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.alternatives.iter().map(|d| d.0)
    }

    /// How far road `d` bends from the approach, positive left.
    fn bend(&self, d: PlanDirection) -> f32 {
        turn_deg(self.approach.unit(), d.unit())
    }
}

/// The roads at each junction group of a route (`junction_groups`, in order), None where they are unknown;
/// empty for a route without road data.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Junctions(Vec<Option<JunctionGeometry>>);

impl Junctions {
    /// The roads at the junction groups of `route` that start at each entry's point index; None when an entry's
    /// index starts no group, or two entries start the same one.
    pub fn for_route(route: &Route, entries: Vec<(usize, JunctionGeometry)>) -> Option<Junctions> {
        let groups = junction_groups(route);
        let mut out = vec![None; groups.len()];
        for (first, geometry) in entries {
            let group = groups.iter().position(|g| g[0] == first)?;
            if out[group].replace(geometry).is_some() {
                return None;
            }
        }
        Some(Junctions(out))
    }

    /// The roads at the `group`th junction group.
    pub fn get(&self, group: usize) -> Option<&JunctionGeometry> {
        self.0.get(group)?.as_ref()
    }

    /// The first point index of each junction group of `route` whose roads are known, with its roads.
    pub fn entries<'a>(&'a self, route: &Route) -> impl Iterator<Item = (usize, &'a JunctionGeometry)> {
        junction_groups(route).into_iter().zip(&self.0).filter_map(|(g, j)| Some((g[0], j.as_ref()?)))
    }
}

impl Route {
    fn road(&self, i: usize) -> RoadPoint {
        self.roads.get(i).copied().unwrap_or_default()
    }

    fn junction(&self, i: usize) -> bool {
        self.road(i).junction
    }

    fn fast(&self, i: usize) -> bool {
        self.road(i).fast
    }

    fn tunnel(&self, i: usize) -> bool {
        self.road(i).tunnel
    }

    /// The lane the game names for the maneuver at point `index`.
    fn given_lane(&self, index: usize) -> Option<Lane> {
        let (groups, cum) = (junction_groups(self), cumulative(&self.points));
        self.lanes.iter().find(|l| one_maneuver(&groups, &cum, l.index, index)).map(|l| l.lane)
    }
}

/// Route points `a` and `b` are the place of one maneuver: the same point, or in one of the junction groups `groups`
/// no farther apart along the route (`cum`) than one maneuver spans. A group can hold several maneuvers, such as the
/// turns of a jog.
fn one_maneuver(groups: &[Vec<usize>], cum: &[f32], a: usize, b: usize) -> bool {
    a == b || (groups.iter().any(|g| g.contains(&a) && g.contains(&b)) && (cum[a] - cum[b]).abs() <= SAME_TURN_M)
}

#[derive(Clone, Debug, PartialEq)]
pub enum RouteState {
    None,
    /// The game has a destination but no route the car is on: still calculating, or the car left the route.
    Calculating {
        dest: V3,
    },
    Ready(Route),
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub time_ms: u32,
    /// The player is in a vehicle.
    pub driving: bool,
    pub pos: V3,
    /// Heading in degrees: 0 faces +y, growing counter-clockwise.
    pub heading_deg: f32,
    pub speed: f32,
    pub route: RouteState,
    pub weather: Weather,
    /// The speed limit of the street of the road node nearest the car; the limit off the route.
    pub limit: SpeedLimit,
}

/// The weather, as far as driving in it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Weather {
    #[default]
    Clear,
    /// Rain or drizzle: the road is wet.
    Rain,
    Fog,
}

impl Weather {
    fn warning(self) -> Option<Event> {
        match self {
            Weather::Clear => None,
            Weather::Rain => Some(Event::Rain),
            Weather::Fog => Some(Event::Fog),
        }
    }
}

/// A street's speed limit: the one the game posts, or where it posts none, the setting for a highway or for
/// any other street.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpeedLimit {
    City,
    Highway,
    /// m/s.
    Posted(f32),
}

impl SpeedLimit {
    /// The setting for a street that is a highway or not.
    pub fn setting(highway: bool) -> SpeedLimit {
        if highway { SpeedLimit::Highway } else { SpeedLimit::City }
    }
}

/// Speed limits in m/s, by whether the street is a highway, for streets the game posts none on.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub city: f32,
    pub highway: f32,
}

pub const DEFAULT_SPEED_LIMIT_KMH: u32 = 80;
pub const DEFAULT_HIGHWAY_SPEED_LIMIT_KMH: u32 = 110;

impl Limits {
    pub fn from_kmh(city: u32, highway: u32) -> Limits {
        Limits { city: city as f32 / 3.6, highway: highway as f32 / 3.6 }
    }

    fn of(&self, limit: SpeedLimit) -> f32 {
        match limit {
            SpeedLimit::City => self.city,
            SpeedLimit::Highway => self.highway,
            SpeedLimit::Posted(ms) => ms,
        }
    }
}

/// Whether the street named `name` (English) gets the highway speed limit: one of Liberty City's freeways, or
/// a highway by its words.
pub fn is_highway(name: &str) -> bool {
    is_highway_with(name, &FREEWAYS)
}

/// Whether the street named `name` (English) gets the highway speed limit: one of `freeways`, or a highway by
/// the Crime and Consequence word rules (excluding names ending in a street type).
pub fn is_highway_with(name: &str, freeways: &[&str]) -> bool {
    freeways.contains(&name) || highway_by_name(name)
}

/// Whether a street named `name` is a highway by its words: Crime and Consequence's rule (its .NET `\b` word
/// boundaries make a match a whole run of word characters; `char::is_alphanumeric` and `_` stand in for .NET's
/// `\w`), unless the name ends in a street type.
pub fn highway_by_name(name: &str) -> bool {
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).collect();
    let is = |word: &str, set: &[&str]| set.iter().any(|s| s.eq_ignore_ascii_case(word));
    let ending = match words.as_slice() {
        [.., last, compass] if is(compass, &COMPASS) => *last,
        [.., last] => *last,
        [] => "",
    };
    words.iter().any(|w| is(w, &HIGHWAY_WORDS)) && !is(ending, &STREET_TYPES)
}

/// Crime and Consequence's red-light camera cells: a hash of the 120 m cell the position is in, with i32
/// wrapping arithmetic and logical shifts as in its C# code.
pub fn has_camera(pos: V3) -> bool {
    let cx = (pos[0] / CAMERA_CELL_M).floor() as i32;
    let cy = (pos[1] / CAMERA_CELL_M).floor() as i32;
    let a = cx.wrapping_mul(-1_640_531_535) ^ cy.wrapping_mul(40_503);
    let b = (a ^ (a as u32 >> 16) as i32).wrapping_mul(-2_048_144_789);
    let c = (b ^ (b as u32 >> 13) as i32).wrapping_mul(-1_028_477_387);
    let u = (c ^ (c as u32 >> 16) as i32) as u32;
    (u as f64 / 4_294_967_296.0) < CAMERA_SHARE
}

/// The phrases a voice has (ids below `phrase::TAKE_STEP`), with the length of each one's longest take.
pub type Phrasebook = HashMap<u16, u32>;

/// Distance stages before a place, in metres from it, and which of the app's stages each is: when its distance
/// cues come due, and the takes they are said in.
pub type Tier = &'static [(u32, Stage)];

/// KakaoNavi uses 2100/1100/650 before a maneuver on fast roads and 1100/550/350 elsewhere, then the cue at the
/// place; Liberty City is far smaller, so a maneuver on its fast roads gets the app's stages for other roads, any
/// other only the last two, each just above a distance the voices can say ("1km", "500m", "300m"), which the cue
/// then names.
const FAST_STAGES: Tier = &[(1_100, Stage::Far), (550, Stage::Middle), (330, Stage::Near)];
pub const CITY_STAGES: Tier = &[(550, Stage::Middle), (330, Stage::Near)];
const CONTEXT_STAGES: Tier = &[(330, Stage::Near)];
/// A sharp curve gets one warning ahead of it.
const CURVE_STAGES: Tier = &[(200, Stage::Near)];

/// Distance stages for a game map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stages {
    pub fast: Tier,
    pub city: Tier,
    pub context: Tier,
    pub curve: Tier,
}

impl Stages {
    pub const GTA4: Stages =
        Stages { fast: FAST_STAGES, city: CITY_STAGES, context: CONTEXT_STAGES, curve: CURVE_STAGES };
}

/// How red-light/speed cameras are sourced along a route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraMode {
    /// GTA IV (Crime and Consequence): filter `route.signals` through `has_camera(pos)`.
    SignalsByCell,
    /// Real map cameras only: announce every landmark in `route.signals` directly and ignore `has_camera`.
    ExplicitOnly,
}

/// Configuration for [`Guide::with_config`].
#[derive(Clone, Copy, Debug)]
pub struct GuideConfig {
    pub limits: Limits,
    pub stages: Stages,
    pub camera_mode: CameraMode,
}

impl GuideConfig {
    pub fn gta4(limits: Limits) -> GuideConfig {
        GuideConfig { limits, stages: Stages::GTA4, camera_mode: CameraMode::SignalsByCell }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Say {
    pub event: Event,
    /// The distance stage the cue belongs to; None for a cue at the place itself or one not about a place.
    pub at_m: Option<u32>,
    pub duration_ms: u32,
    /// Route distance to the maneuver, context or destination when the cue started.
    pub remaining_m: Option<f32>,
    pub node: Option<V3>,
    pub utterance: Utterance,
    /// The maneuver the cue names after its own ("이어서").
    pub then: Option<Then>,
}

/// A maneuver named after the one a cue is about, with its place and the route distance to it when the cue started.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Then {
    pub event: Event,
    pub node: V3,
    pub remaining_m: f32,
}

/// A cue as PqpNavi.log writes it.
pub fn cue_text(s: &Say) -> String {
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
    if let Some(n) = s.then {
        let p = n.node;
        t += &format!(
            " then={} then_rem={:.1} then_node={:.1},{:.1},{:.1}",
            n.event.name(),
            n.remaining_m,
            p[0],
            p[1],
            p[2]
        );
    }
    let ids: Vec<String> = s.utterance.ids().iter().map(u16::to_string).collect();
    t + &format!(" dur={} phrases={}", s.duration_ms, ids.join(","))
}

#[derive(Debug, Default)]
pub struct Step {
    pub say: Option<Say>,
    pub dropped: Vec<Say>,
    /// The player got out of the car this step: the guide speaks in the car, so what plays stops.
    pub got_out: bool,
}

/// A place on the route that gets a cue: a maneuver or a road context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub index: usize,
    pub node: V3,
    pub event: Event,
    pub turn_deg: f32,
    /// Lanes in the route's direction on the road into the maneuver; 0 when unknown or not a maneuver.
    pub lanes: u8,
    /// The place lies this far along the route past point `index`.
    pub ahead_m: f32,
    pub detail: Detail,
}

pub fn dist2d(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Signed angle from `a` to `b` in degrees, positive counter-clockwise (left).
fn turn_deg(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]).to_degrees()
}

fn delta(from: V3, to: V3) -> [f32; 2] {
    [to[0] - from[0], to[1] - from[1]]
}

fn heading_dir(heading_deg: f32) -> [f32; 2] {
    let r = heading_deg.to_radians();
    [-r.sin(), r.cos()]
}

/// The point `span` metres along the route from `k`, stopping early at a junction or the route's end.
fn span_end(route: &Route, k: usize, forward: bool, span: f32) -> usize {
    let p = &route.points;
    let (mut i, mut len) = (k, 0.0);
    loop {
        let next = match forward {
            true if i + 1 < p.len() => i + 1,
            false if i > 0 => i - 1,
            _ => return i,
        };
        len += dist2d(p[i], p[next]);
        i = next;
        if len >= span || route.junction(i) {
            return i;
        }
    }
}

fn turn_at(route: &Route, k: usize, span: f32) -> f32 {
    let p = &route.points;
    turn_deg(delta(p[span_end(route, k, false, span)], p[k]), delta(p[k], p[span_end(route, k, true, span)]))
}

fn classify(turn: f32) -> Option<Event> {
    let pick = |l, r| Some(if turn > 0.0 { l } else { r });
    let a = turn.abs();
    if a >= UTURN_MIN_DEG {
        Some(Event::UTurn)
    } else if a >= TURN_MIN_DEG {
        pick(Event::TurnLeft, Event::TurnRight)
    } else if a >= KEEP_MIN_DEG {
        pick(Event::KeepLeft, Event::KeepRight)
    } else {
        None
    }
}

/// The maneuver at a crossing from its roads. A route road bending `TURN_MIN_DEG` or more from the approach is a
/// turn or U-turn its way. Otherwise the rivals are the other roads that also bend less than that and leave at
/// least `KEEP_MIN_DEG` from the route's road: rivals on one side only make a keep to the other side, and rivals
/// on both sides (the middle road) or none (a lone bend) make no cue.
pub fn classify_junction(g: &JunctionGeometry) -> Option<Event> {
    let selected = g.bend(g.selected);
    if selected.abs() >= TURN_MIN_DEG {
        return classify(selected);
    }
    let sides: Vec<f32> = g
        .alternatives
        .iter()
        .filter(|&&a| g.bend(a).abs() < TURN_MIN_DEG)
        .map(|a| turn_deg(g.selected.unit(), a.unit()))
        .filter(|side| side.abs() >= KEEP_MIN_DEG)
        .collect();
    match (sides.iter().any(|&s| s > 0.0), sides.iter().any(|&s| s < 0.0)) {
        (false, true) => Some(Event::KeepLeft),
        (true, false) => Some(Event::KeepRight),
        _ => None,
    }
}

/// The cue of a junction a jog's next part turns away from by `next_turn` degrees: the way the route's road
/// bends there, when every other road leaves well to the side the next part turns to, where the next part's cue,
/// spoken before this junction, could send the car. None otherwise.
fn jog_bend(g: &JunctionGeometry, next_turn: f32) -> Option<Event> {
    let bend = g.bend(g.selected);
    let toward_next = |a: &PlanDirection| {
        let side = turn_deg(g.selected.unit(), a.unit());
        side * bend < 0.0 && side * next_turn > 0.0 && side.abs() >= KEEP_MIN_DEG
    };
    (!g.alternatives.is_empty() && g.alternatives.iter().all(toward_next)).then(|| classify(bend)).flatten()
}

/// The side a highway exit leaves on: that of the route's road from the road continuing the approach most
/// nearly (bending less than `TURN_MIN_DEG`). None without such a road.
pub fn exit_event(g: &JunctionGeometry) -> Option<Event> {
    let continuing = g
        .alternatives
        .iter()
        .filter(|&&a| g.bend(a).abs() < TURN_MIN_DEG)
        .min_by(|&&a, &&b| g.bend(a).abs().total_cmp(&g.bend(b).abs()))?;
    Some(if turn_deg(continuing.unit(), g.selected.unit()) > 0.0 { Event::ExitLeft } else { Event::ExitRight })
}

pub fn cumulative(points: &[V3]) -> Vec<f32> {
    let mut acc = 0.0;
    let mut cum = vec![0.0];
    for w in points.windows(2) {
        acc += dist2d(w[0], w[1]);
        cum.push(acc);
    }
    cum
}

/// Maximal runs of points satisfying `f`, as inclusive index ranges at least `min_m` long; the run the car is
/// already on (from the route's first point) counts whatever is left of it.
fn runs(route: &Route, cum: &[f32], min_m: f32, f: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for i in 0..=route.points.len() {
        match (start, i < route.points.len() && f(i)) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                if s == 0 || cum[i - 1] - cum[s] >= min_m {
                    out.push((s, i - 1));
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// The route's junctions (point indices) grouped into turns: junction nodes this close (both carriageways of
/// a divided road, or a road that wiggles through a junction) make one turn, judged by its net bend. Only a jog
/// is several maneuvers: a turn whose bend the rest of the group mostly undoes, which splits the group between
/// junctions farther apart than one crossing. The GPS draws a crossing's nodes as zigzag chords, so the bends
/// inside one crossing never split it.
pub fn junction_groups(route: &Route) -> Vec<Vec<usize>> {
    let cum = cumulative(&route.points);
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for k in (1..route.points.len().saturating_sub(1)).filter(|&k| route.junction(k)) {
        match groups.last_mut() {
            Some(g) if cum[k] - cum[*g.last().unwrap()] <= SAME_TURN_M => g.push(k),
            _ => groups.push(vec![k]),
        }
    }
    groups
        .into_iter()
        .flat_map(|g| {
            let strongest = g.iter().map(|&k| turn_at(route, k, DIRECTION_SPAN_M).abs()).fold(0.0, f32::max);
            if strongest < TURN_MIN_DEG || group_turn(route, &g).abs() >= strongest / 2.0 {
                return vec![g];
            }
            let mut parts: Vec<Vec<usize>> = Vec::new();
            for k in g {
                match parts.last_mut() {
                    Some(part) if cum[k] - cum[*part.last().unwrap()] <= SAME_JUNCTION_M => part.push(k),
                    _ => parts.push(vec![k]),
                }
            }
            parts
        })
        .collect()
}

/// The direction change over a group of junctions, from the route before the first to after the last.
fn group_turn(route: &Route, group: &[usize]) -> f32 {
    let (p, first, last) = (&route.points, group[0], group[group.len() - 1]);
    match first == last {
        true => turn_at(route, first, DIRECTION_SPAN_M),
        false => turn_deg(
            delta(p[span_end(route, first, false, DIRECTION_SPAN_M)], p[first]),
            delta(p[last], p[span_end(route, last, true, DIRECTION_SPAN_M)]),
        ),
    }
}

/// A voice with the phrases `has` names can say the cue of maneuver `m`.
fn says(m: Maneuver, has: &impl Fn(u16) -> bool) -> bool {
    let (event, detail) = m.cue();
    compose(Cue { detail, ..event.into() }, When::Now, has).is_some()
}

/// The route's maneuvers in route order, for a voice with the phrases `has` names: the game's own turns where it
/// lists them, else turns at junctions; joining or leaving a highway or an urban expressway; and the maneuvers the
/// map names that the voice can say, in place of the maneuver at their place. A junction the map names as straight
/// on through many roads has none.
pub fn maneuvers(route: &Route, has: impl Fn(u16) -> bool) -> Vec<Point> {
    let p = &route.points;
    let cum = cumulative(p);
    let groups = junction_groups(route);
    let at = |index: usize, event, turn_deg, lanes| Point {
        index,
        node: p[index],
        event,
        turn_deg,
        lanes,
        ahead_m: 0.0,
        detail: Detail::None,
    };
    // The turn of the next part of the same jog: groups this close are parts of one.
    let next_part_turn = |g: usize| {
        let (this, next) = (&groups[g], groups.get(g + 1)?);
        (cum[next[0]] - cum[this[this.len() - 1]] <= SAME_TURN_M).then(|| group_turn(route, next))
    };
    let mut out: Vec<Point> = match &route.turns {
        Some(turns) => turns
            .iter()
            .filter(|t| t.index < p.len())
            .map(|t| at(t.index, t.event(), turn_at(route, t.index, DIRECTION_SPAN_M), route.road(t.index).lanes))
            .collect(),
        None => groups
            .iter()
            .enumerate()
            .filter_map(|(g, group)| {
                let turn = group_turn(route, group);
                // The cue belongs to the node where the route bends most.
                let k = *group
                    .iter()
                    .max_by(|&&a, &&b| {
                        turn_at(route, a, DIRECTION_SPAN_M).abs().total_cmp(&turn_at(route, b, DIRECTION_SPAN_M).abs())
                    })
                    .unwrap();
                let event = match route.junctions.get(g) {
                    Some(roads) => classify_junction(roads).or_else(|| jog_bend(roads, next_part_turn(g)?)),
                    None => classify(turn),
                }?;
                Some(at(k, event, turn, route.road(group[0]).lanes))
            })
            .collect(),
    };
    for (s, e) in runs(route, &cum, HIGHWAY_MIN_M, |i| route.fast(i)) {
        if s > 0 {
            // A game's own turns name the ramp where they name it; the shape's ramp junctions lie just before.
            match route.turns {
                Some(_) => out.retain(|m| m.index != s),
                None => out.retain(|m| !(m.index <= s && cum[s] - cum[m.index] <= RAMP_M)),
            }
            let enter = if route.road(s).urban { Event::CitywayEnter } else { Event::HighwayEnter };
            out.push(at(s, enter, 0.0, route.road(s).lanes));
        }
        // The route leaves at the last junction on the highway (the exit ramp's diverge). A highway that just
        // ends at a junction has no exit; the turn there is announced as it is.
        if e + 1 < p.len()
            && let Some(j) = (s.max(1)..=e).rev().find(|&j| route.junction(j) && cum[e + 1] - cum[j] <= EXIT_SEARCH_M)
        {
            let turn = turn_at(route, j, DIRECTION_SPAN_M * 2.0);
            out.retain(|m| !(m.index >= j && m.index <= e));
            // The game may list the exit a point or two past the junction; a later turn on the stretch is not it.
            let given = route
                .turns
                .iter()
                .flatten()
                .filter(|t| (j..=(j + 2).min(e)).contains(&t.index))
                .min_by_key(|t| t.index);
            let roads = groups.iter().position(|g| g.contains(&j)).and_then(|g| route.junctions.get(g));
            let left = match (given, roads.and_then(exit_event)) {
                (Some(t), _) => t.side == Side::Left,
                (None, Some(event)) => event == Event::ExitLeft,
                (None, None) => turn > 0.0,
            };
            let event = match (route.road(j).urban, left) {
                (false, true) => Event::ExitLeft,
                (false, false) => Event::ExitRight,
                (true, true) => Event::CitywayExitLeft,
                (true, false) => Event::CitywayExitRight,
            };
            out.push(at(j, event, turn, route.road(j).lanes));
        }
    }
    for g in route.given.iter().filter(|g| g.index < p.len()) {
        let straight_on = matches!(g.maneuver, Maneuver::Direction(c) if c.hour() == 12);
        if !straight_on && !says(g.maneuver, &has) {
            continue;
        }
        // The maneuver it names is the one nearest it; the others of its junction group stay.
        let off = |m: &Point| (cum[m.index] - cum[g.index]).abs();
        let named = (0..out.len())
            .filter(|&i| one_maneuver(&groups, &cum, out[i].index, g.index))
            .min_by(|&a, &b| off(&out[a]).total_cmp(&off(&out[b])));
        if let Some(i) = named {
            out.remove(i);
        }
        if !straight_on {
            let (event, detail) = g.maneuver.cue();
            let turn = turn_at(route, g.index, DIRECTION_SPAN_M);
            out.push(Point { detail, ..at(g.index, event, turn, route.road(g.index).lanes) });
        }
    }
    out.sort_by_key(|m| m.index);
    out
}

/// Road contexts on the route in route order: sharp curves, tunnels, overpasses, underpasses, steep grades,
/// red-light cameras, toll booths, railway level crossings, rest areas, other routes' branches and the stretches
/// the map marks.
pub fn contexts(route: &Route) -> Vec<Point> {
    contexts_with(route, CameraMode::SignalsByCell)
}

/// Road contexts on the route in route order, using `camera_mode` to determine camera warnings.
pub fn contexts_with(route: &Route, camera_mode: CameraMode) -> Vec<Point> {
    let p = &route.points;
    let cum = cumulative(p);
    let mut out = Vec::new();
    let point = |index: usize, event| Point {
        index,
        node: p[index],
        event,
        turn_deg: 0.0,
        lanes: 0,
        ahead_m: 0.0,
        detail: Detail::None,
    };
    // A landmark at the point of its segment level with it.
    let place = |l: &Landmark, event| {
        let (ab, ap) = (delta(p[l.seg], p[l.seg + 1]), delta(p[l.seg], l.at));
        let t = ((ap[0] * ab[0] + ap[1] * ab[1]) / (ab[0] * ab[0] + ab[1] * ab[1]).max(1e-6)).clamp(0.0, 1.0);
        Point { node: l.at, ahead_m: (cum[l.seg + 1] - cum[l.seg]) * t, ..point(l.seg, event) }
    };
    let on_route = |l: &&Landmark| l.seg + 1 < p.len();
    for s in route.signals.iter().filter(on_route) {
        if camera_mode == CameraMode::ExplicitOnly || has_camera(s.at) {
            out.push(place(s, Event::RedLightCamera));
        }
    }
    for t in route.tolls.iter().filter(|t| on_route(&&t.site)) {
        out.push(Point { detail: t.fare_won.map_or(Detail::None, Detail::Fare), ..place(&t.site, Event::Toll) });
    }
    for r in route.rail_crossings.iter().filter(on_route) {
        out.push(place(r, Event::RailCrossing));
    }
    let along = |c: &Point| cum[c.index] + c.ahead_m;
    let mut rest: Vec<Point> = route.rest_areas.iter().filter(on_route).map(|r| place(r, Event::RestArea)).collect();
    if let Some(last) = rest.iter_mut().max_by(|a, b| along(a).total_cmp(&along(b))) {
        last.event = Event::LastRestArea;
    }
    out.extend(rest);
    let marked = route.alternatives.iter().map(|&k| (k, Event::AlternativeRoute));
    let marked = marked.chain(route.zones.iter().map(|z| (z.index, z.zone.event())));
    out.extend(marked.filter(|&(k, _)| k > 0 && k < p.len()).map(|(k, event)| point(k, event)));

    // A bend at a junction, or at a turn the game lists, is that maneuver, not a curve.
    let turn_points = route.turns.iter().flatten().map(|t| t.index).filter(|&j| j < p.len());
    let maneuver_points: Vec<usize> = (0..p.len()).filter(|&j| route.junction(j)).chain(turn_points).collect();
    let junction_near = |k: usize| maneuver_points.iter().any(|&j| (cum[j] - cum[k]).abs() < CURVE_CLEAR_M);
    for k in 1..p.len().saturating_sub(1) {
        let turn = turn_at(route, k, CURVE_SPAN_M);
        if turn.abs() >= SHARP_CURVE_DEG && !junction_near(k) {
            out.push(Point { turn_deg: turn, ..point(k, Event::SharpCurve) });
        }
    }
    for (s, _) in runs(route, &cum, TUNNEL_MIN_M, |i| route.tunnel(i)) {
        if s > 0 {
            out.push(point(s, Event::Tunnel));
        }
    }
    // The grade from each point to the first point at least `GRADE_SPAN_M` on.
    let steep = |k: usize| {
        let j = cum.partition_point(|&c| c < cum[k] + GRADE_SPAN_M);
        j < p.len() && (p[j][2] - p[k][2]).abs() >= STEEP_GRADE * (cum[j] - cum[k])
    };
    for (s, _) in runs(route, &cum, 0.0, steep) {
        if s > 0 {
            out.push(point(s, Event::SteepGrade));
        }
    }
    let z_at = |along: f32| -> Option<f32> {
        if along < 0.0 || along > *cum.last()? {
            return None;
        }
        let i = cum.partition_point(|&c| c <= along).clamp(1, p.len() - 1);
        let t = (along - cum[i - 1]) / (cum[i] - cum[i - 1]).max(1e-3);
        Some(p[i - 1][2] + (p[i][2] - p[i - 1][2]) * t)
    };
    for c in &route.crossings {
        let Some(&next) = p.get(c.seg + 1) else { continue };
        let z = p[c.seg][2] + (next[2] - p[c.seg][2]) * c.t;
        let along = cum[c.seg] + (cum[c.seg + 1] - cum[c.seg]) * c.t;
        // The route climbs to the crossing and comes down after it (or dips and climbs back), so it is the route
        // that goes over or under, not a street under an elevated road. A route that starts closer than that to the
        // crossing, from a car already on the ramp or level beneath the road, cannot tell them apart.
        let (Some(before), Some(after)) = (z_at(along - RAMP_LOOK_M), z_at(along + RAMP_LOOK_M)) else { continue };
        let sides = [before, after];
        let event = if z - c.z >= GRADE_SEPARATION_M && sides.iter().all(|&zs| z - zs >= RAMP_RISE_M) {
            Event::Overpass
        } else if c.z - z >= GRADE_SEPARATION_M && sides.iter().all(|&zs| zs - z >= RAMP_RISE_M) {
            Event::Underpass
        } else {
            continue;
        };
        // The cue belongs where the ramp begins: the lowest (overpass) or highest (underpass) point before.
        let start = (0..=c.seg)
            .filter(|&k| along - cum[k] <= RAMP_LOOK_M)
            .min_by(|&a, &b| {
                let (za, zb) = (p[a][2], p[b][2]);
                if event == Event::Overpass { za.total_cmp(&zb) } else { zb.total_cmp(&za) }
            })
            .unwrap_or(c.seg);
        if start > 0 && !route.tunnel(start) {
            out.push(point(start, event));
        }
    }
    out.sort_by(|a, b| along(a).total_cmp(&along(b)));
    let mut merged: Vec<Point> = Vec::new();
    for c in out {
        // Every signalled approach gets its warning; the lights of one crossing are one approach.
        let merge_m = if c.event == Event::RedLightCamera { SAME_TURN_M } else { CONTEXT_MERGE_M };
        if !merged.iter().any(|m| m.event == c.event && (along(&c) - along(m)).abs() < merge_m) {
            merged.push(c);
        }
    }
    merged
}

/// An event of a maneuver at a junction or of joining or leaving a fast road, as `maneuvers` makes them.
fn turn_event(e: Event) -> bool {
    use Event::*;
    matches!(
        e,
        TurnLeft
            | TurnRight
            | KeepLeft
            | KeepRight
            | UTurn
            | ExitLeft
            | ExitRight
            | HighwayEnter
            | HighwayChangeLeft
            | HighwayChangeRight
            | CitywayEnter
            | CitywayExitLeft
            | CitywayExitRight
            | Rotary
            | Roundabout
            | Direction
            | StraightLeft
            | StraightRight
            | JoinAfterBranch
            | UnprotectedLeft
    )
}

/// An event of a structure the route goes into, over or under.
fn structure_event(e: Event) -> bool {
    matches!(e, Event::Tunnel | Event::Overpass | Event::Underpass)
}

/// What the cues of a place say, where it is, and the maneuver after it they name too.
#[derive(Clone, Copy)]
struct Target {
    cue: Cue,
    node: V3,
    then: Option<Then>,
}

impl Target {
    fn at(point: &Point) -> Target {
        Target { cue: Cue { detail: point.detail, ..point.event.into() }, node: point.node, then: None }
    }
}

/// Distance before a maneuver at which its at-maneuver cue starts.
fn at_turn_m(speed: f32, duration_ms: u32) -> f32 {
    (speed * (duration_ms as f32 / 1000.0 + AT_TURN_MARGIN_S).max(AT_TURN_LEAD_S)).max(AT_TURN_MIN_M)
}

struct Progress {
    /// The car is on the segment from point `seg` to point `seg + 1`.
    seg: usize,
    along_m: f32,
    off_m: f32,
    /// The point of the route nearest the car.
    nearest: V3,
}

fn progress(points: &[V3], cum: &[f32], pos: V3) -> Progress {
    let mut best = Progress { seg: 0, along_m: 0.0, off_m: dist2d(points[0], pos), nearest: points[0] };
    for i in 0..(points.len() - 1).min(SEARCH_SEGMENTS) {
        let (a, ab, ap) = (points[i], delta(points[i], points[i + 1]), delta(points[i], pos));
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let proj = [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2]];
        let off = dist2d(proj, pos);
        if i == 0 || off < best.off_m {
            best = Progress { seg: i, along_m: cum[i] + t * len2.sqrt(), off_m: off, nearest: proj };
        }
    }
    best
}

/// Where a point lies against a route: the nearest place on it.
#[derive(Clone, Copy)]
struct Placed {
    seg: usize,
    off_m: f32,
    /// The height between the point and the route there.
    rise_m: f32,
    along_m: f32,
    /// The point lies beyond the route's last point, where the route says nothing about the road.
    past_end: bool,
}

impl Placed {
    fn on_road(&self) -> bool {
        self.off_m < SAME_ROAD_M && self.rise_m < LEVEL_M
    }
}

/// The nearest place to `p` on the route from segment `from` on. Across and up count against what still is the
/// same road, a road's width across and a level up, so a road above or below is not taken for the one beside.
fn place(points: &[V3], cum: &[f32], from: usize, p: V3) -> Placed {
    let last = points.len() - 2;
    let mut best = Placed { seg: from, off_m: f32::INFINITY, rise_m: 0.0, along_m: 0.0, past_end: false };
    let mut best_d = f32::INFINITY;
    for j in from..=last {
        let (a, ab, ap) = (points[j], delta(points[j], points[j + 1]), delta(points[j], p));
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let q = [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + (points[j + 1][2] - a[2]) * t];
        let (off_m, rise_m) = (dist2d(q, p), (q[2] - p[2]).abs());
        let d = (off_m / SAME_ROAD_M).hypot(rise_m / LEVEL_M);
        if d < best_d {
            best_d = d;
            best = Placed { seg: j, off_m, rise_m, along_m: cum[j] + t * len2.sqrt(), past_end: j == last && t >= 1.0 };
        }
    }
    best
}

/// The segment of a route of at least two `points` the car at `pos` is on.
pub fn nearest_segment(points: &[V3], pos: V3) -> usize {
    place(points, &cumulative(points), 0, pos).seg
}

/// The game rerouted the car: `new` does not lead it on along route `old`'s road. A replacement that starts beside
/// the car on that road, drops passed nodes, adds nodes or snaps back from a lane or the wrong side joins the old
/// road and follows it on, so it is silent. One that first leads the car over other ground, turns it around, never
/// takes the old road onward, or leaves it again ahead, is a reroute, also where the car at `pos` is still on the
/// old road, as just past a turn it missed.
fn rerouted(old: &Route, new: &Route, pos: V3) -> bool {
    if old.points.len() < 2 || new.points.len() < 2 || old.points == new.points {
        return false;
    }
    let cum = cumulative(&old.points);
    let ahead = cumulative(&new.points).into_iter().take_while(|&c| c <= REROUTE_LOOK_M).count();
    let placed: Vec<Placed> = new.points[..ahead].iter().map(|&p| place(&old.points, &cum, 0, p)).collect();
    let on = Placed::on_road;
    let Some(join) = placed.windows(2).position(|w| on(&w[0]) && on(&w[1]) && w[1].along_m > w[0].along_m) else {
        return true;
    };
    // The route's first point is where the game puts the car: on a node that may lie off the road the car is on, or
    // on the car itself, wherever beside the road it stands.
    let start_on_road = on(&placed[0]) || on(&place(&old.points, &cum, 0, pos));
    let approach_left_road = !start_on_road || placed[..join].iter().skip(1).any(|p| !on(p));
    // A U-turn at the first point is the one the car is already making.
    let turned_around =
        maneuvers(new, |_| true).iter().any(|m| m.event == Event::UTurn && (1..=join).contains(&m.index));
    if approach_left_road || turned_around {
        return true;
    }
    // Followed from the join on, so a stretch of the old route that passes the same place again is not mistaken
    // for it.
    let mut at = placed[join];
    for &p in &new.points[join + 1..ahead] {
        let next = place(&old.points, &cum, at.seg, p);
        if next.past_end {
            break;
        }
        if !on(&next) || next.along_m < at.along_m {
            return true;
        }
        at = next;
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Key {
    node: [i32; 2],
    event: Event,
    at_m: Option<u32>,
}

impl Key {
    fn new(node: V3, event: Event, at_m: Option<u32>) -> Key {
        Key { node: [node[0].round() as i32, node[1].round() as i32], event, at_m }
    }
}

/// Lower rank speaks first when several cues are due at once.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Rank {
    Recompute,
    /// The start greeting opens the route: a cue at a junction goes first only when it cannot wait for the greeting.
    Start,
    AtManeuver,
    Arrive,
    Announce,
    ContextNow,
    Distance,
    Lane,
    Speeding,
    ContextDistance,
    Continue,
    Destination,
    Notice,
}

#[derive(Clone, Copy)]
struct Candidate {
    rank: Rank,
    say: Say,
    key: Option<Key>,
    /// The cue stops waiting for the speaker once the car is closer than this to its place (0 for cues not about a
    /// place): where it is late, or for a cue at the place where it would no longer end `AT_TURN_MARGIN_S` before it.
    wait_below_m: f32,
}

impl Candidate {
    fn new(rank: Rank, say: Say, key: Option<Key>) -> Candidate {
        Candidate { rank, say, key, wait_below_m: 0.0 }
    }

    /// A cue about a maneuver: at a junction, its distance stages, or the wrong-way U-turn.
    fn maneuver(&self) -> bool {
        matches!(self.rank, Rank::AtManeuver | Rank::Distance) || self.say.event == Event::UTurn
    }

    /// What the cue must not lose the speaker to, lowest first: a maneuver's cues, then the cues of a structure on
    /// the route, then the rest. A cue waits rather than make one of a lower level late.
    fn level(&self) -> u8 {
        match self.say.event {
            _ if self.maneuver() => 0,
            e if structure_event(e) => 1,
            _ => 2,
        }
    }

    /// Waiting `wait_ms` at `speed` would bring the car past the point where this cue can still wait.
    fn late_after(&self, wait_ms: u32, speed: f32) -> bool {
        self.say.remaining_m.is_some_and(|r| r - speed * wait_ms as f32 / 1000.0 < self.wait_below_m)
    }
}

struct Announcement {
    say: Say,
    since: u32,
}

/// Character voices greet, recompute and say goodbye at length; the guidance that comes due meanwhile cuts them
/// short.
#[derive(Clone, Copy, PartialEq)]
enum Playing {
    /// A maneuver cue: plays to the end.
    Guidance,
    /// A maneuver cue of the route the game has since replaced: a maneuver cue of the new route that could not wait
    /// for its end cuts it.
    Replaced,
    /// Any other cue (start, recompute, contexts, notices): the arrival cuts it, and so does a maneuver cue that
    /// could not wait for its end.
    Extra,
    /// A voice preview: also the start cue of a new route cuts it.
    Preview,
    /// The arrival cue: the next route's start or maneuver cue cuts it.
    Farewell,
}

pub struct Guide {
    book: Phrasebook,
    limits: Limits,
    stages: Stages,
    camera_mode: CameraMode,
    busy_until: u32,
    /// When the audio of the last cue ends, before the pause that follows it.
    speaking_until: u32,
    dest: Option<V3>,
    last_route: Option<Route>,
    dest_remaining: Option<f32>,
    arrived: bool,
    played: HashSet<Key>,
    announcement: Option<Announcement>,
    /// The guide has had the car's position.
    located: bool,
    /// The GPS, weather and speeding notices.
    notices: Vec<Announcement>,
    wrong_way_since: Option<u32>,
    wrong_way_said: bool,
    /// The car goes against its route or, off its road, away from it: the maneuver cues wait.
    held: bool,
    /// The car last moved faster than `WRONG_WAY_MIN_SPEED` against its route or away from it, and has not moved
    /// back toward it since.
    moving_away: bool,
    /// The car's place in the last snapshot, and the way it moved from the one before.
    last_pos: Option<V3>,
    motion: Option<[f32; 2]>,
    /// The car heard the reroute and has not driven along its route since: a game recalculates more than once
    /// for one departure. With since when the car has been driving along it.
    departed: bool,
    following_since: Option<u32>,
    waiting: Vec<(Key, Say)>,
    /// The forks into tunnels, overpasses and underpasses the route showed, by node: their cues announce the
    /// structure, so it gets no cue of its own.
    forks_into: Vec<(V3, Event)>,
    /// The cameras the car reached whose chime is still due: a game drops the route's points behind the car.
    reached: Vec<V3>,
    /// The next maneuver seen last step, to notice when the car passed it.
    next_maneuver: Option<Key>,
    continue_since: Option<u32>,
    /// The weather at the last step, clear on foot.
    weather_was: Weather,
    /// When each weather was last warned of.
    weather_said: Vec<(Weather, u32)>,
    speeding_since: Option<u32>,
    speeding_said: Option<u32>,
    /// The car has moved off since the player got in.
    moved_off: bool,
    /// What plays, as far as cutting it short goes.
    playing: Playing,
    /// Route distance until the next cue of the next maneuver and of each structure ahead comes due, with that cue's
    /// level (`Candidate::level`); a cue of a higher level that would still play then waits.
    cues_in_m: Vec<(u8, f32)>,
}

impl Guide {
    pub fn new(book: Phrasebook, limits: Limits) -> Guide {
        Guide::with_config(book, GuideConfig::gta4(limits))
    }

    pub fn with_config(book: Phrasebook, config: GuideConfig) -> Guide {
        Guide {
            book,
            limits: config.limits,
            stages: config.stages,
            camera_mode: config.camera_mode,
            busy_until: 0,
            speaking_until: 0,
            dest: None,
            last_route: None,
            dest_remaining: None,
            arrived: false,
            played: HashSet::new(),
            announcement: None,
            located: false,
            notices: Vec::new(),
            wrong_way_since: None,
            wrong_way_said: false,
            held: false,
            moving_away: false,
            last_pos: None,
            motion: None,
            departed: false,
            following_since: None,
            waiting: Vec::new(),
            forks_into: Vec::new(),
            reached: Vec::new(),
            next_maneuver: None,
            continue_since: None,
            weather_was: Weather::Clear,
            weather_said: Vec::new(),
            speeding_since: None,
            speeding_said: None,
            moved_off: false,
            playing: Playing::Guidance,
            cues_in_m: Vec::new(),
        }
    }

    /// Switches the voice; what was already said stays said.
    pub fn set_voice(&mut self, book: Phrasebook) {
        self.book = book;
    }

    /// Keeps the guide quiet until `until` while a voice preview plays, unless a maneuver or start cue comes due.
    pub fn hold(&mut self, until: u32) {
        self.busy_until = self.busy_until.max(until);
        self.playing = Playing::Preview;
    }

    fn forget_route(&mut self) {
        self.dest = None;
        self.last_route = None;
        self.dest_remaining = None;
        self.arrived = false;
        self.announcement = None;
        self.wrong_way_since = None;
        self.wrong_way_said = false;
        self.moving_away = false;
        self.departed = false;
        self.following_since = None;
        self.forks_into.clear();
        self.reached.clear();
        self.next_maneuver = None;
        self.continue_since = None;
        self.speeding_since = None;
    }

    /// What the voice says for `event` `when`, and how long that takes; None when it cannot say it.
    fn utter(&self, cue: impl Into<Cue>, when: When) -> Option<(Utterance, u32)> {
        let u = compose(cue, when, |id| self.book.contains_key(&id))?;
        Some((u, u.ids().iter().map(|id| self.book[id]).sum()))
    }

    /// The chimes at the cameras the car reached at `pos`, each once until the car is `CHIME_PAST_M` from it.
    fn chimes(&mut self, pos: V3) -> Vec<Candidate> {
        let played = &self.played;
        self.reached.retain(|&n| dist2d(n, pos) < CHIME_PAST_M && !played.contains(&Key::new(n, Event::Alarm, None)));
        let Some((utterance, duration_ms)) = self.utter(Event::Alarm, When::Now) else { return Vec::new() };
        let say = |node: V3| Say {
            event: Event::Alarm,
            at_m: None,
            duration_ms,
            remaining_m: Some(-dist2d(node, pos)),
            node: Some(node),
            utterance,
            then: None,
        };
        let chime = |&node: &V3| Candidate::new(Rank::ContextNow, say(node), Some(Key::new(node, Event::Alarm, None)));
        self.reached.iter().map(chime).collect()
    }

    fn say_now(&self, event: Event, now: u32) -> Option<Announcement> {
        self.utter(event, When::Now).map(|(utterance, duration_ms)| Announcement {
            say: Say { event, at_m: None, duration_ms, remaining_m: None, node: None, utterance, then: None },
            since: now,
        })
    }

    /// Replaces the pending announcement, unless the voice has no cue for `event`.
    fn announce(&mut self, event: Event, now: u32) {
        if let Some(a) = self.say_now(event, now) {
            self.announcement = Some(a);
        }
    }

    fn notice(&mut self, event: Event, now: u32) {
        if let Some(a) = self.say_now(event, now) {
            self.notices.retain(|n| n.say.event != event);
            self.notices.push(a);
        }
    }

    fn recompute(&mut self, now: u32) {
        if !self.departed && !self.announcement.as_ref().is_some_and(|a| a.say.event == Event::Start) {
            self.announce(Event::Recompute, now);
        }
    }

    /// Warns once the car has been above the limit of its street for `SPEEDING_MS`. On the route it is the higher
    /// limit of the route points at either end of the car's segment, so a stretch that leaves or joins a faster
    /// street keeps the higher limit. Off the route, or where neither end's street is known, it is the nearest
    /// named road node's.
    fn check_speed(&mut self, s: &Snapshot) {
        let now = s.time_ms;
        let on_route = match &s.route {
            RouteState::Ready(r) => {
                let at = progress(&r.points, &cumulative(&r.points), s.pos);
                let ends = [r.road(at.seg).limit, r.road(at.seg + 1).limit];
                let limit = ends.into_iter().flatten().map(|l| self.limits.of(l)).reduce(f32::max);
                limit.filter(|_| at.off_m < OFF_ROUTE_M)
            }
            _ => None,
        };
        if s.speed <= on_route.unwrap_or(self.limits.of(s.limit)) {
            self.speeding_since = None;
            return;
        }
        let since = *self.speeding_since.get_or_insert(now);
        let quiet = self.speeding_said.is_none_or(|t| now.wrapping_sub(t) >= SPEEDING_REPEAT_MS);
        if quiet && now.wrapping_sub(since) >= SPEEDING_MS {
            self.speeding_said = Some(now);
            self.notice(Event::Speeding, now);
        }
    }

    /// The car left the route to `dest`, or its route is being calculated.
    fn off_route(&mut self, dest: V3, pos: V3, now: u32) {
        self.following_since = None;
        if self.dest.is_none_or(|d| dist2d(d, dest) > SAME_DEST_M) || self.arrived {
            return;
        }
        let straight = dist2d(pos, dest);
        self.dest_remaining = Some(straight);
        if straight <= ARRIVE_M {
            self.arrived = true;
            self.announce(Event::Arrive, now);
        }
    }

    /// A new route leads the car to its maneuvers anew, so they are announced again; the destination's and the
    /// road's cues stand.
    fn forget_maneuver_cues(&mut self) {
        self.played.retain(|k| !turn_event(k.event));
    }

    fn track(&mut self, route: &Route, pos: V3, now: u32) {
        if self.dest.is_none_or(|d| dist2d(d, route.dest) > SAME_DEST_M) {
            self.forget_route();
            self.played.clear();
            self.dest = Some(route.dest);
            self.announce(Event::Start, now);
            self.continue_since = Some(now);
        } else if !self.arrived && self.last_route.as_ref().is_some_and(|old| rerouted(old, route, pos)) {
            self.recompute(now);
            self.forget_maneuver_cues();
            if self.playing == Playing::Guidance {
                self.playing = Playing::Replaced;
            }
            self.moving_away = false;
        }
        self.last_route = Some(route.clone());
    }

    /// The cues of `target` at the place `remaining` metres ahead, with the distance at which each comes due, in
    /// that order: one per distance stage, then (with `at_place`) one right before the place.
    fn cues(&self, target: Target, stages: Tier, at_place: bool, remaining: f32, speed: f32) -> Vec<(f32, Say)> {
        let say = |at_m, (utterance, duration_ms): (Utterance, u32)| Say {
            event: target.cue.event,
            at_m,
            duration_ms,
            remaining_m: Some(remaining),
            node: Some(target.node),
            utterance,
            then: target.then.filter(|_| utterance.ids().contains(&navpack::phrase::AND_THEN)),
        };
        let place = at_place
            .then(|| self.utter(target.cue, When::Now))
            .flatten()
            .map(|u| (at_turn_m(speed, u.1), say(None, u)));
        let floor = place.as_ref().map_or(0.0, |p| p.0);
        let mut stage_cues: Vec<(f32, Say)> = stages
            .iter()
            .filter(|&&(m, _)| m as f32 > floor)
            .filter_map(|&(m, stage)| {
                Some((m as f32, say(Some(m), self.utter(target.cue, When::Stage(stage, remaining))?)))
            })
            .collect();
        stage_cues.sort_by(|a, b| b.0.total_cmp(&a.0));
        // A fast car reaches the stages in quick succession; a stage that would follow the stage before it or
        // precede the cue at the place too closely is skipped, so the earliest warning and that cue remain.
        let gap = speed * MIN_CUE_GAP_S;
        let mut kept: Vec<(f32, Say)> = Vec::new();
        for cue in stage_cues {
            let spaced =
                kept.last().is_none_or(|k| k.0 - cue.0 >= gap) && place.as_ref().is_none_or(|p| cue.0 - p.0 >= gap);
            if kept.is_empty() || spaced {
                kept.push(cue);
            }
        }
        kept.extend(place);
        kept
    }

    /// Route distance until the next cue of `target`, `remaining` metres ahead, comes due; None when none is left.
    fn next_cue_in_m(
        &self,
        target: Target,
        (stages, at_place): (Tier, bool),
        remaining: f32,
        speed: f32,
    ) -> Option<f32> {
        let (event, node) = (target.cue.event, target.node);
        self.cues(target, stages, at_place, remaining, speed)
            .into_iter()
            .filter(|(trigger, c)| *trigger < remaining && !self.played.contains(&Key::new(node, event, c.at_m)))
            .map(|(trigger, _)| remaining - trigger)
            .reduce(f32::min)
    }

    /// The cue of `target` due at `remaining`: the last one whose trigger distance was crossed. Earlier crossed
    /// cues are superseded and dropped, and so is the due cue once the car is too far past its stage.
    fn due(
        &mut self,
        target: Target,
        (stages, at_place): (Tier, bool),
        (remaining, speed): (f32, f32),
        ranks: (Rank, Rank),
        step: &mut Step,
    ) -> Option<Candidate> {
        let (event, node) = (target.cue.event, target.node);
        let cues = self.cues(target, stages, at_place, remaining, speed);
        // A cue waiting for the speaker stays due when the car slows and its trigger distance shrinks.
        let crossed: Vec<usize> = (0..cues.len())
            .filter(|&i| {
                let key = Key::new(node, event, cues[i].1.at_m);
                !self.played.contains(&key) && (cues[i].0 >= remaining || self.waiting.iter().any(|(k, _)| *k == key))
            })
            .collect();
        let (&due, superseded) = crossed.split_last()?;
        for &i in superseded {
            self.played.insert(Key::new(node, event, cues[i].1.at_m));
            step.dropped.push(cues[i].1);
        }
        let (_, mut cue) = cues[due];
        let key = Key::new(node, event, cue.at_m);
        let next_trigger = cues.get(due + 1).map_or(0.0, |c| c.0);
        let too_long = |duration_ms: u32| remaining < speed * duration_ms as f32 / 1000.0;
        // A cue at the place keeps its lead effect only while half the margin its trigger allows for is left, so
        // a car that speeds up after a late start still hears the words before the junction.
        if cue.at_m.is_none()
            && too_long(cue.duration_ms + (AT_TURN_MARGIN_S * 500.0) as u32)
            && let Some((fx, words)) = cue.utterance.split_effect()
        {
            cue.duration_ms -= self.book[&fx];
            cue.utterance = words;
        }
        let (late_below_m, wait_below_m) = match cue.at_m {
            // A stage cue is also late once it would name no more than the next cue, which comes due soon: below the
            // shortest distance the voice says beyond that cue's trigger.
            Some(m) if due + 1 < cues.len() => {
                let named = navpack::phrase::DISTANCES
                    .iter()
                    .filter(|&&(d, id)| d as f32 > next_trigger && self.book.contains_key(&id))
                    .map(|&(d, _)| d as f32)
                    .fold(f32::INFINITY, f32::min);
                let late = (m as f32 * DISTANCE_CUE_FLOOR).max(named);
                (late, late)
            }
            // A place's last cue said with "잠시 후" stays due like a cue at the place, unless the arrival at the
            // destination takes over. A curve warning names no distance, and its node can lie inside the bend.
            Some(m)
                if event == Event::Destination || !cue.utterance.phrases().any(|id| id == navpack::phrase::SOON) =>
            {
                let late = m as f32 * DISTANCE_CUE_FLOOR;
                (late, late)
            }
            // Too late once the utterance would still play when the car reaches the place; it waits only while it
            // would still end the margin before the place, judged again each step at the car's speed then.
            _ => {
                (speed * cue.duration_ms as f32 / 1000.0, speed * (cue.duration_ms as f32 / 1000.0 + AT_TURN_MARGIN_S))
            }
        };
        if remaining < late_below_m {
            self.played.insert(key);
            step.dropped.push(cue);
            return None;
        }
        let rank = if cue.at_m.is_none() { ranks.0 } else { ranks.1 };
        Some(Candidate { rank, say: cue, key: Some(key), wait_below_m })
    }

    /// The lane cue of maneuver `m` on `route`, `remaining` metres ahead: "왼쪽/오른쪽 차로로 주행하세요" when its
    /// road has lanes to choose from and the game names no lane for it, which its stage cues say. Once, from its
    /// last distance stage until its cue at the junction.
    fn lane_cue(&self, route: &Route, m: &Point, stages: Tier, remaining: f32) -> Option<Candidate> {
        let event = match m.event {
            Event::TurnLeft | Event::KeepLeft | Event::ExitLeft => Event::LaneLeft,
            Event::TurnRight | Event::KeepRight | Event::ExitRight => Event::LaneRight,
            _ => return None,
        };
        let key = Key::new(m.node, event, None);
        let due = remaining <= stages.last()?.0 as f32
            && route.given_lane(m.index).is_none()
            && m.lanes >= LANE_GUIDANCE_MIN_LANES
            && !self.played.contains(&key)
            && !self.played.contains(&Key::new(m.node, m.event, None));
        if !due {
            return None;
        }
        let (utterance, duration_ms) = self.utter(event, When::Now)?;
        let remaining_m = Some(remaining);
        let say = Say { event, at_m: None, duration_ms, remaining_m, node: Some(m.node), utterance, then: None };
        Some(Candidate::new(Rank::Lane, say, Some(key)))
    }

    /// The stages of a maneuver at route point `index`, and whether it gets a cue right before it.
    fn maneuver_stages(&self, route: &Route, event: Event, index: usize) -> (Tier, bool) {
        match event {
            Event::Destination => (self.stages.city, false),
            _ if self.fast_at(route, index) => (self.stages.fast, true),
            _ => (self.stages.city, true),
        }
    }

    /// The maneuver at route point `index` is on a fast road, or leaves one.
    fn fast_at(&self, route: &Route, index: usize) -> bool {
        route.fast(index) || route.fast(index.saturating_sub(1))
    }

    /// The cues of maneuver `m` on `route`: its lane where the game names one, and the maneuver after it where that
    /// comes less than KakaoNavi's distance on (`ahead`, the maneuvers after it in order, where `cum` puts them).
    fn maneuver_target(&self, route: &Route, m: &Point, ahead: &[&Point], cum: &[f32], along_m: f32) -> Target {
        let close = if self.fast_at(route, m.index) { AND_THEN_FAST_M } else { AND_THEN_M };
        let next = ahead.first().filter(|n| cum[n.index] + n.ahead_m - cum[m.index] - m.ahead_m < close);
        let mut target = Target::at(m);
        target.cue.lane = route.given_lane(m.index);
        if let Some(n) = next {
            target.cue.then = Some((n.event, n.detail));
            target.then = Some(Then { event: n.event, node: n.node, remaining_m: cum[n.index] - along_m });
        }
        target
    }

    fn route_candidates(&mut self, route: &Route, s: &Snapshot, step: &mut Step) -> Vec<Candidate> {
        let now = s.time_ms;
        let p = &route.points;
        let cum = cumulative(p);
        let at = progress(p, &cum, s.pos);
        let end = p.len() - 1;
        let dest_remaining = cum[end] - at.along_m + dist2d(p[end], route.dest);
        self.dest_remaining = Some(dest_remaining);
        if !self.arrived && dest_remaining <= ARRIVE_M {
            self.arrived = true;
            self.announce(Event::Arrive, now);
        }

        let on_route = at.off_m < OFF_ROUTE_M;
        let along_route = delta(p[at.seg], p[(at.seg + 1).min(end)]);
        let against = turn_deg(heading_dir(s.heading_deg), along_route).abs() > WRONG_WAY_DEG;
        let wrong_way = against && s.speed > WRONG_WAY_MIN_SPEED && on_route;
        if wrong_way && !self.arrived {
            let since = *self.wrong_way_since.get_or_insert(now);
            let held_ms = now.wrapping_sub(since);
            if !self.wrong_way_said && held_ms >= WRONG_WAY_MS {
                self.wrong_way_said = true;
                self.announce(Event::UTurn, now);
            } else if !self.wrong_way_said {
                self.cues_in_m.push((0, s.speed * (WRONG_WAY_MS - held_ms) as f32 / 1000.0));
            }
        } else {
            self.wrong_way_since = None;
            self.wrong_way_said = false;
        }
        // Driving along the route since the reroute, as long as it takes to count as driving against it.
        let following = self.departed && at.off_m <= LEFT_ROUTE_M && !against && s.speed > WRONG_WAY_MIN_SPEED;
        if !following {
            self.following_since = None;
        } else if now.wrapping_sub(*self.following_since.get_or_insert(now)) >= WRONG_WAY_MS {
            self.departed = false;
        }
        // Against the road the route follows, or off it, however far, and away from it.
        let away = |dir: [f32; 2]| {
            (on_route && turn_deg(dir, along_route).abs() > WRONG_WAY_DEG)
                || (at.off_m > LEFT_ROUTE_M && turn_deg(dir, delta(s.pos, at.nearest)).abs() > WRONG_WAY_DEG)
        };
        // The heading may misread for a moment, so the way the car moved decides where it moved far enough. Standing,
        // or with its place read frozen (which reads as no speed), the car keeps what it was last seen doing; creeping
        // back toward the route ends it.
        let going = self.motion.unwrap_or(heading_dir(s.heading_deg));
        if s.speed > WRONG_WAY_MIN_SPEED {
            self.moving_away = away(going);
        } else if s.speed > 0.0 && !away(going) {
            self.moving_away = false;
        }
        self.held = self.moving_away;

        let mut out = Vec::new();
        if self.arrived {
            return out;
        }
        // A fork cue the voice cannot say leaves the maneuver at the fork, and the structure's own cue, as they were.
        let has = |id: u16| self.book.contains_key(&id);
        for g in route.given.iter().filter(|g| g.index < p.len() && says(g.maneuver, &has)) {
            if let Maneuver::Fork(structure, Fork::Into(_)) = g.maneuver
                && !self.forks_into.contains(&(p[g.index], structure.event()))
            {
                self.forks_into.push((p[g.index], structure.event()));
            }
        }
        let mans = maneuvers(route, has);
        let ahead: Vec<&Point> = mans.iter().filter(|m| m.index > at.seg).collect();
        let next_key = ahead.first().map(|m| Key::new(m.node, m.event, None));
        if self.next_maneuver.is_some() && self.next_maneuver != next_key {
            self.continue_since = Some(now);
        }
        self.next_maneuver = next_key;

        let next_m = ahead.first().map(|m| cum[m.index] - at.along_m);
        let guidance_m = next_m.unwrap_or(dest_remaining);
        if let Some(since) = self.continue_since {
            let target = ahead.first().map_or(route.dest, |m| m.node);
            let key = Key::new(target, Event::ContinueStraight, None);
            match self.utter(Event::ContinueStraight, When::Now) {
                Some((utterance, duration_ms))
                    if guidance_m > CONTINUE_M
                        && now.wrapping_sub(since) <= ANNOUNCE_STALE_MS
                        && !self.played.contains(&key) =>
                {
                    let say = Say {
                        event: Event::ContinueStraight,
                        at_m: None,
                        duration_ms,
                        remaining_m: Some(guidance_m),
                        node: Some(target),
                        utterance,
                        then: None,
                    };
                    out.push(Candidate::new(Rank::Continue, say, Some(key)));
                }
                _ => self.continue_since = None,
            }
        }

        // A car driving against its route or away from it is not heading toward its maneuvers: their cues wait
        // until it turns back.
        if let (Some(m), Some(rem)) = (ahead.first(), next_m)
            && !self.held
        {
            let stages = self.maneuver_stages(route, m.event, m.index);
            // The maneuver following closely is named with "이어서" in every cue of this one; later ones wait until
            // they are next.
            let target = self.maneuver_target(route, m, &ahead[1..], &cum, at.along_m);
            out.extend(self.due(target, stages, (rem, s.speed), (Rank::AtManeuver, Rank::Distance), step));
            self.cues_in_m.extend(self.next_cue_in_m(target, stages, rem, s.speed).map(|m| (0, m)));
            out.extend(self.lane_cue(route, m, stages.0, rem));
        }
        for c in contexts_with(route, self.camera_mode) {
            let rem = cum[c.index] + c.ahead_m - at.along_m;
            if c.event == Event::RedLightCamera
                && rem <= 0.0
                && rem > -CHIME_PAST_M
                && !self.reached.contains(&c.node)
                && !self.played.contains(&Key::new(c.node, Event::Alarm, None))
            {
                self.reached.push(c.node);
            }
            let entered = self.forks_into.iter().any(|&(n, e)| e == c.event && dist2d(n, c.node) < CONTEXT_MERGE_M);
            let unsaid = match c.event {
                Event::RedLightCamera => s.speed < MOVING_MIN_SPEED,
                Event::FloodProne => s.weather != Weather::Rain,
                _ => false,
            };
            if rem <= 0.0 || entered || unsaid {
                continue;
            }
            let stages = match c.event {
                Event::SharpCurve => (self.stages.curve, false),
                Event::Toll => (self.stages.context, c.detail != Detail::None),
                Event::RedLightCamera
                | Event::SteepGrade
                | Event::RailCrossing
                | Event::RestArea
                | Event::LastRestArea => (self.stages.context, false),
                // The app warns of another route's branch once, at its first stage.
                Event::AlternativeRoute => (&self.maneuver_stages(route, c.event, c.index).0[..1], false),
                // The app warns of a marked stretch once, where it begins.
                Event::RoadNarrows | Event::ClimbingLane | Event::FloodProne => (&[][..], true),
                _ => (self.stages.context, true),
            };
            let ranks = (Rank::ContextNow, Rank::ContextDistance);
            out.extend(self.due(Target::at(&c), stages, (rem, s.speed), ranks, step));
            if structure_event(c.event) {
                self.cues_in_m.extend(self.next_cue_in_m(Target::at(&c), stages, rem, s.speed).map(|m| (1, m)));
            }
        }
        let stages = self.maneuver_stages(route, Event::Destination, end);
        let target = Target { cue: Event::Destination.into(), node: route.dest, then: None };
        out.extend(self.due(target, stages, (dest_remaining, s.speed), (Rank::Destination, Rank::Destination), step));
        out
    }

    pub fn step(&mut self, s: &Snapshot) -> Step {
        let now = s.time_ms;
        let mut step = Step::default();
        let mut candidates = Vec::new();
        self.cues_in_m.clear();
        self.held = false;
        if !s.driving {
            step.got_out = self.last_pos.is_some();
            if step.got_out {
                (self.speaking_until, self.busy_until) = (now, now);
            }
            // The notices waiting for the speaker are about the drive.
            step.dropped.extend(self.notices.drain(..).map(|n| n.say));
            self.forget_route();
            self.moved_off = false;
            self.last_pos = None;
            self.motion = None;
        } else {
            self.motion = self.last_pos.filter(|&p| dist2d(p, s.pos) >= MOTION_M).map(|p| delta(p, s.pos));
            self.last_pos = Some(s.pos);
            if !self.moved_off && s.speed >= MOVED_OFF_SPEED {
                self.moved_off = true;
                if s.route == RouteState::None && self.dest.is_none() {
                    self.announce(Event::SafeStart, now);
                }
            }
            match &s.route {
                RouteState::Calculating { dest } => self.off_route(*dest, s.pos, now),
                RouteState::None => {
                    if self.dest.is_some() {
                        let reached = !self.arrived && self.dest_remaining.is_some_and(|r| r <= ARRIVE_ON_CLEAR_M);
                        self.forget_route();
                        if reached {
                            self.arrived = true;
                            self.announce(Event::Arrive, now);
                        }
                    }
                }
                RouteState::Ready(route) => {
                    self.track(route, s.pos, now);
                    candidates = self.route_candidates(route, s, &mut step);
                }
            }
            candidates.extend(self.chimes(s.pos));
            if let Some(event) = s.weather.warning()
                && s.weather != self.weather_was
                && self.weather_said.iter().all(|&(w, t)| w != s.weather || now.wrapping_sub(t) >= WEATHER_REPEAT_MS)
            {
                self.weather_said.retain(|&(w, _)| w != s.weather);
                self.weather_said.push((s.weather, now));
                self.notice(event, now);
            }
            self.check_speed(s);
            // After the warnings of the same moment, which matter more.
            if !self.located {
                self.located = true;
                self.notice(Event::GpsConnected, now);
            }
        }
        self.weather_was = if s.driving { s.weather } else { Weather::Clear };

        if let Some(a) = self.announcement.take() {
            // The start greeting and the news of a new route belong to the route, not to a moment, so they wait out
            // cues that came first; a newer route's news replaces them.
            if !matches!(a.say.event, Event::Start | Event::Recompute) && now.wrapping_sub(a.since) > ANNOUNCE_STALE_MS
            {
                step.dropped.push(a.say);
            } else {
                let rank = match a.say.event {
                    Event::Arrive => Rank::Arrive,
                    Event::Recompute => Rank::Recompute,
                    Event::Start => Rank::Start,
                    _ => Rank::Announce,
                };
                candidates.push(Candidate::new(rank, a.say, None));
                self.announcement = Some(a);
            }
        }
        let speeding = self.speeding_since.is_some();
        // A speeding warning holds as long as the car speeds, however long other cues keep the speaker.
        let stale = |n: &Announcement| match n.say.event {
            Event::Speeding => !speeding,
            _ => now.wrapping_sub(n.since) > ANNOUNCE_STALE_MS,
        };
        let (stale, fresh): (Vec<_>, Vec<_>) = std::mem::take(&mut self.notices).into_iter().partition(stale);
        step.dropped.extend(stale.iter().map(|n| n.say));
        candidates.extend(fresh.iter().map(|n| {
            let rank = if n.say.event == Event::Speeding { Rank::Speeding } else { Rank::Notice };
            Candidate::new(rank, n.say, None)
        }));
        self.notices = fresh;

        let waited = std::mem::take(&mut self.waiting);
        for (key, say) in waited {
            if self.played.contains(&key) || candidates.iter().any(|c| c.key == Some(key)) {
                continue;
            }
            // A cue held back keeps waiting, so it is due again once the car turns back.
            if self.held {
                self.waiting.push((key, say));
            } else {
                self.played.insert(key);
                step.dropped.push(say);
            }
        }

        candidates.sort_by_key(|c| c.rank);
        let cuts = |c: &Candidate| {
            let maneuver = c.maneuver();
            match self.playing {
                Playing::Guidance => false,
                // An extra cue plays on unless waiting for its end would make the maneuver cue late; a wrong-way
                // warning is about the moment, so it never waits.
                Playing::Extra | Playing::Replaced => {
                    (maneuver
                        && (c.say.remaining_m.is_none()
                            || c.late_after(self.speaking_until.saturating_sub(now), s.speed)))
                        || (c.rank == Rank::Arrive && self.playing == Playing::Extra)
                }
                Playing::Preview => maneuver || c.rank == Rank::Arrive || c.say.event == Event::Start,
                Playing::Farewell => maneuver || c.say.event == Event::Start,
            }
        };
        // An extra cue was let run on the promise that the cue fits after its audio, so its pause can't hold the cue.
        let greeted = matches!(self.playing, Playing::Extra) && now >= self.speaking_until;
        let idle = now >= self.busy_until || greeted;
        let protected: Vec<Candidate> = candidates.iter().filter(|c| c.level() < 2).copied().collect();
        // The cues of level `l` that come due soon a cue waits for.
        let waits_for = |c: &Candidate, l: u8| {
            l < c.level()
                && match c.rank {
                    Rank::Lane
                    | Rank::Speeding
                    | Rank::ContextNow
                    | Rank::ContextDistance
                    | Rank::Continue
                    | Rank::Destination
                    | Rank::Notice
                    // The news of a new route is heard whole: it waits for a turn that would cut it.
                    | Rank::Recompute => true,
                    // A maneuver cue cuts an announcement short when it comes due; a structure's cue cannot.
                    Rank::Announce | Rank::Start => l > 0,
                    _ => false,
                }
        };
        let in_the_way = |c: &Candidate| {
            let ms = c.say.duration_ms + GAP_MS;
            let level = c.level();
            self.cues_in_m.iter().any(|&(l, m)| waits_for(c, l) && s.speed * ms as f32 / 1000.0 > m)
                // Any cue but the arrival, the greeting included, also waits while it would hold a due cue of a
                // lower level until it is late.
                || (c.rank != Rank::Arrive && protected.iter().any(|p| p.level() < level && p.late_after(ms, s.speed)))
        };
        let mut chosen = None;
        // What plays is cut only for a cue that may cut it, so a cue ranked ahead that may not waits behind that cue.
        for c in candidates {
            if chosen.is_none() && !in_the_way(&c) && (idle || cuts(&c)) {
                chosen = Some(c);
            } else if let Some(key) = c.key {
                self.waiting.push((key, c.say));
            }
        }
        let Some(c) = chosen else { return step };
        match c.key {
            Some(key) => {
                self.played.insert(key);
                if c.rank == Rank::Continue {
                    self.continue_since = None;
                }
            }
            None => {
                self.announcement.take_if(|a| a.say == c.say);
                self.notices.retain(|n| n.say != c.say);
                self.departed |= c.say.event == Event::Recompute;
            }
        }
        self.speaking_until = now + c.say.duration_ms;
        self.busy_until = self.speaking_until + GAP_MS;
        self.playing = match c.say.event {
            Event::Arrive => Playing::Farewell,
            _ if c.maneuver() => Playing::Guidance,
            _ => Playing::Extra,
        };
        step.say = Some(c.say);
        step
    }
}
