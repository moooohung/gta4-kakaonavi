//! The game's four GPS route slots (slot 0 is the player's waypoint), and its own GPS voice, muted while
//! PqpNavi speaks.

use crate::mem::{self, Image};
use crate::offsets::gps as o;
use pqpnavi_core::guide::{GivenTurn, RoadPoint, Route, RouteState, Side, TurnKind, V3, dist2d};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// One GPS slot as read from memory or a log.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slot {
    /// 0 when the slot holds no route.
    pub state: u8,
    pub active: u8,
    pub calc: u8,
    pub dirty: u8,
    pub dest: V3,
    pub remaining_m: f32,
    pub points: Vec<V3>,
    /// The `CNodeAddress` of each point.
    pub nodes: Vec<u32>,
    /// The game's turn table, its indices into `points`.
    pub turns: Vec<GameTurn>,
}

/// One entry of a slot's turn table, as the game stores it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GameTurn {
    pub index: u32,
    /// 0 marks the entry invalid.
    pub flag: u32,
    /// 0: no instruction (straight on), 7: the destination; 2 to 6: turns whose differences are not settled.
    pub maneuver: u32,
    /// 1: right, 2: left (evidence 7.6).
    pub side: u32,
}

impl GameTurn {
    /// The turn as the guide takes it, at `index` counted from route point `from`; None for an entry that is
    /// invalid, no turn, or before `from`. Every turn code is a plain turn until runs tell them apart.
    fn given(self, from: usize) -> Option<GivenTurn> {
        let kind = match self.maneuver {
            2..=6 if self.flag != 0 => TurnKind::Turn,
            _ => return None,
        };
        let side = match self.side {
            1 => Side::Right,
            2 => Side::Left,
            _ => return None,
        };
        Some(GivenTurn { index: (self.index as usize).checked_sub(from)?, kind, side })
    }
}

impl Slot {
    pub fn has_dest(&self) -> bool {
        self.state != 0 && self.active != 0
    }

    pub fn ready(&self) -> bool {
        self.has_dest() && self.calc != o::CALCULATING && self.points.len() >= 2
    }

    /// Puts the points in driving order: the end nearer the destination is the route's end, whichever way
    /// round the game stores them. Returns whether they were stored the other way.
    pub fn orient(&mut self) -> bool {
        let reversed = self.points.len() >= 2
            && dist2d(self.points[0], self.dest) < dist2d(self.points[self.points.len() - 1], self.dest);
        if reversed {
            let last = self.points.len() - 1;
            self.points.reverse();
            self.nodes.reverse();
            for t in &mut self.turns {
                t.index = (last as u32).wrapping_sub(t.index);
            }
        }
        reversed
    }
}

/// The slot to follow: the first with a ready route, else the first with a destination.
pub fn pick_slot(slots: &[Slot]) -> Option<usize> {
    slots.iter().position(Slot::ready).or_else(|| slots.iter().position(Slot::has_dest))
}

/// The route of the oriented `slot` (with `roads` along its points) as the guide wants it, from the car on:
/// points behind the car's nearest segment are passed, and so are the game's turns at them. A slot without a
/// turn table leaves the guide to read turns from the route's shape.
pub fn route_state(slot: Option<&Slot>, roads: &[RoadPoint], pos: V3) -> RouteState {
    let Some(s) = slot.filter(|s| s.has_dest()) else { return RouteState::None };
    if !s.ready() {
        return RouteState::Calculating { dest: s.dest };
    }
    let mut points = s.points.clone();
    let mut roads: Vec<RoadPoint> = (0..points.len()).map(|i| roads.get(i).copied().unwrap_or_default()).collect();
    let nearest = (0..points.len() - 1)
        .min_by(|&a, &b| {
            segment_dist(points[a], points[a + 1], pos).total_cmp(&segment_dist(points[b], points[b + 1], pos))
        })
        .unwrap_or(0);
    RouteState::Ready(Route {
        dest: s.dest,
        points: points.split_off(nearest),
        roads: roads.split_off(nearest),
        turns: (!s.turns.is_empty()).then(|| s.turns.iter().filter_map(|t| t.given(nearest)).collect()),
        ..Route::default()
    })
}

/// The 2D distance from `p` to the segment `a`-`b`.
pub fn segment_dist(a: V3, b: V3, p: V3) -> f32 {
    let (ab, ap) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
    dist2d([a[0] + ab[0] * t, a[1] + ab[1] * t, 0.0], [p[0], p[1], 0.0])
}

pub fn manager(img: &Image) -> Option<usize> {
    mem::ptr(img.at(o::MANAGER))
}

pub fn slot_base(img: &Image, i: usize) -> Option<usize> {
    Some(mem::ptr(manager(img)? + o::SLOTS)? + i * o::SLOT_SIZE)
}

pub fn read_slot(img: &Image, i: usize) -> Option<Slot> {
    let s = slot_base(img, i)?;
    let count = mem::read::<i32>(s + o::COUNT)?.clamp(0, o::MAX_POINTS as i32) as usize;
    let mut raw = vec![[0f32; 4]; count];
    let mut nodes = vec![0u64; count];
    let turn_count = (mem::read::<u32>(s + o::TURN_COUNT)? as usize).min(o::MAX_POINTS);
    let mut turns = vec![[0u32; o::TURN_SIZE / 4]; turn_count];
    let ok = (count == 0
        || (mem::read_bytes(s + o::POINTS, bytes_of_mut(&mut raw))
            && mem::read_bytes(s + o::NODES, bytes_of_mut(&mut nodes))))
        && (turn_count == 0 || mem::ptr(s + o::TURNS).is_some_and(|t| mem::read_bytes(t, bytes_of_mut(&mut turns))));
    ok.then(|| Slot {
        state: mem::read(s + o::STATE).unwrap_or(0),
        active: mem::read(s + o::ACTIVE).unwrap_or(0),
        calc: mem::read(s + o::CALC_STATE).unwrap_or(0),
        dirty: mem::read(s + o::DIRTY).unwrap_or(0),
        dest: mem::v3(s + o::DEST).unwrap_or_default(),
        remaining_m: mem::read(s + o::REMAINING_M).unwrap_or(0.0),
        points: raw.iter().map(|p| [p[0], p[1], p[2]]).collect(),
        nodes: nodes.iter().map(|&n| n as u32).collect(),
        turns: turns.iter().map(|&[index, flag, maneuver, side]| GameTurn { index, flag, maneuver, side }).collect(),
    })
}

pub fn bytes_of_mut<T: Copy>(v: &mut [T]) -> &mut [u8] {
    unsafe { core::slice::from_raw_parts_mut(v.as_mut_ptr().cast(), size_of_val(v)) }
}

/// The manager whose override was set, and the override flag and setting it held before.
static MUTED_AT: AtomicUsize = AtomicUsize::new(0);
static SAVED: AtomicU64 = AtomicU64::new(0);

/// Forces the GPS voice setting to "off" (both the spoken directions and the turn indicator sounds).
pub fn mute(img: &Image) -> bool {
    let Some(m) = manager(img) else { return false };
    if MUTED_AT.load(Ordering::Relaxed) != m {
        let (Some(flag), Some(setting)) =
            (mem::read::<u8>(m + o::MUTE_OVERRIDE), mem::read::<u32>(m + o::MUTE_SETTING))
        else {
            return false;
        };
        SAVED.store((flag as u64) << 32 | setting as u64, Ordering::Relaxed);
        MUTED_AT.store(m, Ordering::Relaxed);
    }
    mem::write(m + o::MUTE_SETTING, o::MUTE_ALL) && mem::write(m + o::MUTE_OVERRIDE, 1u8)
}

/// Puts back what `mute` overrode.
pub fn unmute() {
    let m = MUTED_AT.swap(0, Ordering::Relaxed);
    if m != 0 {
        let saved = SAVED.load(Ordering::Relaxed);
        mem::write(m + o::MUTE_OVERRIDE, (saved >> 32) as u8);
        mem::write(m + o::MUTE_SETTING, saved as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(points: &[V3], dest: V3) -> Slot {
        Slot { state: 1, active: 1, dest, points: points.to_vec(), ..Slot::default() }
    }

    #[test]
    fn route_runs_from_the_car_to_the_destination_whichever_way_the_game_stores_it() {
        let forward = [[0.0, 0.0, 0.0], [0.0, 100.0, 0.0], [0.0, 200.0, 0.0], [0.0, 300.0, 0.0]];
        let mut backward = forward;
        backward.reverse();
        let roads: Vec<RoadPoint> = (0..4).map(|i| RoadPoint { lanes: i, ..RoadPoint::default() }).collect();
        for (points, reversed) in [(forward, false), (backward, true)] {
            let mut s =
                Slot { nodes: points.iter().map(|p| p[1] as u32).collect(), ..slot(&points, [0.0, 310.0, 0.0]) };
            assert_eq!(s.orient(), reversed);
            assert_eq!(s.nodes, [0, 100, 200, 300]);
            let RouteState::Ready(r) = route_state(Some(&s), &roads, [1.0, 150.0, 0.0]) else { panic!("not ready") };
            assert_eq!(r.points, forward[1..]);
            assert_eq!(r.roads.iter().map(|r| r.lanes).collect::<Vec<_>>(), [1, 2, 3]);
        }
    }

    #[test]
    fn game_turns_count_from_the_car_and_only_turns_with_a_side_are_kept() {
        let points: Vec<V3> = (0..6).map(|i| [0.0, i as f32 * 100.0, 0.0]).collect();
        let turn = |index, flag, maneuver, side| GameTurn { index, flag, maneuver, side };
        let s = Slot {
            turns: vec![
                turn(1, 2, 5, 2),
                turn(2, 2, 0, 0),
                turn(3, 2, 4, 1),
                turn(3, 0, 2, 2),
                turn(4, 2, 6, 3),
                turn(5, 1, 7, 0),
            ],
            ..slot(&points, [0.0, 510.0, 0.0])
        };
        let RouteState::Ready(r) = route_state(Some(&s), &[], [1.0, 250.0, 0.0]) else { panic!("not ready") };
        // The car is past point 2: the left turn at point 1 is behind it; the right turn at point 3 is next.
        assert_eq!(r.turns, Some(vec![GivenTurn { index: 1, kind: TurnKind::Turn, side: Side::Right }]));
        let mut reversed = Slot { turns: vec![turn(1, 2, 5, 2)], ..s.clone() };
        reversed.points.reverse();
        reversed.orient();
        let RouteState::Ready(r) = route_state(Some(&reversed), &[], [1.0, 50.0, 0.0]) else { panic!("not ready") };
        assert_eq!(r.turns, Some(vec![GivenTurn { index: 4, kind: TurnKind::Turn, side: Side::Left }]));
        // Without a turn table the guide reads turns from the route's shape.
        let RouteState::Ready(r) = route_state(Some(&slot(&points, [0.0, 510.0, 0.0])), &[], [0.0; 3]) else {
            panic!("not ready")
        };
        assert_eq!(r.turns, None);
    }

    #[test]
    fn a_slot_without_points_or_still_calculating_is_calculating_and_an_empty_one_is_none() {
        let dest = [5.0, 5.0, 0.0];
        assert_eq!(route_state(Some(&slot(&[], dest)), &[], dest), RouteState::Calculating { dest });
        let calculating = Slot { calc: o::CALCULATING, ..slot(&[[0.0; 3], [1.0, 0.0, 0.0]], dest) };
        assert_eq!(route_state(Some(&calculating), &[], dest), RouteState::Calculating { dest });
        assert_eq!(route_state(Some(&Slot::default()), &[], dest), RouteState::None);
        assert_eq!(pick_slot(&[Slot::default(), slot(&[], dest), slot(&[[0.0; 3], [1.0, 0.0, 0.0]], dest)]), Some(2));
    }
}
