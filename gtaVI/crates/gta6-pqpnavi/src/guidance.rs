//! Test runs only: whether a course's guidance was right, judged in the course as its arrival and route are. From
//! the seat to the verdict the judge gathers GPS slot 0 as the guide gets it, with the maneuver the guide makes of
//! each of the game's own turn-table entries; the ticks slot 0 or its turn table could not be read; the car's
//! track; every cue PqpNavi said, with the car's speed then and whether it could be heard; and readings of the
//! game's GPS voice setting. The guidance passes when
//! - the car drove through at least one entry, and every entry it drove through (its place, while the game listed
//!   it) got an audible final cue (not a distance stage) of the guide's maneuver there, said on the approach to that
//!   drive through and at least `LEAD_S` ahead at the car's speed then; a cue counts for one entry only;
//! - every maneuver cue with a place was for a place the car then drove through; there, a cue naming a side named
//!   the side of a game entry the car drove through, or where the game listed none, not the side opposite to a turn
//!   of `TURN_DEG` or more the car made; a turn cue was for a game entry or a turn the car made;
//! - the car's turn could be measured at every place a cue was judged by it;
//! - slot 0 and its turn table were read whole on every tick of the drive;
//! - every reading found the game's GPS voice muted, and there was at least one.
//!
//! A cue without a place (a U-turn said while the car drives against the route) has no lead; it counts only for a
//! U-turn entry the game listed when it was said.

use crate::course::ARRIVE_M;
use crate::gps::{self, Slot};
use crate::map::RouteMap;
use navpack::Event;
use pqpnavi_core::guide::{GivenTurn, RoadPoint, RouteState, Say, Side, TurnKind, V3, dist2d, maneuvers};
use std::sync::Mutex;

/// The car drove through a place when its track came this close: a junction's point is its centre, and a car
/// turning there from the outer lane of a three-lane road passes about three lanes from it.
const DRIVEN_M: f32 = 10.0;
/// Entries and cues within this of each other are about the same junction: the game lists a junction at the same
/// point before the car reaches it and at it, within 1 m (evidence 7.7, flag 1).
const SAME_PLACE_M: f32 = 10.0;
/// An entry stays on the route until this long after the car drove through its place: the game drops a junction's
/// entry 1 to 2 s after the car reaches it (c2b-hurricane-r1).
const LISTED_AFTER_MS: u32 = 5_000;
/// The car took an entry's maneuver when, after its place, it came near the route's point this far along the route
/// beyond the place: a car that drives straight on past a turn, or on without turning back, keeps well clear of that
/// point. Where the route ends sooner, its last point is the destination, which the course stops `ARRIVE_M` short of.
const EXIT_M: f32 = 30.0;
/// The final cue comes at least this long before the place, at the car's speed when it is said.
pub const LEAD_S: f32 = 4.0;
/// The car turned at a place when its heading changed this much over `TURN_REACH_M` of track either side. The
/// game's keeps bend the route 13° at most, and every game turn the car turned more than 30° at was on the
/// entry's side (evidence 7.7).
const TURN_DEG: f32 = 30.0;
const TURN_REACH_M: f32 = 30.0;

/// One occurrence of a game turn-table entry: from its first listing until the game has had `LISTED_AFTER_MS` to
/// drop it after the car drove through its place.
#[derive(Clone, Debug)]
struct Entry {
    /// The game's maneuver: its junction's point, kind and side.
    at: V3,
    kind: TurnKind,
    side: Side,
    /// The maneuver the guide makes of it and the place of that, from each listing that changed them on: the guide
    /// names a highway exit so only while the route ahead still holds the highway before it.
    said_as: Vec<(u32, Event, V3)>,
    /// The route's point `EXIT_M` along it beyond the place, or its last, and how near the car must come to it; as
    /// last listed.
    exit: V3,
    exit_m: f32,
    first_gt: u32,
    last_gt: u32,
    passage: Option<Passage>,
}

impl Entry {
    /// The maneuver and place the guide made of the entry at `gt`.
    fn said_at(&self, gt: u32) -> (Event, V3) {
        let (_, event, node) = self.said_as[self.said_as.partition_point(|s| s.0 <= gt).max(1) - 1];
        (event, node)
    }

    fn node(&self) -> V3 {
        self.said_as[self.said_as.len() - 1].2
    }
}

/// A drive through a place: the run of track samples (by index) within `DRIVEN_M` of it, and the nearest of them;
/// `done` once the car is out of reach again.
#[derive(Clone, Copy, Debug)]
struct Passage {
    first: usize,
    nearest: usize,
    last: usize,
    done: bool,
}

impl Passage {
    fn overlaps(&self, other: &Passage) -> bool {
        self.first <= other.last && other.first <= self.last
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    gt: u32,
    pos: V3,
}

#[derive(Clone, Copy, Debug)]
struct Cue {
    gt: u32,
    event: Event,
    staged: bool,
    remaining_m: Option<f32>,
    node: Option<V3>,
    speed: f32,
    /// A speaker was open, the voice loaded, and the gain above 0 with the game window focused.
    audible: bool,
}

impl Cue {
    /// Seconds to the place at the car's speed when the cue was said.
    fn lead_s(&self) -> Option<f32> {
        self.remaining_m.map(|r| r / self.speed)
    }
}

#[derive(Debug, Default)]
pub struct Judge {
    entries: Vec<Entry>,
    track: Vec<Sample>,
    cues: Vec<Cue>,
    /// Ticks slot 0 or its turn table could not be read whole.
    gaps: Vec<u32>,
    muted: u32,
    unmuted: u32,
    unread: u32,
}

/// A game entry the car drove through, and the audible final cues said on its approach.
#[derive(Debug)]
pub struct Driven {
    pub node: V3,
    /// The guide's maneuver for the entry.
    pub event: Event,
    pub at_gt: u32,
    /// The car then came near the route's point `EXIT_M` beyond the place.
    pub taken: bool,
    /// Each final cue's event and lead in seconds.
    pub finals: Vec<(Event, Option<f32>)>,
}

impl Driven {
    pub fn ok(&self) -> bool {
        self.finals.iter().any(|(_, lead)| lead.is_some_and(|s| s >= LEAD_S))
    }
}

#[derive(Debug, PartialEq)]
pub enum Miscue {
    /// A maneuver cue for a place the car did not drive through after it.
    NotDriven { gt: u32, event: Event, node: V3 },
    /// A cue naming the side opposite to every game entry the car drove through at its place.
    AgainstEntry { gt: u32, event: Event, node: V3, side: Side },
    /// Where the game listed no entry, a cue naming the side opposite to the car's turn there.
    AgainstTurn { gt: u32, event: Event, node: V3, deg: f32 },
    /// Where the game listed no entry, a turn cue where the car turned less than `TURN_DEG`.
    NoTurn { gt: u32, event: Event, node: V3, deg: f32 },
}

/// A cue to be judged by the car's turn at its place, where the track does not reach `TURN_REACH_M` either side.
#[derive(Debug, PartialEq)]
pub struct Unmeasured {
    pub gt: u32,
    pub event: Event,
    pub node: V3,
}

#[derive(Debug)]
pub struct Verdict {
    pub driven: Vec<Driven>,
    pub wrong: Vec<Miscue>,
    pub unmeasured: Vec<Unmeasured>,
    /// Ticks of the drive slot 0 or its turn table could not be read whole.
    pub gaps: Vec<u32>,
    pub muted: u32,
    pub unmuted: u32,
    pub unread: u32,
}

impl Verdict {
    fn muted_always(&self) -> bool {
        self.unmuted == 0 && self.unread == 0 && self.muted > 0
    }

    /// Everything the guidance is judged on was there to judge.
    fn judged(&self) -> bool {
        !self.driven.is_empty() && self.unmeasured.is_empty() && self.gaps.is_empty()
    }

    pub fn pass(&self) -> bool {
        self.judged() && self.driven.iter().all(Driven::ok) && self.wrong.is_empty() && self.muted_always()
    }

    /// PASS; FAIL on any miss found; else UNJUDGED.
    pub fn status(&self) -> &'static str {
        if self.pass() {
            "PASS"
        } else if self.driven.iter().any(|d| !d.ok()) || !self.wrong.is_empty() || !self.muted_always() {
            "FAIL"
        } else {
            "UNJUDGED"
        }
    }

    /// One line per driven entry, wrong cue and unmeasured cue, for what left the guidance unjudged, and for the
    /// GPS voice.
    pub fn lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .driven
            .iter()
            .map(|d| {
                let finals: Vec<String> = d
                    .finals
                    .iter()
                    .map(|(e, lead)| format!("{} {}", e.name(), lead.map_or("?".to_owned(), |s| format!("{s:.1} s"))))
                    .collect();
                format!(
                    "{} {} at {} driven at gt {} ({}): final cues [{}]{}",
                    if d.ok() { "ok" } else { "FAIL" },
                    d.event.name(),
                    v2(d.node),
                    d.at_gt,
                    if d.taken { "taken" } else { "not taken" },
                    finals.join(", "),
                    if d.ok() { String::new() } else { format!("; none {LEAD_S} s or more ahead") }
                )
            })
            .collect();
        out.extend(self.wrong.iter().map(|w| match w {
            Miscue::NotDriven { gt, event, node } => {
                format!("FAIL {} at gt {gt} for {}: the car did not drive through it after", event.name(), v2(*node))
            }
            Miscue::AgainstEntry { gt, event, node, side } => {
                format!("FAIL {} at gt {gt} for {}: the game's entry there is {side:?}", event.name(), v2(*node))
            }
            Miscue::AgainstTurn { gt, event, node, deg } => format!(
                "FAIL {} at gt {gt} for {}: no game entry there, and the car turned {deg:+.0}°",
                event.name(),
                v2(*node)
            ),
            Miscue::NoTurn { gt, event, node, deg } => format!(
                "FAIL {} at gt {gt} for {}: no game entry there, and the car turned only {deg:+.0}°",
                event.name(),
                v2(*node)
            ),
        }));
        out.extend(self.unmeasured.iter().map(|u| {
            format!(
                "UNJUDGED {} at gt {} for {}: the car's track does not reach {TURN_REACH_M} m either side of it",
                u.event.name(),
                u.gt,
                v2(u.node)
            )
        }));
        if self.driven.is_empty() {
            out.push("UNJUDGED the car drove through no game maneuver".to_owned());
        }
        if let (Some(first), Some(last)) = (self.gaps.first(), self.gaps.last()) {
            out.push(format!(
                "UNJUDGED slot 0 or its turn table could not be read whole on {} ticks of the drive, gt {first} to {last}",
                self.gaps.len()
            ));
        }
        out.push(format!(
            "{} the game's GPS voice muted in {} of {} readings ({} unreadable)",
            if self.muted_always() { "ok" } else { "FAIL" },
            self.muted,
            self.muted + self.unmuted + self.unread,
            self.unread
        ));
        out
    }
}

fn v2(p: V3) -> String {
    format!("{:.1},{:.1}", p[0], p[1])
}

fn maneuver(e: Event) -> bool {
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
            | LaneLeft
            | LaneRight
    )
}

fn turn(e: Event) -> bool {
    matches!(e, Event::TurnLeft | Event::TurnRight | Event::UTurn | Event::UnprotectedLeft)
}

fn side_of(e: Event) -> Option<Side> {
    use Event::*;
    match e {
        TurnLeft | KeepLeft | ExitLeft | LaneLeft | HighwayChangeLeft | CitywayExitLeft | StraightLeft
        | UnprotectedLeft => Some(Side::Left),
        TurnRight | KeepRight | ExitRight | LaneRight | HighwayChangeRight | CitywayExitRight | StraightRight => {
            Some(Side::Right)
        }
        _ => None,
    }
}

/// The cue of a game turn the guide says as it is (the core's `GivenTurn::event`, which is private).
fn given_event(t: &GivenTurn) -> Event {
    use Event::*;
    let left = t.side == Side::Left;
    match t.kind {
        TurnKind::Turn if left => TurnLeft,
        TurnKind::Turn => TurnRight,
        TurnKind::Keep if left => KeepLeft,
        TurnKind::Keep => KeepRight,
        TurnKind::Exit if left => ExitLeft,
        TurnKind::Exit => ExitRight,
        TurnKind::UTurn => UTurn,
    }
}

/// The point `m` metres along the path `p` from its first point; None when the path is shorter.
fn along(p: &[V3], m: f32) -> Option<V3> {
    let mut left = m;
    for w in p.windows(2) {
        let d = dist2d(w[0], w[1]);
        if d > 0.0 && d >= left {
            let f = left / d;
            return Some([0, 1, 2].map(|i| w[0][i] + (w[1][i] - w[0][i]) * f));
        }
        left -= d;
    }
    None
}

/// Heading from `a` to `b` in degrees, counter-clockwise from +x, so a positive change turns left.
fn bearing(a: V3, b: V3) -> f32 {
    (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees()
}

fn wrap(d: f32) -> f32 {
    (d + 540.0).rem_euclid(360.0) - 180.0
}

impl Judge {
    /// Takes in GPS slot 0 (in driving order, with `roads` along its points and `map` of them) as the guide gets it
    /// with the car at `pos`, at `gt`.
    pub fn route(&mut self, gt: u32, slot: &Slot, roads: &[RoadPoint], map: &RouteMap, pos: V3) {
        let RouteState::Ready(route) = gps::route_state(Some(slot), roads, map, pos) else { return };
        let Some(turns) = &route.turns else { return };
        let p = &route.points;
        let mans = maneuvers(&route, |_| true);
        for t in turns.iter().filter(|t| t.index < p.len()) {
            // The guide names the place of a game turn up to two points past a highway exit's junction by the
            // exit there, and a turn at a highway's start by joining it.
            let carried = mans.iter().find(|m| m.index == t.index).or_else(|| {
                mans.iter().find(|m| {
                    matches!(m.event, Event::ExitLeft | Event::ExitRight) && m.index < t.index && t.index <= m.index + 2
                })
            });
            let (event, index) = carried.map_or((given_event(t), t.index), |m| (m.event, m.index));
            let (at, node) = (p[t.index], p[index]);
            let (exit, exit_m) = along(&p[index..], EXIT_M).map_or((p[p.len() - 1], ARRIVE_M), |x| (x, DRIVEN_M));
            let track = &self.track;
            let this = |e: &&mut Entry| {
                e.kind == t.kind
                    && e.side == t.side
                    && dist2d(e.at, at) <= SAME_PLACE_M
                    && e.passage.is_none_or(|v| !v.done || gt <= track[v.last].gt.saturating_add(LISTED_AFTER_MS))
            };
            match self.entries.iter_mut().find(this) {
                Some(e) => {
                    if e.said_at(gt) != (event, node) {
                        e.said_as.push((gt, event, node));
                    }
                    (e.at, e.exit, e.exit_m, e.last_gt) = (at, exit, exit_m, gt);
                }
                None => self.entries.push(Entry {
                    at,
                    kind: t.kind,
                    side: t.side,
                    said_as: vec![(gt, event, node)],
                    exit,
                    exit_m,
                    first_gt: gt,
                    last_gt: gt,
                    passage: None,
                }),
            }
        }
    }

    /// A tick at `gt` whose slot 0 or turn table could not be read whole.
    pub fn gap(&mut self, gt: u32) {
        self.gaps.push(gt);
    }

    /// The car at `pos` at `gt`, while the player is in it.
    pub fn sample(&mut self, gt: u32, pos: V3) {
        let k = self.track.len();
        self.track.push(Sample { gt, pos });
        let track = &self.track;
        for e in &mut self.entries {
            let (node, listed_until) = (e.node(), e.last_gt.saturating_add(LISTED_AFTER_MS));
            let near = dist2d(pos, node) <= DRIVEN_M;
            match &mut e.passage {
                None if near && gt <= listed_until => {
                    e.passage = Some(Passage { first: k, nearest: k, last: k, done: false });
                }
                Some(v) if !v.done && near => {
                    v.last = k;
                    if dist2d(pos, node) < dist2d(track[v.nearest].pos, node) {
                        v.nearest = k;
                    }
                }
                Some(v) => v.done = true,
                None => {}
            }
        }
    }

    /// A cue said at `gt` with the car at `speed` m/s; `audible` when it could be heard. The maneuver it names after
    /// its own ("이어서") counts as a cue of that maneuver said with it.
    pub fn said(&mut self, gt: u32, say: &Say, speed: f32, audible: bool) {
        let cue = Cue {
            gt,
            event: say.event,
            staged: say.at_m.is_some(),
            remaining_m: say.remaining_m,
            node: say.node,
            speed,
            audible,
        };
        self.cues.push(cue);
        if let Some(then) = say.then {
            self.cues.push(Cue {
                event: then.event,
                remaining_m: Some(then.remaining_m),
                node: Some(then.node),
                ..cue
            });
        }
    }

    /// A reading of whether the game's GPS voice is muted; None when it could not be read.
    pub fn mute(&mut self, muted: Option<bool>) {
        match muted {
            Some(true) => self.muted += 1,
            Some(false) => self.unmuted += 1,
            None => self.unread += 1,
        }
    }

    /// The first track sample at or after `gt`.
    fn from(&self, gt: u32) -> usize {
        self.track.partition_point(|s| s.gt < gt)
    }

    /// The car's first drive through `node` from track sample `from` on.
    fn visit(&self, node: V3, from: usize) -> Option<Passage> {
        let near = |k: &usize| dist2d(self.track[*k].pos, node) <= DRIVEN_M;
        let first = (from..self.track.len()).find(near)?;
        let last = (first..self.track.len()).take_while(near).last()?;
        let nearest = (first..=last)
            .min_by(|&a, &b| dist2d(self.track[a].pos, node).total_cmp(&dist2d(self.track[b].pos, node)))?;
        Some(Passage { first, nearest, last, done: true })
    }

    /// The car's heading change at track sample `k` over `TURN_REACH_M` either side, positive left; None at a
    /// track end.
    fn turned(&self, along: &[f32], k: usize) -> Option<f32> {
        let back = (0..k).rev().find(|&b| along[k] - along[b] >= TURN_REACH_M)?;
        let ahead = (k + 1..self.track.len()).find(|&f| along[f] - along[k] >= TURN_REACH_M)?;
        let p = |i: usize| self.track[i].pos;
        Some(wrap(bearing(p(k), p(ahead)) - bearing(p(back), p(k))))
    }

    pub fn verdict(&self) -> Verdict {
        let mut along = vec![0.0f32; self.track.len()];
        for k in 1..self.track.len() {
            along[k] = along[k - 1] + dist2d(self.track[k - 1].pos, self.track[k].pos);
        }
        // The car drove through a place after the game listed it only if it came nearest the place after that: an
        // entry of a route computed anew with the car at or just past its place was not driven to (c4b-uturn-g2).
        let mut passed: Vec<(&Entry, Passage)> = self
            .entries
            .iter()
            .filter_map(|e| Some((e, e.passage?)))
            .filter(|(e, v)| self.track[v.nearest].gt > e.first_gt)
            .collect();
        passed.sort_by_key(|(_, v)| v.nearest);
        let mut used = vec![false; self.cues.len()];
        let mut driven = Vec::new();
        for (e, v) in &passed {
            let at_gt = self.track[v.nearest].gt;
            let mut finals = Vec::new();
            for (c, used) in self.cues.iter().zip(used.iter_mut()) {
                let (event, node) = e.said_at(c.gt);
                if *used || c.staged || !c.audible || c.gt > at_gt || c.event != event {
                    continue;
                }
                let approach = match c.node {
                    // Said before the car drove through the place again: its first drive through after the cue is
                    // this one.
                    Some(n) => {
                        dist2d(n, node) <= SAME_PLACE_M && self.visit(n, self.from(c.gt)).is_some_and(|w| w.overlaps(v))
                    }
                    None => {
                        event == Event::UTurn
                            && (e.first_gt..=e.last_gt.saturating_add(LISTED_AFTER_MS)).contains(&c.gt)
                    }
                };
                if approach {
                    *used = true;
                    finals.push((c.event, c.lead_s()));
                }
            }
            let taken = self.track[v.nearest..].iter().any(|s| dist2d(s.pos, e.exit) <= e.exit_m);
            let (event, node) = e.said_at(self.track[v.first].gt);
            driven.push(Driven { node, event, at_gt, taken, finals });
        }
        let mut wrong = Vec::new();
        let mut unmeasured = Vec::new();
        for c in self.cues.iter().filter(|c| maneuver(c.event)) {
            let Some(node) = c.node else { continue };
            let (gt, event) = (c.gt, c.event);
            let Some(w) = self.visit(node, self.from(gt)) else {
                wrong.push(Miscue::NotDriven { gt, event, node });
                continue;
            };
            let sides: Vec<Side> = passed
                .iter()
                .filter(|(e, v)| dist2d(e.said_at(gt).1, node) <= SAME_PLACE_M && v.overlaps(&w))
                .map(|(e, _)| e.side)
                .collect();
            let side = side_of(event);
            if let Some(&listed) = sides.first() {
                if let Some(s) = side
                    && !sides.contains(&s)
                {
                    wrong.push(Miscue::AgainstEntry { gt, event, node, side: listed });
                }
                continue;
            }
            if side.is_none() && !turn(event) {
                continue;
            }
            let Some(deg) = self.turned(&along, w.nearest) else {
                unmeasured.push(Unmeasured { gt, event, node });
                continue;
            };
            if let Some(s) = side
                && deg.abs() >= TURN_DEG
                && (deg > 0.0) != (s == Side::Left)
            {
                wrong.push(Miscue::AgainstTurn { gt, event, node, deg });
            }
            if turn(event) && deg.abs() < TURN_DEG {
                wrong.push(Miscue::NoTurn { gt, event, node, deg });
            }
        }
        let gaps = match (self.track.first(), self.track.last()) {
            (Some(a), Some(b)) => self.gaps.iter().copied().filter(|g| (a.gt..=b.gt).contains(g)).collect(),
            _ => Vec::new(),
        };
        Verdict { driven, wrong, unmeasured, gaps, muted: self.muted, unmuted: self.unmuted, unread: self.unread }
    }
}

static JUDGE: Mutex<Option<Judge>> = Mutex::new(None);

fn with(f: impl FnOnce(&mut Judge)) {
    if let Some(j) = JUDGE.lock().unwrap().as_mut() {
        f(j);
    }
}

/// Starts gathering for a course's guidance verdict.
pub fn begin() {
    *JUDGE.lock().unwrap() = Some(Judge::default());
}

/// Stops gathering; what was gathered since `begin` (nothing without it).
pub fn end() -> Judge {
    JUDGE.lock().unwrap().take().unwrap_or_default()
}

pub fn route(gt: u32, slot: &Slot, roads: &[RoadPoint], map: &RouteMap, pos: V3) {
    with(|j| j.route(gt, slot, roads, map, pos));
}

pub fn gap(gt: u32) {
    with(|j| j.gap(gt));
}

pub fn sample(gt: u32, pos: V3) {
    with(|j| j.sample(gt, pos));
}

pub fn said(gt: u32, say: &Say, speed: f32, audible: bool) {
    with(|j| j.said(gt, say, speed, audible));
}

pub fn mute(muted: Option<bool>) {
    with(|j| j.mute(muted));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gps::GameTurn;
    use crate::replay::parse_route;
    use pqpnavi_core::guide::Then;

    fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
        line.split_whitespace().find_map(|w| w.strip_prefix(key)?.strip_prefix('='))
    }

    fn v3(s: &str) -> V3 {
        let v: Vec<f32> = s.split(',').map(|v| v.parse().unwrap()).collect();
        [v[0], v[1], v[2]]
    }

    /// The judge fed from a course log the way the course feeds it: from the seat to the verdict, at each `T` tick
    /// slot 0 with its roads and the GPS voice setting as last logged (`ROUTE`, `PROBE gps` and `GPSREAD` lines are
    /// written on a change; a `GPSREAD` line for slot 0 starts or ends a gap), the car's track, and the cues said.
    /// A `CUE` line without `audible` (logs before it) was audible while the game window was focused.
    fn from_log(text: &str) -> Judge {
        let mut j = Judge::default();
        let (mut on, mut slot0, mut muted, mut torn, mut focused) =
            (false, None::<(Slot, Vec<RoadPoint>, RouteMap)>, None, false, true);
        for line in text.lines() {
            let kind = line.split_whitespace().next();
            match kind {
                Some("COURSE") if line.contains(" seat verified:") => on = true,
                Some("COURSE") if line.contains(" verdict: arrival") => break,
                Some("ROUTE") => {
                    let (i, s, roads, map) = parse_route(line).unwrap();
                    if i == 0 {
                        slot0 = Some((s, roads, map));
                    }
                }
                Some("PROBE") if line.starts_with("PROBE gps ") => {
                    muted = line.find("mute=(").map(|at| &line[at + 6..]).and_then(|m| match &m[..m.find("))")? + 1] {
                        "Some(1), Some(3)" => Some(true),
                        m if m.contains("None") => None,
                        _ => Some(false),
                    });
                }
                Some("FOCUS") => focused = field(line, "focused") == Some("true"),
                Some("GPSREAD") if field(line, "slot") == Some("0") => {
                    torn = !line.ends_with(" read whole");
                    if torn && on {
                        j.gap(field(line, "gt").unwrap().parse().unwrap());
                    }
                }
                _ if !on => {}
                Some("T") => {
                    let gt = field(line, "gt").unwrap().parse().unwrap();
                    let pos = v3(field(line, "pos").unwrap());
                    if torn {
                        j.gap(gt);
                    }
                    if let Some((s, roads, map)) = &slot0 {
                        j.route(gt, s, roads, map, pos);
                    }
                    j.mute(muted);
                    if field(line, "car") != Some("0") {
                        j.sample(gt, pos);
                    }
                }
                Some("CUE") => {
                    // Logs before "이어서" joined the cue it follows wrote it as a cue of its own.
                    let event = field(line, "event").unwrap();
                    let cue = Cue {
                        gt: field(line, "gt").unwrap().parse().unwrap(),
                        event: Event::from_name(event.strip_prefix("and_then_").unwrap_or(event)).unwrap(),
                        staged: field(line, "at").is_some(),
                        remaining_m: field(line, "rem").map(|r| r.parse().unwrap()),
                        node: field(line, "node").map(v3),
                        speed: field(line, "spd").unwrap().parse().unwrap(),
                        audible: field(line, "audible").map_or(focused, |a| a == "1"),
                    };
                    j.cues.push(cue);
                    if let Some(then) = field(line, "then") {
                        j.cues.push(Cue {
                            event: Event::from_name(then).unwrap(),
                            remaining_m: field(line, "then_rem").map(|r| r.parse().unwrap()),
                            node: field(line, "then_node").map(v3),
                            ..cue
                        });
                    }
                }
                _ => {}
            }
        }
        j
    }

    const SUITE: &str = r"E:\nabi\gta6-disasm\runs\suite";

    fn suite(name: &str) -> Verdict {
        from_log(&std::fs::read_to_string(format!(r"{SUITE}\{name}.log")).unwrap()).verdict()
    }

    #[test]
    #[ignore = "reads the private suite logs in E:\\nabi\\gta6-disasm\\runs\\suite"]
    fn suite_runs_whose_final_cues_all_came_in_time_pass() {
        // Their CUE lines put every final cue 4.5 s or more ahead (rem / spd), and every maneuver cue at a game
        // entry the car drove through: c2b-hurricane-r1 drove four of them.
        for name in [
            "c2b-hurricane-r1",
            "c2b-sharp-right-p1",
            "c3-right-turns-p2",
            "c1-highway-a-p1",
            "c2b-sharp-right-f1",
            "c3-right-turns-f1",
            "c5-highway-b-f1",
            "c2b-amrain-f1",
            "c2b-sharp-right-g1",
            "c3-right-turns-g1",
            "c5-highway-b-g1",
            "c2b-amrain-g1",
            "c1-highway-a-g2",
        ] {
            let v = suite(name);
            assert!(v.pass(), "{name}: {:#?}", v.lines());
        }
        assert_eq!(suite("c2b-hurricane-r1").driven.len(), 4);
    }

    #[test]
    #[ignore = "reads the private suite logs in E:\\nabi\\gta6-disasm\\runs\\suite"]
    fn c4b_uturn_p1_fails_on_a_late_final_cue_and_a_cue_for_a_turn_not_driven() {
        let v = suite("c4b-uturn-p1");
        // The right turn at (-1328.6, 859.4) had one final cue, 46.7 m ahead at 12.3 m/s: 3.8 s.
        let late = v.driven.iter().find(|d| dist2d(d.node, [-1328.6, 859.4, 0.0]) < 1.0).unwrap();
        assert!(!late.ok());
        // course-judge: the turn_right said at gt 82547 for (-1133.6, -361.4) was at no entry, and the car turned
        // nowhere near it.
        assert!(v.wrong.iter().any(|w| matches!(w, Miscue::NotDriven { gt: 82_547, .. })));
        assert!(!v.pass());
    }

    #[test]
    #[ignore = "reads the private suite logs in E:\\nabi\\gta6-disasm\\runs\\suite"]
    fn final_suite_runs_whose_cues_named_a_route_the_car_did_not_drive_fail() {
        // c1-highway-a-f1: the game computed a new route at gt 133,185 with the car in the lanes of a branch 9 m
        // right of the route, after exit_right (1100, 550 m) and lane_right for the exit at (-930.0, -212.3).
        let c1 = suite("c1-highway-a-f1");
        let at = |w: &Miscue| matches!(w, Miscue::NotDriven { node, .. } if dist2d(*node, [-930.0, -212.3, 0.0]) < 1.0);
        assert_eq!(c1.wrong.iter().filter(|w| at(w)).count(), 3, "{:#?}", c1.lines());
        // c4b-uturn-f1: keep_right (330 m) at gt 85,891 for (-1184.6, -103.7) on a route starting 14 m behind the car
        // as it drove away; the game computed a route ahead 2.4 s later.
        let c4b = suite("c4b-uturn-f1");
        assert!(c4b.wrong.iter().any(|w| matches!(w, Miscue::NotDriven { gt: 85_891, .. })), "{:#?}", c4b.lines());
        assert!(!c1.pass() && !c4b.pass());
        // c1-highway-a-g1 did the same at gt 146,291, after exit_right at 1100, 550 and 330 m.
        let c1 = suite("c1-highway-a-g1");
        assert_eq!(c1.wrong.iter().filter(|w| at(w)).count(), 3, "{:#?}", c1.lines());
    }

    #[test]
    #[ignore = "reads the private suite logs in E:\\nabi\\gta6-disasm\\runs\\suite"]
    fn c4b_uturn_g_runs_fail_only_on_a_cue_for_the_route_behind_the_car() {
        // g1: at gt 96,249 the game computed a route starting 7.7 m behind the car with a U-turn entry 1.7 m from it,
        // and at gt 96,453 the guide said turn_right (40.7 m) for the turn at (-1133.6, -361.4) behind the car.
        // g2: at gt 107,747 a route whose first point, a left-turn entry, lay 8.5 m behind the car; at gt 107,850
        // keep_right (330 m) for (-1184.6, -103.7) along it. Neither entry was driven to; every other entry was cued.
        for (name, gt) in [("c4b-uturn-g1", 96_453), ("c4b-uturn-g2", 107_850)] {
            let v = suite(name);
            assert!(v.driven.iter().all(Driven::ok), "{name}: {:#?}", v.lines());
            assert!(matches!(v.wrong[..], [Miscue::NotDriven { gt: g, .. }] if g == gt), "{name}: {:#?}", v.lines());
        }
    }

    /// North along x = 0 for 100 m, then right (east) for 100 m; the game lists the right turn at (0, 100).
    fn right_turn() -> Slot {
        let mut points: Vec<V3> = (0..=10).map(|i| [0.0, i as f32 * 10.0, 0.0]).collect();
        points.extend((1..=10).map(|i| [i as f32 * 10.0, 100.0, 0.0]));
        let turns = Some(vec![GameTurn { index: 9, flag: 2, maneuver: 4, side: 1 }]);
        Slot { state: 1, active: 1, dest: [100.0, 100.0, 0.0], points, turns, ..Slot::default() }
    }

    /// `right_turn`'s route with no game entries.
    fn no_entries() -> Slot {
        Slot { turns: Some(Vec::new()), ..right_turn() }
    }

    const JUNCTION: V3 = [0.0, 100.0, 0.0];

    /// The car drives `path` at 10 m/s from game time `gt` on, sampled every 100 ms, with slot 0 as `slot` (and
    /// `roads`) and the GPS voice muted.
    fn drive_on(j: &mut Judge, gt: &mut u32, slot: &Slot, roads: &[RoadPoint], path: &[V3]) {
        for w in path.windows(2) {
            let steps = (dist2d(w[0], w[1]) as u32).max(1);
            for s in 0..steps {
                let f = s as f32 / steps as f32;
                let pos = [w[0][0] + (w[1][0] - w[0][0]) * f, w[0][1] + (w[1][1] - w[0][1]) * f, 0.0];
                j.route(*gt, slot, roads, &RouteMap::default(), pos);
                j.mute(Some(true));
                j.sample(*gt, pos);
                *gt += 100;
            }
        }
    }

    fn driven(slot: &Slot, path: &[V3], cues: &[Cue]) -> Judge {
        let mut j = Judge::default();
        drive_on(&mut j, &mut 0, slot, &[], path);
        j.cues = cues.to_vec();
        j
    }

    fn drive(path: &[V3], cues: &[Cue]) -> Verdict {
        driven(&right_turn(), path, cues).verdict()
    }

    const TURNED: [V3; 3] = [[0.0, 0.0, 0.0], JUNCTION, [100.0, 100.0, 0.0]];
    const STRAIGHT_ON: [V3; 2] = [[0.0, 0.0, 0.0], [0.0, 200.0, 0.0]];

    /// An audible cue for the place at `node` said `remaining` m before it at 10 m/s, at the moment a car driving
    /// north along x = 0 from the origin is there.
    fn cue(event: Event, remaining: f32, node: V3) -> Cue {
        let gt = ((node[1] - remaining) * 100.0) as u32;
        Cue { gt, event, staged: false, remaining_m: Some(remaining), node: Some(node), speed: 10.0, audible: true }
    }

    #[test]
    fn a_driven_game_turn_needs_an_audible_final_cue_of_its_side_4_s_or_more_ahead() {
        assert!(drive(&TURNED, &[cue(Event::TurnRight, 80.0, JUNCTION)]).pass());
        // 35 m at 10 m/s is 3.5 s.
        let late = drive(&TURNED, &[cue(Event::TurnRight, 35.0, JUNCTION)]);
        assert!(!late.pass() && !late.driven[0].ok());
        // A distance stage is not the final cue, and a cue no one could hear is none.
        let staged = Cue { staged: true, ..cue(Event::TurnRight, 80.0, JUNCTION) };
        assert!(!drive(&TURNED, &[staged]).pass());
        let unheard = Cue { audible: false, ..cue(Event::TurnRight, 80.0, JUNCTION) };
        assert!(!drive(&TURNED, &[unheard]).driven[0].ok());
        // The cue of a maneuver 30 m before it that names the turn after it ("이어서") is the turn's final cue.
        let mut chained = driven(&right_turn(), &TURNED, &[]);
        let then = Some(Then { event: Event::TurnRight, node: JUNCTION, remaining_m: 80.0 });
        let node = Some([0.0, 50.0, 0.0]);
        let utterance = navpack::Utterance::default();
        let say = Say {
            event: Event::KeepLeft,
            at_m: None,
            duration_ms: 2_000,
            remaining_m: Some(30.0),
            node,
            utterance,
            then,
        };
        chained.said(2_000, &say, 10.0, true);
        assert!(chained.verdict().pass(), "{:?}", chained.verdict().lines());
        let wrong = drive(&TURNED, &[cue(Event::TurnLeft, 80.0, JUNCTION)]);
        assert!(!wrong.driven[0].ok());
        assert!(matches!(wrong.wrong[..], [Miscue::AgainstEntry { side: Side::Right, .. }]), "{:?}", wrong.wrong);
    }

    #[test]
    fn a_game_turn_the_car_drove_through_straight_on_still_needs_its_cue() {
        let on = drive(&STRAIGHT_ON, &[]);
        assert!(matches!(on.driven[..], [Driven { taken: false, .. }]), "{:?}", on.driven);
        assert_eq!(on.status(), "FAIL");
        assert!(drive(&STRAIGHT_ON, &[cue(Event::TurnRight, 80.0, JUNCTION)]).pass());
    }

    #[test]
    fn a_game_entry_first_listed_with_the_car_just_past_its_place_was_not_driven_through() {
        // The game lists the right turn only once the car is 8 m past the junction, driving on north.
        let mut j = Judge::default();
        let mut gt = 0;
        drive_on(&mut j, &mut gt, &no_entries(), &[], &[[0.0, 0.0, 0.0], [0.0, 108.0, 0.0]]);
        drive_on(&mut j, &mut gt, &right_turn(), &[], &[[0.0, 108.0, 0.0], [0.0, 200.0, 0.0]]);
        let v = j.verdict();
        assert!(v.driven.is_empty(), "{:?}", v.driven);
        assert_eq!(v.status(), "UNJUDGED");
    }

    #[test]
    fn a_maneuver_cue_needs_a_place_the_car_drove_through_and_a_turn_it_made_there() {
        let away = [cue(Event::TurnRight, 80.0, JUNCTION), cue(Event::KeepLeft, 50.0, [300.0, 0.0, 0.0])];
        assert!(matches!(drive(&TURNED, &away).wrong[..], [Miscue::NotDriven { .. }]));
        // A turn cue for a bend in no road, where the car drove straight.
        let bend = Cue { gt: 2_000, ..cue(Event::TurnLeft, 30.0, [0.0, 50.0, 0.0]) };
        let straight = [cue(Event::TurnRight, 80.0, JUNCTION), bend];
        assert!(matches!(drive(&TURNED, &straight).wrong[..], [Miscue::NoTurn { .. }]));
    }

    #[test]
    fn a_cue_said_before_an_earlier_drive_through_its_place_counts_for_no_later_one() {
        // North through the junction with no game entry there, back south, then north again, where the game lists
        // the right turn and the car takes it. The cue came on the first approach.
        let mut j = Judge::default();
        let mut gt = 0;
        drive_on(&mut j, &mut gt, &no_entries(), &[], &[[0.0, 0.0, 0.0], [0.0, 150.0, 0.0], [0.0, 0.0, 0.0]]);
        drive_on(&mut j, &mut gt, &right_turn(), &[], &TURNED);
        j.cues = vec![cue(Event::TurnRight, 80.0, JUNCTION)];
        let v = j.verdict();
        assert!(matches!(v.driven[..], [Driven { taken: true, .. }]) && !v.driven[0].ok(), "{:?}", v.driven);
        assert!(matches!(v.wrong[..], [Miscue::NoTurn { .. }]), "{:?}", v.wrong);
    }

    #[test]
    fn a_side_cue_against_the_game_entry_is_wrong_however_little_the_route_bends() {
        // North to (0, 100), then on 10° to the right; the game lists a keep right there.
        let (sin, cos) = 10f32.to_radians().sin_cos();
        let mut points: Vec<V3> = (0..=10).map(|i| [0.0, i as f32 * 10.0, 0.0]).collect();
        points.extend((1..=10).map(|i| [i as f32 * 10.0 * sin, 100.0 + i as f32 * 10.0 * cos, 0.0]));
        let end = points[points.len() - 1];
        let turns = Some(vec![GameTurn { index: 9, flag: 2, maneuver: 3, side: 1 }]);
        let keep = Slot { state: 1, active: 1, dest: end, points, turns, ..Slot::default() };
        let path = [[0.0, 0.0, 0.0], JUNCTION, end];
        assert!(driven(&keep, &path, &[cue(Event::KeepRight, 80.0, JUNCTION)]).verdict().pass());
        let v = driven(&keep, &path, &[cue(Event::KeepLeft, 80.0, JUNCTION)]).verdict();
        assert!(matches!(v.wrong[..], [Miscue::AgainstEntry { side: Side::Right, .. }]), "{:?}", v.wrong);
    }

    #[test]
    fn a_cue_judged_by_a_turn_the_track_cannot_measure_leaves_the_guidance_unjudged() {
        // The keep left is for a place 10 m from where the track starts, with no game entry.
        let v = drive(&TURNED, &[cue(Event::TurnRight, 80.0, JUNCTION), cue(Event::KeepLeft, 10.0, [0.0, 10.0, 0.0])]);
        assert!(matches!(v.unmeasured[..], [Unmeasured { .. }]), "{:?}", v.unmeasured);
        assert_eq!(v.status(), "UNJUDGED");
    }

    #[test]
    fn a_drive_with_slot_0_unread_or_no_game_maneuver_is_unjudged() {
        let mut j = driven(&right_turn(), &TURNED, &[cue(Event::TurnRight, 80.0, JUNCTION)]);
        assert!(j.verdict().pass());
        j.gap(5_000);
        assert_eq!(j.verdict().status(), "UNJUDGED");
        assert_eq!(driven(&no_entries(), &TURNED, &[]).verdict().status(), "UNJUDGED");
    }

    #[test]
    fn a_keep_at_a_highway_exit_needs_the_exit_cue_the_guide_makes_of_it() {
        // A highway north to its exit junction at (0, 300), then a ramp to the north-east; the game lists a keep
        // right at the junction.
        let mut points: Vec<V3> = (0..=30).map(|i| [0.0, i as f32 * 10.0, 0.0]).collect();
        points.extend((1..=10).map(|i| [i as f32 * 7.0, 300.0 + i as f32 * 7.0, 0.0]));
        let end = points[points.len() - 1];
        let roads: Vec<RoadPoint> =
            (0..points.len()).map(|i| RoadPoint { fast: i <= 30, junction: i == 30, ..RoadPoint::default() }).collect();
        let turns = Some(vec![GameTurn { index: 29, flag: 2, maneuver: 3, side: 1 }]);
        let exit = Slot { state: 1, active: 1, dest: end, points, turns, ..Slot::default() };
        let node = [0.0, 300.0, 0.0];
        let run = |event| {
            let mut j = Judge::default();
            drive_on(&mut j, &mut 0, &exit, &roads, &[[0.0, 0.0, 0.0], node, end]);
            j.cues = vec![cue(event, 80.0, node)];
            j.verdict()
        };
        let exit = run(Event::ExitRight);
        assert!(exit.pass(), "{:#?}", exit.lines());
        let keep = run(Event::KeepRight);
        assert!(matches!(keep.driven[..], [Driven { event: Event::ExitRight, .. }]) && !keep.driven[0].ok());
    }

    #[test]
    fn the_game_gps_voice_must_read_muted_every_time() {
        let mut j = driven(&right_turn(), &TURNED, &[cue(Event::TurnRight, 80.0, JUNCTION)]);
        j.mute(None);
        assert_eq!(j.verdict().status(), "FAIL");
        let mut j = driven(&right_turn(), &TURNED, &[cue(Event::TurnRight, 80.0, JUNCTION)]);
        j.mute(Some(false));
        assert_eq!(j.verdict().status(), "FAIL");
    }
}
