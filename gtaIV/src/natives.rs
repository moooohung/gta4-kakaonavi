//! Calls script natives the way the script VM does (layout and lookup taken from FusionFix's natives.ixx).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

type Handler = unsafe extern "C" fn(*mut Ctx);
type GetNativeAddress = unsafe extern "system" fn(u32) -> usize;

#[repr(C)]
pub struct Ctx {
    ret: *mut u32,
    argc: u32,
    args: *mut u32,
    data_count: u32,
    original: [*mut [f32; 3]; 4],
    temporary: [[f32; 4]; 4],
    stack: [u32; 16],
}

static GET_NATIVE_ADDRESS: OnceLock<GetNativeAddress> = OnceLock::new();
static HANDLERS: Mutex<Option<HashMap<u32, Handler>>> = Mutex::new(None);

pub fn init(get_native_address: usize) {
    let f: GetNativeAddress = unsafe { core::mem::transmute(get_native_address) };
    let _ = GET_NATIVE_ADDRESS.set(f);
}

fn handler(hash: u32) -> Option<Handler> {
    let mut cache = HANDLERS.lock().unwrap();
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(h) = cache.get(&hash) {
        return Some(*h);
    }
    let addr = unsafe { (GET_NATIVE_ADDRESS.get()?)(hash) };
    if addr == 0 {
        pqpnavi_core::log!("native {hash:08X} not found");
        return None;
    }
    let h: Handler = unsafe { core::mem::transmute(addr) };
    cache.insert(hash, h);
    Some(h)
}

/// Must run on the game thread while the game is not paused.
pub fn call(hash: u32, args: &[u32]) -> u32 {
    let Some(h) = handler(hash) else { return 0 };
    let mut c = Ctx {
        ret: core::ptr::null_mut(),
        argc: args.len() as u32,
        args: core::ptr::null_mut(),
        data_count: 0,
        original: [core::ptr::null_mut(); 4],
        temporary: [[0.0; 4]; 4],
        stack: [0; 16],
    };
    c.stack[..args.len()].copy_from_slice(args);
    c.ret = c.stack.as_mut_ptr();
    c.args = c.stack.as_mut_ptr();
    unsafe {
        h(&mut c);
        while c.data_count > 0 {
            c.data_count -= 1;
            let i = c.data_count as usize;
            let t = c.temporary[i];
            *c.original[i] = [t[0], t[1], t[2]];
        }
    }
    c.stack[0]
}

fn f(v: f32) -> u32 {
    v.to_bits()
}
fn p<T>(v: &mut T) -> u32 {
    v as *mut T as usize as u32
}
fn b(v: bool) -> u32 {
    v as u32
}
fn truthy(r: u32) -> bool {
    r & 0xFF != 0
}

mod h {
    pub const ADD_BLIP_FOR_COORD: u32 = 0x3E7D3074;
    pub const CALCULATE_TRAVEL_DISTANCE_BETWEEN_NODES: u32 = 0x09A558A5;
    pub const CLEAR_CHAR_TASKS: u32 = 0x4AB470F3;
    pub const CLEAR_WANTED_LEVEL: u32 = 0x205622AC;
    pub const CONVERT_INT_TO_PLAYERINDEX: u32 = 0x5996315E;
    pub const CREATE_CAR: u32 = 0x2F1D6843;
    pub const CREATE_CAR_GENERATOR: u32 = 0x0F132F7E;
    pub const SWITCH_CAR_GENERATOR: u32 = 0x7CE83A30;
    pub const SET_HAS_BEEN_OWNED_FOR_CAR_GENERATOR: u32 = 0x60E335FA;
    pub const DELETE_CAR_GENERATOR: u32 = 0x76E738A3;
    pub const CREATE_CARS_ON_GENERATORS_IN_AREA: u32 = 0x0D940AF4;
    pub const GET_CAR_CHAR_IS_USING: u32 = 0x1B067237;
    pub const GET_CAR_HEADING: u32 = 0x46803CFA;
    pub const GET_CAR_SPEED: u32 = 0x16DD2D00;
    pub const GET_CHAR_COORDINATES: u32 = 0x2B5C06E6;
    pub const GET_CLOSEST_CAR_NODE: u32 = 0x27F87222;
    pub const GET_CLOSEST_CAR_NODE_WITH_HEADING: u32 = 0x371467E0;
    pub const GET_GAME_TIMER: u32 = 0x022B2DA9;
    pub const GET_HASH_KEY: u32 = 0x68FF7165;
    pub const GET_PLAYER_CHAR: u32 = 0x511454A9;
    pub const GET_PLAYER_ID: u32 = 0x62E319C6;
    pub const HAS_MODEL_LOADED: u32 = 0x4E61480A;
    pub const IS_CAR_DEAD: u32 = 0x2AAB340A;
    pub const IS_CHAR_IN_ANY_CAR: u32 = 0x71184DA3;
    pub const IS_PLAYER_PLAYING: u32 = 0x08274BA4;
    pub const MARK_CAR_AS_NO_LONGER_NEEDED: u32 = 0x20C76FD1;
    pub const MARK_MODEL_AS_NO_LONGER_NEEDED: u32 = 0x00FA0E33;
    pub const REMOVE_BLIP: u32 = 0x7BBF3625;
    pub const REQUEST_MODEL: u32 = 0x502B5185;
    pub const SET_CAR_CAN_BE_DAMAGED: u32 = 0x394E733E;
    pub const SET_CAR_CAN_BE_VISIBLY_DAMAGED: u32 = 0x4727446B;
    pub const SET_CAR_HEADING: u32 = 0x75E40528;
    pub const SET_CAR_COORDINATES: u32 = 0x567B6C56;
    pub const SET_CAR_ON_GROUND_PROPERLY: u32 = 0x0E717E98;
    pub const SET_CAR_PROOFS: u32 = 0x137C35BA;
    pub const SET_CHAR_INVINCIBLE: u32 = 0x2A58578B;
    pub const SET_CHAR_COORDINATES: u32 = 0x689D0F5F;
    pub const WARP_CHAR_FROM_CAR_TO_COORD: u32 = 0x6A77506A;
    pub const SET_CHAR_WILL_FLY_THROUGH_WINDSCREEN: u32 = 0x6FC75ABD;
    pub const SET_MAX_WANTED_LEVEL: u32 = 0x5D622498;
    pub const SET_PLAYER_CONTROL: u32 = 0x1A6203EA;
    pub const SET_POLICE_IGNORE_PLAYER: u32 = 0x619D51D3;
    pub const SET_ROUTE: u32 = 0x7B8D68E7;
    pub const TASK_CAR_DRIVE_TO_COORD: u32 = 0x69715285;
    pub const TASK_CAR_MISSION_COORS_TARGET: u32 = 0x36D51DDF;
    pub const DOES_OBJECT_OF_TYPE_EXIST_AT_COORDS: u32 = 0x1F881A88;
    pub const DOES_VEHICLE_EXIST: u32 = 0x67A42263;
    pub const GET_CAR_MODEL: u32 = 0x5FF84497;
    pub const GET_CURRENT_WEATHER: u32 = 0x27E421EA;
    pub const GET_CLOSEST_CAR: u32 = 0x2CB303F8;
    pub const FORCE_WEATHER_NOW: u32 = 0x63737D31;
    pub const RELEASE_WEATHER: u32 = 0x3A115D9D;
    pub const GET_WATER_HEIGHT_NO_WAVES: u32 = 0x67C82864;
    pub const IS_CHAR_GETTING_IN_TO_A_CAR: u32 = 0x5C8C2E39;
    pub const LOAD_ALL_PATH_NODES: u32 = 0x356C2DDB;
    pub const TASK_ENTER_CAR_AS_DRIVER: u32 = 0x5BF03315;
    pub const WARP_CHAR_INTO_CAR: u32 = 0x73D3504A;
    pub const WARP_CHAR_INTO_CAR_AS_PASSENGER: u32 = 0x172376FE;
    pub const CREATE_CHAR_INSIDE_CAR: u32 = 0x2702274D;
    pub const DELETE_CHAR: u32 = 0x0E3B49BF;
    pub const IS_CHAR_DEAD: u32 = 0x6A6B4F18;
    pub const SET_BLOCKING_OF_NON_TEMPORARY_EVENTS: u32 = 0x76247429;
    pub const SET_CHAR_KEEP_TASK: u32 = 0x264009D3;
    pub const SET_CHAR_STAY_IN_CAR_WHEN_JACKED: u32 = 0x1A02748F;
    pub const SET_CHAR_CANT_BE_DRAGGED_OUT: u32 = 0x2E5C36C0;
}

pub type V3 = [f32; 3];

pub fn player_index() -> u32 {
    call(h::CONVERT_INT_TO_PLAYERINDEX, &[call(h::GET_PLAYER_ID, &[])])
}
pub fn is_player_playing(player: u32) -> bool {
    truthy(call(h::IS_PLAYER_PLAYING, &[player]))
}
pub fn player_char(player: u32) -> u32 {
    let mut ped = 0u32;
    call(h::GET_PLAYER_CHAR, &[player, p(&mut ped)]);
    ped
}
pub fn game_timer() -> u32 {
    let mut t = 0u32;
    call(h::GET_GAME_TIMER, &[p(&mut t)]);
    t
}
pub fn char_coordinates(ped: u32) -> V3 {
    let (mut x, mut y, mut z) = (0f32, 0f32, 0f32);
    call(h::GET_CHAR_COORDINATES, &[ped, p(&mut x), p(&mut y), p(&mut z)]);
    [x, y, z]
}
pub fn is_char_in_any_car(ped: u32) -> bool {
    truthy(call(h::IS_CHAR_IN_ANY_CAR, &[ped]))
}
pub fn car_char_is_using(ped: u32) -> u32 {
    let mut veh = 0u32;
    call(h::GET_CAR_CHAR_IS_USING, &[ped, p(&mut veh)]);
    veh
}
pub fn car_heading(veh: u32) -> f32 {
    let mut v = 0f32;
    call(h::GET_CAR_HEADING, &[veh, p(&mut v)]);
    v
}
pub fn car_speed(veh: u32) -> f32 {
    let mut v = 0f32;
    call(h::GET_CAR_SPEED, &[veh, p(&mut v)]);
    v
}
pub fn is_car_dead(veh: u32) -> bool {
    truthy(call(h::IS_CAR_DEAD, &[veh]))
}
pub fn does_vehicle_exist(veh: u32) -> bool {
    truthy(call(h::DOES_VEHICLE_EXIST, &[veh]))
}
pub fn car_model(veh: u32) -> u32 {
    let mut m = 0u32;
    call(h::GET_CAR_MODEL, &[veh, p(&mut m)]);
    m
}
pub fn is_char_getting_in_to_a_car(ped: u32) -> bool {
    truthy(call(h::IS_CHAR_GETTING_IN_TO_A_CAR, &[ped]))
}
/// eWeatherType: 0 extra sunny, 1 sunny, 2 sunny windy, 3 cloudy, 4 rain, 5 drizzle, 6 foggy, 7 lightning.
pub fn current_weather() -> u32 {
    let mut w = 0u32;
    call(h::GET_CURRENT_WEATHER, &[p(&mut w)]);
    w
}
/// Water surface height at x,y (ignoring waves), if there is water there.
pub fn water_height(x: f32, y: f32, z: f32) -> Option<f32> {
    let mut height = 0f32;
    truthy(call(h::GET_WATER_HEIGHT_NO_WAVES, &[f(x), f(y), f(z), p(&mut height)])).then_some(height)
}
pub fn object_of_type_near(at: V3, radius: f32, model: u32) -> bool {
    truthy(call(h::DOES_OBJECT_OF_TYPE_EXIST_AT_COORDS, &[f(at[0]), f(at[1]), f(at[2]), f(radius), model]))
}
pub fn closest_car(at: V3, radius: f32) -> u32 {
    call(h::GET_CLOSEST_CAR, &[f(at[0]), f(at[1]), f(at[2]), f(radius), 0, 70])
}
pub fn force_weather_now(weather: u32) {
    call(h::FORCE_WEATHER_NOW, &[weather]);
}
pub fn release_weather() {
    call(h::RELEASE_WEATHER, &[]);
}
pub fn load_all_path_nodes(on: bool) {
    call(h::LOAD_ALL_PATH_NODES, &[b(on)]);
}
pub fn task_enter_car_as_driver(ped: u32, veh: u32) {
    call(h::TASK_ENTER_CAR_AS_DRIVER, &[ped, veh, -1i32 as u32]);
}

pub fn travel_distance(a: V3, b: V3) -> f32 {
    f32::from_bits(call(
        h::CALCULATE_TRAVEL_DISTANCE_BETWEEN_NODES,
        &[f(a[0]), f(a[1]), f(a[2]), f(b[0]), f(b[1]), f(b[2])],
    ))
}
pub fn closest_car_node(at: V3) -> Option<V3> {
    let (mut x, mut y, mut z) = (0f32, 0f32, 0f32);
    truthy(call(h::GET_CLOSEST_CAR_NODE, &[f(at[0]), f(at[1]), f(at[2]), p(&mut x), p(&mut y), p(&mut z)]))
        .then_some([x, y, z])
}
pub fn closest_car_node_with_heading(at: V3) -> Option<(V3, f32)> {
    let (mut x, mut y, mut z, mut hd) = (0f32, 0f32, 0f32, 0f32);
    truthy(call(
        h::GET_CLOSEST_CAR_NODE_WITH_HEADING,
        &[f(at[0]), f(at[1]), f(at[2]), p(&mut x), p(&mut y), p(&mut z), p(&mut hd)],
    ))
    .then_some(([x, y, z], hd))
}
pub fn hash_key(name: &core::ffi::CStr) -> u32 {
    call(h::GET_HASH_KEY, &[name.as_ptr() as usize as u32])
}
pub fn request_model(model: u32) {
    call(h::REQUEST_MODEL, &[model]);
}
pub fn has_model_loaded(model: u32) -> bool {
    truthy(call(h::HAS_MODEL_LOADED, &[model]))
}
pub fn mark_model_as_no_longer_needed(model: u32) {
    call(h::MARK_MODEL_AS_NO_LONGER_NEEDED, &[model]);
}
/// A car generator like the safehouse ones: always on, and owned by the player.
pub fn create_owned_car_generator(at: V3, heading: f32, model: u32) -> u32 {
    let mut cargen = 0u32;
    let any = -1i32 as u32;
    call(
        h::CREATE_CAR_GENERATOR,
        &[f(at[0]), f(at[1]), f(at[2]), f(heading), f(5.0), f(5.0), model, any, any, any, any, 0, 0, 0, p(&mut cargen)],
    );
    call(h::SWITCH_CAR_GENERATOR, &[cargen, 101]);
    call(h::SET_HAS_BEEN_OWNED_FOR_CAR_GENERATOR, &[cargen, b(true)]);
    cargen
}
/// Makes the car generators around `at` spawn their cars now.
pub fn create_cars_on_generators_near(at: V3, radius: f32) {
    let (a, b) = ([at[0] - radius, at[1] - radius, at[2] - radius], [at[0] + radius, at[1] + radius, at[2] + radius]);
    call(h::CREATE_CARS_ON_GENERATORS_IN_AREA, &[f(a[0]), f(a[1]), f(a[2]), f(b[0]), f(b[1]), f(b[2])]);
}
pub fn delete_car_generator(cargen: u32) {
    call(h::DELETE_CAR_GENERATOR, &[cargen]);
}
pub fn create_car(model: u32, at: V3) -> u32 {
    let mut veh = 0u32;
    call(h::CREATE_CAR, &[model, f(at[0]), f(at[1]), f(at[2]), p(&mut veh), b(true)]);
    veh
}
pub fn mark_car_as_no_longer_needed(mut veh: u32) {
    call(h::MARK_CAR_AS_NO_LONGER_NEEDED, &[p(&mut veh)]);
}
pub fn set_car_heading(veh: u32, heading: f32) {
    call(h::SET_CAR_HEADING, &[veh, f(heading)]);
}
pub fn set_car_coordinates(veh: u32, at: V3) {
    call(h::SET_CAR_COORDINATES, &[veh, f(at[0]), f(at[1]), f(at[2])]);
}
pub fn set_car_on_ground_properly(veh: u32) {
    call(h::SET_CAR_ON_GROUND_PROPERLY, &[veh]);
}
pub fn warp_char_from_car_to(ped: u32, at: V3) {
    call(h::WARP_CHAR_FROM_CAR_TO_COORD, &[ped, f(at[0]), f(at[1]), f(at[2])]);
}
pub fn set_char_coordinates(ped: u32, at: V3) {
    call(h::SET_CHAR_COORDINATES, &[ped, f(at[0]), f(at[1]), f(at[2])]);
}
pub fn warp_char_into_car(ped: u32, veh: u32) {
    call(h::WARP_CHAR_INTO_CAR, &[ped, veh]);
}
pub fn warp_char_into_car_as_passenger(ped: u32, veh: u32, seat: u32) {
    call(h::WARP_CHAR_INTO_CAR_AS_PASSENGER, &[ped, veh, seat]);
}
pub fn create_char_inside_car(veh: u32, pedtype: u32, model: u32) -> u32 {
    let mut ped = 0u32;
    call(h::CREATE_CHAR_INSIDE_CAR, &[veh, pedtype, model, p(&mut ped)]);
    ped
}
pub fn delete_char(mut ped: u32) {
    call(h::DELETE_CHAR, &[p(&mut ped)]);
}
pub fn is_char_dead(ped: u32) -> bool {
    truthy(call(h::IS_CHAR_DEAD, &[ped]))
}
/// Keeps a script-made driver on its task: unkillable, not reacting to events, not leaving the car.
pub fn make_chauffeur(ped: u32) {
    call(h::SET_CHAR_INVINCIBLE, &[ped, b(true)]);
    call(h::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[ped, b(true)]);
    call(h::SET_CHAR_KEEP_TASK, &[ped, b(true)]);
    call(h::SET_CHAR_STAY_IN_CAR_WHEN_JACKED, &[ped, b(true)]);
    call(h::SET_CHAR_CANT_BE_DRAGGED_OUT, &[ped, b(true)]);
    call(h::SET_CHAR_WILL_FLY_THROUGH_WINDSCREEN, &[ped, b(false)]);
}
pub fn make_indestructible(ped: u32, veh: u32) {
    call(h::SET_CAR_PROOFS, &[veh, 1, 1, 1, 1, 1]);
    call(h::SET_CAR_CAN_BE_DAMAGED, &[veh, b(false)]);
    call(h::SET_CAR_CAN_BE_VISIBLY_DAMAGED, &[veh, b(false)]);
    call(h::SET_CHAR_WILL_FLY_THROUGH_WINDSCREEN, &[ped, b(false)]);
}
pub fn set_char_invincible(ped: u32, on: bool) {
    call(h::SET_CHAR_INVINCIBLE, &[ped, b(on)]);
}
pub fn set_wanted_suppressed(player: u32, on: bool) {
    call(h::SET_MAX_WANTED_LEVEL, &[if on { 0 } else { 6 }]);
    if on {
        call(h::CLEAR_WANTED_LEVEL, &[player]);
    }
    call(h::SET_POLICE_IGNORE_PLAYER, &[player, b(on)]);
}
pub fn set_player_control(player: u32, on: bool) {
    call(h::SET_PLAYER_CONTROL, &[player, b(on)]);
}
pub fn clear_char_tasks(ped: u32) {
    call(h::CLEAR_CHAR_TASKS, &[ped]);
}
pub fn add_route_blip(at: V3) -> u32 {
    let mut blip = 0u32;
    call(h::ADD_BLIP_FOR_COORD, &[f(at[0]), f(at[1]), f(at[2]), p(&mut blip)]);
    call(h::SET_ROUTE, &[blip, b(true)]);
    blip
}
pub fn remove_blip(blip: u32) {
    call(h::REMOVE_BLIP, &[blip]);
}
/// Within this distance of the target the AI leaves the road network and heads straight for it.
const STRAIGHT_LINE_DIST: f32 = 20.0;

/// TASK_CAR_MISSION_COORS_TARGET(ped, car, x, y, z, mission 4 = go to, speed, style, reached dist, straight-line dist).
pub fn task_car_mission_goto(ped: u32, veh: u32, to: V3, speed: f32, style: u32, stop_radius: f32) {
    call(
        h::TASK_CAR_MISSION_COORS_TARGET,
        &[ped, veh, f(to[0]), f(to[1]), f(to[2]), 4, f(speed), style, f(stop_radius), f(STRAIGHT_LINE_DIST)],
    );
}
/// TASK_CAR_DRIVE_TO_COORD(ped, car, x, y, z, speed, flag, model 0, style, stop radius, straight-line dist).
pub fn task_drive_to(ped: u32, veh: u32, to: V3, speed: f32, flag: u32, style: u32, stop_radius: f32) {
    call(
        h::TASK_CAR_DRIVE_TO_COORD,
        &[ped, veh, f(to[0]), f(to[1]), f(to[2]), f(speed), flag, 0, style, f(stop_radius), f(STRAIGHT_LINE_DIST)],
    );
}
