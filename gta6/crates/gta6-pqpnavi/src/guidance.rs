//! Test runs only: whether a course's guidance was right, judged in the course as its arrival and route are. From
//! the seat to the verdict the judge gathers GPS slot 0's turn table (the game's own maneuvers), the car's track,
//! every cue PqpNavi said with the car's speed then, and readings of the game's GPS voice setting. The guidance
//! passes when
//! - every turn-table entry the car drove through (its junction, then the route beyond it) got a final cue (not a
//!   distance stage) of the entry's kind and side, said before the car got there and at least `LEAD_S` ahead at
//!   the car's speed then;
//! - every maneuver cue with a place was for a place the car then drove through; a turn cue there was for a game
//!   maneuver or a turn the car made; no cue named the side opposite to the car's turn there;
//! - every reading found the game's GPS voice muted, and there was at least one.
//!
//! A cue without a place (a U-turn said because the route starts behind the car) is not judged.

use crate::course::ARRIVE_M;
use crate::gps::Slot;
use navpack::Event;
use pqpnavi_core::guide::{Say, Side, TurnKind, V3, dist2d};
use std::sync::Mutex;

/// The car drove through a place when its track came this close: a junction's point is its centre, and a car
/// turning there from the outer lane of a three-lane road passes about three lanes from it.
const DRIVEN_M: f32 = 10.0;
/// Entries and cues within this of each other are about the same junction: the game lists a junction at the same
/// point before the car reaches it and at it, within 1 m (evidence 7.7, flag 1).
const SAME_PLACE_M: f32 = 10.0;
/// An entry stays on the route until this long after the game last listed it: the game drops a junction's entry
/// 1 to 2 s after the car reaches it (c2b-hurricane-r1).
const LISTED_AFTER_MS: u32 = 5_000;
/// The car took an entry's maneuver when, after its junction, it drove through the route's point this far beyond
/// it: a car that drives straight on past a turn, or on without turning back, keeps well clear of that point.
/// Where the route ends sooner, its last point is the destination, which the course stops `ARRIVE_M` short of.
const EXIT_M: f32 = 30.0;
/// The final cue comes at least this long before the place, at the car's speed when it is said.
pub const LEAD_S: f32 = 4.0;
/// The car turned at a place when its heading changed this much over `TURN_REACH_M` of track either side. The
/// game's keeps bend the route 13° at most, and every game turn the car turned more than 30° at was on the
/// entry's side (evidence 7.7).
const TURN_DEG: f32 = 30.0;
const TURN_REACH_M: f32 = 30.0;

#[derive(Clone, Copy, Debug)]
struct Entry {
    node: V3,
    /// The route's point `EXIT_M` beyond the junction, or its last, and how near the car must come to it.
    exit: V3,
    exit_m: f32,
    kind: TurnKind,
    side: Side,
    first_gt: u32,
    last_gt: u32,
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
    muted: u32,
    unmuted: u32,
    unread: u32,
}

/// A turn-table entry the car drove through, and the final cues of its kind and side said before it.
#[derive(Debug)]
pub struct Driven {
    pub node: V3,
    pub kind: TurnKind,
    pub side: Side,
    pub at_gt: u32,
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
    /// A turn cue for a place the car drove through without turning there or taking a game maneuver there.
    NoTurn { gt: u32, event: Event, node: V3, deg: Option<f32> },
    /// A cue naming the side opposite to the car's turn at its place.
    WrongSide { gt: u32, event: Event, node: V3, deg: f32 },
}

#[derive(Debug)]
pub struct Verdict {
    pub driven: Vec<Driven>,
    pub wrong: Vec<Miscue>,
    pub muted: u32,
    pub unmuted: u32,
    pub unread: u32,
}

impl Verdict {
    pub fn pass(&self) -> bool {
        self.driven.iter().all(Driven::ok) && self.wrong.is_empty() && self.unmuted == 0 && self.muted > 0
    }

    /// One line per driven entry, per wrong cue, and for the GPS voice.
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
                    "{} {:?} {:?} at {} driven at gt {}: final cues [{}]{}",
                    if d.ok() { "ok" } else { "FAIL" },
                    d.kind,
                    d.side,
                    v2(d.node),
                    d.at_gt,
                    finals.join(", "),
                    if d.ok() { String::new() } else { format!("; none {LEAD_S} s or more ahead") }
                )
            })
            .collect();
        out.extend(self.wrong.iter().map(|w| match w {
            Miscue::NotDriven { gt, event, node } => {
                format!("FAIL {} at gt {gt} for {}: the car did not drive through it after", event.name(), v2(*node))
            }
            Miscue::NoTurn { gt, event, node, deg } => format!(
                "FAIL {} at gt {gt} for {}: the car took no game maneuver there and turned {}",
                event.name(),
                v2(*node),
                deg.map_or("an unmeasured amount".to_owned(), |d| format!("{d:+.0}°"))
            ),
            Miscue::WrongSide { gt, event, node, deg } => {
                format!("FAIL {} at gt {gt} for {}: the car turned {deg:+.0}° there", event.name(), v2(*node))
            }
        }));
        out.push(format!(
            "{} the game's GPS voice muted in {} of {} readings ({} unreadable)",
            if self.unmuted == 0 && self.muted > 0 { "ok" } else { "FAIL" },
            self.muted,
            self.muted + self.unmuted,
            self.unread
        ));
        out
    }
}

fn v2(p: V3) -> String {
    format!("{:.1},{:.1}", p[0], p[1])
}

fn base(e: Event) -> Event {
    e.and_then_of().unwrap_or(e)
}

fn maneuver(e: Event) -> bool {
    use Event::*;
    matches!(
        base(e),
        TurnLeft
            | TurnRight
            | KeepLeft
            | KeepRight
            | UTurn
            | ExitLeft
            | ExitRight
            | HighwayEnter
            | LaneLeft
            | LaneRight
    )
}

fn turn(e: Event) -> bool {
    matches!(base(e), Event::TurnLeft | Event::TurnRight | Event::UTurn)
}

fn side_of(e: Event) -> Option<Side> {
    use Event::*;
    match base(e) {
        TurnLeft | KeepLeft | ExitLeft | LaneLeft => Some(Side::Left),
        TurnRight | KeepRight | ExitRight | LaneRight => Some(Side::Right),
        _ => None,
    }
}

/// The final cues for a maneuver: the guide says a keep at a highway exit as an exit.
fn finals(kind: TurnKind, side: Side) -> &'static [Event] {
    use Event::*;
    match (kind, side) {
        (TurnKind::Turn, Side::Left) => &[TurnLeft],
        (TurnKind::Turn, Side::Right) => &[TurnRight],
        (TurnKind::Keep | TurnKind::Exit, Side::Left) => &[KeepLeft, ExitLeft],
        (TurnKind::Keep | TurnKind::Exit, Side::Right) => &[KeepRight, ExitRight],
        (TurnKind::UTurn, _) => &[UTurn],
    }
}

/// Heading from `a` to `b` in degrees, counter-clockwise from +x, so a positive change turns left.
fn bearing(a: V3, b: V3) -> f32 {
    (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees()
}

fn wrap(d: f32) -> f32 {
    (d + 540.0).rem_euclid(360.0) - 180.0
}

impl Judge {
    /// Takes in GPS slot 0 (in driving order) as it stands at `gt`.
    pub fn route(&mut self, gt: u32, slot: &Slot) {
        for t in slot.turns.iter().flatten() {
            let Some(given) = t.given(0) else { continue };
            let Some(&node) = slot.points.get(given.index) else { continue };
            let same =
                |e: &&mut Entry| e.kind == given.kind && e.side == given.side && dist2d(e.node, node) <= SAME_PLACE_M;
            if let Some(e) = self.entries.iter_mut().find(same) {
                e.last_gt = gt;
                continue;
            }
            let mut beyond = 0.0;
            let (exit, exit_m) = slot.points[given.index..]
                .windows(2)
                .find(|w| {
                    beyond += dist2d(w[0], w[1]);
                    beyond >= EXIT_M
                })
                .map_or((slot.points[slot.points.len() - 1], ARRIVE_M), |w| (w[1], DRIVEN_M));
            let (kind, side) = (given.kind, given.side);
            self.entries.push(Entry { node, exit, exit_m, kind, side, first_gt: gt, last_gt: gt });
        }
    }

    /// The car at `pos` at `gt`, while the player is in it.
    pub fn sample(&mut self, gt: u32, pos: V3) {
        self.track.push(Sample { gt, pos });
    }

    /// A cue said at `gt` with the car at `speed` m/s.
    pub fn said(&mut self, gt: u32, say: &Say, speed: f32) {
        self.cues.push(Cue {
            gt,
            event: say.event,
            staged: say.at_m.is_some(),
            remaining_m: say.remaining_m,
            node: say.node,
            speed,
        });
    }

    /// A reading of whether the game's GPS voice is muted; None when it could not be read.
    pub fn mute(&mut self, muted: Option<bool>) {
        match muted {
            Some(true) => self.muted += 1,
            Some(false) => self.unmuted += 1,
            None => self.unread += 1,
        }
    }

    /// The track sample nearest `node` from `from` to `to` (game ms), when within `within`.
    fn near(&self, node: V3, from: u32, to: u32, within: f32) -> Option<usize> {
        (0..self.track.len())
            .filter(|&k| (from..=to).contains(&self.track[k].gt))
            .min_by(|&a, &b| dist2d(self.track[a].pos, node).total_cmp(&dist2d(self.track[b].pos, node)))
            .filter(|&k| dist2d(self.track[k].pos, node) <= within)
    }

    fn through(&self, node: V3, from: u32, to: u32) -> Option<usize> {
        self.near(node, from, to, DRIVEN_M)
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
        let driven: Vec<Driven> = self
            .entries
            .iter()
            .filter_map(|e| {
                let k = self.through(e.node, e.first_gt, e.last_gt.saturating_add(LISTED_AFTER_MS))?;
                let at_gt = self.track[k].gt;
                self.near(e.exit, at_gt, u32::MAX, e.exit_m)?;
                // The guide says a U-turn the route starts with, or one the car drives away from, without a place.
                let here = |c: &&Cue| match c.node {
                    Some(n) => dist2d(n, e.node) <= SAME_PLACE_M,
                    None => e.kind == TurnKind::UTurn && c.gt >= e.first_gt,
                };
                let finals = self
                    .cues
                    .iter()
                    .filter(|c| !c.staged && c.gt <= at_gt && finals(e.kind, e.side).contains(&c.event))
                    .filter(here)
                    .map(|c| (c.event, c.lead_s()))
                    .collect();
                Some(Driven { node: e.node, kind: e.kind, side: e.side, at_gt, finals })
            })
            .collect();
        let mut wrong = Vec::new();
        for c in self.cues.iter().filter(|c| maneuver(c.event)) {
            let Some(node) = c.node else { continue };
            let (gt, event) = (c.gt, c.event);
            let Some(k) = self.through(node, c.gt, u32::MAX) else {
                wrong.push(Miscue::NotDriven { gt, event, node });
                continue;
            };
            let deg = self.turned(&along, k);
            if let (Some(side), Some(d)) = (side_of(c.event), deg)
                && d.abs() >= TURN_DEG
                && (d > 0.0) != (side == Side::Left)
            {
                wrong.push(Miscue::WrongSide { gt, event, node, deg: d });
            }
            let listed = driven.iter().any(|d| dist2d(d.node, node) <= SAME_PLACE_M);
            if turn(c.event) && !listed && deg.is_none_or(|d| d.abs() < TURN_DEG) {
                wrong.push(Miscue::NoTurn { gt, event, node, deg });
            }
        }
        Verdict { driven, wrong, muted: self.muted, unmuted: self.unmuted, unread: self.unread }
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

pub fn route(gt: u32, slot: &Slot) {
    with(|j| j.route(gt, slot));
}

pub fn sample(gt: u32, pos: V3) {
    with(|j| j.sample(gt, pos));
}

pub fn said(gt: u32, say: &Say, speed: f32) {
    with(|j| j.said(gt, say, speed));
}

pub fn mute(muted: Option<bool>) {
    with(|j| j.mute(muted));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gps::GameTurn;
    use crate::replay::parse_route;

    fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
        line.split_whitespace().find_map(|w| w.strip_prefix(key)?.strip_prefix('='))
    }

    fn v3(s: &str) -> V3 {
        let v: Vec<f32> = s.split(',').map(|v| v.parse().unwrap()).collect();
        [v[0], v[1], v[2]]
    }

    /// The judge fed from a course log the way the course feeds it: from the seat to the verdict, at each `T` tick
    /// slot 0 and the GPS voice setting as last logged (`ROUTE` and `PROBE gps` lines are written on a change), the
    /// car's track, and the cues said.
    fn from_log(text: &str) -> Judge {
        let mut j = Judge::default();
        let (mut on, mut slot0, mut muted) = (false, None::<Slot>, None);
        for line in text.lines() {
            let kind = line.split_whitespace().next();
            match kind {
                Some("COURSE") if line.contains(" seat verified:") => on = true,
                Some("COURSE") if line.contains(" verdict: arrival") => break,
                Some("ROUTE") => {
                    let (i, s, _) = parse_route(line).unwrap();
                    if i == 0 {
                        slot0 = Some(s);
                    }
                }
                Some("PROBE") if line.starts_with("PROBE gps ") => {
                    muted = line.find("mute=(").map(|at| &line[at + 6..]).and_then(|m| match &m[..m.find("))")? + 1] {
                        "Some(1), Some(3)" => Some(true),
                        m if m.contains("None") => None,
                        _ => Some(false),
                    });
                }
                _ if !on => {}
                Some("T") => {
                    let gt = field(line, "gt").unwrap().parse().unwrap();
                    if let Some(s) = &slot0 {
                        j.route(gt, s);
                    }
                    j.mute(muted);
                    if field(line, "car") != Some("0") {
                        j.sample(gt, v3(field(line, "pos").unwrap()));
                    }
                }
                Some("CUE") => j.cues.push(Cue {
                    gt: field(line, "gt").unwrap().parse().unwrap(),
                    event: Event::from_name(field(line, "event").unwrap()).unwrap(),
                    staged: field(line, "at").is_some(),
                    remaining_m: field(line, "rem").map(|r| r.parse().unwrap()),
                    node: field(line, "node").map(v3),
                    speed: field(line, "spd").unwrap().parse().unwrap(),
                }),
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
        // Their CUE lines put every final cue 4.5 s or more ahead (rem / spd), and course-judge found every
        // maneuver cue but highway_enter (which has no entry) at a game entry the car drove: c2b-hurricane-r1
        // drove four of them.
        for name in ["c2b-hurricane-r1", "c2b-sharp-right-p1", "c3-right-turns-p2", "c1-highway-a-p1"] {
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

    /// North along x = 0 for 100 m, then right (east) for 100 m; the game lists the right turn at (0, 100).
    fn right_turn() -> Slot {
        let mut points: Vec<V3> = (0..=10).map(|i| [0.0, i as f32 * 10.0, 0.0]).collect();
        points.extend((1..=10).map(|i| [i as f32 * 10.0, 100.0, 0.0]));
        let turns = Some(vec![GameTurn { index: 9, flag: 2, maneuver: 4, side: 1 }]);
        Slot { state: 1, active: 1, dest: [100.0, 100.0, 0.0], points, turns, ..Slot::default() }
    }

    const JUNCTION: V3 = [0.0, 100.0, 0.0];

    /// The car drives `path` at 10 m/s, sampled every 100 ms, with slot 0 as `right_turn` and the GPS voice
    /// muted; then `cues`.
    fn drive(path: &[V3], cues: &[Cue]) -> Verdict {
        let mut j = Judge::default();
        let slot = right_turn();
        let mut gt = 0;
        for w in path.windows(2) {
            let steps = (dist2d(w[0], w[1]) as u32).max(1);
            for s in 0..steps {
                let f = s as f32 / steps as f32;
                j.route(gt, &slot);
                j.mute(Some(true));
                j.sample(gt, [w[0][0] + (w[1][0] - w[0][0]) * f, w[0][1] + (w[1][1] - w[0][1]) * f, 0.0]);
                gt += 100;
            }
        }
        j.cues = cues.to_vec();
        j.verdict()
    }

    const TURNED: [V3; 3] = [[0.0, 0.0, 0.0], JUNCTION, [100.0, 100.0, 0.0]];
    const STRAIGHT_ON: [V3; 2] = [[0.0, 0.0, 0.0], [0.0, 200.0, 0.0]];

    /// A cue said `remaining` m before the place at `node` at 10 m/s, at the moment the car is there.
    fn cue(event: Event, remaining: f32, node: V3) -> Cue {
        let gt = ((100.0 - remaining) * 100.0) as u32;
        Cue { gt, event, staged: false, remaining_m: Some(remaining), node: Some(node), speed: 10.0 }
    }

    #[test]
    fn a_driven_game_turn_needs_a_final_cue_of_its_side_4_s_or_more_ahead() {
        assert!(drive(&TURNED, &[cue(Event::TurnRight, 80.0, JUNCTION)]).pass());
        // 35 m at 10 m/s is 3.5 s.
        let late = drive(&TURNED, &[cue(Event::TurnRight, 35.0, JUNCTION)]);
        assert!(!late.pass() && !late.driven[0].ok());
        // A distance stage is not the final cue.
        let staged = Cue { staged: true, ..cue(Event::TurnRight, 80.0, JUNCTION) };
        assert!(!drive(&TURNED, &[staged]).pass());
        let wrong = drive(&TURNED, &[cue(Event::TurnLeft, 80.0, JUNCTION)]);
        assert!(!wrong.driven[0].ok());
        assert!(matches!(wrong.wrong[..], [Miscue::WrongSide { deg, .. }] if deg < -80.0), "{:?}", wrong.wrong);
    }

    #[test]
    fn a_maneuver_cue_needs_a_place_the_car_drove_through_and_a_turn_it_made_there() {
        // A car that drives straight on past the game's turn took no maneuver; a turn cue there names a turn not
        // driven, and the turn owes no cue.
        let on = drive(&STRAIGHT_ON, &[cue(Event::TurnRight, 80.0, JUNCTION)]);
        assert!(on.driven.is_empty());
        assert!(matches!(on.wrong[..], [Miscue::NoTurn { .. }]), "{:?}", on.wrong);
        assert!(drive(&STRAIGHT_ON, &[]).pass());
        // A cue for a place off the drive, or for a bend in no road, where the car drove straight.
        let away = [cue(Event::TurnRight, 80.0, JUNCTION), cue(Event::KeepLeft, 50.0, [300.0, 0.0, 0.0])];
        assert!(matches!(drive(&TURNED, &away).wrong[..], [Miscue::NotDriven { .. }]));
        let bend = Cue { gt: 2_000, ..cue(Event::TurnLeft, 30.0, [0.0, 50.0, 0.0]) };
        let straight = [cue(Event::TurnRight, 80.0, JUNCTION), bend];
        assert!(matches!(drive(&TURNED, &straight).wrong[..], [Miscue::NoTurn { .. }]));
    }

    #[test]
    fn the_game_gps_voice_must_read_muted_every_time_and_at_least_once() {
        let mut j = Judge::default();
        assert!(!j.verdict().pass());
        j.mute(Some(true));
        assert!(j.verdict().pass());
        j.mute(None);
        assert!(j.verdict().pass());
        j.mute(Some(false));
        assert!(!j.verdict().pass());
    }
}
