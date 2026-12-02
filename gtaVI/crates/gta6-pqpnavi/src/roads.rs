//! The road under the GPS route and under the car, from the road graph of the regions the game has streamed in.
//! The slot keeps no usable node per route point (`+0x122C0` read zero in every suite run), so each point is
//! matched to a car node by place: the GPS draws its points on the nodes, moved sideways into a lane, and cuts
//! the corners of junctions (evidence 7.8).

use crate::map::Graph;
use crate::mem::Image;
use crate::offsets::path as p;
use crate::world;
pub use crate::world::{Link, Node};
use pqpnavi_core::guide::{RoadPoint, SpeedLimit, V3, dist2d};
use std::collections::HashMap;

/// The farthest a route point lies from its node in plan view: up to 13 m on the widest roads, and up to 16 m
/// from the junction whose corner it cuts (evidence 7.8).
pub const MATCH_M: f32 = 20.0;
/// A node this far above or below a point is on another level: the guide's grade separation.
pub const MATCH_DZ_M: f32 = 4.0;

/// A node cars drive: not a footpath, a boat route or closed.
pub fn car_node(n: &Node) -> bool {
    n.flags & (p::NODE_FOOTPATH | p::NODE_WATER | p::NODE_BLOCKED) == 0
}

/// The node of `nodes` a route point at `at` lies on, when `prev` (read with its links) is the node of the point
/// before. Of the car nodes off the railway within `MATCH_M` in plan view and `MATCH_DZ_M` in height, the nearest,
/// if it is `prev` or `prev` leads to it; else the nearest `prev` leads to, if any. Where the GPS cuts a junction's
/// corner, the point between the roads in and out so lands on the junction the route passes rather than on the
/// road beyond it, which `prev` does not lead to.
pub fn next_node<'a>(nodes: impl IntoIterator<Item = &'a Node>, at: V3, prev: Option<&Node>) -> Option<&'a Node> {
    let reach: Vec<(f32, &Node)> = nodes
        .into_iter()
        .filter(|n| car_node(n) && n.class != p::RAIL_CLASS && (n.pos[2] - at[2]).abs() <= MATCH_DZ_M)
        .map(|n| (dist2d(n.pos, at), n))
        .filter(|&(d, _)| d <= MATCH_M)
        .collect();
    let linked = |n: &Node| prev.is_some_and(|p| p.links.iter().any(|l| l.to == n.addr && l.lanes_forward > 0));
    let nearest = |only_linked: bool| {
        let c = reach.iter().filter(|(_, n)| !only_linked || linked(n));
        c.min_by(|a, b| a.0.total_cmp(&b.0)).map(|&(_, n)| n)
    };
    let closest = nearest(false)?;
    if prev.is_some_and(|p| p.addr == closest.addr) || linked(closest) {
        return Some(closest);
    }
    nearest(true).or(Some(closest))
}

/// The road at each route point from the node it matched, read with its links: a junction where three or more
/// links meet, fast on a freeway node, the node's tunnel flag and posted speed limit, and the lanes of the link
/// from the node before; an unmatched point is unknown road. Two points on one node share the lanes.
pub fn road_points(nodes: &[Option<Node>]) -> Vec<RoadPoint> {
    let mut out: Vec<RoadPoint> = Vec::with_capacity(nodes.len());
    for (i, n) in nodes.iter().enumerate() {
        let Some(n) = n else {
            out.push(RoadPoint::default());
            continue;
        };
        let lanes = match i.checked_sub(1).and_then(|j| nodes[j].as_ref()) {
            Some(prev) if prev.addr == n.addr => out[i - 1].lanes,
            Some(prev) => prev.links.iter().find(|l| l.to == n.addr).map_or(0, |l| l.lanes_forward),
            None => 0,
        };
        out.push(RoadPoint {
            junction: n.link_count >= p::JUNCTION_MIN_LINKS,
            fast: n.class == p::FREEWAY_CLASS,
            tunnel: n.flags & p::NODE_TUNNEL != 0,
            lanes,
            limit: Some(limit_of(n)),
            ..RoadPoint::default()
        });
    }
    out
}

/// The regions within `r` of `at` in plan view.
fn around(at: V3, r: f32) -> Vec<u32> {
    let mut out: Vec<u32> = [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]]
        .iter()
        .filter_map(|s| world::region_at([at[0] + s[0] * r, at[1] + s[1] * r, 0.0]))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// A region's nodes without their links, and its link array (`world::region_whole`).
pub type Region = (Vec<Node>, Vec<Link>);

/// The road graph of the game's memory, each region read whole through `read` the first time a node of it is wanted.
/// It stays complete while every region wanted was streamed in and every node's links lay in its region's links.
pub struct Live<F> {
    read: F,
    regions: HashMap<u32, Option<Region>>,
    complete: bool,
}

impl<F: FnMut(u32) -> Option<Region>> Live<F> {
    pub fn new(read: F) -> Live<F> {
        Live { read, regions: HashMap::new(), complete: true }
    }

    pub fn complete(&self) -> bool {
        self.complete
    }

    fn region(&mut self, r: u32) -> Option<&Region> {
        let read = &mut self.read;
        let region = self.regions.entry(r).or_insert_with(|| read(r)).as_ref();
        self.complete &= region.is_some();
        region
    }
}

impl<F: FnMut(u32) -> Option<Region>> Graph for Live<F> {
    fn node(&mut self, addr: u32) -> Option<Node> {
        let (nodes, links) = self.region(addr & 0xFFFF)?;
        let node = world::linked(nodes.get((addr >> 16) as usize)?.clone(), links);
        self.complete &= node.is_some();
        node
    }

    fn near(&mut self, at: V3, r: f32) -> Vec<Node> {
        let mut out = Vec::new();
        let mut all_linked = true;
        for reg in around(at, r) {
            let Some((nodes, links)) = self.region(reg) else { continue };
            for n in nodes.iter().filter(|n| dist2d(n.pos, at) <= r) {
                let node = world::linked(n.clone(), links);
                all_linked &= node.is_some();
                out.extend(node);
            }
        }
        self.complete &= all_linked;
        out
    }
}

/// The node each of `points` lies on, with its links; None where no car node is near or its region is not
/// streamed in.
pub fn match_route(g: &mut impl Graph, points: &[V3]) -> Vec<Option<Node>> {
    let mut nodes: Vec<Option<Node>> = Vec::with_capacity(points.len());
    for &at in points {
        let near = g.near(at, MATCH_M);
        let node = next_node(&near, at, nodes.last().and_then(Option::as_ref)).cloned();
        nodes.push(node);
    }
    nodes
}

/// The speed limit of node `n`'s street: its posted limit on a public road class, else the city setting, as
/// also where the posted limit does not read as a speed.
pub fn limit_of(n: &Node) -> SpeedLimit {
    let ms = n.speed_limit;
    match n.class <= p::POSTED_CLASS_MAX && ms.is_finite() && ms > 0.0 {
        true => SpeedLimit::Posted(ms),
        false => SpeedLimit::City,
    }
}

/// The speed limit of the car node nearest `pos`; the city setting where no car node is near.
pub fn limit_at(img: &Image, pos: V3) -> SpeedLimit {
    let near = Live::new(|r| world::region_whole(img, r)).near(pos, MATCH_M);
    next_node(&near, pos, None).map_or(SpeedLimit::City, limit_of)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(addr: u32, pos: V3, class: u8, link_count: u8, links: &[(u32, u8)]) -> Node {
        let links = links.iter().map(|&(to, lanes_forward)| Link { to, flags: 0, lanes_forward }).collect();
        Node { addr, pos, class, link_count, links, ..Node::default() }
    }

    #[test]
    fn a_point_takes_the_nearest_car_node_on_its_level_within_reach() {
        let road = node(1, [0.0, 0.0, 10.0], 2, 2, &[]);
        let footpath = Node { flags: p::NODE_FOOTPATH, ..node(2, [1.0, 0.0, 10.0], 9, 2, &[]) };
        let below = node(3, [0.5, 0.0, 3.0], 0, 2, &[]);
        let nodes = [road.clone(), footpath, below];
        let at = |p: V3| next_node(&nodes, p, None).map(|n| n.addr);
        // A lane offset to the side of the road's node, above a freeway and next to a footpath.
        assert_eq!(at([2.0, 0.0, 10.2]), Some(1));
        assert_eq!(at([0.5, 0.0, 3.1]), Some(3));
        assert_eq!(at([MATCH_M + 1.0, 0.0, 10.0]), None);
    }

    #[test]
    fn a_point_cutting_a_junction_corner_stays_on_the_junction_the_route_passes() {
        // The road in ends at junction 2, whose roads out lead to 3 and on; the GPS point between the road in
        // and road 3 lies nearer node 3.
        let road_in = node(1, [0.0, 0.0, 0.0], 2, 2, &[(2, 1)]);
        let junction = node(2, [0.0, 20.0, 0.0], 2, 4, &[(1, 1), (3, 1), (4, 1), (5, 1)]);
        let out = node(3, [12.0, 22.0, 0.0], 2, 2, &[(2, 1)]);
        let nodes = [road_in.clone(), junction, out];
        let corner = [9.0, 17.0, 0.0];
        assert_eq!(next_node(&nodes, corner, Some(&road_in)).map(|n| n.addr), Some(2));
        assert_eq!(next_node(&nodes, corner, None).map(|n| n.addr), Some(3));
    }

    #[test]
    fn roads_mark_junctions_freeways_and_the_lanes_leading_in() {
        let nodes = [
            Some(node(1, [0.0; 3], 2, 2, &[(2, 1)])),
            Some(node(2, [0.0, 20.0, 0.0], 2, 3, &[(1, 1), (3, 3), (9, 1)])),
            Some(node(3, [0.0, 40.0, 0.0], 0, 2, &[(4, 3)])),
            Some(node(3, [0.0, 45.0, 0.0], 0, 2, &[(4, 3)])),
            None,
            Some(node(5, [0.0, 80.0, 0.0], 2, 2, &[])),
        ];
        let roads = road_points(&nodes);
        assert_eq!(roads.iter().map(|r| r.junction).collect::<Vec<_>>(), [false, true, false, false, false, false]);
        assert_eq!(roads.iter().map(|r| r.fast).collect::<Vec<_>>(), [false, false, true, true, false, false]);
        // Lanes of the link from the node before; none at the start, after a gap or without a link.
        assert_eq!(roads.iter().map(|r| r.lanes).collect::<Vec<_>>(), [0, 1, 3, 3, 0, 0]);
    }

    #[test]
    fn an_alley_posted_10_mph_and_an_unreadable_limit_get_the_city_setting() {
        let limit = |class, ms| limit_of(&Node { speed_limit: ms, ..node(1, [0.0; 3], class, 2, &[]) });
        assert_eq!(limit(2, 17.875), SpeedLimit::Posted(17.875));
        assert_eq!(limit(7, 4.47), SpeedLimit::City);
        assert_eq!(limit(2, 0.0), SpeedLimit::City);
        assert_eq!(limit(2, f32::NAN), SpeedLimit::City);
    }

    #[test]
    fn a_node_whose_links_lie_outside_its_regions_links_leaves_the_route_incomplete_so_it_is_read_again() {
        let points = [[256.0, 256.0, 0.0], [256.0, 356.0, 0.0]];
        let region = world::region_at(points[0]).unwrap();
        let addr = |index: u32| index << 16 | region;
        let bare = |index, at: V3, link_base| Node { link_base, ..node(addr(index), at, 2, 1, &[]) };
        let links = vec![Link { to: addr(1), flags: 0, lanes_forward: 2 }];
        // A region whose node 1 has its one link at `base`.
        let read = |base: i16| {
            let region_data = (vec![bare(0, points[0], 0), bare(1, points[1], base)], links.clone());
            move |r: u32| (r == region).then(|| region_data.clone())
        };
        let mut live = Live::new(read(0));
        let nodes = match_route(&mut live, &points);
        assert!(live.complete());
        assert_eq!(road_points(&nodes)[1].lanes, 2);
        // Node 1's link lies past the region's one link: its point gets no node, and the route is read again.
        let mut live = Live::new(read(1));
        let nodes = match_route(&mut live, &points);
        assert!(!live.complete());
        assert_eq!(nodes.iter().map(|n| n.as_ref().map(|n| n.addr)).collect::<Vec<_>>(), [Some(addr(0)), None]);
    }
}
