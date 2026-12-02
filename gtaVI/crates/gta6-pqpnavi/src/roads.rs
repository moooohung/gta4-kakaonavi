//! The road under the GPS route and under the car, from the road graph of the regions the game has streamed in.
//! The slot keeps no usable node per route point (`+0x122C0` read zero in every suite run), so each point is
//! matched to a car node by place: the GPS draws its points on the nodes, moved sideways into a lane, and cuts
//! the corners of junctions (evidence 7.8).

use crate::mem::Image;
use crate::offsets::path as p;
use crate::world;
pub use crate::world::{Link, Node};
use pqpnavi_core::guide::{RoadPoint, V3, dist2d};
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
/// before. Of the car nodes within `MATCH_M` in plan view and `MATCH_DZ_M` in height, the nearest, if it is
/// `prev` or `prev` leads to it; else the nearest `prev` leads to, if any. Where the GPS cuts a junction's
/// corner, the point between the roads in and out so lands on the junction the route passes rather than on the
/// road beyond it, which `prev` does not lead to.
pub fn next_node<'a>(nodes: impl IntoIterator<Item = &'a Node>, at: V3, prev: Option<&Node>) -> Option<&'a Node> {
    let reach: Vec<(f32, &Node)> = nodes
        .into_iter()
        .filter(|n| car_node(n) && (n.pos[2] - at[2]).abs() <= MATCH_DZ_M)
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
/// links meet, fast and a highway street on a freeway node, and the lanes of the link from the node before; an
/// unmatched point is unknown road. Two points on one node share the lanes.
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
        let freeway = n.class == p::FREEWAY_CLASS;
        out.push(RoadPoint {
            junction: n.link_count >= p::JUNCTION_MIN_LINKS,
            fast: freeway,
            tunnel: false,
            lanes,
            highway: freeway.then_some(true),
        });
    }
    out
}

/// The regions within `MATCH_M` of `at` in plan view.
fn around(at: V3) -> Vec<u32> {
    let mut out: Vec<u32> = [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]]
        .iter()
        .filter_map(|s| world::region_at([at[0] + s[0] * MATCH_M, at[1] + s[1] * MATCH_M, 0.0]))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The nodes of the regions some points need, each region read once; None for one not streamed in.
struct Regions(HashMap<u32, Option<Vec<Node>>>);

impl Regions {
    fn read(img: &Image, points: &[V3]) -> Regions {
        let mut read = HashMap::new();
        for &at in points {
            for r in around(at) {
                read.entry(r).or_insert_with(|| world::region_nodes_bare(img, r));
            }
        }
        Regions(read)
    }

    fn complete(&self) -> bool {
        self.0.values().all(Option::is_some)
    }

    fn next_node(&self, at: V3, prev: Option<&Node>) -> Option<&Node> {
        next_node(around(at).iter().filter_map(|r| self.0.get(r)?.as_ref()).flatten(), at, prev)
    }

    /// The node each of `points` lies on, with its links from `read_links` (a node whose links it cannot read is
    /// kept without them), and whether every matched node's links were read.
    fn match_points(
        &self,
        points: &[V3],
        mut read_links: impl FnMut(&Node) -> Option<Node>,
    ) -> (Vec<Option<Node>>, bool) {
        let mut linked: HashMap<u32, Option<Node>> = HashMap::new();
        let mut all_read = true;
        let mut nodes: Vec<Option<Node>> = Vec::with_capacity(points.len());
        for &at in points {
            let prev = nodes.last().and_then(Option::as_ref);
            let node = self.next_node(at, prev).map(|n| {
                let read = linked.entry(n.addr).or_insert_with(|| read_links(n));
                all_read &= read.is_some();
                read.clone().unwrap_or_else(|| n.clone())
            });
            nodes.push(node);
        }
        (nodes, all_read)
    }
}

/// The node each of `points` lies on, with its links (None: no car node near, or its region not streamed in),
/// and whether every region the points need and every matched node's links were read.
pub fn match_route(img: &Image, points: &[V3]) -> (Vec<Option<Node>>, bool) {
    let regions = Regions::read(img, points);
    let (nodes, linked) = regions.match_points(points, |n| world::with_links(img, n.clone()));
    (nodes, regions.complete() && linked)
}

/// Whether the car node nearest `pos` is a freeway's.
pub fn on_freeway(img: &Image, pos: V3) -> bool {
    Regions::read(img, &[pos]).next_node(pos, None).is_some_and(|n| n.class == p::FREEWAY_CLASS)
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
        assert_eq!(
            roads.iter().map(|r| r.highway).collect::<Vec<_>>(),
            [None, None, Some(true), Some(true), None, None]
        );
        // Lanes of the link from the node before; none at the start, after a gap or without a link.
        assert_eq!(roads.iter().map(|r| r.lanes).collect::<Vec<_>>(), [0, 1, 3, 3, 0, 0]);
    }

    #[test]
    fn a_node_whose_links_cannot_be_read_leaves_the_route_incomplete_so_it_is_read_again() {
        let bare = |addr, y| node(addr, [0.0, y, 0.0], 2, 2, &[]);
        let region = world::region_at([0.0; 3]).unwrap();
        let regions = Regions(HashMap::from([(region, Some(vec![bare(1, 0.0), bare(2, 100.0)]))]));
        let points = [[0.0, 0.0, 0.0], [0.0, 100.0, 0.0]];
        let with_link = |n: &Node| Some(node(n.addr, n.pos, 2, 2, &[(n.addr + 1, 2)]));
        let (nodes, all_read) = regions.match_points(&points, with_link);
        assert!(all_read);
        assert_eq!(road_points(&nodes)[1].lanes, 2);
        // Node 1's links fail to read: both points keep their node, without the lanes it would give.
        let (nodes, all_read) = regions.match_points(&points, |n| with_link(n).filter(|n| n.addr != 1));
        assert!(!all_read);
        assert_eq!(nodes.iter().map(|n| n.as_ref().map(|n| n.addr)).collect::<Vec<_>>(), [Some(1), Some(2)]);
        assert_eq!(road_points(&nodes)[1].lanes, 0);
    }
}
