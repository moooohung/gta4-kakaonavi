//! GTA IV's train tracks, from `common/data/paths/Tracks*.dat` (a point count, then one `x y z flag` line per
//! point of the track), for the level crossings of a route: where its road links cross a track at the height
//! of the road. examples/nodescan.rs found the same-height crossings with these files and thresholds.

use crate::world::plan_cross;
use pqpnavi_core::guide::V3;
use pqpnavi_core::log;
use std::collections::HashMap;
use std::path::Path;

/// A track this close in height to the road it crosses is at the road's level; bridges and cuttings differ more.
const LEVEL_M: f32 = 2.5;
const CELL_M: f32 = 50.0;

fn cell(x: f32, y: f32) -> (i32, i32) {
    ((x / CELL_M).floor() as i32, (y / CELL_M).floor() as i32)
}

/// The track segments, on a grid for crossing tests.
#[derive(Default)]
pub struct Rails {
    segments: Vec<(V3, V3)>,
    grid: HashMap<(i32, i32), Vec<usize>>,
}

/// The points of one track file.
pub fn parse(text: &str) -> Vec<V3> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let v: Vec<f32> = l.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
            (v.len() == 3).then(|| [v[0], v[1], v[2]])
        })
        .collect()
}

impl Rails {
    /// The tracks of the files in the game's paths directory `dir`; the planes' tracks are not railways.
    pub fn load(dir: &Path) -> Rails {
        let mut tracks = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.starts_with("tracks") && !name.contains("plane") {
                match std::fs::read_to_string(entry.path()) {
                    Ok(text) => tracks.push(parse(&text)),
                    Err(e) => log!("tracks {}: {e}", entry.path().display()),
                }
            }
        }
        let rails = Rails::from_tracks(&tracks);
        log!("tracks: {} segments in {} files from {}", rails.segments.len(), tracks.len(), dir.display());
        rails
    }

    pub fn from_tracks(tracks: &[Vec<V3>]) -> Rails {
        let mut rails = Rails::default();
        for (a, b) in tracks.iter().flat_map(|t| t.windows(2).map(|w| (w[0], w[1]))) {
            let i = rails.segments.len();
            rails.segments.push((a, b));
            let (ca, cb) = (cell(a[0], a[1]), cell(b[0], b[1]));
            for gx in ca.0.min(cb.0)..=ca.0.max(cb.0) {
                for gy in ca.1.min(cb.1)..=ca.1.max(cb.1) {
                    rails.grid.entry((gx, gy)).or_default().push(i);
                }
            }
        }
        rails
    }

    /// Where the road from `a` to `b` crosses a track at its own level, in order from `a`.
    pub fn level_crossings(&self, a: V3, b: V3) -> Vec<V3> {
        let (ca, cb) = (cell(a[0], a[1]), cell(b[0], b[1]));
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<(f32, V3)> = Vec::new();
        for gx in ca.0.min(cb.0)..=ca.0.max(cb.0) {
            for gy in ca.1.min(cb.1)..=ca.1.max(cb.1) {
                for &i in self.grid.get(&(gx, gy)).into_iter().flatten() {
                    let (c, d) = self.segments[i];
                    if !seen.insert(i) {
                        continue;
                    }
                    let Some((t, u)) = plan_cross(a, b, c, d) else { continue };
                    let road = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
                    if (c[2] + (d[2] - c[2]) * u - road[2]).abs() < LEVEL_M {
                        out.push((t, road));
                    }
                }
            }
        }
        out.sort_by(|x, y| x.0.total_cmp(&y.0));
        out.into_iter().map(|(_, p)| p).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_road_crosses_a_track_at_its_level_only() {
        let text = "3\n0 -50 10.5 0\n0 0 11 0 \n0 50 20 0\n";
        let rails = Rails::from_tracks(&[parse(text)]);
        assert_eq!(rails.level_crossings([-40.0, -20.0, 10.0], [40.0, -20.0, 10.0]), [[0.0, -20.0, 10.0]]);
        // Where the track is 8 m above the road, the road passes under it.
        assert!(rails.level_crossings([-40.0, 40.0, 10.0], [40.0, 40.0, 10.0]).is_empty());
        assert!(rails.level_crossings([10.0, -20.0, 10.0], [40.0, -20.0, 10.0]).is_empty());
    }

    #[test]
    fn crossings_of_two_tracks_come_in_order_along_the_road() {
        let track = |x| vec![[x, -10.0, 0.0], [x, 10.0, 0.0]];
        let rails = Rails::from_tracks(&[track(60.0), track(20.0)]);
        let xs: Vec<f32> =
            rails.level_crossings([0.0, 0.0, 0.0], [100.0, 0.0, 0.0]).iter().map(|p| p[0].round()).collect();
        assert_eq!(xs, [20.0, 60.0]);
    }
}
