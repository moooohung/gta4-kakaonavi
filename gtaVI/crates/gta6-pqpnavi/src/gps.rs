//! The game's four GPS route slots (slot 0 is the player's waypoint), and its own GPS voice, muted while
//! PqpNavi speaks.

use crate::map::RouteMap;
use crate::mem::{self, Image};
use crate::offsets::gps as o;
use pqpnavi_core::guide::{GivenTurn, RoadPoint, Route, RouteState, Side, Toll, TurnKind, V3, dist2d, nearest_segment};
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
    /// The game's turn table, its indices into `points`; None when it could not be read.
    pub turns: Option<Vec<GameTurn>>,
}

/// One entry of a slot's turn table, as the game stores it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GameTurn {
    /// With flag 2, the last route point before the maneuver's junction, which is the next point (evidence 7.8).
    /// With flag 1, the junction point itself: once the car reaches it the game drops the point before it from the
    /// route and lists the entry at 0 (evidence 7.7).
    pub index: u32,
    /// 0 marks the entry invalid; 2 lists it ahead of its junction, 1 at it.
    pub flag: u32,
    /// 0: no instruction (straight on); 2, 4, 5: turns not told apart yet; 3: keeping to one side at a fork or
    /// exit (13° at most); 6: a U-turn; 7: the destination (evidence 7.7).
    pub maneuver: u32,
    /// 1: right, 2: left (evidence 7.6).
    pub side: u32,
}

impl GameTurn {
    /// Points from `index` to the junction in driving order.
    fn step(self) -> u32 {
        u32::from(self.flag != 1)
    }

    /// The maneuver as the guide takes it, at its junction's point counted from route point `from`; None for an
    /// entry that is invalid, no maneuver, or before `from`.
    pub(crate) fn given(self, from: usize) -> Option<GivenTurn> {
        let kind = match self.maneuver {
            _ if self.flag == 0 => return None,
            2 | 4 | 5 => TurnKind::Turn,
            3 => TurnKind::Keep,
            6 => TurnKind::UTurn,
            _ => return None,
        };
        let side = match self.side {
            1 => Side::Right,
            2 => Side::Left,
            _ => return None,
        };
        let junction = self.index.checked_add(self.step())? as usize;
        Some(GivenTurn { index: junction.checked_sub(from)?, kind, side })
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
            // The junction is what flips, not the entry's own point; stepping back after lets `given` step onto
            // it again. A junction flipped onto the first point has no point before it, so the entry becomes one
            // at its junction; an entry past the route is invalid.
            for t in self.turns.iter_mut().flatten().filter(|t| t.flag != 0) {
                match t.index.checked_add(t.step()).and_then(|j| (last as u32).checked_sub(j)) {
                    Some(junction) if junction >= t.step() => t.index = junction - t.step(),
                    Some(junction) => (t.index, t.flag) = (junction, 1),
                    None => t.flag = 0,
                }
            }
        }
        reversed
    }
}

/// The slot to follow: the first with a ready route, else the first with a destination.
pub fn pick_slot(slots: &[Slot]) -> Option<usize> {
    slots.iter().position(Slot::ready).or_else(|| slots.iter().position(Slot::has_dest))
}

/// The route of the oriented `slot` (with `roads` along its points and `map` of them) as the guide wants it, from
/// the car on: points behind the car's nearest segment are passed, and so are the game's turns and what the map
/// shows at them. A slot without a turn table, or whose table could not be read, leaves the guide to read turns from
/// the route's shape.
pub fn route_state(slot: Option<&Slot>, roads: &[RoadPoint], map: &RouteMap, pos: V3) -> RouteState {
    let Some(s) = slot.filter(|s| s.has_dest()) else { return RouteState::None };
    if !s.ready() {
        return RouteState::Calculating { dest: s.dest };
    }
    let mut points = s.points.clone();
    let mut roads: Vec<RoadPoint> = (0..points.len()).map(|i| roads.get(i).copied().unwrap_or_default()).collect();
    let nearest = nearest_segment(&points, pos);
    let RouteMap { given, lanes, zones, crossings, tolls, rails, rings } = map.from_point(nearest);
    let turns = s.turns.as_ref().filter(|t| !t.is_empty()).map(|t| {
        let mut turns: Vec<GivenTurn> = t.iter().filter_map(|t| t.given(nearest)).collect();
        // The game lists a roundabout as the turns around its ring; the map names it as one maneuver at its entry,
        // which stands for them all, and none once the car is on the ring.
        for r in &rings {
            let on = |t: &GivenTurn| (r.first..=r.last).contains(&t.index);
            let Some(k) = turns.iter().position(on) else { continue };
            let entry = given.iter().any(|g| g.index == r.first).then_some(GivenTurn { index: r.first, ..turns[k] });
            turns.retain(|t| !on(t));
            turns.splice(k..k, entry);
        }
        turns
    });
    RouteState::Ready(Route {
        dest: s.dest,
        points: points.split_off(nearest),
        roads: roads.split_off(nearest),
        turns,
        given,
        lanes,
        zones,
        crossings,
        // Leonida's tolls are in dollars, which no voice can say in won.
        tolls: tolls.into_iter().map(|site| Toll { site, fare_won: None }).collect(),
        rail_crossings: rails,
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

/// What a slot read must find unchanged afterwards: the point count, the first and last point (as bits), and the
/// turn table's count and pointer. The game trims points as the car passes them and rewrites the route and its
/// table on a recalculation, so a read that straddles either pairs one route's points with another's table.
#[derive(Debug, PartialEq)]
struct Shape {
    count: usize,
    ends: Option<([u32; 4], [u32; 4])>,
    table: (u32, usize),
}

fn shape(s: usize) -> Option<Shape> {
    let count = mem::read::<i32>(s + o::COUNT)?.clamp(0, o::MAX_POINTS as i32) as usize;
    let ends = match count {
        0 => None,
        n => Some((mem::read::<[u32; 4]>(s + o::POINTS)?, mem::read::<[u32; 4]>(s + o::POINTS + (n - 1) * 16)?)),
    };
    Some(Shape { count, ends, table: (mem::read::<u32>(s + o::TURN_COUNT)?, mem::read::<usize>(s + o::TURNS)?) })
}

/// Reads of a slot that changed underneath before one is given up for this tick.
const READ_TRIES: usize = 3;

/// GPS slot `i`, read whole: None when it cannot be read, or changed under every one of `READ_TRIES` reads.
pub fn read_slot(img: &Image, i: usize) -> Option<Slot> {
    read_slot_at(slot_base(img, i)?)
}

fn read_slot_at(s: usize) -> Option<Slot> {
    for _ in 0..READ_TRIES {
        let before = shape(s)?;
        let slot = read_once(s, &before)?;
        if shape(s)? == before {
            return Some(slot);
        }
    }
    None
}

/// The slot at `s` laid out as `shape` says. A turn table that cannot be read leaves `turns` None; the points do
/// not depend on it.
fn read_once(s: usize, shape: &Shape) -> Option<Slot> {
    let count = shape.count;
    let mut raw = vec![[0f32; 4]; count];
    if count > 0 && !mem::read_bytes(s + o::POINTS, bytes_of_mut(&mut raw)) {
        return None;
    }
    let (turn_count, table) = (shape.table.0 as usize, shape.table.1);
    let turns = match turn_count {
        0 => Some(Vec::new()),
        n if n > o::MAX_POINTS => None,
        n => {
            let mut entries = vec![[0u32; o::TURN_SIZE / 4]; n];
            mem::read_bytes(table, bytes_of_mut(&mut entries)).then(|| {
                entries.iter().map(|&[index, flag, maneuver, side]| GameTurn { index, flag, maneuver, side }).collect()
            })
        }
    };
    Some(Slot {
        state: mem::read(s + o::STATE).unwrap_or(0),
        active: mem::read(s + o::ACTIVE).unwrap_or(0),
        calc: mem::read(s + o::CALC_STATE).unwrap_or(0),
        dirty: mem::read(s + o::DIRTY).unwrap_or(0),
        dest: mem::v3(s + o::DEST).unwrap_or_default(),
        remaining_m: mem::read(s + o::REMAINING_M).unwrap_or(0.0),
        points: raw.iter().map(|p| [p[0], p[1], p[2]]).collect(),
        turns,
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

/// Whether the game's GPS voice is muted as `mute` leaves it, read back; None when it cannot be read.
pub fn muted(img: &Image) -> Option<bool> {
    let m = manager(img)?;
    Some(mem::read::<u8>(m + o::MUTE_OVERRIDE)? == 1 && mem::read::<u32>(m + o::MUTE_SETTING)? == o::MUTE_ALL)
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
            let mut s = slot(&points, [0.0, 310.0, 0.0]);
            assert_eq!(s.orient(), reversed);
            let RouteState::Ready(r) = route_state(Some(&s), &roads, &RouteMap::default(), [1.0, 150.0, 0.0]) else {
                panic!("not ready")
            };
            assert_eq!(r.points, forward[1..]);
            assert_eq!(r.roads.iter().map(|r| r.lanes).collect::<Vec<_>>(), [1, 2, 3]);
        }
    }

    #[test]
    fn a_car_on_a_bridge_is_placed_on_the_bridge_not_on_the_route_below_it() {
        // c5-highway-b-h1 gt 325343: on an elevated stretch the car lay nearer, across, to the route's later stretch
        // 13 m below; trimming to it left a 54 m route for a frame, which read as a reroute.
        let points = [
            [0.0, 0.0, 12.0],
            [100.0, 0.0, 12.0],
            [200.0, 0.0, 12.0],
            [300.0, 0.0, 12.0],
            [300.0, -60.0, 2.0],
            [150.0, 3.0, 0.0],
            [0.0, 3.0, 0.0],
            [-100.0, 3.0, 0.0],
        ];
        let s = slot(&points, [-110.0, 3.0, 0.0]);
        let RouteState::Ready(r) = route_state(Some(&s), &[], &RouteMap::default(), [120.0, 2.5, 12.5]) else {
            panic!("not ready")
        };
        assert_eq!(r.points[0], points[1]);
    }

    #[test]
    fn a_car_fallen_beside_a_bridge_keeps_the_route_from_the_bridge_on() {
        // c1-highway-a-p1 gt 155109: the car fell 5 m below the elevated road it drove; a stretch 840 m on passed at
        // its new height, and trimming to it dropped most of the route.
        let points = [
            [0.0, 0.0, 12.0],
            [100.0, 0.0, 12.0],
            [200.0, 0.0, 12.0],
            [600.0, 0.0, 12.0],
            [900.0, 0.0, 6.0],
            [1000.0, 0.0, 6.0],
        ];
        let s = slot(&points, [1010.0, 0.0, 6.0]);
        let RouteState::Ready(r) = route_state(Some(&s), &[], &RouteMap::default(), [120.0, 12.0, 6.5]) else {
            panic!("not ready")
        };
        assert_eq!(r.points[0], points[1]);
    }

    #[test]
    fn a_fallen_car_keeps_the_road_at_its_level_over_a_nearer_bridge_above() {
        // c1-highway-a-p1 gt 157737: after the fall the replacement's own road lay 12.4 m across at the car's height,
        // and the bridge it later climbs 6.1 m across but 9.4 m up; trimming to the bridge dropped 69 points and the
        // new route's first turns.
        let points = [
            [0.0, -12.4, 0.0],
            [100.0, -12.4, 0.0],
            [300.0, -12.4, 0.0],
            [400.0, 100.0, 9.4],
            [120.0, 6.1, 9.4],
            [0.0, 6.1, 9.4],
            [-200.0, 6.1, 9.4],
        ];
        let s = slot(&points, [-210.0, 6.1, 9.4]);
        let RouteState::Ready(r) = route_state(Some(&s), &[], &RouteMap::default(), [50.0, 0.0, 0.0]) else {
            panic!("not ready")
        };
        assert_eq!(r.points[0], points[0]);
    }

    #[test]
    fn game_turns_count_from_the_car_and_only_turns_with_a_side_are_kept() {
        let points: Vec<V3> = (0..6).map(|i| [0.0, i as f32 * 100.0, 0.0]).collect();
        let turn = |index, flag, maneuver, side| GameTurn { index, flag, maneuver, side };
        let s = Slot {
            turns: Some(vec![
                turn(1, 2, 5, 2),
                turn(2, 2, 0, 0),
                turn(3, 2, 4, 1),
                turn(3, 0, 2, 2),
                turn(4, 2, 6, 3),
                turn(5, 1, 7, 0),
            ]),
            ..slot(&points, [0.0, 510.0, 0.0])
        };
        let RouteState::Ready(r) = route_state(Some(&s), &[], &RouteMap::default(), [1.0, 350.0, 0.0]) else {
            panic!("not ready")
        };
        // The car is past point 3: the left turn listed at point 1 has its junction at point 2, behind it; the
        // right turn listed at point 3 has its junction at point 4, next.
        assert_eq!(r.turns, Some(vec![GivenTurn { index: 1, kind: TurnKind::Turn, side: Side::Right }]));
        // Stored the other way round, the entries keep naming the point before their junction in the stored
        // order: the junction of a flag-2 entry at stored point 1 is stored point 2, and a flag-1 entry's is its
        // own point. Once oriented, each turn must land on its junction's position.
        let mut reversed = Slot { turns: Some(vec![turn(1, 2, 5, 2), turn(3, 1, 4, 1)]), ..s.clone() };
        reversed.points.reverse();
        let junctions = [reversed.points[2], reversed.points[3]];
        reversed.orient();
        let RouteState::Ready(r) = route_state(Some(&reversed), &[], &RouteMap::default(), [1.0, 50.0, 0.0]) else {
            panic!("not ready")
        };
        let at: Vec<V3> = r.turns.unwrap().iter().map(|t| r.points[t.index]).collect();
        assert_eq!(at, junctions);
        // A junction flipped onto the first point stays there.
        let mut first = Slot { turns: Some(vec![turn(4, 2, 5, 2)]), ..s.clone() };
        first.points.reverse();
        first.orient();
        let RouteState::Ready(r) = route_state(Some(&first), &[], &RouteMap::default(), [1.0, 50.0, 0.0]) else {
            panic!("not ready")
        };
        assert_eq!(r.turns, Some(vec![GivenTurn { index: 0, kind: TurnKind::Turn, side: Side::Left }]));
        // An invalid entry stays invalid wherever its junction flips to.
        let mut invalid = Slot { turns: Some(vec![turn(4, 0, 5, 2)]), ..s.clone() };
        invalid.points.reverse();
        invalid.orient();
        let RouteState::Ready(r) = route_state(Some(&invalid), &[], &RouteMap::default(), [1.0, 50.0, 0.0]) else {
            panic!("not ready")
        };
        assert_eq!(r.turns, Some(vec![]));
        // Without a turn table the guide reads turns from the route's shape.
        let RouteState::Ready(r) =
            route_state(Some(&slot(&points, [0.0, 510.0, 0.0])), &[], &RouteMap::default(), [0.0; 3])
        else {
            panic!("not ready")
        };
        assert_eq!(r.turns, None);
    }

    #[test]
    fn code_3_keeps_to_a_side_6_turns_back_and_2_4_5_turn() {
        let kind = |maneuver| GameTurn { index: 1, flag: 2, maneuver, side: 2 }.given(0).map(|t| t.kind);
        let (turn, keep, back) = (Some(TurnKind::Turn), Some(TurnKind::Keep), Some(TurnKind::UTurn));
        assert_eq!([2, 3, 4, 5, 6].map(kind), [turn, keep, turn, turn, back]);
        assert_eq!([0, 1, 7, 8].map(kind), [None; 4]);
    }

    #[test]
    fn a_turn_the_car_has_reached_stays_at_its_junction_point() {
        let at = |index, flag| GameTurn { index, flag, maneuver: 4, side: 2 }.given(0).map(|t| t.index);
        // Ahead, the entry names the point before the junction; at the junction the game names that point itself.
        assert_eq!(at(0, 2), Some(1));
        assert_eq!(at(0, 1), Some(0));
        // A torn entry whose step would pass the end of u32 is no maneuver at the first point.
        assert_eq!(at(u32::MAX, 2), None);
    }

    /// A slot laid out in this process's memory as the game lays it out: `points` and a turn table of `turns`
    /// entries at `table` (the entries themselves are not needed here).
    fn slot_in_memory(points: &[V3], turns: u32, table: usize) -> Vec<u8> {
        let mut m = vec![0u8; o::SLOT_SIZE];
        let mut put = |at: usize, bytes: &[u8]| m[at..at + bytes.len()].copy_from_slice(bytes);
        put(o::COUNT, &(points.len() as i32).to_le_bytes());
        for (i, p) in points.iter().enumerate() {
            for (k, c) in p.iter().enumerate() {
                put(o::POINTS + i * 16 + k * 4, &c.to_le_bytes());
            }
        }
        put(o::STATE, &[4, 1]);
        for (k, c) in points[points.len() - 1].iter().enumerate() {
            put(o::DEST + k * 4, &c.to_le_bytes());
        }
        put(o::TURN_COUNT, &turns.to_le_bytes());
        put(o::TURNS, &table.to_le_bytes());
        m
    }

    #[test]
    fn a_turn_table_that_cannot_be_read_keeps_the_route_and_leaves_turns_to_its_shape() {
        let points = [[0.0, 0.0, 0.0], [0.0, 100.0, 0.0], [0.0, 200.0, 0.0]];
        let entries: [[u32; 4]; 1] = [[1, 2, 4, 2]];
        let readable = slot_in_memory(&points, 1, entries.as_ptr() as usize);
        let s = read_slot_at(readable.as_ptr() as usize).unwrap();
        assert_eq!(s.turns, Some(vec![GameTurn { index: 1, flag: 2, maneuver: 4, side: 2 }]));
        // A count with a pointer no table is behind: the game's in the middle of replacing it, or the field moved.
        for table in [0, 0x10] {
            let unreadable = slot_in_memory(&points, 3, table);
            let s = read_slot_at(unreadable.as_ptr() as usize).unwrap();
            assert_eq!((s.points.len(), s.turns.clone()), (3, None));
            let RouteState::Ready(r) = route_state(Some(&s), &[], &RouteMap::default(), [0.0; 3]) else {
                panic!("the route was dropped")
            };
            assert_eq!((r.points.len(), r.turns), (3, None));
        }
    }

    #[test]
    fn a_slot_without_points_or_still_calculating_is_calculating_and_an_empty_one_is_none() {
        let dest = [5.0, 5.0, 0.0];
        assert_eq!(
            route_state(Some(&slot(&[], dest)), &[], &RouteMap::default(), dest),
            RouteState::Calculating { dest }
        );
        let calculating = Slot { calc: o::CALCULATING, ..slot(&[[0.0; 3], [1.0, 0.0, 0.0]], dest) };
        assert_eq!(route_state(Some(&calculating), &[], &RouteMap::default(), dest), RouteState::Calculating { dest });
        assert_eq!(route_state(Some(&Slot::default()), &[], &RouteMap::default(), dest), RouteState::None);
        assert_eq!(pick_slot(&[Slot::default(), slot(&[], dest), slot(&[[0.0; 3], [1.0, 0.0, 0.0]], dest)]), Some(2));
    }
}
