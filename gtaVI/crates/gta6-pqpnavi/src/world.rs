//! The player, the car, the weather and the path network, read by pointer traversal only: the worker thread
//! never calls into the game.

use crate::mem::{self, Image};
use crate::offsets::{path as p, pause as pz, ped, vehicle as veh, weather as w};
use pqpnavi_core::guide::{self, V3, dist2d};

#[derive(Clone, Debug)]
pub struct Vehicle {
    pub ptr: usize,
    pub guid: u32,
    pub pos: V3,
    /// Right, forward and up rows of the entity matrix.
    pub axes: [V3; 3],
    /// Diagnostic only: no runtime discriminator has both a personal and a street observation.
    pub personal: Option<bool>,
    /// CEntity+0xE8; 0x20843F0 tests bits 19..21 for POPTYPE_MISSION.
    pub population_flags: Option<u32>,
    pub mission_entity: Option<bool>,
    /// 0x3C2FD39 extracts bits 18..21; 0x3C2FD60 decrements and maps raw 1..8.
    pub population_type: Option<u8>,
}

#[derive(Clone, Debug)]
pub struct Player {
    pub ped: usize,
    pub guid: u32,
    pub pos: V3,
    pub vehicle: Option<Vehicle>,
}

/// The ped's component `component` (0x4DD7540, 0x4FA1860).
fn ped_component(img: &Image, guid: u32, component: usize) -> Option<usize> {
    if guid & ped::GUID_TYPE_MASK != ped::GUID_TYPE_PED {
        return None;
    }
    let stride = mem::read::<u32>(img.at(ped::COMPONENT_STRIDE))?;
    let indices = mem::ptr(img.at(ped::COMPONENT_INDICES))?;
    let slot = ((guid & ped::GUID_INDEX_MASK).wrapping_mul(stride)).wrapping_add(component as u32);
    let index = mem::read::<u16>(indices + slot as usize * 2)?;
    if index == 0xFFFF {
        return None;
    }
    let storage = mem::ptr(img.at(ped::COMPONENT_POOL))? + component * ped::POOL_ENTRY;
    let size = mem::read::<usize>(storage + 8)?;
    Some(mem::ptr(storage)? + index as usize * size)
}

pub fn vehicle_component(img: &Image, guid: u32) -> Option<usize> {
    ped_component(img, guid, ped::VEHICLE_COMPONENT)
}

/// Whether the ped is marked as one that cannot be dragged out of a vehicle.
pub fn no_drag_out(img: &Image, guid: u32) -> Option<bool> {
    let comp = ped_component(img, guid, ped::DRAG_COMPONENT)?;
    Some(mem::read::<u64>(comp + ped::NO_DRAG_OUT)? & ped::NO_DRAG_OUT_BIT != 0)
}

/// The car the ped is in (0x4DD7510).
pub fn vehicle_of(img: &Image, guid: u32) -> Option<usize> {
    let comp = vehicle_component(img, guid)?;
    (mem::read::<u8>(comp + ped::IN_VEHICLE)? & ped::IN_VEHICLE_BIT != 0)
        .then(|| mem::ptr(comp + ped::VEHICLE))
        .flatten()
}

/// The car the ped is in, else the one it last drove, as `GET_PLAYERS_LAST_VEHICLE` (0x4AB1610) finds it.
pub fn last_vehicle(img: &Image, guid: u32) -> Option<Vehicle> {
    let ptr = match vehicle_of(img, guid) {
        Some(v) => v,
        None => mem::ptr(vehicle_component(img, guid)? + ped::LAST_VEHICLE)?,
    };
    vehicle(img, ptr)
}

/// The model key of an entity's model.
pub fn model_key(entity: usize) -> Option<u64> {
    mem::read::<u64>(mem::ptr(entity + veh::MODEL_INFO)? + veh::MODEL_KEY)
}

/// The ped in the car's driver seat: Some(None) when the seat is empty, None when it cannot be read.
pub fn driver(img: &Image, car_guid: u32) -> Option<Option<usize>> {
    let handle = driver_handle(img, car_guid)?;
    if handle == veh::SEAT_EMPTY {
        return Some(None);
    }
    let pool = mem::ptr(img.at(veh::OCCUPANT_POOL))?;
    let index = handle & veh::HANDLE_INDEX;
    let slot = mem::read::<u32>(mem::ptr(pool + veh::POOL_SLOTS)? + index as usize * 4)?;
    let allocated = !slot & mem::read::<u32>(pool + veh::POOL_MASK)? == 0;
    if !allocated || slot & veh::SLOT_GENERATION != handle & veh::HANDLE_GENERATION {
        return None;
    }
    let size = mem::read::<u32>(pool + veh::POOL_SIZE)? as usize;
    Some(Some(mem::ptr(pool + veh::POOL_STORAGE)? + index as usize * size))
}

/// The handle of whoever sits in the car's driver seat, `SEAT_EMPTY` when no one does.
pub fn driver_handle(img: &Image, car_guid: u32) -> Option<u32> {
    let kind = ((car_guid >> veh::GUID_TYPE_SHIFT) & veh::GUID_TYPE_BITS) as usize;
    let table = img.at(veh::COMPONENT_TYPES + kind * veh::COMPONENT_TYPE_SIZE);
    let slots = mem::read::<u32>(table + veh::TYPE_SLOTS).filter(|&s| s != 0)?;
    let slot = mem::read::<u8>(table + veh::TYPE_SEAT_SLOT).filter(|&s| s != 0xFF)? as u32;
    let at = (car_guid & ped::GUID_INDEX_MASK).wrapping_mul(slots).wrapping_add(slot);
    let index = mem::read::<u16>(mem::ptr(table + veh::TYPE_INDICES)? + at as usize * 2).filter(|&i| i != 0xFFFF)?;
    let pool = mem::ptr(table + veh::TYPE_POOLS)? + slot as usize * 0x10;
    let seats = mem::ptr(pool)? + index as usize * mem::read::<usize>(pool + 8)?;
    mem::read::<u32>(seats + veh::SEAT_HANDLES)
}

/// Plate text from component 0x3B +0x508, the Ganado's observed `J26 4B7` field.
pub fn plate_text(img: &Image, guid: u32) -> Option<String> {
    let component = vehicle_components_slot(img, guid, 0x3B)?;
    let mut bytes = [0u8; 8];
    mem::read_bytes(component + 0x508, &mut bytes).then(|| {
        String::from_utf8_lossy(&bytes).trim_matches(['\0', ' ']).to_owned()
    }).filter(|s| !s.is_empty())
}

fn vehicle_components_slot(img: &Image, guid: u32, wanted: usize) -> Option<usize> {
    let kind = ((guid >> veh::GUID_TYPE_SHIFT) & veh::GUID_TYPE_BITS) as usize;
    let table = img.at(veh::COMPONENT_TYPES + kind * veh::COMPONENT_TYPE_SIZE);
    let slots = mem::read::<u32>(table + veh::TYPE_SLOTS)?;
    let at = (guid & ped::GUID_INDEX_MASK).wrapping_mul(slots).wrapping_add(wanted as u32);
    let index = mem::read::<u16>(mem::ptr(table + veh::TYPE_INDICES)? + at as usize * 2).filter(|&i| i != 0xFFFF)?;
    let pool = mem::ptr(table + veh::TYPE_POOLS)? + wanted * 0x10;
    Some(mem::ptr(pool)? + index as usize * mem::read::<usize>(pool + 8)?)
}

/// An entity's position row: x, y, z within its 32 m cell, then the cell's x and y index.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Located {
    pub local: V3,
    pub cell: [i16; 2],
}

impl Located {
    /// The row as the game stores it at `+0x70..+0x80`: three f32, then two i16 in the w lane.
    fn from_row(row: [u32; 4]) -> Option<Located> {
        let local = [row[0], row[1], row[2]].map(f32::from_bits);
        local
            .iter()
            .all(|c| c.is_finite())
            .then_some(Located { local, cell: [row[3] as u16 as i16, (row[3] >> 16) as u16 as i16] })
    }

    pub fn world(&self) -> V3 {
        in_world(self.local, self.cell)
    }
}

/// The world position of a cell-local position.
pub fn in_world(local: V3, cell: [i16; 2]) -> V3 {
    [local[0] + cell[0] as f32 * ped::CELL_M, local[1] + cell[1] as f32 * ped::CELL_M, local[2]]
}

/// Reads a row the game may be rewriting until two reads in a row agree. One read can pair a frame's x, y, z
/// with another frame's cell, 32 m off; reads microseconds apart rarely straddle two writes, so after three
/// reads that never agreed this sample is given up.
fn settled<T: PartialEq>(mut read: impl FnMut() -> Option<T>) -> Option<T> {
    let mut last = read()?;
    for _ in 1..3 {
        let next = read()?;
        if next == last {
            return Some(next);
        }
        last = next;
    }
    None
}

/// An entity's position row, read whole and only once it holds still.
pub fn located(entity: usize) -> Option<Located> {
    Located::from_row(settled(|| mem::read::<[u32; 4]>(entity + ped::POSITION))?)
}

/// The 32 m cell an entity's position is in.
pub fn cell(entity: usize) -> Option<[i16; 2]> {
    located(entity).map(|l| l.cell)
}

/// An entity's world position.
pub fn position(entity: usize) -> Option<V3> {
    located(entity).map(|l| l.world())
}

pub fn population_type(flags: u32) -> Option<u8> {
    let raw = flags >> veh::POP_TYPE_SHIFT & veh::POP_TYPE_MASK;
    raw.checked_sub(1).filter(|&i| i < 8).map(|i| i as u8 + 1)
}

/// 0x20843F0: CEntity+0xE8 bits 19..21 all set means POPTYPE_MISSION.
pub fn mission_entity(flags: u32) -> bool {
    flags & veh::MISSION_MASK == veh::MISSION_BITS
}

pub fn vehicle(_img: &Image, ptr: usize) -> Option<Vehicle> {
    let guid = mem::read::<u32>(ptr + ped::GUID)?;
    let m = ptr + ped::MATRIX;
    let population_flags = mem::read::<u32>(ptr + 0xE8);
    Some(Vehicle {
        ptr,
        guid,
        pos: position(ptr)?,
        axes: [mem::v3(m)?, mem::v3(m + 0x10)?, mem::v3(m + 0x20)?],
        personal: None,
        population_flags,
        population_type: population_flags.and_then(population_type),
        mission_entity: population_flags.map(mission_entity),
    })
}

/// Allocated vehicles from the factory pool 0xF3E640, nearest first, filtered to a car-like model type 5.
pub fn vehicles_near(img: &Image, at: V3, radius: f32) -> Vec<Vehicle> {
    let Some(pool) = mem::ptr(img.at(veh::VEHICLE_POOL)) else { return Vec::new() };
    let (Some(storage), Some(stride), Some(capacity), Some(slots)) =
        (mem::ptr(pool), mem::read::<u32>(pool + 8), mem::read::<u32>(pool + 0xC), mem::ptr(pool + 0x28))
    else { return Vec::new() };
    if stride != 0x100 || capacity == 0 || capacity > 16_384 { return Vec::new(); }
    let mut states = vec![0u32; capacity as usize];
    let mut bytes = vec![0u8; states.len() * 4];
    if !mem::read_bytes(slots, &mut bytes) { return Vec::new(); }
    for (state, bytes) in states.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *state = u32::from_le_bytes(*bytes);
    }
    let mut found: Vec<_> = states.into_iter().enumerate().filter_map(|(i, state)| {
        if state & 0x1_FFFF != 0x1_FFFF { return None; }
        let ptr = storage + i * stride as usize;
        let info = mem::ptr(ptr + veh::MODEL_INFO)?;
        if mem::read::<u8>(info + 0x99)? & 7 != 5 { return None; }
        let v = vehicle(img, ptr)?;
        (dist2d(v.pos, at) <= radius).then_some(v)
    }).collect();
    found.sort_by(|a, b| dist2d(a.pos, at).total_cmp(&dist2d(b.pos, at)));
    found
}

/// The player, or None for this sample when it or its car cannot be read whole: a car read that fails is not
/// the player getting out.
pub fn player(img: &Image) -> Option<Player> {
    let ped = mem::ptr(img.at(ped::PLAYER))?;
    let guid = mem::read::<u32>(ped + ped::GUID)?;
    let vehicle = match vehicle_of(img, guid) {
        Some(v) => Some(vehicle(img, v)?),
        None => None,
    };
    Some(Player { ped, guid, pos: position(ped)?, vehicle })
}

/// Heading in degrees, 0 facing +y and growing counter-clockwise, of a forward vector.
pub fn heading_deg(forward: V3) -> f32 {
    (-forward[0]).atan2(forward[1]).to_degrees()
}

/// The game's pause bytes (`offsets::pause`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pause {
    pub timer: [u8; 2],
    pub requests: u8,
}

impl Pause {
    /// Paused as the game's own updates tell it: any of the bytes set.
    pub fn paused(self) -> bool {
        self.timer != [0, 0] || self.requests != 0
    }
}

pub fn pause(img: &Image) -> Option<Pause> {
    let byte = |rva| mem::read::<u8>(img.at(rva));
    Some(Pause { timer: [byte(pz::TIMER[0])?, byte(pz::TIMER[1])?], requests: byte(pz::REQUESTS)? })
}

#[derive(Clone, Copy, Debug)]
pub struct Weather {
    pub prev: u32,
    pub next: u32,
    pub lerp: f32,
    /// Fog and rain of the prev and the next entry.
    pub entries: [[f32; 2]; 2],
    /// The game's rain level `[RAIN_LEVEL]`, above 0 while rain falls.
    pub rain_level: f32,
}

impl Weather {
    /// Fog and rain blended the way 0x9E25B0 blends them.
    pub fn blended(&self) -> [f32; 2] {
        let [prev, next] = self.entries;
        [0, 1].map(|i| prev[i] * (1.0 - self.lerp) + next[i] * self.lerp)
    }

    /// Fog and rain of the one entry 0x245EEF0 classes the weather from: the next once `lerp` is above
    /// `SELECT_NEXT`, else the prev.
    pub fn classed(&self) -> [f32; 2] {
        self.entries[usize::from(self.lerp > w::SELECT_NEXT)]
    }

    /// Fog as 0x245EEF0 classes it from that entry (above `FOGGY`), else rain while the game's rain level is above
    /// 0: the entry's own rain is 0 in ordinary rain.
    pub fn kind(&self) -> guide::Weather {
        match self.classed() {
            [fog, _] if fog > w::FOGGY => guide::Weather::Fog,
            _ if self.rain_level > 0.0 => guide::Weather::Rain,
            _ => guide::Weather::Clear,
        }
    }
}

/// The weather table's prev and next entries and the blend between them.
pub fn weather(img: &Image) -> Option<Weather> {
    let table = mem::ptr(img.at(w::TABLE))?;
    let (prev, next) = (mem::read::<u32>(img.at(w::PREV))?, mem::read::<u32>(img.at(w::NEXT))?);
    let lerp = mem::read::<f32>(img.at(w::LERP))?;
    let entry = |i: u32| table + i as usize * w::ENTRY_SIZE;
    let param = |i: u32, off: usize| mem::read::<f32>(mem::ptr(entry(i) + w::PARAMS)? + off);
    let params = |i: u32| Some([param(i, w::FOG)?, param(i, w::RAIN)?]);
    Some(Weather {
        prev: mem::read(entry(prev))?,
        next: mem::read(entry(next))?,
        lerp,
        entries: [params(prev)?, params(next)?],
        rain_level: mem::read(img.at(w::RAIN_LEVEL))?,
    })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Link {
    pub to: u32,
    pub flags: u32,
    pub lanes_forward: u8,
}

#[derive(Clone, Debug, Default)]
pub struct Node {
    pub addr: u32,
    pub pos: V3,
    pub flags: u64,
    pub street: u32,
    /// The posted speed limit, m/s.
    pub speed_limit: f32,
    pub class: u8,
    pub area: u32,
    pub link_count: u8,
    /// The node's first link in its region's link array.
    pub link_base: i16,
    /// Empty when only the node was read (`region_whole`).
    pub links: Vec<Link>,
}

fn region(img: &Image, r: u32) -> Option<usize> {
    if r >= p::REGION_COUNT {
        return None;
    }
    mem::ptr(mem::ptr(img.at(p::FIND))? + p::REGIONS + r as usize * 8)
}

/// The region a world position lies in.
pub fn region_at(pos: V3) -> Option<u32> {
    let col = (pos[0] / p::REGION_M).floor() as i32 + p::GRID_COLS / 2;
    let row = (pos[1] / p::REGION_M).floor() as i32 + p::GRID_ROWS / 2;
    ((0..p::GRID_COLS).contains(&col) && (0..p::GRID_ROWS).contains(&row)).then(|| (row * p::GRID_COLS + col) as u32)
}

pub fn region_nodes(img: &Image, r: u32) -> Option<(usize, u16)> {
    let reg = region(img, r)?;
    Some((mem::ptr(reg + p::REGION_NODES)?, mem::read::<u16>(reg + p::REGION_NODE_COUNT)?))
}

/// An IEEE 754 half-precision value.
fn f16_to_f32(h: u16) -> f32 {
    let (sign, exp, frac) = (h >> 15, i32::from((h >> 10) & 0x1F), f32::from(h & 0x3FF));
    let magnitude = match exp {
        0 => frac * 2f32.powi(-24),
        0x1F if frac == 0.0 => f32::INFINITY,
        0x1F => f32::NAN,
        _ => (1.0 + frac / 1024.0) * 2f32.powi(exp - 15),
    };
    if sign == 1 { -magnitude } else { magnitude }
}

/// A node from its `NODE_SIZE` bytes, without its links.
fn parse_node(raw: &[u8; p::NODE_SIZE]) -> Node {
    let u32_at = |o: usize| u32::from_le_bytes(raw[o..o + 4].try_into().unwrap());
    let f = |o: usize| f32::from_bits(u32_at(o));
    Node {
        addr: u32_at(p::NODE_ADDRESS),
        pos: [f(0), f(4), f(8)],
        flags: u64::from_le_bytes(raw[p::NODE_FLAGS..p::NODE_FLAGS + 8].try_into().unwrap()),
        street: u32_at(p::NODE_STREET),
        speed_limit: f16_to_f32(u16::from_le_bytes([raw[p::NODE_SPEED_LIMIT], raw[p::NODE_SPEED_LIMIT + 1]])),
        class: raw[p::NODE_CLASS],
        area: u32_at(p::NODE_AREA),
        link_count: raw[p::NODE_LINK_COUNT],
        link_base: i16::from_le_bytes([raw[p::NODE_LINK_BASE], raw[p::NODE_LINK_BASE + 1]]),
        links: Vec::new(),
    }
}

/// `node` with all its links; None when they cannot all be read: its region's link array is unreadable, a link
/// lies outside that array, or a link's bytes cannot be read.
pub fn with_links(img: &Image, mut node: Node) -> Option<Node> {
    let reg = region(img, node.addr & 0xFFFF)?;
    let (links, count) = (mem::ptr(reg + p::REGION_LINKS)?, mem::read::<u16>(reg + p::REGION_LINK_COUNT)?);
    node.links = (0..node.link_count)
        .map(|k| {
            let mut l = [0u8; p::LINK_SIZE];
            mem::read_bytes(link_at(links, count, node.link_base, k)?, &mut l).then(|| parse_link(&l))
        })
        .collect::<Option<_>>()?;
    Some(node)
}

fn parse_link(l: &[u8; p::LINK_SIZE]) -> Link {
    Link {
        to: u32::from_le_bytes(l[p::LINK_TO..p::LINK_TO + 4].try_into().unwrap()),
        flags: u32::from_le_bytes(l[p::LINK_FLAGS..p::LINK_FLAGS + 4].try_into().unwrap()),
        lanes_forward: l[p::LINK_LANES_FORWARD],
    }
}

/// `node` with its links from `links`, its region's whole link array; None when a link lies outside it.
pub fn linked(mut node: Node, links: &[Link]) -> Option<Node> {
    let count = u16::try_from(links.len()).ok()?;
    node.links = (0..node.link_count)
        .map(|k| links.get(link_index(count, node.link_base, k)?).copied())
        .collect::<Option<_>>()?;
    Some(node)
}

fn read_node(img: &Image, at: usize) -> Option<Node> {
    let mut raw = [0u8; p::NODE_SIZE];
    mem::read_bytes(at, &mut raw).then(|| parse_node(&raw)).and_then(|n| with_links(img, n))
}

/// The nodes of region `r` without their links, and its link array, each in one read; None when the region is not
/// streamed in.
pub fn region_whole(img: &Image, r: u32) -> Option<(Vec<Node>, Vec<Link>)> {
    let (nodes, count) = region_nodes(img, r)?;
    let mut raw = vec![0u8; count as usize * p::NODE_SIZE];
    let nodes = mem::read_bytes(nodes, &mut raw).then(|| raw.as_chunks().0.iter().map(parse_node).collect())?;
    let reg = region(img, r)?;
    let (links, count) = (mem::ptr(reg + p::REGION_LINKS)?, mem::read::<u16>(reg + p::REGION_LINK_COUNT)?);
    let mut raw = vec![0u8; count as usize * p::LINK_SIZE];
    let links = mem::read_bytes(links, &mut raw).then(|| raw.as_chunks().0.iter().map(parse_link).collect())?;
    Some((nodes, links))
}

/// The index of a node's `k`th link in a region with `count` links: the node's link base plus `k`. None for an
/// index outside the region's links, which a node read stale or torn can hold.
fn link_index(count: u16, base: i16, k: u8) -> Option<usize> {
    usize::try_from(i32::from(base) + i32::from(k)).ok().filter(|&i| i < usize::from(count))
}

/// The address of a node's `k`th link in a region whose `count` links start at `links`.
fn link_at(links: usize, count: u16, base: i16, k: u8) -> Option<usize> {
    links.checked_add(link_index(count, base, k)?.checked_mul(p::LINK_SIZE)?)
}

/// The node at `CNodeAddress` `addr`, when its region is streamed in.
pub fn node(img: &Image, addr: u32) -> Option<Node> {
    let (nodes, count) = region_nodes(img, addr & 0xFFFF)?;
    let index = addr >> 16;
    (index < count as u32).then(|| read_node(img, nodes + index as usize * p::NODE_SIZE)).flatten()
}

/// The nodes of the region at `pos`.
pub fn nodes_near(img: &Image, pos: V3) -> Vec<Node> {
    let Some((nodes, count)) = region_at(pos).and_then(|r| region_nodes(img, r)) else { return Vec::new() };
    (0..count as usize).filter_map(|i| read_node(img, nodes + i * p::NODE_SIZE)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn population_and_mission_fields_match_the_game_instruction_extracts() {
        assert_eq!(population_type(0), None);
        assert_eq!(population_type(0x001C_0F80), Some(7));
        assert_eq!(population_type(0x001C_CF80), Some(7));
        assert_eq!(population_type(0x001C_C500), Some(7));
        assert!(mission_entity(0x001C_CF80));
        assert!(!mission_entity(0x000C_CF80));
    }

    #[test]
    fn the_recorded_ganado_is_not_an_owned_voice_decision_without_a_street_control() {
        for flags in [0x001C_CF80, 0x001C_0F80, 0x001C_C500] {
            let car = Vehicle {
                ptr: 0,
                guid: 0x0044_0032,
                pos: [0.0; 3],
                axes: [[0.0; 3]; 3],
                personal: None,
                population_flags: Some(flags),
                mission_entity: Some(mission_entity(flags)),
                population_type: population_type(flags),
            };
            assert_eq!(car.mission_entity, Some(true));
            assert_eq!(car.personal, None, "mission state alone must not select the owned voice");
        }
    }

    #[test]
    fn regions_follow_the_512_m_grid_of_the_node_files() {
        // nodes1396.bin holds n[0] = (-6689.5, -8389.5).
        assert_eq!(region_at([-6689.5, -8389.5, 0.3]), Some(1396));
        assert_eq!(region_at([-20_000.0, 0.0, 0.0]), None);
    }

    #[test]
    fn world_position_adds_the_cell_times_32_m_to_x_and_y_only() {
        // From the 23-minute run: y wrapped 31.98 -> 0.45 between two samples 0.1 s apart while x stayed at
        // -20.1, so the cell's y index went up by one and the world position moved 0.47 m, not 31.5 m.
        let before = in_world([-20.08, 31.98, 3.4], [-40, 12]);
        let after = in_world([-20.16, 0.45, 3.4], [-40, 13]);
        assert!((after[1] - before[1] - 0.47).abs() < 1e-3);
        assert_eq!(before, [-20.08 - 1280.0, 31.98 + 384.0, 3.4]);
    }

    fn row(local: V3, cell: [i16; 2]) -> [u32; 4] {
        let [x, y, z] = local.map(f32::to_bits);
        [x, y, z, cell[0] as u16 as u32 | (cell[1] as u16 as u32) << 16]
    }

    #[test]
    fn a_row_read_while_the_game_crosses_a_cell_is_not_used() {
        let old = row([-20.08, 31.98, 3.4], [-40, 12]);
        let new = row([-20.16, 0.45, 3.4], [-40, 13]);
        // The new x, y, z with the old cell: 32 m short of where the player is.
        let torn = row([-20.16, 0.45, 3.4], [-40, 12]);
        let read = |rows: &[[u32; 4]]| {
            let mut rows = rows.iter().copied();
            settled(|| rows.next()).and_then(Located::from_row).map(|l| l.world())
        };
        let new_world = Located::from_row(new).unwrap().world();
        assert_eq!(read(&[torn, new, new]), Some(new_world));
        assert_eq!(read(&[old, torn, new, new]), None);
        assert_eq!(read(&[torn, new]), None);
        assert_eq!(read(&[old, old]), Located::from_row(old).map(|l| l.world()));
        assert_eq!(Located::from_row(new).map(|l| l.cell), Some([-40, 13]));
    }

    #[test]
    fn a_link_index_outside_the_regions_links_or_past_the_address_space_gives_no_address() {
        assert_eq!(link_at(0x1000, 4, 2, 1), Some(0x1000 + 3 * p::LINK_SIZE));
        assert_eq!(link_at(0x1000, 4, -1, 1), Some(0x1000));
        assert_eq!(link_at(0x1000, 4, -2, 1), None);
        assert_eq!(link_at(0x1000, 4, i16::MIN, 255), None);
        // A stale node's base past its region's 4 links, which would read another array's bytes as links.
        assert_eq!(link_at(0x1000, 4, 3, 1), None);
        assert_eq!(link_at(0x1000, 0, 0, 0), None);
        assert_eq!(link_at(usize::MAX - 8, 2, 0, 1), None);
        assert_eq!(link_at(usize::MAX - 8, u16::MAX, i16::MAX, 255), None);
    }

    #[test]
    fn fog_comes_from_the_entry_the_game_reads_in_either_direction_and_rain_from_the_rain_level() {
        use guide::Weather::{Clear, Fog, Rain};
        let kind = |from: [f32; 2], to: [f32; 2], lerp, rain_level| {
            Weather { prev: 0, next: 0, lerp, entries: [from, to], rain_level }.kind()
        };
        let clear = [0.0, 0.0];
        // Fog leaving at 0.3: the game still reads the foggy entry, though the blend is 0.42.
        assert_eq!(kind([0.6, 0.0], clear, 0.3, 0.0), Fog);
        assert_eq!(kind([0.6, 0.0], clear, 0.7, 0.0), Clear);
        // Fog coming: the game reads the clear entry until the blend factor passes 0.5.
        assert_eq!(kind(clear, [0.9, 0.0], 0.4, 0.0), Clear);
        assert_eq!(kind(clear, [0.9, 0.0], 0.6, 0.0), Fog);
        // Thinner fog coming at 0.6: the game reads the 0.3 entry, though the blend is 0.54.
        assert_eq!(kind([0.9, 0.0], [0.3, 0.0], 0.6, 0.0), Clear);
        // AM_Rain's entry has no rain of its own; the rain level has it.
        assert_eq!(kind(clear, clear, 0.0, 0.25), Rain);
        assert_eq!(kind([0.0, 0.8], [0.0, 0.8], 1.0, 0.0), Clear);
        assert_eq!(kind([0.6, 0.0], [0.6, 0.0], 1.0, 0.25), Fog);
    }

    #[test]
    fn a_node_reads_its_posted_speed_limit_as_a_half_float_at_0x24() {
        // nodes.tsv rows at 60, 40, 70 and 10 mph, with the half floats nearest their speeds.
        let rows = [
            ("0154097e", 26.81, 0x4EB4),
            ("00270907", 17.88, 0x4C78),
            ("007e0811", 31.28, 0x4FD2),
            ("002305eb", 4.47, 0x4478),
        ];
        for (addr, mps, half) in rows {
            let mut raw = [0u8; p::NODE_SIZE];
            raw[p::NODE_SPEED_LIMIT..p::NODE_SPEED_LIMIT + 2].copy_from_slice(&u16::to_le_bytes(half));
            let limit = parse_node(&raw).speed_limit;
            assert!((limit - mps).abs() < 0.005, "{addr}: {limit} m/s");
        }
    }

    #[test]
    fn heading_is_zero_north_and_grows_counter_clockwise() {
        assert!(heading_deg([0.0, 1.0, 0.0]).abs() < 1e-4);
        assert!((heading_deg([-1.0, 0.0, 0.0]) - 90.0).abs() < 1e-4);
        assert!((heading_deg([1.0, 0.0, 0.0]) + 90.0).abs() < 1e-4);
    }
}
