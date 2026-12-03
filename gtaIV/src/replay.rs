//! Reads PqpNavi.log of GTA IV test drives back into guide snapshots, replays them through the guide, and
//! checks the cues against what the car then did: its heading change where it passed each announced junction,
//! and how each run ended.

use crate::gps::{LaneChange, Slot, SlotRoads, pick_slot, route_state};
use crate::world::OtherRoad;
use navpack::{Event, Utterance, When, compose};
use pqpnavi_core::guide::{
    CITY_STAGES, Crossing, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH, DEFAULT_SPEED_LIMIT_KMH, Guide, JunctionGeometry,
    Junctions, Landmark, Limits, Phrasebook, Route, RouteState, Say, Snapshot, SpeedLimit, Then, V3, Weather,
    classify_junction, cumulative, dist2d, exit_event, is_highway, junction_groups,
};

pub struct Tick {
    pub run: u32,
    pub snap: Snapshot,
    /// The game's own off-route distance for the selected slot (slot +0xD9C), -1 without a route.
    pub off_route: f32,
}

pub struct RunEnd {
    pub run: u32,
    pub time_ms: u32,
    pub reason: String,
    pub dist: f32,
}

#[derive(Clone, Copy)]
pub struct Said {
    pub time_ms: u32,
    pub run: u32,
    pub say: Say,
}

#[derive(Default)]
pub struct Session {
    pub ticks: Vec<Tick>,
    pub ends: Vec<RunEnd>,
    /// Cues the plugin logged as spoken (CUE lines), for checking in-game runs.
    pub logged: Vec<Said>,
    /// The voice each run spoke in, from its CUE lines.
    pub run_voices: Vec<(u32, String)>,
    /// When a voice switch played its preview, which cuts whatever was playing.
    pub previews: Vec<u32>,
}

fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|w| w.strip_prefix(key)?.strip_prefix('='))
}

fn floats(s: &str) -> Vec<f32> {
    s.split(',').filter_map(|v| v.parse().ok()).collect()
}

fn v3(s: &str) -> Option<V3> {
    let v = floats(s);
    (v.len() == 3).then(|| [v[0], v[1], v[2]])
}

fn bracket<'a>(line: &'a str, key: &str) -> &'a str {
    let Some(start) = line.find(key) else { return "" };
    let rest = &line[start + key.len()..];
    &rest[..rest.find(']').unwrap_or(rest.len())]
}

/// A logged route slot with the road data logged for its points (empty in logs that predate it).
#[derive(Clone, Default)]
pub struct LoggedSlot {
    pub slot: Slot,
    pub roads: SlotRoads,
}

pub fn parse_slot(line: &str) -> Option<(usize, LoggedSlot)> {
    let index: usize = field(line, "slot")?.parse().ok()?;
    let slot = Slot {
        state: field(line, "state")?.parse().ok()?,
        dest: v3(field(line, "dest")?)?,
        off_route: field(line, "off")?.parse().ok()?,
        points: bracket(line, "pts=[").split(';').filter_map(v3).collect(),
        flags: bracket(line, "flags=[").split_whitespace().filter_map(|f| u8::from_str_radix(f, 16).ok()).collect(),
    };
    let node_flags = bracket(line, "nf=[")
        .split_whitespace()
        .filter_map(|w| u32::from_str_radix(w, 16).ok().map(|v| v.to_be_bytes()))
        .collect();
    let crossings = bracket(line, "cross=[")
        .split(';')
        .filter_map(|c| {
            let mut it = c.split(':');
            Some(Crossing { seg: it.next()?.parse().ok()?, t: it.next()?.parse().ok()?, z: it.next()?.parse().ok()? })
        })
        .collect();
    let links = bracket(line, "ln=[").split_whitespace().filter_map(|l| u8::from_str_radix(l, 16).ok()).collect();
    let landmarks = |key| {
        bracket(line, key)
            .split(';')
            .filter_map(|s| {
                let (seg, at) = s.split_once(':')?;
                Some(Landmark { seg: seg.parse().ok()?, at: v3(at)? })
            })
            .collect()
    };
    let streets = match bracket(line, " st=[") {
        "" => Vec::new(),
        names => names.split(';').map(str::to_owned).collect(),
    };
    let (signals, tolls, rails) = (landmarks("sig=["), landmarks("toll=["), landmarks("rail=["));
    let lane_changes = bracket(line, " lc=[")
        .split(';')
        .filter_map(|c| {
            let mut it = c.split(':');
            let (seg, at, lanes) = (it.next()?.parse().ok()?, v3(it.next()?)?, it.next()?);
            let (from, to) = lanes.split_once('>')?;
            Some(LaneChange { seg, at, from: from.parse().ok()?, to: to.parse().ok()? })
        })
        .collect();
    let other_roads = bracket(line, " or=[").split(';').filter_map(other_road).collect();
    let mut roads = SlotRoads {
        node_flags,
        streets,
        links,
        crossings,
        signals,
        tolls,
        rails,
        other_roads,
        lane_changes,
        ..SlotRoads::default()
    };
    let entries = junction_entries(bracket(line, "jn=["));
    if !entries.is_empty()
        && let RouteState::Ready(route) = route_state(Some(&slot), &roads)
    {
        roads.junctions = Junctions::for_route(&route, entries).unwrap_or_default();
    }
    Some((index, LoggedSlot { slot, roads }))
}

/// One road of a ROUTE line's `or` field (see `navi::other_roads_field`).
fn other_road(entry: &str) -> Option<OtherRoad> {
    let (first, rest) = entry.split_once('>')?;
    let (nodes, cross) = rest.split_once('|')?;
    let nodes = nodes
        .split_whitespace()
        .map(|n| {
            let v = floats(n);
            (v.len() == 4).then(|| ([v[0], v[1], v[2]], v[3] != 0.0))
        })
        .collect::<Option<Vec<_>>>()?;
    let crossings = cross
        .split_whitespace()
        .map(|c| {
            let mut it = c.split(':');
            Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(OtherRoad { first: first.parse().ok()?, nodes, crossings })
}

/// The junction roads of a ROUTE line's `jn` field (see `navi::junctions_field`), by the first point index of
/// their group; an entry that does not parse is left out.
fn junction_entries(field: &str) -> Vec<(usize, JunctionGeometry)> {
    let pair = |s: &str| {
        let v = floats(s);
        (v.len() == 2).then(|| [v[0], v[1]])
    };
    field
        .split(';')
        .filter_map(|entry| {
            let (first, rest) = entry.split_once(':')?;
            let (approach, rest) = rest.split_once('>')?;
            let (selected, others) = rest.split_once('|')?;
            let others = floats(others).as_chunks::<2>().0.to_vec();
            Some((first.parse().ok()?, JunctionGeometry::new(pair(approach)?, pair(selected)?, others)?))
        })
        .collect()
}

/// The ready route of a logged slot, with the maneuvers its roads prove.
pub fn ready_route(slot: &LoggedSlot) -> Option<Route> {
    match route_state(Some(&slot.slot), &slot.roads) {
        RouteState::Ready(route) => Some(route),
        _ => None,
    }
}

fn logged_route(slots: &[LoggedSlot]) -> RouteState {
    let plain: Vec<Slot> = slots.iter().map(|s| s.slot.clone()).collect();
    let Some(picked) = pick_slot(&plain) else { return RouteState::None };
    let l = &slots[plain.iter().position(|s| std::ptr::eq(s, picked)).unwrap_or(0)];
    route_state(Some(picked), &l.roads)
}

impl Session {
    pub fn parse(text: &str) -> Session {
        let mut s = Session::default();
        let mut slots = vec![LoggedSlot::default(); 2];
        let mut run = 0;
        let (mut last_time, mut run_base) = (0u32, 0u32);
        let mut last_snap: Option<Snapshot> = None;
        let mut limit = SpeedLimit::City;
        for line in text.lines() {
            let kind = line.split_whitespace().next().unwrap_or("");
            match kind {
                // Cues after a series come from driving outside the test, which has no car log to check against.
                "SERIES" => run = 0,
                "RUN" => {
                    let mut words = line.split_whitespace().skip(1);
                    let no: u32 = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
                    match words.next() {
                        Some("start") => {
                            run = no;
                            run_base = last_time + 1000;
                        }
                        Some("end:") => {
                            let reason = words.next().unwrap_or("").to_owned();
                            let dist = field(line, "dist").and_then(|d| d.parse().ok()).unwrap_or(f32::NAN);
                            last_time += 1;
                            s.ends.push(RunEnd { run: no, time_ms: last_time, reason, dist });
                            // The test driver removes the route blip when a run ends.
                            for slot in &mut slots {
                                *slot = LoggedSlot::default();
                            }
                            if let Some(mut snap) = last_snap.take() {
                                snap.time_ms = last_time;
                                snap.route = RouteState::None;
                                s.ticks.push(Tick { run: no, snap, off_route: -1.0 });
                            }
                        }
                        _ => {}
                    }
                }
                "ROUTE" => {
                    if let Some((i, slot)) = parse_slot(line)
                        && i < slots.len()
                    {
                        slots[i] = slot;
                    }
                }
                "T" => {
                    let (Some(pos), Some(hdg), Some(spd)) = (
                        field(line, "pos").and_then(v3),
                        field(line, "hdg").and_then(|v| v.parse().ok()),
                        field(line, "spd").and_then(|v| v.parse().ok()),
                    ) else {
                        continue;
                    };
                    let time = match field(line, "gt").and_then(|v| v.parse().ok()) {
                        Some(gt) => gt,
                        None => run_base + field(line, "t").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0),
                    };
                    last_time = time;
                    let route = logged_route(&slots);
                    let off_route = slots.iter().find(|l| l.slot.state == 3).map_or(-1.0, |l| l.slot.off_route);
                    let weather = match (field(line, "fog"), field(line, "rain")) {
                        (Some("1"), _) => Weather::Fog,
                        (_, Some("1")) => Weather::Rain,
                        _ => Weather::Clear,
                    };
                    let snap = Snapshot {
                        time_ms: time,
                        driving: true,
                        pos,
                        heading_deg: hdg,
                        speed: spd,
                        route,
                        weather,
                        limit,
                    };
                    last_snap = Some(snap.clone());
                    s.ticks.push(Tick { run, snap, off_route });
                }
                "STREET" => limit = SpeedLimit::setting(is_highway(line.split_once(" name=").map_or("", |(_, n)| n))),
                "PREVIEW" => s.previews.extend(field(line, "gt").and_then(|v| v.parse::<u32>().ok())),
                "CUE" => {
                    let say = (|| {
                        // Logs before "이어서" joined the cue it follows wrote it as a cue of its own.
                        let event = field(line, "event")?;
                        let then = field(line, "then").and_then(Event::from_name).and_then(|event| {
                            let remaining_m = field(line, "then_rem")?.parse().ok()?;
                            Some(Then { event, node: field(line, "then_node").and_then(v3)?, remaining_m })
                        });
                        Some(Say {
                            event: Event::from_name(event.strip_prefix("and_then_").unwrap_or(event))?,
                            then,
                            at_m: field(line, "at").and_then(|v| v.parse().ok()),
                            duration_ms: field(line, "dur")?.parse().ok()?,
                            remaining_m: field(line, "rem").and_then(|v| v.parse().ok()),
                            node: field(line, "node").and_then(v3),
                            utterance: Utterance::from_ids(
                                &field(line, "phrases")
                                    .unwrap_or("")
                                    .split(',')
                                    .filter_map(|i| i.parse().ok())
                                    .collect::<Vec<u16>>(),
                            ),
                        })
                    })();
                    let time = field(line, "gt").and_then(|v| v.parse().ok());
                    if let (Some(say), Some(time_ms)) = (say, time) {
                        s.logged.push(Said { time_ms, run, say });
                    }
                    if let Some(voice) = field(line, "voice")
                        && !s.run_voices.iter().any(|(r, _)| *r == run)
                    {
                        s.run_voices.push((run, voice.to_owned()));
                    }
                }
                _ => {}
            }
        }
        s
    }

    /// Feeds every tick through a fresh guide speaking `voice` with the default speed limits; returns what it
    /// said and what it dropped.
    pub fn replay(&self, voice: &Phrasebook) -> (Vec<Said>, Vec<Said>) {
        self.replay_with(voice, Limits::from_kmh(DEFAULT_SPEED_LIMIT_KMH, DEFAULT_HIGHWAY_SPEED_LIMIT_KMH))
    }

    pub fn replay_with(&self, voice: &Phrasebook, limits: Limits) -> (Vec<Said>, Vec<Said>) {
        let mut guide = Guide::new(voice.clone(), limits);
        let (mut said, mut dropped) = (Vec::new(), Vec::new());
        for t in &self.ticks {
            let step = guide.step(&t.snap);
            let at = |say| Said { time_ms: t.snap.time_ms, run: t.run, say };
            said.extend(step.say.map(at));
            dropped.extend(step.dropped.into_iter().map(at));
        }
        (said, dropped)
    }
}

fn wrap(deg: f32) -> f32 {
    (deg + 540.0).rem_euclid(360.0) - 180.0
}

const PASS_M: f32 = 15.0;
const TURN_SPAN_M: f32 = 25.0;
/// The car followed the route through a junction when it came this close to the route point 25 m past it.
const FOLLOW_M: f32 = 12.0;
const FOLLOW_DETOUR_M: f32 = 30.0;
const APPROACH_DEG: f32 = 60.0;
/// A turn cue matches a car that clearly turned its way; the car's own heading change is only a lower bound,
/// as it cuts corners and the road may bend just before the junction.
const CLEAR_TURN_DEG: f32 = 25.0;
/// Real turns the guide must announce: the car turned at least this much at a junction it saw this far ahead.
const MUST_ANNOUNCE_DEG: f32 = 60.0;
const MUST_ANNOUNCE_SEEN_M: f32 = 80.0;
/// Route length before a junction that leaves room for an at-maneuver cue at city speeds.
const AT_TURN_ROOM_M: f32 = 45.0;

struct Pass {
    time_ms: u32,
    turn_deg: f32,
    /// The heading change from before the span to its end.
    net_deg: f32,
    index: usize,
    heading_before: f32,
}

/// The route junctions that make one maneuver with the junction at `node` (see `SAME_TURN_M`), in route order,
/// and the route distances from the first of them to `node` and from `node` to the last.
fn turn_group(route: &Route, node: V3) -> (Vec<V3>, f32, f32) {
    let p = &route.points;
    let cum = cumulative(p);
    let Some(k) = (0..p.len()).find(|&k| dist2d(p[k], node) < 1.0) else { return (vec![node], 0.0, 0.0) };
    let group = junction_groups(route).into_iter().find(|g| g.contains(&k)).unwrap_or(vec![k]);
    let (first, last) = (group[0], group[group.len() - 1]);
    (group.iter().map(|&j| p[j]).collect(), cum[k] - cum[first], cum[last] - cum[k])
}

/// Where the car (ticks of one run, from `from`) passed `node`, and its largest heading change over the 25 m
/// (plus `after_m`) after it, against its heading 25 m (plus `before_m`) before (largest, so a turn followed by
/// an opposite bend still counts).
fn pass(ticks: &[&Tick], from: usize, node: V3) -> Option<Pass> {
    pass_span(ticks, from, node, 0.0, 0.0)
}

fn pass_span(ticks: &[&Tick], from: usize, node: V3, before_m: f32, after_m: f32) -> Option<Pass> {
    let mut path = vec![0.0f32; ticks.len()];
    for i in 1..ticks.len() {
        path[i] = path[i - 1] + dist2d(ticks[i - 1].snap.pos, ticks[i].snap.pos);
    }
    let mut best: Option<(usize, f32)> = None;
    for (i, t) in ticks.iter().enumerate().skip(from) {
        let d = dist2d(t.snap.pos, node);
        if d < PASS_M && best.is_none_or(|(_, b)| d < b) {
            best = Some((i, d));
        } else if best.is_some_and(|(_, b)| d > b + 10.0) {
            break;
        }
    }
    let (i, _) = best?;
    let before = (0..=i).rev().find(|&j| path[j] <= path[i] - TURN_SPAN_M - before_m).unwrap_or(0);
    let after = (i..ticks.len()).find(|&j| path[j] >= path[i] + TURN_SPAN_M + after_m)?;
    let h0 = ticks[before].snap.heading_deg;
    // Summed tick by tick, so two left turns in a row read +180, not a wrapped -180.
    let mut turned = vec![0.0f32; after + 1 - before];
    for j in before + 1..=after {
        turned[j - before] = turned[j - 1 - before] + wrap(ticks[j].snap.heading_deg - ticks[j - 1].snap.heading_deg);
    }
    let turn_deg = turned[i - before..].iter().copied().max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0);
    let net_deg = turned[after - before];
    Some(Pass { time_ms: ticks[i].snap.time_ms, turn_deg, net_deg, index: i, heading_before: h0 })
}

/// The point `dist` metres along `route` after its point nearest to `node`.
fn ahead_of(route: &Route, node: V3, dist: f32) -> Option<V3> {
    let p = &route.points;
    let k = (0..p.len()).min_by(|&a, &b| dist2d(p[a], node).total_cmp(&dist2d(p[b], node)))?;
    let mut left = dist;
    for w in p[k..].windows(2) {
        let len = dist2d(w[0], w[1]);
        if len >= left {
            let t = left / len;
            return Some([w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t, w[1][2]]);
        }
        left -= len;
    }
    None
}

/// The car came in along the route's segment into the junction at `node` (the first of its turn group) and
/// went on to the route point 25 m past the group's last junction, without a detour.
fn followed(ticks: &[&Tick], pass: &Pass, route: &Route, node: V3) -> bool {
    let (group, _, after_m) = turn_group(route, node);
    let Some(next) = ahead_of(route, *group.last().unwrap_or(&node), TURN_SPAN_M) else { return false };
    let p = &route.points;
    let Some(k) = (1..p.len()).find(|&k| dist2d(p[k], group[0]) < 1.0) else { return false };
    let incoming = (p[k][1] - p[k - 1][1]).atan2(p[k][0] - p[k - 1][0]).to_degrees();
    let h = pass.heading_before.to_radians();
    let car = h.cos().atan2(-h.sin()).to_degrees();
    if wrap(car - incoming).abs() > APPROACH_DEG {
        return false;
    }
    let mut path = 0.0;
    for w in ticks[pass.index..].windows(2) {
        if dist2d(w[0].snap.pos, next) < FOLLOW_M {
            return true;
        }
        path += dist2d(w[0].snap.pos, w[1].snap.pos);
        if path > TURN_SPAN_M + after_m + FOLLOW_DETOUR_M {
            return false;
        }
    }
    false
}

/// The roads logged at the junction group of `route` that holds its point at `node`.
fn recorded_roads(route: &Route, node: V3) -> Option<&JunctionGeometry> {
    let k = (0..route.points.len()).find(|&k| dist2d(route.points[k], node) < 1.0)?;
    route.junctions.get(junction_groups(route).iter().position(|g| g.contains(&k))?)
}

/// The side (+1 left, -1 right) of the logged `roads` the car drove out of the crossing on, judged as the guide
/// judges a keep or a highway exit (`event`) with the car's heading after the pass as the road it took; None
/// when that gives no side.
fn side_taken(roads: &JunctionGeometry, event: Event, pass: &Pass) -> Option<f32> {
    let h = (pass.heading_before + pass.net_deg).to_radians();
    let taken = JunctionGeometry::new(roads.approach(), [-h.sin(), h.cos()], roads.alternatives().collect())?;
    let judged = match event {
        Event::ExitLeft | Event::ExitRight => exit_event(&taken),
        _ => classify_junction(&taken),
    };
    direction(judged?)
}

fn direction(event: Event) -> Option<f32> {
    match event {
        Event::TurnLeft | Event::KeepLeft | Event::ExitLeft | Event::StraightLeft => Some(1.0),
        Event::TurnRight | Event::KeepRight | Event::ExitRight | Event::StraightRight => Some(-1.0),
        _ => None,
    }
}

/// The side (+1 left, -1 right) a cue sends the car to: its event's, or the road its fork phrase names where the
/// road forks before a tunnel, overpass or underpass.
fn side(say: &Say) -> Option<f32> {
    use navpack::phrase::{AND_THEN, OVERPASS_FORK, TUNNEL_FORK, UNDERPASS_FORK};
    let fork = |id: u16| {
        let at = [TUNNEL_FORK, OVERPASS_FORK, UNDERPASS_FORK].iter().find_map(|f| f.iter().position(|&p| p == id))?;
        Some(if at < 2 { 1.0 } else { -1.0 })
    };
    direction(say.event).or_else(|| say.utterance.phrases().take_while(|&id| id != AND_THEN).find_map(fork))
}

fn is_maneuver(say: &Say) -> bool {
    side(say).is_some() || say.event == Event::UTurn
}

/// The cues `said` names, each on its own: a cue, and the maneuver it names after its own ("이어서") as a cue at
/// that maneuver's place said at the same time, with the words that name it.
fn named(said: &[Said]) -> Vec<Said> {
    said.iter()
        .flat_map(|s| {
            let then = s.say.then.map(|n| {
                let words: Vec<u16> =
                    s.say.utterance.phrases().skip_while(|&id| id != navpack::phrase::AND_THEN).skip(1).collect();
                Said {
                    say: Say {
                        event: n.event,
                        at_m: None,
                        remaining_m: Some(n.remaining_m),
                        node: Some(n.node),
                        then: None,
                        utterance: Utterance::from_ids(&words),
                        ..s.say
                    },
                    ..*s
                }
            });
            [Some(*s), then].into_iter().flatten()
        })
        .collect()
}

fn is_context(event: Event) -> bool {
    matches!(
        event,
        Event::SharpCurve
            | Event::Tunnel
            | Event::Overpass
            | Event::Underpass
            | Event::SteepGrade
            | Event::HighwayEnter
            | Event::RedLightCamera
            | Event::Toll
            | Event::RailCrossing
            | Event::RestArea
            | Event::LastRestArea
    )
}

/// A car turning back swings wide, so a U-turn is measured over this much more road.
const UTURN_EXTRA_M: f32 = 35.0;
/// A U-turn cue matches a car that turned at least this much.
const UTURN_MATCH_DEG: f32 = 120.0;

/// A sharp-curve cue matches a car that then changed heading this much around the curve.
const CURVE_TURN_DEG: f32 = 40.0;

#[derive(Default)]
pub struct Report {
    pub lines: Vec<String>,
    pub failures: Vec<String>,
    pub turns_checked: usize,
    pub turns_skipped: usize,
    /// Each maneuver cue whose junction the car went through on the route: its run, junction, event and how long
    /// before the car passed the junction it started.
    pub leads: Vec<(u32, V3, Event, u32)>,
}

impl Report {
    fn fail(&mut self, msg: String) {
        self.lines.push(format!("FAIL {msg}"));
        self.failures.push(msg);
    }
}

fn route_at<'a>(ticks: &[&'a Tick], time: u32) -> Option<&'a Route> {
    ticks.iter().rev().find(|t| t.snap.time_ms <= time).and_then(|t| match &t.snap.route {
        RouteState::Ready(r) => Some(r),
        _ => None,
    })
}

fn fmt_say(s: &Said) -> String {
    let at = s.say.at_m.map_or("now".to_owned(), |m| format!("{m}m"));
    let rem = s.say.remaining_m.map_or(String::new(), |r| format!(" rem={r:.0}"));
    format!("run {} t={} {:?}@{at}{rem}", s.run, s.time_ms, s.say.event)
}

/// Checks spoken cues (`said`, in time order); `voice_of` gives the phrases of each run's voice.
pub fn evaluate<'v>(session: &Session, voice_of: &dyn Fn(u32) -> &'v Phrasebook, said: &[Said]) -> Report {
    let mut r = Report::default();

    for w in said.windows(2) {
        let (first, next) = (&w[0].say, &w[1].say);
        let guidance = |s: &Say| is_maneuver(s) || s.event == Event::HighwayEnter;
        let wrong_way = |s: &Say| s.event == Event::UTurn && s.node.is_none();
        // A maneuver cue plays to its end; the guide cuts any other cue for one, and the arrival for a new route.
        // The momentary wrong-way U-turn both cuts a greeting and yields to a late maneuver of the new route.
        let cuts_greeting = match first.event {
            Event::Arrive => guidance(next) || next.event == Event::Start,
            _ if guidance(first) && !wrong_way(first) => false,
            _ => guidance(next) || next.event == Event::Arrive,
        };
        let cut_by_preview = session.previews.iter().any(|&t| t >= w[0].time_ms && t <= w[1].time_ms);
        if w[1].time_ms < w[0].time_ms + w[0].say.duration_ms && !cuts_greeting && !cut_by_preview {
            r.fail(format!("overlap: {} starts before {} ends", fmt_say(&w[1]), fmt_say(&w[0])));
        }
    }

    let runs: Vec<u32> = {
        let mut v: Vec<u32> = session.ticks.iter().map(|t| t.run).collect();
        v.dedup();
        v
    };
    let named = named(said);
    for &run in &runs {
        let ticks: Vec<&Tick> = session.ticks.iter().filter(|t| t.run == run).collect();
        let run_said: Vec<&Said> = named.iter().filter(|s| s.run == run).collect();
        let end = session.ends.iter().find(|e| e.run == run);
        let voice = voice_of(run);
        let can = |e: Event, when: When| compose(e, when, |id| voice.contains_key(&id)).is_some();
        r.lines.push(format!(
            "== run {run}: {} ticks, end {}",
            ticks.len(),
            end.map_or("none".to_owned(), |e| format!("{} at {:.0} m", e.reason, e.dist))
        ));
        for s in &run_said {
            r.lines.push(format!("  {}", fmt_say(s)));
        }

        let first_ready = ticks.iter().find(|t| matches!(t.snap.route, RouteState::Ready(_)));
        if can(Event::Start, When::Now)
            && let Some(first) = first_ready
        {
            let starts: Vec<&&Said> = run_said.iter().filter(|s| s.say.event == Event::Start).collect();
            // The start cue gives way to guidance that is due as soon as the route appears, or is left out.
            let busy_at_once = run_said.iter().any(|s| is_maneuver(&s.say) && s.time_ms <= first.snap.time_ms + 8_000);
            let ok = match starts.as_slice() {
                [] => busy_at_once,
                [s] => s.time_ms <= first.snap.time_ms + 8_000 || busy_at_once,
                _ => false,
            };
            if !ok {
                r.fail(format!("run {run}: {} start cues, expected one within 8 s of the route", starts.len()));
            }
        }
        if can(Event::Arrive, When::Now)
            && let Some(e) = end
        {
            let arrives = run_said.iter().filter(|s| s.say.event == Event::Arrive).count()
                + said
                    .iter()
                    .filter(|s| {
                        s.say.event == Event::Arrive
                            && s.run != run
                            && s.time_ms > e.time_ms
                            && s.time_ms <= e.time_ms + 8_000
                    })
                    .count();
            if e.reason == "arrived" && arrives != 1 {
                r.fail(format!("run {run} arrived but {arrives} arrive cues"));
            }
            if e.dist > 100.0 && arrives != 0 {
                r.fail(format!("run {run} ended {:.0} m away but {arrives} arrive cues", e.dist));
            }
        }

        for s in &run_said {
            // A fork cue into a tunnel, overpass or underpass is the maneuver at the fork.
            let context = is_context(s.say.event) && !is_maneuver(&s.say);
            // A context's last stage cue said with "잠시 후" stays due below its window.
            let open_below = context && s.say.utterance.ids().contains(&navpack::phrase::SOON);
            if let (Some(m), Some(rem)) = (s.say.at_m, s.say.remaining_m)
                && (rem > m as f32 + 1.0 || (rem < m as f32 * 0.7 - 1.0 && !open_below))
            {
                r.fail(format!("{}: distance cue outside its window", fmt_say(s)));
            }
            if let (Some(named), Some(rem)) = (s.say.utterance.distance_m(), s.say.remaining_m)
                && named as f32 > rem + 1.0
            {
                r.fail(format!("{}: says {named} m with {rem:.0} m left", fmt_say(s)));
            }
            if let Some(node) = s.say.node.filter(|_| context) {
                let from = ticks.iter().position(|t| t.snap.time_ms >= s.time_ms).unwrap_or(ticks.len());
                match pass(&ticks, from, node) {
                    None => r.lines.push(format!("    car never reached {:.1},{:.1}", node[0], node[1])),
                    Some(p) => {
                        r.lines.push(format!(
                            "    car passed {:.1},{:.1} {} ms after the cue, turning {:+.0}",
                            node[0],
                            node[1],
                            p.time_ms - s.time_ms,
                            p.turn_deg
                        ));
                        if s.say.event == Event::SharpCurve && p.turn_deg.abs() < CURVE_TURN_DEG {
                            r.fail(format!("{}: car turned only {:+.0}", fmt_say(s), p.turn_deg));
                        }
                    }
                }
                continue;
            }
            let Some(node) = s.say.node.filter(|_| is_maneuver(&s.say)) else { continue };
            let Some(route) = route_at(&ticks, s.time_ms) else { continue };
            let (_, before_m, mut after_m) = turn_group(route, node);
            if s.say.event == Event::UTurn {
                after_m += UTURN_EXTRA_M;
            }
            let from = ticks.iter().position(|t| t.snap.time_ms >= s.time_ms).unwrap_or(ticks.len());
            let Some(p) = pass_span(&ticks, from, node, before_m, after_m) else {
                r.turns_skipped += 1;
                r.lines.push(format!("    car never reached {:.1},{:.1}", node[0], node[1]));
                continue;
            };
            if !followed(&ticks, &p, route, node) {
                r.turns_skipped += 1;
                r.lines.push(format!(
                    "    car left the route at {:.1},{:.1} (turned {:+.0})",
                    node[0], node[1], p.turn_deg
                ));
                continue;
            }
            r.lines.push(format!(
                "    car turned {:+.0} at {:.1},{:.1}, {} ms after the cue",
                p.turn_deg,
                node[0],
                node[1],
                p.time_ms - s.time_ms
            ));
            r.leads.push((run, node, s.say.event, p.time_ms - s.time_ms));
            // None when the side the car took cannot be told.
            let ok = match (s.say.event, side(&s.say), recorded_roads(route, node)) {
                (Event::UTurn, ..) => Some(p.turn_deg.abs() >= UTURN_MATCH_DEG),
                // The way the car turned, or the way it ended up facing after a loop ramp.
                (Event::TurnLeft | Event::TurnRight, Some(sign), _) => {
                    Some([p.turn_deg, wrap(p.turn_deg)].iter().any(|d| d * sign >= CLEAR_TURN_DEG))
                }
                // A keep or exit where the crossing's roads were logged: the car left it on the cued side of them.
                (event, Some(sign), Some(roads)) => side_taken(roads, event, &p).map(|side| side == sign),
                (_, Some(sign), None) => {
                    Some(p.turn_deg.abs() < 15.0 || [p.turn_deg, wrap(p.turn_deg)].iter().any(|d| d * sign > 0.0))
                }
                _ => Some(true),
            };
            match ok {
                Some(true) => r.turns_checked += 1,
                Some(false) => {
                    r.turns_checked += 1;
                    r.fail(format!("{}: car turned {:+.0}", fmt_say(s), p.turn_deg));
                }
                None => {
                    r.turns_skipped += 1;
                    r.lines.push("    side unchecked: the logged roads give the car's way out no side".to_owned());
                }
            }
            // A cue that names the maneuver after its own ("이어서") has said its own once that part starts.
            let words_ms = match s.say.then {
                Some(_) => {
                    let own = s.say.utterance.ids().iter().take_while(|&&id| id != navpack::phrase::AND_THEN);
                    own.map(|id| voice.get(id).copied().unwrap_or(0)).sum()
                }
                None => s.say.duration_ms,
            };
            if s.say.at_m.is_none() && s.time_ms + words_ms > p.time_ms + 500 {
                r.fail(format!(
                    "{}: clip ends {} ms after the car passed the junction",
                    fmt_say(s),
                    s.time_ms + words_ms - p.time_ms
                ));
            }
        }

        // Every sharp turn the car made at a route junction while following the route was announced, when the
        // route left room for one of the voice's cues after the junction before it.
        let mut seen: Vec<(V3, u32, f32)> = Vec::new();
        for t in &ticks {
            let RouteState::Ready(route) = &t.snap.route else { continue };
            let p = &route.points;
            let junction = |k: usize| route.roads.get(k).is_some_and(|r| r.junction);
            for k in 1..p.len().saturating_sub(1) {
                if !junction(k)
                    || seen.iter().any(|(n, _, _)| dist2d(*n, p[k]) < 1.0)
                    || dist2d(t.snap.pos, p[k]) < MUST_ANNOUNCE_SEEN_M
                {
                    continue;
                }
                let prev = (1..k).rev().find(|&j| junction(j)).unwrap_or(0);
                let room: f32 = p[prev..=k].windows(2).map(|w| dist2d(w[0], w[1])).sum();
                seen.push((p[k], t.snap.time_ms, room));
            }
        }
        for (node, seen_at, room) in seen {
            let from = ticks.iter().position(|t| t.snap.time_ms >= seen_at).unwrap_or(0);
            let Some(first) = pass(&ticks, from, node) else { continue };
            let Some(route) = route_at(&ticks, ticks[first.index].snap.time_ms) else { continue };
            // A crossing of several junction nodes is one maneuver: the way the car came out of it, from the first.
            let (group, _, after_m) = turn_group(route, node);
            if dist2d(group[0], node) > 1.0 {
                continue;
            }
            let (p, turn) = match group.len() {
                1 => {
                    let turn = first.turn_deg;
                    (first, turn)
                }
                _ => match pass_span(&ticks, from, node, 0.0, after_m) {
                    Some(p) => {
                        let turn = p.net_deg;
                        (p, turn)
                    }
                    None => continue,
                },
            };
            if turn.abs() < MUST_ANNOUNCE_DEG || !followed(&ticks, &p, route, node) {
                continue;
            }
            let want = if turn > 0.0 { Event::TurnLeft } else { Event::TurnRight };
            let (last_m, last_stage) = *CITY_STAGES.last().unwrap();
            let needed = match (can(want, When::Now), can(want, When::Stage(last_stage, last_m as f32))) {
                (true, _) => AT_TURN_ROOM_M,
                (false, true) => last_m as f32,
                (false, false) => f32::INFINITY,
            };
            if room < needed {
                continue;
            }
            let announced = run_said.iter().any(|s| {
                s.time_ms <= p.time_ms
                    && s.say.node.is_some_and(|n| group.iter().any(|g| dist2d(n, *g) < 3.0))
                    && (side(&s.say).is_some_and(|d| [turn, wrap(turn)].iter().any(|t| d * t > 0.0))
                        || (s.say.event == Event::UTurn && turn.abs() >= UTURN_MATCH_DEG))
            });
            if !announced {
                r.fail(format!("run {run}: car turned {turn:+.0} at {:.1},{:.1} without a cue", node[0], node[1]));
            }
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A road leaving 40 degrees right of a car going north.
    const FORK: &str = " jn=[1:0,1>0,1|0.643,0.766]";

    fn failures(jn: &str, event: Event) -> Vec<String> {
        report(jn, event).failures
    }

    /// The report on `event` cued 50 m before a junction at 0,100 that a car drives straight north through, with
    /// the logged roads `jn` there.
    fn report(jn: &str, event: Event) -> Report {
        let mut log = format!(
            "ROUTE slot=0 state=3 n=3 dest=0.0,300.0,0.0 off=0.0 pts=[0.0,0.0,0.0;0.0,100.0,0.0;0.0,300.0,0.0] \
             flags=[02 03 02]{jn}\n"
        );
        for i in 0..=150 {
            log += &format!("T gt={} pos=0.0,{}.0,0.0 hdg=0.0 spd=10.0\n", i * 200, i * 2);
        }
        let session = Session::parse(&log);
        let say = Say {
            event,
            at_m: None,
            duration_ms: 500,
            remaining_m: Some(50.0),
            node: Some([0.0, 100.0, 0.0]),
            utterance: Utterance::from_ids(&[]),
            then: None,
        };
        let voice = Phrasebook::new();
        evaluate(&session, &|_| &voice, &[Said { time_ms: 5_000, run: 0, say }])
    }

    #[test]
    fn rain_logged_beside_fog_replays_as_a_slippery_road_warning() {
        let log: String = (0..100)
            .map(|i| format!("T gt={} pos=0.0,{i}.0,0.0 hdg=0.0 spd=10.0 fog=0 rain={}\n", i * 100, u8::from(i >= 50)))
            .collect();
        let voice = Phrasebook::from([(navpack::phrase::SLIPPERY_ROAD, 1_000)]);
        let (said, _) = Session::parse(&log).replay(&voice);
        let said: Vec<(u32, Event, Vec<u16>)> =
            said.iter().map(|s| (s.time_ms, s.say.event, s.say.utterance.ids().to_vec())).collect();
        assert_eq!(said, [(5_000, Event::Rain, vec![navpack::phrase::SLIPPERY_ROAD])]);
    }

    #[test]
    fn a_keep_cue_is_checked_against_the_logged_roads_of_its_junction() {
        assert_eq!(failures(FORK, Event::KeepLeft), Vec::<String>::new());
        assert_eq!(failures(FORK, Event::KeepRight).len(), 1);
        // Without logged roads, driving straight on fits a keep either way.
        assert_eq!(failures("", Event::KeepRight), Vec::<String>::new());
    }

    #[test]
    fn a_late_maneuver_may_cut_the_momentary_wrong_way_warning() {
        let say = |event: Event, node: Option<V3>, duration_ms: u32| Said {
            time_ms: if node.is_none() { 5_000 } else { 5_500 },
            run: 0,
            say: Say {
                event,
                at_m: None,
                duration_ms,
                remaining_m: node.map(|_| 10.0),
                node,
                utterance: Utterance::from_ids(&[]),
                then: None,
            },
        };
        let said = [say(Event::UTurn, None, 2_000), say(Event::KeepRight, Some([0.0, 100.0, 0.0]), 500)];
        let voice = Phrasebook::new();
        assert!(evaluate(&Session::default(), &|_| &voice, &said).failures.is_empty());
    }

    #[test]
    fn a_keep_cue_where_the_logged_roads_give_no_side_is_unchecked_not_passed() {
        // Roads leave 40 degrees left and right, so the car went down the middle.
        let r = report(" jn=[1:0,1>0,1|0.643,0.766,-0.643,0.766]", Event::KeepLeft);
        assert_eq!((r.failures.len(), r.turns_checked, r.turns_skipped), (0, 0, 1));
    }
}
