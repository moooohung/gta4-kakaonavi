//! Reads the `T` and `ROUTE` lines of PqpNavi.log back into frames and runs them through a fresh `Brain`,
//! so a drive logged in game, or one written by a test, replays exactly.

use crate::gps::{GameTurn, Slot, pick_slot, route_state};
use crate::map::RouteMap;
use crate::navi::{Brain, Car, Frame, VoiceChange, limit_of, road_of};
use pqpnavi_core::guide::{GuideConfig, Phrasebook, RoadPoint, Say, SpeedLimit, V3, Weather};
use std::collections::HashMap;

fn field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_whitespace().find_map(|w| w.strip_prefix(key)?.strip_prefix('='))
}

fn v3(s: &str) -> Option<V3> {
    let v: Vec<f32> = s.split(',').filter_map(|v| v.parse().ok()).collect();
    (v.len() == 3).then(|| [v[0], v[1], v[2]])
}

fn bracket<'a>(line: &'a str, key: &str) -> &'a str {
    let Some(start) = line.find(key) else { return "" };
    let rest = &line[start + key.len()..];
    &rest[..rest.find(']').unwrap_or(rest.len())]
}

fn hex_words<T>(s: &str, parse: impl Fn(&str) -> Option<T>) -> Vec<T> {
    s.split_whitespace().filter_map(parse).collect()
}

/// A `turns=` field: `?` for a table that could not be read, `[index:flag:maneuver:side ...]` for one that was;
/// None for a line written before the field existed. A malformed entry is an error.
fn parse_turns(line: &str) -> Result<Option<Vec<GameTurn>>, String> {
    let Some(text) = field(line, "turns") else { return Ok(None) };
    if text == "?" {
        return Ok(None);
    }
    if !text.starts_with('[') {
        return Err(format!("turns={text}: not ? or [...]"));
    }
    let key = "turns=[";
    let rest = &line[line.find(key).map_or(line.len(), |s| s + key.len())..];
    let Some(end) = rest.find(']') else { return Err("turns=[...: no closing ]".to_owned()) };
    rest[..end]
        .split_whitespace()
        .map(|w| {
            let v: Vec<u32> = w.split(':').map(|n| n.parse().ok()).collect::<Option<_>>().unwrap_or_default();
            match v[..] {
                [index, flag, maneuver, side] => Ok(GameTurn { index, flag, maneuver, side }),
                _ => Err(format!("turn entry {w:?}: not index:flag:maneuver:side")),
            }
        })
        .collect::<Result<_, _>>()
        .map(Some)
}

/// A `ROUTE` line: the slot it is for, the slot, the road at each point and what the map shows of the route. A line
/// some field of which is missing or malformed is an error.
pub fn parse_route(line: &str) -> Result<(usize, Slot, Vec<RoadPoint>, RouteMap), String> {
    let missing = |k: &str| format!("ROUTE line without a valid {k}");
    let num = |k| field(line, k).and_then(|v| v.parse::<u8>().ok()).ok_or_else(|| missing(k));
    let slot = Slot {
        state: num("state")?,
        active: num("active")?,
        calc: num("calc")?,
        dirty: num("dirty")?,
        dest: field(line, "dest").and_then(v3).ok_or_else(|| missing("dest"))?,
        remaining_m: field(line, "rem").and_then(|v| v.parse().ok()).ok_or_else(|| missing("rem"))?,
        points: bracket(line, "pts=[").split(';').filter_map(v3).collect(),
        turns: parse_turns(line)?,
    };
    let roads = hex_words(bracket(line, "road=["), road_of);
    let i = field(line, "slot").and_then(|v| v.parse().ok()).ok_or_else(|| missing("slot"))?;
    Ok((i, slot, roads, RouteMap::parse_log(line)?))
}

/// The frames of a log, each with the route its slots held at that tick; an error names the first `ROUTE` line
/// that does not parse.
pub fn parse(text: &str) -> Result<Vec<Frame>, String> {
    let mut slots: Vec<(Slot, Vec<RoadPoint>, RouteMap)> = vec![Default::default(); 4];
    let mut frames = Vec::new();
    for (n, line) in text.lines().enumerate() {
        match line.split_whitespace().next() {
            Some("ROUTE") => {
                let (i, slot, roads, map) = parse_route(line).map_err(|e| format!("line {}: {e}", n + 1))?;
                if i < slots.len() {
                    slots[i] = (slot, roads, map);
                }
            }
            Some("T") => {
                let tick = || {
                    let pos = v3(field(line, "pos")?)?;
                    let car = match field(line, "car")? {
                        "0" => None,
                        g => Some(Car {
                            guid: u32::from_str_radix(g, 16).ok()?,
                            personal: match field(line, "own")? {
                                "?" => None,
                                own => Some(own == "1"),
                            },
                        }),
                    };
                    let plain: Vec<Slot> = slots.iter().map(|s| s.0.clone()).collect();
                    let picked = pick_slot(&plain);
                    let flag = |k| field(line, k) == Some("1");
                    Some(Frame {
                        time_ms: field(line, "gt")?.parse().ok()?,
                        car,
                        pos,
                        heading_deg: field(line, "hdg")?.parse().ok()?,
                        speed: field(line, "spd")?.parse().ok()?,
                        route: match picked {
                            Some(i) => route_state(Some(&plain[i]), &slots[i].1, &slots[i].2, pos),
                            None => route_state(None, &[], &RouteMap::default(), pos),
                        },
                        weather: match (flag("fog"), flag("rain")) {
                            (true, _) => Weather::Fog,
                            (false, true) => Weather::Rain,
                            (false, false) => Weather::Clear,
                        },
                        // Logs before posted limits have `hw=`, the nearest node on a freeway.
                        limit: field(line, "lim").map_or(Some(SpeedLimit::setting(flag("hw"))), limit_of)?,
                        key: flag("key"),
                        paused: flag("pause"),
                    })
                };
                frames.extend(tick());
            }
            _ => {}
        }
    }
    Ok(frames)
}

#[derive(Default)]
pub struct Replayed {
    pub said: Vec<(u32, Say)>,
    pub dropped: Vec<(u32, Say)>,
    pub entered: Vec<(u32, VoiceChange)>,
    pub switched: Vec<(u32, VoiceChange)>,
}

/// Runs `frames` through a fresh brain with voices `books` installed (by id, in their sorted order).
pub fn replay(
    frames: &[Frame],
    config: GuideConfig,
    owned_voice: &str,
    books: &HashMap<String, Phrasebook>,
    random: fn(usize) -> usize,
) -> Replayed {
    let mut ids: Vec<String> = books.keys().cloned().collect();
    ids.sort();
    let mut brain = Brain::new(config, owned_voice, ids, random);
    let mut load = |id: &str| books.get(id).cloned();
    let mut r = Replayed::default();
    for f in frames {
        let out = brain.tick(f, &mut load);
        let t = f.time_ms;
        r.said.extend(out.say.map(|s| (t, s)));
        r.dropped.extend(out.dropped.into_iter().map(|s| (t, s)));
        r.entered.extend(out.entered.map(|v| (t, v)));
        r.switched.extend(out.switched.map(|v| (t, v)));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTE: &str = "ROUTE slot=0 state=4 active=1 calc=0 dirty=0 n=2 rev=0 dest=0.00,100.00,0.00 rem=100.0 \
                         pts=[0.00,0.00,0.00;0.00,100.00,0.00] nodes=[00000001 00000002] road=[0 0]";

    #[test]
    fn a_route_line_keeps_its_turn_table_or_its_absence() {
        let turns = |tail: &str| parse_route(&format!("{ROUTE} {tail}")).map(|r| r.1.turns);
        let entry = GameTurn { index: 1, flag: 2, maneuver: 4, side: 2 };
        assert_eq!(
            turns("turns=[1:2:4:2 1:1:7:0]"),
            Ok(Some(vec![entry, GameTurn { flag: 1, maneuver: 7, side: 0, ..entry }]))
        );
        assert_eq!(turns("turns=[]"), Ok(Some(Vec::new())));
        assert_eq!(turns("turns=?"), Ok(None));
        assert_eq!(parse_route(ROUTE).map(|r| r.1.turns), Ok(None));
    }

    #[test]
    fn limits_read_back_from_logs_before_and_after_posted_limits() {
        use pqpnavi_core::guide::RouteState;
        let limits = |log: &str| {
            let f = &parse(log).unwrap()[0];
            let RouteState::Ready(r) = &f.route else { panic!("no route") };
            (f.limit, r.roads.iter().map(|r| r.limit).collect::<Vec<_>>())
        };
        let route = |roads: &str| ROUTE.replace("state=4", "state=1").replace("road=[0 0]", &format!("road=[{roads}]"));
        let tick = "T gt=1 car=0 pos=0.00,0.00,0.00 hdg=0.0 spd=0.00 fog=0 rain=0";
        // Before: the nearest node on a freeway (hw=1) and route points on one (code bits 3 and 4).
        assert_eq!(
            limits(&format!("{}\n{tick} hw=1 key=0\n", route("18 8"))),
            (SpeedLimit::Highway, vec![Some(SpeedLimit::Highway), Some(SpeedLimit::City)])
        );
        // After: the limits the game posts, as frame_line and route_line write them.
        assert_eq!(
            limits(&format!("{}\n{tick} lim=17.875 key=0\n", route("C/26.8125 0"))),
            (SpeedLimit::Posted(17.875), vec![Some(SpeedLimit::Posted(26.8125)), None])
        );
    }

    #[test]
    fn a_malformed_turn_entry_rejects_the_line_and_the_log() {
        for tail in [
            "turns=[1:2:4]",
            "turns=[1:2:4:2:9]",
            "turns=[1:2:x:2]",
            "turns=[1:2:4:2 -1:2:4:2]",
            "turns=nope",
            "turns=[1:2:4:2",
        ] {
            assert!(parse_route(&format!("{ROUTE} {tail}")).is_err(), "accepted: {tail}");
        }
        let log = format!("T gt=1 car=0 pos=0.00,0.00,0.00 hdg=0.0 spd=0.00 fog=0 hw=0 key=0\n{ROUTE} turns=[1:2:4]\n");
        assert_eq!(parse(&log).map(|f| f.len()).map_err(|e| e.starts_with("line 2: ")), Err(true));
    }
}
