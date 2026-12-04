//! RVAs and structure offsets in the title image (`game_scarlett_master.exe`, loaded by victory.exe as
//! `victory-image-*.dll`), from docs/gta6-evidence.md and the disassembly cited there.

/// `"nodes%d\0"`, the region file name `CPathFind` formats; identifies the build.
pub const SIGNATURE_RVA: usize = 0x678_4FF7;
pub const SIGNATURE: &[u8; 8] = b"nodes%d\0";
pub const MIN_IMAGE_SIZE: usize = 0x0A00_0000;

pub mod gps {
    /// `CGpsManager*` (getter 0x9370D0).
    pub const MANAGER: usize = 0x7BC_7E88;
    /// `[manager + SLOTS]` is the slot array (0x936C80, 0x9F5D70 load it before 0x936F20 indexes it).
    pub const SLOTS: usize = 0x30;
    pub const SLOT_SIZE: usize = 0x2_FB90;
    pub const SLOT_COUNT: usize = 4;
    pub const COUNT: usize = 0x10;
    pub const POINTS: usize = 0xA0;
    pub const MAX_POINTS: usize = 0x9FF;
    /// Two candidates for the cumulative route length per point; the probe settles which.
    pub const CUMULATIVE: [usize; 2] = [0xFAAC, 0xFABC];
    pub const STATE: usize = 0x2_F990;
    pub const ACTIVE: usize = 0x2_F991;
    pub const DEST: usize = 0x2_F9A0;
    pub const CALC_STATE: usize = 0x2_FA10;
    pub const CALCULATING: u8 = 2;
    pub const DIRTY: usize = 0x2_FA14;
    /// The slot's turn table (evidence 7.6): count, pointer, and 16-byte entries of four `u32`: route point
    /// index, valid flag (0: invalid), maneuver code, side.
    pub const TURN_COUNT: usize = 0x84;
    pub const TURNS: usize = 0x88;
    pub const TURN_SIZE: usize = 0x10;
    pub const NEXT_TURN_M: usize = 0x2_FA70;
    pub const REMAINING_M: usize = 0x2_FA78;
    /// 0x2A792B0: an override flag and the GPS voice setting it forces; 3 silences voice and turn indicators.
    pub const MUTE_OVERRIDE: usize = 0x1A0;
    pub const MUTE_SETTING: usize = 0x1A4;
    pub const MUTE_ALL: u32 = 3;
}

/// The save flow (evidence 7.7).
pub mod save {
    /// `[[SETTINGS] + SETTINGS_INNER] + SETTINGS_OBJECT` is the settings object: 0x447F5E0 calls vtable `+0x48` on
    /// `[[SETTINGS] + SETTINGS_INNER]`, which is 0x5073A10, `lea rax,[rcx+848h]`.
    pub const SETTINGS: usize = 0xAAD_3CE0;
    pub const SETTINGS_INNER: usize = 0x8;
    pub const SETTINGS_OBJECT: usize = 0x848;
    /// Byte of the settings object: autosave on (1) or off (0). The autosave request command queues nothing at 0.
    pub const AUTOSAVE: usize = 0x410;
    /// `u32`: the save message number 0x2897670 shows; 9, 10, 20 and 21 are "Couldn't Save".
    pub const MESSAGE: usize = 0x692_CF10;
    /// `u32`: the state of the slot save flow 0x289A590.
    pub const FLOW_STATE: usize = 0x78C_CD78;
    /// `u32`: the state of the type-0x10 save job (0x289FC60), which the autosave byte does not gate.
    pub const JOB10_STATE: usize = 0x78B_2C88;
}

pub mod ped {
    /// Local player `CPed*`.
    pub const PLAYER: usize = 0xAB5_6E38;
    pub const GUID: usize = 0x9C;
    /// Entity matrix: right, forward, up rows then the position (`mat34V`).
    pub const MATRIX: usize = 0x40;
    /// The position row: x, y, z within a 32 m cell, then the cell's x and y index as two i16 in the w lane.
    /// 0x640C2 and 0x104E52 unpack them (`vpunpckhwd`, `vpsrad 16`, `vcvtdq2ps`) and add them times
    /// (32, 32, 0, 0) from 0x6159C90.
    pub const POSITION: usize = 0x70;
    pub const CELL_M: f32 = 32.0;
    /// The component table that maps a ped guid to its components: 0x4DD7540 for component 0x47, 0x4FA1860 for
    /// 0x25. Component `i`'s storage is at `[COMPONENT_POOL] + i * POOL_ENTRY`, its element size 8 bytes on.
    pub const GUID_TYPE_MASK: u32 = 0x3E_0000;
    pub const GUID_TYPE_PED: u32 = 0x6_0000;
    pub const GUID_INDEX_MASK: u32 = 0x1_FFFF;
    pub const COMPONENT_STRIDE: usize = 0xABB_EECC;
    pub const COMPONENT_INDICES: usize = 0xABB_EED8;
    pub const COMPONENT_POOL: usize = 0xABB_EEE8;
    pub const POOL_ENTRY: usize = 0x10;
    pub const VEHICLE_COMPONENT: usize = 0x47;
    /// Bit 42 of `+NO_DRAG_OUT` in component 0x25 is set when the ped cannot be dragged out of a vehicle:
    /// `SET_PED_CAN_BE_DRAGGED_OUT` writes the negated bool there (0x4BE1EB0).
    pub const DRAG_COMPONENT: usize = 0x25;
    pub const NO_DRAG_OUT: usize = 0xE48;
    pub const NO_DRAG_OUT_BIT: u64 = 1 << 42;
    /// 0x4DD7510.
    pub const IN_VEHICLE: usize = 0x10;
    pub const IN_VEHICLE_BIT: u8 = 0x20;
    pub const VEHICLE: usize = 0x898;
    /// The car the ped last drove, read by `GET_PLAYERS_LAST_VEHICLE` (0x4AB1610) when the ped is in none.
    pub const LAST_VEHICLE: usize = 0x8A8;
}

pub mod vehicle {
    /// 0x20843F0 tests these bits for 0x180000 (POPTYPE_MISSION).
    pub const MISSION_MASK: u32 = 0x38_0000;
    pub const MISSION_BITS: u32 = 0x18_0000;
    /// Observed on street car 01040177 only after conversion to the player's vehicle.
    /// Neither bit occurs on personal Ganado 0044003F or the five Mandy ambient controls.
    pub const PLAYER_VEHICLE_BIT_22: u32 = 0x0040_0000;
    pub const PLAYER_VEHICLE_BIT_24: u32 = 0x0100_0000;
    pub const PLAYER_VEHICLE_BITS: u32 = 0x0140_0000;
    /// Vehicle allocation pool used by factory 0xF3E640 (stride 0x100, slot mask 0x1FFFF).
    pub const VEHICLE_POOL: usize = 0xABB_E8C8;
    /// 0x4EB3780: an entity's seat component. One `COMPONENT_TYPE_SIZE` entry per guid type (`(guid >> 17) & 0x1F`)
    /// holds the per-entity slot count, the seat component's slot (0xFF: none), the u16 index table and the pools
    /// (base, element size) by slot.
    pub const COMPONENT_TYPES: usize = 0xABB_F3B0;
    pub const COMPONENT_TYPE_SIZE: usize = 0x238;
    pub const GUID_TYPE_SHIFT: u32 = 17;
    pub const GUID_TYPE_BITS: u32 = 0x1F;
    pub const TYPE_SLOTS: usize = 0x14;
    pub const TYPE_SEAT_SLOT: usize = 0x77;
    pub const TYPE_INDICES: usize = 0x20;
    pub const TYPE_POOLS: usize = 0x30;
    /// 0x4DB6390 (component `+0x40`): the occupant handle of each of 16 seats, 0x1FFFF when empty; seat 0 is the
    /// driver's (`SET_PED_INTO_VEHICLE` seat -1 plus one, 0x2145EF0).
    pub const SEAT_HANDLES: usize = 0x84;
    pub const SEAT_EMPTY: u32 = 0x1_FFFF;
    /// 0x4DB6390 turns an occupant handle into its ped: the handle's low 17 bits index the pool `[OCCUPANT_POOL]`
    /// (storage `+0x0`, element size `+0x8`, slot words `+0x28`, allocated mask `+0x30`), and its high bits must
    /// equal the slot word's generation bits.
    pub const OCCUPANT_POOL: usize = 0xABB_6918;
    pub const POOL_STORAGE: usize = 0x0;
    pub const POOL_SIZE: usize = 0x8;
    pub const POOL_SLOTS: usize = 0x28;
    pub const POOL_MASK: usize = 0x30;
    pub const HANDLE_INDEX: u32 = 0x1_FFFF;
    pub const HANDLE_GENERATION: u32 = 0xFFFE_0000;
    pub const SLOT_GENERATION: u32 = 0x7FE_0000;
    /// An entity's model info, and the model key in it (0x1B95E00 reads `[info+0x60]`).
    pub const MODEL_INFO: usize = 0x20;
    pub const MODEL_KEY: usize = 0x60;
}

pub mod weather {
    /// 0x9E25B0 lerps the weather table entries `[PREV]` and `[NEXT]` by `[LERP]`.
    pub const TABLE: usize = 0xAB4_5EB8;
    pub const ENTRY_SIZE: usize = 0x38;
    pub const PARAMS: usize = 0x28;
    pub const FOG: usize = 0x20;
    pub const RAIN: usize = 0x18;
    pub const PREV: usize = 0xAB4_6190;
    pub const NEXT: usize = 0xAB4_6194;
    pub const LERP: usize = 0xAB4_6198;
    pub const FOGGY: f32 = 0.5;
    /// 0x245EEF0 classes the weather from one entry, `[NEXT]` once `[LERP]` is above `SELECT_NEXT` (`[0x5FC6EDC]`,
    /// 0.5), else `[PREV]`: fog above `FOGGY` (the same 0.5) is fog, else the entry's `RAIN` above 0 is rain. That
    /// `RAIN` is 0 in ordinary rain, which comes from precipitation modifiers (`RAIN_LEVEL`).
    pub const SELECT_NEXT: f32 = 0.5;
    /// f32, what `GET_RAIN_LEVEL` returns. The weather update 0xB0C990 sets it every frame through 0x2371230 from
    /// the rain GPU effect: 0 unless the effect's density multiplier times its density is above 0, so it follows
    /// the precipitation modifiers' `gpu_fx_density`/`gpu_fx_heaviness`, not the weather entry's `RAIN`.
    pub const RAIN_LEVEL: usize = 0xAB4_6204;
}

/// The bytes the game's pause check 0x3EB0870 (`_GET_PAUSE_STATE_FLAGS`, ragetools/openrage, MIT) reads; the
/// weather update and hundreds of other updates skip their frame while any is set (docs/gta6-natives.md 3.2).
pub mod pause {
    /// The timer update 0x22264D0 sets the first from the requests `[0x744627A]`/`[0x744627B]` and copies the
    /// second from `[0x7446279]`; getters 0x523C900 and 0x523C910.
    pub const TIMER: [usize; 2] = [0xABB_E2E0, 0xABB_E2E1];
    /// Pause requests by level, a bit each, that 0x22264D0 counts (0x2226990 sets one, 0x22269A0 clears it);
    /// 0x4F7B6A0 tests the whole byte.
    pub const REQUESTS: usize = 0x744_6278;
}

pub mod path {
    /// `CPathFind*` (0x1DC4D0).
    pub const FIND: usize = 0xA9E_88C0;
    pub const REGIONS: usize = 0xC30;
    pub const REGION_COUNT: u32 = 0x12C0;
    pub const REGION_NODES: usize = 0x00;
    pub const REGION_NODE_COUNT: usize = 0x08;
    pub const REGION_LINKS: usize = 0x10;
    /// u16; in `nodes1396..1398` it is 26, 28 and 38, the link block's size over `LINK_SIZE` (evidence 2.1).
    pub const REGION_LINK_COUNT: usize = 0x18;
    pub const NODE_SIZE: usize = 0x34;
    pub const NODE_FLAGS: usize = 0x0C;
    pub const NODE_ADDRESS: usize = 0x14;
    pub const NODE_STREET: usize = 0x20;
    /// f16: the posted speed limit in m/s, 31.28 down to 4.47 for 70 to 10 mph (walkthestars/GTA6-Asset-Info,
    /// formats/16-roads.md; every node of `nodes*.bin` holds one).
    pub const NODE_SPEED_LIMIT: usize = 0x24;
    pub const NODE_LINK_BASE: usize = 0x26;
    pub const NODE_CLASS: usize = 0x2B;
    pub const NODE_LINK_COUNT: usize = 0x2C;
    pub const NODE_AREA: usize = 0x30;
    pub const LINK_SIZE: usize = 0x20;
    pub const LINK_TO: usize = 0x04;
    pub const LINK_FLAGS: usize = 0x14;
    pub const LINK_LANES_FORWARD: usize = 0x1B;
    /// Link flag of a link no car may take: 0x52612FA skips a link with it (evidence 2.1).
    pub const LINK_BLOCKED: u32 = 4;
    pub const JUNCTION_MIN_LINKS: u8 = 3;
    /// The sea's height: 88.5% of the boat-route nodes (`NODE_WATER`) lie at z 0.30 (evidence 7.7).
    pub const SEA_LEVEL_Z: f32 = 0.3;
    /// Node flags of roads no car drives (evidence 7.7): footpaths, boat routes (88.5% of them at sea level) and
    /// nodes closed to traffic (0x5261280).
    pub const NODE_FOOTPATH: u64 = 0x1000;
    pub const NODE_WATER: u64 = 0x8;
    pub const NODE_BLOCKED: u64 = 0x40;
    /// Node flag of roads in a tunnel: 961 nodes, in runs such as the class-1 road at z = -29.5 along x = 339
    /// (walkthestars/GTA6-Asset-Info, formats/16-roads.md).
    pub const NODE_TUNNEL: u64 = 0x20;
    /// `PNF_RailwayCrossing` and `PNF_Roundabout` of the u64 node flags (SixNG `paths.rs` `NODE_FLAGS`): 36 and 197
    /// car nodes of `nodes*.bin` (docs/road-data.md).
    pub const NODE_RAIL_CROSSING: u64 = 1 << 34;
    pub const NODE_ROUNDABOUT: u64 = 1 << 35;
    /// The class of the 12,995 nodes along railway tracks, each flagged `NoGps`: every place a car link crosses one
    /// of their links at its height has a `NODE_RAIL_CROSSING` end (docs/road-data.md).
    pub const RAIL_CLASS: u8 = 11;
    /// The class of the freeways: 60 to 70 mph three-lane one-way carriageways, and their connectors (evidence
    /// 7.7).
    pub const FREEWAY_CLASS: u8 = 0;
    /// The highest class whose posted limit the speeding warning uses: classes 0 to 4 post 25 to 70 mph on most
    /// car nodes, while 5 to 8, 10 and 12 (alleys, lots and other service roads) post 8 to 15 mph on most of
    /// theirs (`nodes.tsv`), which a car on them is driven well above.
    pub const POSTED_CLASS_MAX: u8 = 4;
    /// The node classes (`+0x2B`) nearest the car while it drove the GPS route of the 03:02 run (evidence 7.6);
    /// the footpath nodes seen have class 7, 10 or 12 and flag 0x1000.
    pub const ROAD_CLASSES: [u8; 2] = [1, 3];
    /// 512 m regions on a 60 x 80 grid; region `row * 60 + col` starts at ((col - 30) * 512, (row - 40) * 512).
    pub const REGION_M: f32 = 512.0;
    pub const GRID_COLS: i32 = 60;
    pub const GRID_ROWS: i32 = 80;
}
