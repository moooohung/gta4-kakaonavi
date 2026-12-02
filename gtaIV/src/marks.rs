//! What Liberty City's road data proves at a GPS route's forks beyond a keep to one side: a branch that dips
//! under or climbs over another road, the level road beside such a branch, or one the route keeps straight on.
//! The guide says them with KakaoNavi's own phrases for them.

use crate::world::OtherRoad;
use navpack::Event;
use pqpnavi_core::guide::{
    CONTEXT_MERGE_M, Clock, Fork, GRADE_SEPARATION_M, GivenManeuver, JunctionGeometry, Maneuver, RAMP_RISE_M, Route,
    Side, Structure, cumulative, junction_groups, maneuvers,
};

/// A fork leads into the structure only this close before it: the guide drops the structure's own cue within
/// this distance of a cue into it.
const FORK_STRUCTURE_M: f32 = CONTEXT_MERGE_M;

/// How far road `d` bends from the approach of `g`, positive to the left.
fn bend(g: &JunctionGeometry, d: [f32; 2]) -> f32 {
    let a = g.approach();
    (a[0] * d[1] - a[1] * d[0]).atan2(a[0] * d[0] + a[1] * d[1]).to_degrees()
}

/// The structure the route's branch out of the junction group `group` goes into: it dips under or climbs over
/// another road within `FORK_STRUCTURE_M`, before any other junction.
fn branch_structure(route: &Route, cum: &[f32], group: &[usize]) -> Option<Structure> {
    let (p, last) = (&route.points, group[group.len() - 1]);
    let junction = |k: usize| route.roads.get(k).is_some_and(|r| r.junction);
    let end = (last + 1..p.len()).find(|&k| junction(k)).unwrap_or(p.len() - 1);
    route.crossings.iter().filter(|c| (last..end).contains(&c.seg)).find_map(|c| {
        let (a, b) = (p[c.seg], p[c.seg + 1]);
        if cum[c.seg] + (cum[c.seg + 1] - cum[c.seg]) * c.t - cum[last] > FORK_STRUCTURE_M {
            return None;
        }
        let z = a[2] + (b[2] - a[2]) * c.t;
        let fork_z = p[last][2];
        if c.z - z >= GRADE_SEPARATION_M && fork_z - z >= RAMP_RISE_M {
            Some(Structure::Underpass)
        } else if z - c.z >= GRADE_SEPARATION_M && z - fork_z >= RAMP_RISE_M {
            Some(Structure::Overpass)
        } else {
            None
        }
    })
}

/// The structure the other road `road` out of a fork goes into: it dips under or climbs over another road within
/// `FORK_STRUCTURE_M` of the fork, before its next junction.
fn other_structure(road: &OtherRoad) -> Option<Structure> {
    let n = &road.nodes;
    let fork_z = n.first()?.0[2];
    let cum = cumulative(&n.iter().map(|p| p.0).collect::<Vec<_>>());
    road.crossings.iter().find_map(|&(i, t, other_z)| {
        let (a, b) = (n.get(i)?.0, n.get(i + 1)?.0);
        if cum[i] + (cum[i + 1] - cum[i]) * t > FORK_STRUCTURE_M {
            return None;
        }
        let z = a[2] + (b[2] - a[2]) * t;
        if other_z - z >= GRADE_SEPARATION_M && fork_z - z >= RAMP_RISE_M {
            Some(Structure::Underpass)
        } else if z - other_z >= GRADE_SEPARATION_M && z - fork_z >= RAMP_RISE_M {
            Some(Structure::Overpass)
        } else {
            None
        }
    })
}

/// The fork maneuvers the route's roads prove, in place of a keep to one side: the branch on that side goes
/// under or over another road ("왼쪽 지하차도로 진입하세요"); the route's branch stays level while the other one
/// (`others`, the roads out of the route's junction groups it does not take) goes under or over another road, so
/// the route takes the road beside it ("왼쪽 고가도로 옆길입니다"); or, where the junction's roads were read, another
/// road splits off and the route's road carries on at 12 o'clock, so the route keeps straight on its branch
/// ("왼쪽 직진입니다").
pub fn given(route: &Route, others: &[OtherRoad]) -> Vec<GivenManeuver> {
    let groups = junction_groups(route);
    let cum = cumulative(&route.points);
    maneuvers(route, |_| true)
        .into_iter()
        .filter_map(|m| {
            let side = match m.event {
                Event::KeepLeft => Side::Left,
                Event::KeepRight => Side::Right,
                _ => return None,
            };
            let g = groups.iter().position(|g| g.contains(&m.index))?;
            let beside = || others.iter().filter(|r| r.first == groups[g][0]).find_map(other_structure);
            let maneuver = match (branch_structure(route, &cum, &groups[g]), beside()) {
                (Some(structure), _) => Maneuver::Fork(structure, Fork::Into(side)),
                (None, Some(structure)) => Maneuver::Fork(structure, Fork::Beside(side)),
                (None, None) => {
                    let roads = route.junctions.get(g)?;
                    let ahead = Clock::from_turn_deg(bend(roads, roads.selected())).hour() == 12;
                    ahead.then_some(Maneuver::Straight(side))?
                }
            };
            Some(GivenManeuver { index: m.index, maneuver })
        })
        .collect()
}
