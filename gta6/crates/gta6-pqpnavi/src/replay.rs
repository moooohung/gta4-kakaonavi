//! Reads the `T` and `ROUTE` lines of PqpNavi.log back into frames and runs them through a fresh `Brain`,
//! so a drive logged in game, or one written by a test, replays exactly.

use crate::gps::{GameTurn, Slot, pick_slot, route_state};
use crate::navi::{Brain, Car, Frame, VoiceChange, road_of};
use pqpnavi_core::guide::{GuideConfig, Phrasebook, RoadPoint, Say, V3};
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

pub fn parse_route(line: &str) -> Option<(usize, Slot, Vec<RoadPoint>)> {
    let num = |k| field(line, k)?.parse::<u8>().ok();
    let slot = Slot {
        state: num("state")?,
        active: num("active")?,
        calc: num("calc")?,
        dirty: num("dirty")?,
        dest: v3(field(line, "dest")?)?,
        remaining_m: field(line, "rem")?.parse().ok()?,
        points: bracket(line, "pts=[").split(';').filter_map(v3).collect(),
        nodes: hex_words(bracket(line, "nodes=["), |w| u32::from_str_radix(w, 16).ok()),
        turns: hex_words(bracket(line, "turns=["), |w| {
            let v: Vec<u32> = w.split(':').map(|n| n.parse().ok()).collect::<Option<_>>()?;
            let [index, flag, maneuver, side] = v[..] else { return None };
            Some(GameTurn { index, flag, maneuver, side })
        }),
    };
    let roads = hex_words(bracket(line, "road=["), |w| u16::from_str_radix(w, 16).ok().map(road_of));
    Some((field(line, "slot")?.parse().ok()?, slot, roads))
}

/// The frames of a log, each with the route its slots held at that tick.
pub fn parse(text: &str) -> Vec<Frame> {
    let mut slots: Vec<(Slot, Vec<RoadPoint>)> = vec![Default::default(); 4];
    let mut frames = Vec::new();
    for line in text.lines() {
        match line.split_whitespace().next() {
            Some("ROUTE") => {
                if let Some((i, slot, roads)) = parse_route(line).filter(|r| r.0 < slots.len()) {
                    slots[i] = (slot, roads);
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
                        route: route_state(picked.map(|i| &plain[i]), picked.map_or(&[], |i| &slots[i].1), pos),
                        foggy: flag("fog"),
                        highway: flag("hw"),
                        key: flag("key"),
                    })
                };
                frames.extend(tick());
            }
            _ => {}
        }
    }
    frames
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
