//! Calls the title's own script command handlers (the functions its scripts call to move entities, set the
//! waypoint, seat peds and give driving tasks) from inside a script command call on a script thread, as GTA IV
//! and V natives are called. Handler RVAs, ids and argument layouts: docs/gta6-natives.md.

use crate::mem::{self, Image};
use crate::world;
use pqpnavi_core::guide::{V3, dist2d};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, GetLastError, HANDLE, HMODULE, INVALID_HANDLE_VALUE,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_CONTROL_AMD64, FlushInstructionCache, GetThreadContext,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread,
    THREAD_GET_CONTEXT, THREAD_SUSPEND_RESUME, THREAD_SYNCHRONIZE, WaitForSingleObject,
};

/// A script command handler. `id` is the 64-bit constant the handler stores through its argument pointer when
/// called with a negative argument count; `verify` finds it at `id_at` so a different build is refused, not
/// called. The names are ours: the title keeps no command names.
#[derive(Clone, Copy, Debug)]
pub struct Command {
    pub name: &'static str,
    rva: usize,
    id: u64,
    id_at: usize,
}

/// `(u8 player)` -> ped reference; player `0xFF` is the local player (0x4B02E0 reads `[0xAB56E38]` then).
pub const GET_PLAYER_PED: Command =
    Command { name: "GET_PLAYER_PED", rva: 0x450_13E0, id: 0x2DFE_46C8_D8A0_DAA1, id_at: 0x51 };
/// `(entity reference, position, 4 x bool, f32)`; 0x5C30320 range-checks the position, resolves the entity
/// (0x7BA630) and moves it.
pub const SET_ENTITY_COORDS: Command =
    Command { name: "SET_ENTITY_COORDS", rva: 0x3C1_3760, id: 0xF9F5_FD94_F97B_C258, id_at: 0x87 };
/// `(f32 x, f32 y, f32 z, i32)`; offline it calls 0x22E06E0 on the waypoint manager `[0x74FC268]`, which places
/// the waypoint blip and starts the GPS slot 0 route (0x22B3820 -> 0x2A780B0).
pub const SET_WAYPOINT: Command =
    Command { name: "SET_WAYPOINT", rva: 0x44C_3730, id: 0x43D5_F41A_ED04_7FF0, id_at: 0x4B };
/// `()` -> vehicle reference: the local player's vehicle while in one, else the last one (0x4AB1610 reads the
/// player's vehicle component `+0x898`, then `+0x8A8`); a null reference when there is none.
pub const GET_PLAYERS_LAST_VEHICLE: Command =
    Command { name: "GET_PLAYERS_LAST_VEHICLE", rva: 0x4A8_3E40, id: 0x4696_A1E6_56B0_C1F5, id_at: 0x4C };
/// `(ped reference, vehicle reference, i32 seat)`; seat -1 is the driver, -2 the first free seat. 0x2145EF0
/// checks the seat is in range and empty, then gives the ped a seat task (0x19DB670, flags `0x2_0000_0010`)
/// through 0x1A5F680.
pub const SET_PED_INTO_VEHICLE: Command =
    Command { name: "SET_PED_INTO_VEHICLE", rva: 0x4BF_A240, id: 0xEE3A_097B_6582_F6EB, id_at: 0x58 };
/// `(ped reference, vehicle reference, position, f32 speed, i32 slot 7, (slot 8 unread), i32 driving style,
/// f32 stop range, f32)`; 0x44DA850 asks 0x1945420 for the goto task that suits the vehicle's type (jump table
/// 0x676FE80 on `[vehicle+0xFA]`; cars get the task with vtable 0x66BEB80, built by 0x18546A0). This is the
/// road-following drive; the name is openrage's.
pub const TASK_VEHICLE_DRIVE_TO_COORD: Command =
    Command { name: "TASK_VEHICLE_DRIVE_TO_COORD", rva: 0x44C_9120, id: 0x9A62_8858_1D5D_55D0, id_at: 0x90 };
/// `(ped reference, vehicle reference, position, f32 speed, i32 driving style, f32)`; 0x44D8FA0 fills vehicle
/// mission parameters (target `+0x110`, style `+0x40`, default `0x104083`, cruise speed `+0xD4` when > 0) and
/// always builds one task class (0x5749280, vtable 0x66BF460) whatever the vehicle. openrage names it
/// `TASK_VEHICLE_GOTO_NAVMESH`.
pub const TASK_VEHICLE_GOTO_NAVMESH: Command =
    Command { name: "TASK_VEHICLE_GOTO_NAVMESH", rva: 0x44C_9870, id: 0xC310_1D11_E6A5_114E, id_at: 0x7C };
/// `(ped reference, vehicle reference, f32 speed, i32 driving style, bool)`; 0x1B7E0E0 builds the same vehicle
/// task with mission 7 (0x1B7E470) and no target.
pub const TASK_VEHICLE_DRIVE_WANDER: Command =
    Command { name: "TASK_VEHICLE_DRIVE_WANDER", rva: 0x44C_9430, id: 0x62CC_82FF_B7FE_BD6A, id_at: 0x69 };
/// `(u64 model key)`: adds a streaming request as a resource of the calling script (0x19477F0).
pub const REQUEST_MODEL: Command =
    Command { name: "REQUEST_MODEL", rva: 0x446_1060, id: 0x9DB9_03CF_05D7_01C5, id_at: 0x3C };
/// `(u64 model key)` -> bool; 0x1B95E00 resolves the key (0xBF810) and checks the model's assets (0x4F16110),
/// for a vehicle model also those of the model at `+0x3C8`.
pub const HAS_MODEL_LOADED: Command =
    Command { name: "HAS_MODEL_LOADED", rva: 0x446_95E0, id: 0x622A_2E49_ED7C_4747, id_at: 0x46 };
/// `(u64 model key)` -> bool; 0x166AE10: the key resolves to a model id (0xBF810, else 0xE2A370).
pub const IS_MODEL_VALID: Command =
    Command { name: "IS_MODEL_VALID", rva: 0x445_F9B0, id: 0xF848_F103_C6D3_7271, id_at: 0x46 };
/// `(u64 model key)` -> bool; 0x5E523C0: the model's type (`[info+0x99] & 7`) is 5, vehicle.
pub const IS_MODEL_A_VEHICLE: Command =
    Command { name: "IS_MODEL_A_VEHICLE", rva: 0x446_0540, id: 0xD218_24F5_CAB0_9D98, id_at: 0x46 };
/// `(u64 model key)`; 0x4482280 removes the calling script's streaming resource for the model.
pub const SET_MODEL_AS_NO_LONGER_NEEDED: Command =
    Command { name: "SET_MODEL_AS_NO_LONGER_NEEDED", rva: 0x446_0770, id: 0xD742_B065_B526_9106, id_at: 0x3C };
/// `(ped reference, i32 level)`; the reference is resolved as a ped (0x526E340), then 0x3E952C0. Level 0 clears.
pub const SET_PLAYER_WANTED_LEVEL: Command =
    Command { name: "SET_PLAYER_WANTED_LEVEL", rva: 0x3E9_1DB0, id: 0x88C9_7E5E_37D8_2C5F, id_at: 0x64 };
/// `(i32 level)`; 0x3E960C0.
pub const SET_MAX_WANTED_LEVEL: Command =
    Command { name: "SET_MAX_WANTED_LEVEL", rva: 0x3E9_0B70, id: 0x11DC_91E6_D75B_42D3, id_at: 0x3B };
/// `(entity reference, bool)`; 0x3C26990.
pub const SET_ENTITY_INVINCIBLE: Command =
    Command { name: "SET_ENTITY_INVINCIBLE", rva: 0x3C1_4370, id: 0x3BD9_0347_5A3C_78C9, id_at: 0x4D };
/// `(entity reference, bool)` -> 16-byte world position. 0x350100 resolves the reference as an entity (class
/// `B1389614`); with the bool false a ped (`[entity+0x30] == 3`) in a vehicle gives the vehicle's position
/// (0x350210). 0x3501B0 turns the position row `+0x70` into world coordinates (0x4DC3790).
pub const GET_ENTITY_COORDS: Command =
    Command { name: "GET_ENTITY_COORDS", rva: 0x3C0_9D00, id: 0x6C66_0BB2_5792_A0F9, id_at: 0x64 };
/// `()` -> bool: the autosave byte of the settings object (0x447F5E0, `offsets::save`).
pub const IS_AUTOSAVE_ON: Command =
    Command { name: "IS_AUTOSAVE_ON", rva: 0x446_1D20, id: 0x3CFB_9100_DA26_9303, id_at: 0x40 };
/// `(ped reference, bool)`; 0x4BE1EB0 writes the negated bool to bit 42 of `+0xE48` in the ped's component
/// 0x25 (0x4FA1860), the bit vehicle-entry code tests as `[+0xE4D] & 4` (0xD79675, 0xCE12CC). It writes only
/// when the ped passes `[ped+0xE8] & 0x380000 == 0x180000` or component 0x12's `[+0x2B] & 2`.
pub const SET_PED_CAN_BE_DRAGGED_OUT: Command =
    Command { name: "SET_PED_CAN_BE_DRAGGED_OUT", rva: 0x4BD_8070, id: 0x7407_071E_2640_1238, id_at: 0x67 };
/// `(ped reference, bool)`; 0x3E96610 sets (0x1A33B30) or clears (0x1171240) entry 7 of the ped's reason-keyed
/// flag set (0x51CCAF0, key `48391B87`); a ped without one gets bit 6 of `+0x10` in 0x20A0320's record instead.
pub const SET_EVERYONE_IGNORE_PLAYER: Command =
    Command { name: "SET_EVERYONE_IGNORE_PLAYER", rva: 0x3E9_0490, id: 0x76DA_47AD_CB9C_F589, id_at: 0x67 };
/// `(ped reference, bool)`; 0x3E95C70, the same as `SET_EVERYONE_IGNORE_PLAYER` with entry 6.
pub const SET_POLICE_IGNORE_PLAYER: Command =
    Command { name: "SET_POLICE_IGNORE_PLAYER", rva: 0x3E9_0FF0, id: 0x3CDC_5451_252F_7504, id_at: 0x67 };
/// `(ped reference, bool)`; 0x13CE0A0 resolves the ped, takes its component from 0x4FDF400 and passes the bool to
/// 0x4DFA80. Skipped for a ped 0x4E52850 accepts.
pub const SET_BLOCKING_OF_NON_TEMPORARY_EVENTS: Command =
    Command { name: "SET_BLOCKING_OF_NON_TEMPORARY_EVENTS", rva: 0x4BD_5CB0, id: 0x9268_240B_6075_56B2, id_at: 0x4D };
/// `(u32 weather, bool, bool, bool transition, f32 seconds, i32, bool)`; 0x3E950F0 looks the weather up as a
/// weather table entry hash (0x1CD5210, after the alias list `[0xAB45ED8]`). With slots 1 and 2 set and no
/// transition it calls 0x2371E60, which makes the entry both `PREV` and `NEXT` and keeps it (`[0xAB461CC]`); the
/// weather cycle (0x2370F50) leaves the weather alone while that is set.
pub const SET_WEATHER_TYPE: Command =
    Command { name: "SET_WEATHER_TYPE", rva: 0x3E9_20D0, id: 0x01F6_A4A5_A6E8_B0E5, id_at: 0x72 };
/// `()`; 0x3EB8510 releases a kept weather through 0x2370C10, which ends in 0x2370E70 (`[0xAB461CC] = -1`).
pub const CLEAR_WEATHER_TYPE_PERSIST: Command =
    Command { name: "CLEAR_WEATHER_TYPE_PERSIST", rva: 0x3E8_3470, id: 0xECE1_B516_27A2_01A3, id_at: 0x31 };
/// `()` -> u32: the hash of weather table entry `PREV` (0x3EB0580).
pub const GET_PREV_WEATHER_TYPE_HASH_NAME: Command =
    Command { name: "GET_PREV_WEATHER_TYPE_HASH_NAME", rva: 0x3E8_6EC0, id: 0x4358_CD16_B414_BD51, id_at: 0x3F };
/// `()` -> u32: the hash of weather table entry `NEXT` (0x3EB0CF0).
pub const GET_NEXT_WEATHER_TYPE_HASH_NAME: Command =
    Command { name: "GET_NEXT_WEATHER_TYPE_HASH_NAME", rva: 0x3E8_6810, id: 0x09D5_557C_AEFD_E2C9, id_at: 0x3F };
/// `()` -> f32: the rain level `[weather::RAIN_LEVEL]`, through `RAIN_LEVEL_GETTER`.
pub const GET_RAIN_LEVEL: Command =
    Command { name: "GET_RAIN_LEVEL", rva: 0x3E8_7050, id: 0x3ECF_DDB4_6CE4_A0B3, id_at: 0x49 };
/// `(entity reference)` -> f32 m/s; 0x2084A20 resolves the entity, takes its vehicle when it is a ped in one
/// (0xA9D6A0 -> 0x350210 with the bool false), and returns the length of the velocity 0x4E40A00 gives for its
/// physics body (`[entity+0x9C]` through 0x50BB780), 0 below `[0x6159BFC]` squared. Name and id: GTA VI NativeDB
/// from ScriptHook VI, CC BY 4.0.
pub const GET_ENTITY_SPEED: Command =
    Command { name: "GET_ENTITY_SPEED", rva: 0x3C0_A900, id: 0x5ACC_207E_0494_5AEF, id_at: 0x59 };
/// `(entity reference)` -> script hash; 0x3C0A820 stores 0x5B4D4934A2E49B9E at +0x4F.
pub const GET_ENTITY_SCRIPT: Command =
    Command { name: "GET_ENTITY_SCRIPT", rva: 0x3C0_A820, id: 0x5B4D_4934_A2E4_9B9E, id_at: 0x4F };
/// HUD entity-handle query 0x4466BD0; 0x5BAD560 -> 0x1DB6730 scans records whose +0x20 is the entity guid.
pub const GET_ENTITY_HUD_HANDLE: Command =
    Command { name: "GET_ENTITY_HUD_HANDLE", rva: 0x446_6BD0, id: 0xF6C8_0128_24E0_56C7, id_at: 0x4F };

/// The driving style the title's own drive tasks default to.
pub const DEFAULT_DRIVING_STYLE: u32 = 0x10_4083;
/// `SET_PED_INTO_VEHICLE` seats.
pub const SEAT_DRIVER: i32 = -1;
pub const SEAT_ANY_FREE: i32 = -2;

const COMMANDS: [Command; 30] = [
    GET_ENTITY_SCRIPT,
    GET_ENTITY_HUD_HANDLE,
    GET_ENTITY_SPEED,
    SET_WEATHER_TYPE,
    CLEAR_WEATHER_TYPE_PERSIST,
    GET_PREV_WEATHER_TYPE_HASH_NAME,
    GET_NEXT_WEATHER_TYPE_HASH_NAME,
    GET_RAIN_LEVEL,
    SET_PED_CAN_BE_DRAGGED_OUT,
    SET_EVERYONE_IGNORE_PLAYER,
    SET_POLICE_IGNORE_PLAYER,
    SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
    GET_ENTITY_COORDS,
    IS_AUTOSAVE_ON,
    GET_PLAYER_PED,
    SET_ENTITY_COORDS,
    SET_WAYPOINT,
    GET_PLAYERS_LAST_VEHICLE,
    SET_PED_INTO_VEHICLE,
    TASK_VEHICLE_DRIVE_TO_COORD,
    TASK_VEHICLE_GOTO_NAVMESH,
    TASK_VEHICLE_DRIVE_WANDER,
    REQUEST_MODEL,
    HAS_MODEL_LOADED,
    IS_MODEL_VALID,
    IS_MODEL_A_VEHICLE,
    SET_MODEL_AS_NO_LONGER_NEEDED,
    SET_PLAYER_WANTED_LEVEL,
    SET_MAX_WANTED_LEVEL,
    SET_ENTITY_INVINCIBLE,
];

/// Where jobs run: the entry of `GET_PLAYER_PED`, which scripts call to reach the local player. Its first 14
/// bytes are whole instructions without RIP-relative operands, so `stub` replays them unchanged.
const HOOK: Command = GET_PLAYER_PED;
const HOOK_PROLOGUE: [u8; 14] = [
    0x56, // push rsi
    0x57, // push rdi
    0x53, // push rbx
    0x48, 0x83, 0xEC, 0x30, // sub rsp,30h
    0x83, 0x79, 0x10, 0x00, // cmp dword ptr [rcx+10h],0
    0x48, 0x89, 0xCE, // mov rsi,rcx
];

/// What a handler receives: argument slots (8 bytes each, a vector or a reference takes two), the result slots,
/// and the slot count. Handlers read only these three fields; the rest is spare room.
#[repr(C)]
struct CallContext {
    args: *mut u64,
    ret: *mut u64,
    argc: i32,
    spare: [u32; 9],
}

/// A 16-byte script object reference, as handlers take and return entities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScriptRef(pub [u64; 2]);

/// Proof that the code runs inside a script command call on a script thread; jobs get one.
pub struct OnScriptThread {
    base: usize,
}

type Job = Box<dyn FnOnce(&OnScriptThread) + Send>;

static BASE: AtomicUsize = AtomicUsize::new(0);
/// Where `stub` continues in the hooked handler, after the replayed prologue.
static RESUME: AtomicUsize = AtomicUsize::new(0);
static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static PENDING: AtomicBool = AtomicBool::new(false);
/// Set while a thread runs jobs: the handlers they call may reach the hooked one again.
static DRAINING: AtomicBool = AtomicBool::new(false);
/// Hook entries, for the log: zero means no script called `HOOK` and jobs cannot run.
pub static HOOK_HITS: AtomicU64 = AtomicU64::new(0);
static INSTALLED: OnceLock<Result<(), String>> = OnceLock::new();

#[unsafe(naked)]
unsafe extern "system" fn stub() {
    core::arch::naked_asm!(
        "push rcx",
        "sub rsp, 0x20",
        "call {drain}",
        "add rsp, 0x20",
        "pop rcx",
        "push rsi",
        "push rdi",
        "push rbx",
        "sub rsp, 0x30",
        "cmp dword ptr [rcx + 0x10], 0",
        "mov rsi, rcx",
        "jmp qword ptr [rip + {resume}]",
        drain = sym drain,
        resume = sym RESUME,
    )
}

extern "system" fn drain() {
    HOOK_HITS.fetch_add(1, Ordering::Relaxed);
    if !PENDING.load(Ordering::Acquire) || DRAINING.swap(true, Ordering::Acquire) {
        return;
    }
    let jobs = {
        let mut queue = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        PENDING.store(false, Ordering::Release);
        std::mem::take(&mut *queue)
    };
    let thread = OnScriptThread { base: BASE.load(Ordering::Relaxed) };
    for job in jobs {
        job(&thread);
    }
    DRAINING.store(false, Ordering::Release);
}

fn verify(image: &Image, c: Command) -> Result<(), String> {
    match mem::read::<u64>(image.at(c.rva + c.id_at)) {
        Some(id) if id == c.id => Ok(()),
        found => Err(format!("{} at RVA {:#X}: id {found:X?}, expected {:#018X}", c.name, c.rva, c.id)),
    }
}

/// A thread of this process held for patching: open, and suspended unless it had already exited.
struct Held {
    id: u32,
    handle: HANDLE,
    suspended: bool,
}

/// Why the other threads could not all be held. Built while threads are suspended, so it carries no allocation.
enum HoldError {
    Snapshot,
    Open { id: u32, error: u32 },
    Suspend { id: u32 },
    TooMany,
}

/// Room for every thread of the process, reserved before any is suspended.
const MAX_THREADS: usize = 8192;

/// Suspends every thread of this process but the calling one. Lists the threads again after each pass, since a
/// thread may start meanwhile, until a listing shows none that is not held. A thread that exits between listing
/// and opening is skipped. The thread listing works from virtual memory and a section, not the process heap,
/// so it is safe while other threads are suspended.
fn hold_other_threads(held: &mut Vec<Held>) -> Result<(), HoldError> {
    let (process, own) = unsafe { (GetCurrentProcessId(), GetCurrentThreadId()) };
    loop {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(HoldError::Snapshot);
        }
        let mut entry: THREADENTRY32 = unsafe { core::mem::zeroed() };
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut added = false;
        let mut result = Ok(());
        let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
        while more && result.is_ok() {
            let id = entry.th32ThreadID;
            if entry.th32OwnerProcessID == process && id != own && !held.iter().any(|h| h.id == id) {
                result = hold(held, id);
                added = true;
            }
            more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
        }
        // A listing cut short by an error, not by its end, may have missed live threads.
        if result.is_ok() && !more && unsafe { GetLastError() } != ERROR_NO_MORE_FILES {
            result = Err(HoldError::Snapshot);
        }
        unsafe { CloseHandle(snapshot) };
        if result.is_err() || !added {
            return result;
        }
    }
}

fn hold(held: &mut Vec<Held>, id: u32) -> Result<(), HoldError> {
    let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_SYNCHRONIZE;
    let handle = unsafe { OpenThread(access, 0, id) };
    if handle.is_null() {
        return match unsafe { GetLastError() } {
            ERROR_INVALID_PARAMETER => Ok(()),
            error => Err(HoldError::Open { id, error }),
        };
    }
    if held.len() == held.capacity() {
        unsafe { CloseHandle(handle) };
        return Err(HoldError::TooMany);
    }
    let suspended = unsafe { SuspendThread(handle) } != u32::MAX;
    held.push(Held { id, handle, suspended });
    if suspended || unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0 {
        Ok(())
    } else {
        Err(HoldError::Suspend { id })
    }
}

fn release(held: &mut Vec<Held>) {
    for h in held.drain(..) {
        if h.suspended {
            unsafe { ResumeThread(h.handle) };
        }
        unsafe { CloseHandle(h.handle) };
    }
}

/// `GetThreadContext` needs a 16-byte aligned `CONTEXT`.
#[repr(C, align(16))]
struct AlignedContext(CONTEXT);

/// Whether the suspended `thread` is stopped outside the instruction bytes after `site`'s first one; a thread at
/// `site` itself has run none of them and takes the new jump.
fn stopped_outside(thread: HANDLE, site: usize, len: usize) -> bool {
    let mut ctx: AlignedContext = unsafe { core::mem::zeroed() };
    ctx.0.ContextFlags = CONTEXT_CONTROL_AMD64;
    let read = unsafe { GetThreadContext(thread, &mut ctx.0) } != 0;
    let rip = ctx.0.Rip as usize;
    read && !(site < rip && rip < site + len)
}

/// A thread found inside the patched bytes leaves them within a few instructions once resumed.
const PATCH_TRIES: u32 = 50;

fn write_code<const N: usize>(site: usize, bytes: [u8; N]) -> bool {
    mem::write(site, bytes) && unsafe { FlushInstructionCache(GetCurrentProcess(), site as *const _, N) } != 0
}

/// Writes `bytes` over live code at `site` while every other thread of the process is suspended and none is
/// stopped inside the range, then flushes the instruction cache. If the write or the flush fails, the original
/// bytes are written back before any thread resumes, so an error means the game code is unchanged, except
/// when the error says the restore failed too. Nothing allocates while threads are suspended, since a
/// suspended thread may hold the heap lock.
fn patch_code<const N: usize>(site: usize, bytes: [u8; N]) -> Result<(), String> {
    let mut original = [0u8; N];
    if !mem::read_bytes(site, &mut original) {
        return Err(format!("could not read {N} bytes at {site:#X}"));
    }
    let mut held = Vec::with_capacity(MAX_THREADS);
    for _ in 0..PATCH_TRIES {
        if let Err(e) = hold_other_threads(&mut held) {
            release(&mut held);
            return Err(match e {
                HoldError::Snapshot => "could not list the process's threads".to_owned(),
                HoldError::Open { id, error } => format!("could not open thread {id} (error {error})"),
                HoldError::Suspend { id } => format!("could not suspend thread {id}"),
                HoldError::TooMany => format!("more than {MAX_THREADS} threads"),
            });
        }
        let clear = held.iter().all(|h| !h.suspended || stopped_outside(h.handle, site, N));
        if clear {
            let written = write_code(site, bytes);
            let restored = written || write_code(site, original);
            release(&mut held);
            return match (written, restored) {
                (true, _) => Ok(()),
                (false, true) => Err(format!("could not write {N} bytes at {site:#X}; the original bytes are back")),
                (false, false) => Err(format!("could not write {N} bytes at {site:#X} nor restore the original ones")),
            };
        }
        release(&mut held);
        std::thread::sleep(Duration::from_millis(1));
    }
    Err(format!("a thread stayed inside {site:#X}..+{N} or could not be checked, {PATCH_TRIES} tries"))
}

/// Keeps this DLL loaded until the process ends: patched game code jumps into it.
fn pin_this_module() -> Result<(), String> {
    let mut module: HMODULE = core::ptr::null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN;
    if unsafe { GetModuleHandleExW(flags, (stub as *const ()).cast(), &mut module) } == 0 {
        return Err("could not pin this DLL".to_owned());
    }
    Ok(())
}

/// Checks every command and the hook site against this build, pins this DLL, then routes `HOOK` through `stub`.
/// Once per process; later calls return the first result.
pub fn install(image: &Image) -> Result<(), String> {
    INSTALLED
        .get_or_init(|| {
            for c in COMMANDS {
                verify(image, c)?;
            }
            verify_code(image, RAIN_LEVEL_GETTER)?;
            let site = image.at(HOOK.rva);
            let mut prologue = [0u8; 14];
            if !mem::read_bytes(site, &mut prologue) || prologue != HOOK_PROLOGUE {
                return Err(format!("{} prologue is {prologue:02X?}, not the expected one", HOOK.name));
            }
            pin_this_module()?;
            BASE.store(image.base, Ordering::Relaxed);
            RESUME.store(site + HOOK_PROLOGUE.len(), Ordering::Release);
            let mut patch = [0u8; 14];
            patch[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
            patch[6..].copy_from_slice(&(stub as *const () as usize).to_le_bytes());
            patch_code(site, patch).map_err(|e| format!("{} hook: {e}", HOOK.name))
        })
        .clone()
}

const QUEUED: u8 = 0;
const STARTED: u8 = 1;
const CANCELLED: u8 = 2;

/// Why `run` returned no result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunError {
    /// No script call started the job within the timeout: it was cancelled and never runs.
    NotStarted { timeout: Duration, hook_hits: u64 },
    /// The job started but did not finish within a further timeout. A started job cannot be cancelled: it may
    /// still be running on the script thread, and may finish later.
    Unfinished { timeout: Duration },
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::NotStarted { timeout, hook_hits } => write!(
                f,
                "no script called {} within {timeout:?} ({hook_hits} hook entries so far); the job was cancelled",
                HOOK.name
            ),
            RunError::Unfinished { timeout } => {
                write!(f, "the job started but did not finish within {timeout:?}; it cannot be cancelled")
            }
        }
    }
}

impl From<RunError> for String {
    fn from(e: RunError) -> String {
        e.to_string()
    }
}

/// Runs `job` inside the next script call of `HOOK` and returns its result. If no script call starts it within
/// `timeout`, it is cancelled and never runs. One that started by then gets `timeout` again to finish.
pub fn run<T: Send + 'static>(
    job: impl FnOnce(&OnScriptThread) -> T + Send + 'static,
    timeout: Duration,
) -> Result<T, RunError> {
    let (tx, rx) = mpsc::channel();
    let state = Arc::new(AtomicU8::new(QUEUED));
    let claim = Arc::clone(&state);
    post(Box::new(move |t| {
        if claim.compare_exchange(QUEUED, STARTED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            let _ = tx.send(job(t));
        }
    }));
    match rx.recv_timeout(timeout) {
        Ok(result) => Ok(result),
        Err(_) if state.compare_exchange(QUEUED, CANCELLED, Ordering::AcqRel, Ordering::Acquire).is_ok() => {
            Err(RunError::NotStarted { timeout, hook_hits: HOOK_HITS.load(Ordering::Relaxed) })
        }
        Err(_) => rx.recv_timeout(timeout).map_err(|_| RunError::Unfinished { timeout }),
    }
}

fn post(job: Job) {
    let mut queue = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    queue.push(job);
    PENDING.store(true, Ordering::Release);
}

/// A value read on a script thread without waiting for it: each `take` queues the next read unless the last one
/// queued has not run yet, and returns the latest value read and how long ago.
struct Reading<T> {
    queued: AtomicBool,
    latest: Mutex<Option<(T, Instant)>>,
}

impl<T: Copy + Send + 'static> Reading<T> {
    const fn new() -> Reading<T> {
        Reading { queued: AtomicBool::new(false), latest: Mutex::new(None) }
    }

    /// `read` gives None when the value cannot be read; the latest value then stays.
    fn take(&'static self, read: fn(&OnScriptThread) -> Option<T>) -> Option<(T, Duration)> {
        if !self.queued.swap(true, Ordering::AcqRel) {
            post(Box::new(move |t| {
                if let Some(v) = read(t) {
                    *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some((v, Instant::now()));
                }
                self.queued.store(false, Ordering::Release);
            }));
        }
        let latest = *self.latest.lock().unwrap_or_else(|e| e.into_inner());
        latest.map(|(v, at)| (v, at.elapsed()))
    }
}

static PLAYER_SPEED: Reading<f32> = Reading::new();

/// `GET_ENTITY_SPEED` of the local player's ped, which is its vehicle's while it sits in one: the latest reading
/// in m/s and its age, None before the first. Jobs run only once `install` succeeded, and only when a script asks
/// for the player ped: while the car drove in `c3-speed-pause-k2` the reading was 86 ms old at the median and
/// 1.3 s at most, while it stood up to 6 s (evidence 7.9).
pub fn player_speed() -> Option<(f32, Duration)> {
    PLAYER_SPEED.take(|t| {
        let ped = t.local_player_ped();
        (ped != ScriptRef::default()).then(|| t.entity_speed(ped)).filter(|s| s.is_finite())
    })
}

#[derive(Clone, Copy, Debug)]
pub struct VehicleScriptValues {
    pub guid: u32,
    pub script: Option<u32>,
    pub hud: Option<u32>,
}

/// Queues one script-thread read for a live entity; the caller checks the guid in the returned value.
pub fn vehicle_script_values(guid: u32, ptr: usize) -> mpsc::Receiver<Option<VehicleScriptValues>> {
    let (tx, rx) = mpsc::channel();
    post(Box::new(move |t| {
        let value = (mem::read::<u32>(ptr + crate::offsets::ped::GUID) == Some(guid))
            .then(|| t.vehicle_script_values(guid, ptr));
        let _ = tx.send(value);
    }));
    rx
}

fn f32_slot(v: f32) -> u64 {
    u64::from(v.to_bits())
}

fn vector_slots(v: [f32; 3]) -> [u64; 2] {
    [f32_slot(v[0]) | (f32_slot(v[1]) << 32), f32_slot(v[2])]
}

impl OnScriptThread {
    fn call(&self, c: Command, args: &mut [u64]) -> [u64; 2] {
        let mut ret = [0u64; 4];
        let mut ctx =
            CallContext { args: args.as_mut_ptr(), ret: ret.as_mut_ptr(), argc: args.len() as i32, spare: [0; 9] };
        let handler: unsafe extern "system" fn(*mut CallContext) =
            unsafe { core::mem::transmute::<usize, _>(self.base + c.rva) };
        unsafe { handler(&raw mut ctx) };
        [ret[0], ret[1]]
    }

    pub fn local_player_ped(&self) -> ScriptRef {
        ScriptRef(self.call(GET_PLAYER_PED, &mut [0xFF]))
    }

    /// Moves `entity` to `pos` (world metres). `heading` goes in the last `f32` slot; that it is a heading in
    /// degrees is unverified.
    pub fn set_entity_coords(&self, entity: ScriptRef, pos: [f32; 3], heading: f32) {
        let [v0, v1] = vector_slots(pos);
        let mut args = [entity.0[0], entity.0[1], v0, v1, 0, 0, 0, 0, f32_slot(heading)];
        self.call(SET_ENTITY_COORDS, &mut args);
    }

    pub fn set_waypoint(&self, pos: [f32; 3]) {
        self.call(SET_WAYPOINT, &mut [f32_slot(pos[0]), f32_slot(pos[1]), f32_slot(pos[2]), 0]);
    }

    pub fn players_last_vehicle(&self) -> ScriptRef {
        ScriptRef(self.call(GET_PLAYERS_LAST_VEHICLE, &mut []))
    }

    pub fn set_ped_into_vehicle(&self, ped: ScriptRef, vehicle: ScriptRef, seat: i32) {
        let mut args = [ped.0[0], ped.0[1], vehicle.0[0], vehicle.0[1], u64::from(seat.cast_unsigned())];
        self.call(SET_PED_INTO_VEHICLE, &mut args);
    }

    /// The road-following drive. `speed` in m/s; `style` is a driving-style bit set (`DEFAULT_DRIVING_STYLE`);
    /// `stop_m` (slot 10) goes to the mission parameters' `+0x5C`, the field the navmesh task's last argument
    /// fills and 0x1945420 defaults to 4.0, read as the arrival distance (unverified). Slot 7 is 0 (2 would add
    /// style bit `0x400`). Slot 11 is -1, which 0x44DA850 replaces with its default 20.0, a distance only the car
    /// goto task reads (task `+0x414`), meaning unknown. A target `z` at or below -200 is moved to the ground.
    pub fn task_vehicle_drive_to_coord(
        &self,
        ped: ScriptRef,
        vehicle: ScriptRef,
        to: [f32; 3],
        speed: f32,
        style: u32,
        stop_m: f32,
    ) {
        let [v0, v1] = vector_slots(to);
        let mut args = [
            ped.0[0],
            ped.0[1],
            vehicle.0[0],
            vehicle.0[1],
            v0,
            v1,
            f32_slot(speed),
            0,
            0,
            u64::from(style),
            f32_slot(stop_m),
            f32_slot(-1.0),
        ];
        self.call(TASK_VEHICLE_DRIVE_TO_COORD, &mut args);
    }

    /// `speed` in m/s; `style` is a driving-style bit set (`DEFAULT_DRIVING_STYLE`); the last argument's use is
    /// unknown and passed as `arrive_m`.
    pub fn task_vehicle_goto_navmesh(
        &self,
        ped: ScriptRef,
        vehicle: ScriptRef,
        to: [f32; 3],
        speed: f32,
        style: u32,
        arrive_m: f32,
    ) {
        let [v0, v1] = vector_slots(to);
        let mut args = [
            ped.0[0],
            ped.0[1],
            vehicle.0[0],
            vehicle.0[1],
            v0,
            v1,
            f32_slot(speed),
            u64::from(style),
            f32_slot(arrive_m),
        ];
        self.call(TASK_VEHICLE_GOTO_NAVMESH, &mut args);
    }

    fn model_query(&self, c: Command, model: u64) -> bool {
        self.call(c, &mut [model])[0] & 0xFF != 0
    }

    pub fn request_model(&self, model: u64) {
        self.call(REQUEST_MODEL, &mut [model]);
    }

    pub fn has_model_loaded(&self, model: u64) -> bool {
        self.model_query(HAS_MODEL_LOADED, model)
    }

    pub fn is_model_valid(&self, model: u64) -> bool {
        self.model_query(IS_MODEL_VALID, model)
    }

    pub fn is_model_a_vehicle(&self, model: u64) -> bool {
        self.model_query(IS_MODEL_A_VEHICLE, model)
    }

    pub fn set_model_as_no_longer_needed(&self, model: u64) {
        self.call(SET_MODEL_AS_NO_LONGER_NEEDED, &mut [model]);
    }

    pub fn set_player_wanted_level(&self, ped: ScriptRef, level: i32) {
        self.call(SET_PLAYER_WANTED_LEVEL, &mut [ped.0[0], ped.0[1], u64::from(level.cast_unsigned())]);
    }

    pub fn set_max_wanted_level(&self, level: i32) {
        self.call(SET_MAX_WANTED_LEVEL, &mut [u64::from(level.cast_unsigned())]);
    }

    /// `entity`'s world position; for a ped in a vehicle, its own rather than the vehicle's.
    pub fn entity_coords(&self, entity: ScriptRef) -> [f32; 3] {
        let [xy, z] = self.call(GET_ENTITY_COORDS, &mut [entity.0[0], entity.0[1], 1]);
        [f32::from_bits(xy as u32), f32::from_bits((xy >> 32) as u32), f32::from_bits(z as u32)]
    }

    pub fn is_autosave_on(&self) -> bool {
        self.call(IS_AUTOSAVE_ON, &mut [])[0] & 0xFF != 0
    }

    pub fn set_entity_invincible(&self, entity: ScriptRef, on: bool) {
        self.call(SET_ENTITY_INVINCIBLE, &mut [entity.0[0], entity.0[1], u64::from(on)]);
    }

    pub fn set_ped_can_be_dragged_out(&self, ped: ScriptRef, can: bool) {
        self.call(SET_PED_CAN_BE_DRAGGED_OUT, &mut [ped.0[0], ped.0[1], u64::from(can)]);
    }

    /// `ped` is the player's ped, not a player index.
    pub fn set_everyone_ignore_player(&self, ped: ScriptRef, ignore: bool) {
        self.call(SET_EVERYONE_IGNORE_PLAYER, &mut [ped.0[0], ped.0[1], u64::from(ignore)]);
    }

    /// `ped` is the player's ped, not a player index.
    pub fn set_police_ignore_player(&self, ped: ScriptRef, ignore: bool) {
        self.call(SET_POLICE_IGNORE_PLAYER, &mut [ped.0[0], ped.0[1], u64::from(ignore)]);
    }

    /// Makes `weather` (`probe::joaat` of a weather type name, e.g. `AM_Rain`) the current weather at once and
    /// keeps it until `clear_weather_type_persist`. A name the table lacks changes nothing; read the result back
    /// with `weather_type_hashes`.
    pub fn set_weather_type_persist(&self, weather: u32) {
        self.call(SET_WEATHER_TYPE, &mut [u64::from(weather), 1, 1, 0, 0, 0, 0]);
    }

    pub fn clear_weather_type_persist(&self) {
        self.call(CLEAR_WEATHER_TYPE_PERSIST, &mut []);
    }

    /// The hashes of weather table entries `PREV` and `NEXT`.
    pub fn weather_type_hashes(&self) -> [u32; 2] {
        [
            self.call(GET_PREV_WEATHER_TYPE_HASH_NAME, &mut [])[0] as u32,
            self.call(GET_NEXT_WEATHER_TYPE_HASH_NAME, &mut [])[0] as u32,
        ]
    }

    pub fn rain_level(&self) -> f32 {
        f32::from_bits(self.call(GET_RAIN_LEVEL, &mut [])[0] as u32)
    }

    fn vehicle_script_values(&self, guid: u32, ptr: usize) -> VehicleScriptValues {
        let entity = self.script_ref(ptr);
        if entity == ScriptRef::default() || entity.0[0] as u32 == 0xFFFF_FFFF {
            return VehicleScriptValues { guid, script: None, hud: None };
        }
        let script = self.entity_script_if_extension(entity);
        let hud = self.entity_hud_if_extension(entity);
        VehicleScriptValues { guid, script, hud }
    }

    /// 0xC51680 calls 0x4372D0 then blindly invokes extension vtable +8. An entity without the
    /// 9423CDDB extension must not reach GET_ENTITY_SCRIPT: report no value rather than fault there.
    fn entity_script_if_extension(&self, entity: ScriptRef) -> Option<u32> {
        if !self.has_extension(entity, 0x9423_CDDB) { return None; }
        let mut args = [entity.0[0], entity.0[1]];
        Some(self.call(GET_ENTITY_SCRIPT, &mut args)[0] as u32)
    }

    /// 0x7BA630 likewise dereferences extension 291DD2F1 before the HUD query can return zero.
    fn entity_hud_if_extension(&self, entity: ScriptRef) -> Option<u32> {
        if !self.has_extension(entity, 0x291D_D2F1) { return None; }
        let mut args = [entity.0[0], entity.0[1]];
        Some(self.call(GET_ENTITY_HUD_HANDLE, &mut args)[0] as u32)
    }

    /// The class test 0x7BA630/0xC51680/0xD35050 make: registry extension vtable +8(class id).
    fn has_extension(&self, entity: ScriptRef, class: u32) -> bool {
        let extension: unsafe extern "system" fn(*const ScriptRef) -> usize =
            unsafe { core::mem::transmute(self.base + 0x437_2D0) };
        let ext = unsafe { extension(&raw const entity) };
        let Some(vtable) = mem::ptr(ext) else { return false };
        let Some(check) = mem::ptr(vtable + 8) else { return false };
        let check: unsafe extern "system" fn(usize, u32) -> bool =
            unsafe { core::mem::transmute(check) };
        unsafe { check(ext, class) }
    }

    pub fn entity_speed(&self, entity: ScriptRef) -> f32 {
        f32::from_bits(self.call(GET_ENTITY_SPEED, &mut [entity.0[0], entity.0[1]])[0] as u32)
    }

    pub fn set_blocking_of_non_temporary_events(&self, ped: ScriptRef, block: bool) {
        self.call(SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &mut [ped.0[0], ped.0[1], u64::from(block)]);
    }

    /// The script reference of a game entity, as the title's own handlers make one (0x2A6520(entity, &out, 2)).
    pub(crate) fn script_ref(&self, entity: usize) -> ScriptRef {
        let mut out = ScriptRef::default();
        let make: unsafe extern "system" fn(usize, *mut ScriptRef, u32) =
            unsafe { core::mem::transmute::<usize, _>(self.base + MAKE_SCRIPT_REF.rva) };
        unsafe { make(entity, &raw mut out, 2) };
        out
    }

    /// Submits a vehicle creation through the title's own request entry 0x4ABE250 and returns its request id and
    /// status (5: accepted; the vehicle is built later by a job). 0x4ABE250 reads the request before it returns
    /// (into its own stack parameters, 0x4AB8920; the mod array and variation data are copied by value) and
    /// passes only its own objects to the queue (0x7920B0), so the request may end with this call.
    fn create_vehicle_request(&self, model: u64, at: [f32; 3], heading_rad: f32) -> (u32, i32) {
        let mut request = VehicleRequest::new(model, at, heading_rad);
        request.mods = request.inline_mods.as_ptr();
        let callbacks = NoCallbacks([0; 12]);
        let mut status = 0i32;
        let create: unsafe extern "system" fn(*mut VehicleRequest, *const NoCallbacks, *mut i32) -> u32 =
            unsafe { core::mem::transmute::<usize, _>(self.base + CREATE_VEHICLE_REQUEST.rva) };
        let id = unsafe { create(&raw mut request, &raw const callbacks, &raw mut status) };
        (id, status)
    }

    pub fn task_vehicle_drive_wander(&self, ped: ScriptRef, vehicle: ScriptRef, speed: f32, style: u32) {
        let mut args = [ped.0[0], ped.0[1], vehicle.0[0], vehicle.0[1], f32_slot(speed), u64::from(style), 0];
        self.call(TASK_VEHICLE_DRIVE_WANDER, &mut args);
    }
}

/// The test-run demo: calls `SET_ENTITY_COORDS` on the local player with `at` and `heading`, then
/// `SET_WAYPOINT` with `waypoint`, and returns the player reference used, for the log. `Ok` means only that both
/// handlers were called and returned. The caller checks the effects: the player's position near `at`, and the
/// GPS slot 0 route to `waypoint`. `SET_WAYPOINT` takes the path traced in docs/gta6-natives.md only outside a
/// network session (0x5542460); `heading` goes in a `f32` slot whose meaning is unknown.
pub fn call_teleport_and_set_waypoint(
    image: &Image,
    at: [f32; 3],
    heading: f32,
    waypoint: [f32; 3],
    timeout: Duration,
) -> Result<ScriptRef, String> {
    install(image)?;
    run(
        move |t| {
            let ped = t.local_player_ped();
            if ped == ScriptRef::default() {
                return Err("GET_PLAYER_PED(local) returned no reference".to_owned());
            }
            t.set_entity_coords(ped, at, heading);
            t.set_waypoint(waypoint);
            Ok(ped)
        },
        timeout,
    )?
}

/// Test-run helper: move the local player through the game's own SET_ENTITY_COORDS handler.
pub fn teleport(image: &Image, at: [f32; 3], heading: f32) -> Result<(), String> {
    install(image)?;
    run(move |t| {
        let ped = t.local_player_ped();
        if ped == ScriptRef::default() { return Err("GET_PLAYER_PED(local) returned no reference".to_owned()); }
        t.set_entity_coords(ped, at, heading);
        Ok(())
    }, Duration::from_secs(15))??;
    Ok(())
}

/// A model key: MurmurHash3 x64-128, seed 0, of the lower-case model name; the low 64 bits (h1). The title's
/// hash 0x4F66DE0 uses the MurmurHash3 x64 constants; the algorithm and the key values in the tests are
/// gta6master's (analysis/vehicle-model-catalog-scarlett.md).
pub fn model_key(name: &str) -> u64 {
    const C1: u64 = 0x87C3_7B91_1142_53D5;
    const C2: u64 = 0x4CF5_AD43_2745_937F;
    fn fmix(mut k: u64) -> u64 {
        k ^= k >> 33;
        k = k.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        k ^= k >> 33;
        k = k.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
        k ^ (k >> 33)
    }
    let mix1 = |k: u64| k.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    let mix2 = |k: u64| k.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    let data: Vec<u8> = name.bytes().map(|b| b.to_ascii_lowercase()).collect();
    let (mut h1, mut h2) = (0u64, 0u64);
    let (blocks, tail) = data.as_chunks::<16>();
    for block in blocks {
        let (k1, k2) = block.split_at(8);
        h1 ^= mix1(u64::from_le_bytes(k1.try_into().unwrap_or_default()));
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52DC_E729);
        h2 ^= mix2(u64::from_le_bytes(k2.try_into().unwrap_or_default()));
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5AB5);
    }
    let lane = |bytes: &[u8]| bytes.iter().rev().fold(0u64, |k, &b| (k << 8) | u64::from(b));
    if tail.len() > 8 {
        h2 ^= mix2(lane(&tail[8..]));
    }
    if !tail.is_empty() {
        h1 ^= mix1(lane(&tail[..tail.len().min(8)]));
    }
    let len = data.len() as u64;
    h1 ^= len;
    h2 ^= len;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix(h1);
    h2 = fmix(h2);
    h1.wrapping_add(h2)
}

/// A game function called directly, not a script handler; `verify_code` checks its first bytes.
#[derive(Clone, Copy)]
struct Code {
    name: &'static str,
    rva: usize,
    prologue: &'static [u8],
}

/// `(request*, callbacks*, i32* status)` -> request id. Status 0 at entry, 1 queue not ready, 2 model/position
/// check failed (0x4AB8720), 3 not a vehicle model (0x4AB8800), 4 submit failed, 5 accepted (0x4ABE6C5).
/// Found by gta6master (analysis/vehicle-spawn-scarlett.md).
const CREATE_VEHICLE_REQUEST: Code = Code {
    name: "CreateVehicleRequest",
    rva: 0x4AB_E250,
    prologue: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x68, 0x08, 0x00, 0x00],
};
/// `(entity*, ScriptRef* out, 2)`: the script reference handlers return for an entity.
const MAKE_SCRIPT_REF: Code =
    Code { name: "MakeScriptRef", rva: 0x2A_6520, prologue: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x38] };

/// `GET_RAIN_LEVEL`'s getter, `vmovss xmm0,[rip+0x79BC0DC]; ret`: the displacement pins `weather::RAIN_LEVEL`,
/// which `world::weather` reads without calling the game.
const RAIN_LEVEL_GETTER: Code =
    Code { name: "GetRainLevel", rva: 0x318_A120, prologue: &[0xC5, 0xFA, 0x10, 0x05, 0xDC, 0xC0, 0x9B, 0x07, 0xC3] };

fn verify_code(image: &Image, c: Code) -> Result<(), String> {
    let mut found = vec![0u8; c.prologue.len()];
    if mem::read_bytes(image.at(c.rva), &mut found) && found == c.prologue {
        Ok(())
    } else {
        Err(format!("{} at RVA {:#X}: first bytes {found:02X?}, not the expected ones", c.name, c.rva))
    }
}

// The request layout and the spawn sequence below are adapted from gta6master's src/vehicle_spawn.cpp:
// Copyright (c) 2026 gta6master contributors, MIT License.

/// The request 0x4ABE250 reads, 0xC0 bytes (gta6master's layout; the offsets 0x4ABE250 itself reads are `+0x20`,
/// `+0x39`, `+0x3A`, `+0x46`, `+0x48`, `+0x64`, `+0x68`, `+0xA0`, `+0xB0`, `+0xB4`, `+0xB8`).
#[repr(C, align(16))]
struct VehicleRequest {
    model: u64,
    random_type: u32,
    reserved0: u32,
    variation: usize,
    variation_key: u32,
    region: i32,
    position: [f32; 4],
    heading_rad: f32,
    ground_offset: f32,
    flags: [u8; 0x18],
    tuning: f32,
    placement_radius: f32,
    reserved1: u64,
    mod_capacity: u32,
    mod_count: u32,
    mods: *const u32,
    inline_mods: [u32; 9],
    reserved2: [u32; 3],
    rotation: [f32; 4],
    script_hash: u32,
    source_index: i32,
    extra_tuning: f32,
    reserved3: u32,
}

const _: () = {
    assert!(size_of::<VehicleRequest>() == 0xC0);
    assert!(core::mem::offset_of!(VehicleRequest, position) == 0x20);
    assert!(core::mem::offset_of!(VehicleRequest, flags) == 0x38);
    assert!(core::mem::offset_of!(VehicleRequest, mods) == 0x68);
    assert!(core::mem::offset_of!(VehicleRequest, rotation) == 0xA0);
    assert!(core::mem::offset_of!(VehicleRequest, extra_tuning) == 0xB8);
};

impl VehicleRequest {
    /// gta6master's basic spawn: only the options `+0x3A` and `+0x45` set, placement radius 3.0, nine inline mod
    /// slots and none used. `mods` must point at `inline_mods` once the request is in place.
    fn new(model: u64, at: [f32; 3], heading_rad: f32) -> VehicleRequest {
        let mut flags = [0u8; 0x18];
        flags[0x3A - 0x38] = 1;
        flags[0x45 - 0x38] = 1;
        VehicleRequest {
            model,
            random_type: 0,
            reserved0: 0,
            variation: 0,
            variation_key: 0,
            region: -1,
            position: [at[0], at[1], at[2], 0.0],
            heading_rad,
            ground_offset: 0.0,
            flags,
            tuning: 0.0,
            placement_radius: 3.0,
            reserved1: 0,
            mod_capacity: 9,
            mod_count: 0,
            mods: core::ptr::null(),
            inline_mods: [0; 9],
            reserved2: [0; 3],
            rotation: [0.0; 4],
            script_hash: 0,
            source_index: -1,
            extra_tuning: 0.0,
            reserved3: 0,
        }
    }
}

/// Three empty callback descriptors (0x20 bytes each): each is installed only when its `+8` function is set.
#[repr(C, align(16))]
struct NoCallbacks([u64; 12]);

/// The vehicle pool `[0xABBE8C8]` the factory 0xF3E640 allocates from: entries of `stride` bytes at `storage`,
/// one `u32` per slot at `slots`; an allocated slot has all `mask` bits set and changes when reused.
#[derive(Clone, Copy, PartialEq, Eq)]
struct VehiclePool {
    storage: usize,
    stride: usize,
    capacity: usize,
    slots: usize,
    mask: u32,
}

const VEHICLE_POOL_RVA: usize = 0xABB_E8C8;

impl VehiclePool {
    /// The pool, if its header has the layout gta6master found (stride 0x100, mask 0x1FFFF).
    fn read(base: usize) -> Option<VehiclePool> {
        let pool = mem::ptr(base + VEHICLE_POOL_RVA)?;
        let p = VehiclePool {
            storage: mem::ptr(pool)?,
            stride: mem::read::<u32>(pool + 0x8)? as usize,
            capacity: mem::read::<u32>(pool + 0xC)? as usize,
            slots: mem::ptr(pool + 0x28)?,
            mask: mem::read::<u32>(pool + 0x30)?,
        };
        (p.stride == 0x100 && (1..=16_384).contains(&p.capacity) && p.mask == 0x1_FFFF).then_some(p)
    }

    fn slot_states(&self) -> Option<Vec<u32>> {
        let mut bytes = vec![0u8; self.capacity * 4];
        mem::read_bytes(self.slots, &mut bytes)
            .then(|| bytes.as_chunks::<4>().0.iter().map(|&c| u32::from_le_bytes(c)).collect())
    }

    fn entity(&self, slot: usize) -> usize {
        self.storage + slot * self.stride
    }

    /// Whether `slot` still holds the allocation `state` names and a vehicle of `model`: the entity's model info
    /// (`+0x20`) holds the model key at `+0x60` (as 0x1B95E00 reads it) and type 5 at `+0x99`.
    fn holds(&self, slot: usize, state: u32, model: u64) -> bool {
        let entity = self.entity(slot);
        state & self.mask == self.mask
            && mem::read::<u32>(self.slots + slot * 4) == Some(state)
            && mem::ptr(entity + 0x20).is_some_and(|info| {
                mem::read::<u64>(info + 0x60) == Some(model) && mem::read::<u8>(info + 0x99).is_some_and(|t| t & 7 == 5)
            })
    }

    /// The slots allocated since `before` that hold a vehicle of `model` whose world position is within
    /// `SPAWN_MATCH_M` of `at` horizontally, with their slot states.
    fn new_vehicles_near(&self, before: &[u32], model: u64, at: V3) -> Option<Vec<(usize, u32)>> {
        let after = self.slot_states()?;
        Some(
            after
                .into_iter()
                .zip(before)
                .enumerate()
                .filter(|&(slot, (state, &old))| state != old && self.holds(slot, state, model))
                .filter(|&(slot, _)| world::position(self.entity(slot)).is_some_and(|p| dist2d(p, at) <= SPAWN_MATCH_M))
                .map(|(slot, (state, _))| (slot, state))
                .collect(),
        )
    }
}

/// Test runs: the world position of every vehicle of `model` in the vehicle pool, read from memory only; None when
/// the pool does not have the expected layout.
pub fn vehicles_of_model(image: &Image, model: u64) -> Option<Vec<V3>> {
    let pool = VehiclePool::read(image.base)?;
    let states = pool.slot_states()?;
    Some(
        states
            .into_iter()
            .enumerate()
            .filter(|&(slot, state)| pool.holds(slot, state, model))
            .filter_map(|(slot, _)| world::position(pool.entity(slot)))
            .collect(),
    )
}

/// How far from the requested point a new vehicle of the model may stand and still count as ours. The request
/// asks for a 3 m placement radius (`+0x54`, gta6master); z is left out because 0x4AB8920 moves the point to
/// the ground (0xFDBA70).
const SPAWN_MATCH_M: f32 = 5.0;

/// How often `spawn_vehicle` checks the model and the pool, and waits after a busy queue (gta6master's periods).
const SPAWN_POLL: Duration = Duration::from_millis(100);
const SPAWN_QUEUE_BUSY: Duration = Duration::from_millis(250);

/// A vehicle `spawn_vehicle` made: its script reference, and its entity in the vehicle pool, so a caller can tell
/// it from any other car by the entity's guid.
#[derive(Clone, Copy, Debug)]
pub struct Spawned {
    pub vehicle: ScriptRef,
    pub entity: usize,
}

/// Test runs: spawns a vehicle of `model` (a `model_key`) at `at`, facing `heading_rad` (radians, as gta6master
/// found for the title's headings), through the title's own request path, and returns it.
/// Requests the model, waits until it is loaded, submits one creation request (0x4ABE250), then waits for a new
/// vehicle of that model within `SPAWN_MATCH_M` of `at` in the vehicle pool. Blocks the calling thread, never the
/// script thread; `timeout` bounds the whole spawn. Two such vehicles at once make the result ambiguous, which is
/// an error.
///
/// The model request is never released: `REQUEST_MODEL` files it under whichever script thread ran the job, so a
/// release from a later job could remove another script's request, and a held request in a test run costs only
/// the model staying loaded.
pub fn spawn_vehicle(
    image: &Image,
    model: u64,
    at: [f32; 3],
    heading_rad: f32,
    timeout: Duration,
) -> Result<Spawned, String> {
    install(image)?;
    verify_code(image, CREATE_VEHICLE_REQUEST)?;
    verify_code(image, MAKE_SCRIPT_REF)?;
    let deadline = std::time::Instant::now() + timeout;
    let left = || deadline.saturating_duration_since(std::time::Instant::now());
    let valid = run(
        move |t| {
            let valid = t.is_model_valid(model) && t.is_model_a_vehicle(model);
            if valid {
                t.request_model(model);
            }
            valid
        },
        timeout,
    )
    .map_err(|e| format!("model check: {e}"))?;
    if !valid {
        return Err(format!("model {model:#018X} is not a valid vehicle model"));
    }
    let past = || format!("model {model:#018X}: no vehicle within the timeout");
    while !run(move |t| t.has_model_loaded(model), left()).map_err(|e| format!("load check: {e}"))? {
        if left() < SPAWN_POLL {
            return Err(format!("{}; the model did not load", past()));
        }
        std::thread::sleep(SPAWN_POLL);
    }
    let (pool, before, id) = loop {
        let submitted = run(
            move |t| {
                let pool = VehiclePool::read(t.base).ok_or("the vehicle pool does not have the expected layout")?;
                let before = pool.slot_states().ok_or("the vehicle pool slots could not be read")?;
                let (id, status) = t.create_vehicle_request(model, at, heading_rad);
                Ok::<_, &str>((pool, before, id, status))
            },
            left(),
        )
        .map_err(|e| format!("create request: {e}"))??;
        match submitted {
            (pool, before, id, 5) => break (pool, before, id),
            (.., 1) if left() > SPAWN_QUEUE_BUSY => std::thread::sleep(SPAWN_QUEUE_BUSY),
            (.., status) => return Err(format!("CreateVehicleRequest refused the request, status {status}")),
        }
    };
    loop {
        let before = before.clone();
        let found = run(
            move |t| {
                if VehiclePool::read(t.base) != Some(pool) {
                    return Err("the vehicle pool changed".to_owned());
                }
                let new =
                    pool.new_vehicles_near(&before, model, at).ok_or("the vehicle pool slots could not be read")?;
                match new[..] {
                    [(slot, state)] if pool.holds(slot, state, model) => {
                        let entity = pool.entity(slot);
                        let vehicle = t.script_ref(entity);
                        let seen = t.entity_coords(vehicle);
                        if dist2d(seen, at) <= SPAWN_MATCH_M {
                            Ok(Some(Spawned { vehicle, entity }))
                        } else {
                            Err(format!("the reference made for the new vehicle reads position {seen:?}"))
                        }
                    }
                    [] | [_] => Ok(None),
                    _ => Err(format!(
                        "{} new vehicles of the model within {SPAWN_MATCH_M} m; which one is request {id} is unknown",
                        new.len()
                    )),
                }
            },
            left(),
        )
        .map_err(|e| format!("pool check: {e}"))??;
        if let Some(spawned) = found {
            return Ok(spawned);
        }
        if left() < SPAWN_POLL {
            return Err(format!("{}; request {id} was accepted", past()));
        }
        std::thread::sleep(SPAWN_POLL);
    }
}

// Test-run logging of vehicle creation (docs/gta6-natives.md 3.2): the spawn-request builder 0x4AB94C0 that the
// handler 0x4A801F0 calls, and the request processor 0xF3DE40 that builds a vehicle from a queued request. Both
// are wrapped: the stub logs the arguments, calls the original through a trampoline that replays the
// overwritten 15 bytes, then logs the result.

/// One call of the spawn-request builder 0x4AB94C0.
#[derive(Clone, Debug)]
pub struct SpawnRequestCall {
    /// The return address's RVA: 0x4A80238 when the handler 0x4A801F0 called.
    pub caller_rva: usize,
    /// The 48-byte request (script slots 0-5): `+0x0` `u32` hash, `+0x10` position, `+0x20` `f32`, `+0x28` flags.
    pub request: Vec<u8>,
    pub slot6: u64,
    pub slot7: u32,
    /// What the handler returns to the script.
    pub result: u64,
    /// `[0xA922F10]` bytes `+0x60..+0xB0` after the call: the queue the builder inserts into (`+0x60`) and the
    /// counts the spawn job reads (`+0x74`, `+0x88`, `+0x8C`, `+0xA8`).
    pub queue: Vec<u8>,
    seq: u64,
    finished: bool,
}

/// One call of the request processor 0xF3DE40.
#[derive(Clone, Debug)]
pub struct SpawnBuildCall {
    pub request: usize,
    /// Request bytes `+0x630..+0x6A0`: model id `+0x630` and `+0x634` (the factory 0xF3E640's arguments),
    /// `+0x638`, `+0x644`, script-reference flag `+0x690`.
    pub fields: Vec<u8>,
    /// The vehicle the factory returned, 0 when none, and its vtable's RVA.
    pub vehicle: usize,
    pub vehicle_vtable_rva: usize,
    seq: u64,
    finished: bool,
}

const SPAWN_REQUEST_RVA: usize = 0x4AB_94C0;
const SPAWN_BUILD_RVA: usize = 0xF3_DE40;
const SPAWN_QUEUE_MANAGER_RVA: usize = 0xA92_2F10;
const SPAWN_REQUEST_PROLOGUE: [u8; 15] = [
    0x56, // push rsi
    0x57, // push rdi
    0x53, // push rbx
    0x48, 0x81, 0xEC, 0x20, 0x09, 0x00, 0x00, // sub rsp,920h
    0x48, 0x8D, 0x44, 0x24, 0x60, // lea rax,[rsp+60h]
];
const SPAWN_BUILD_PROLOGUE: [u8; 15] = [
    0x56, // push rsi
    0x57, // push rdi
    0x48, 0x83, 0xEC, 0x38, // sub rsp,38h
    0x48, 0x89, 0xCE, // mov rsi,rcx
    0x8B, 0x89, 0x30, 0x06, 0x00, 0x00, // mov ecx,[rcx+630h]
];

/// Records not yet taken: a script that requests a vehicle every frame must not grow the log without bound.
const SPAWN_LOG_CAP: usize = 256;
static SPAWN_REQUESTS: Mutex<Vec<SpawnRequestCall>> = Mutex::new(Vec::new());
static SPAWN_BUILDS: Mutex<Vec<SpawnBuildCall>> = Mutex::new(Vec::new());
static SPAWN_SEQ: AtomicU64 = AtomicU64::new(0);
/// Calls not recorded because the log was full.
pub static SPAWN_LOG_DROPPED: AtomicU64 = AtomicU64::new(0);
static SPAWN_REQUEST_RESUME: AtomicUsize = AtomicUsize::new(0);
static SPAWN_BUILD_RESUME: AtomicUsize = AtomicUsize::new(0);
static SPAWN_LOG_INSTALLED: OnceLock<Result<(), String>> = OnceLock::new();

/// A stub that calls `enter(rcx, rdx, r8, return address)`, then `original` with the caller's arguments, then
/// `leave(enter's result, original's result)`, and returns the original's result. The originals take at most
/// four integer arguments in registers.
macro_rules! logged_call_stub {
    ($name:ident, $enter:path, $original:path, $leave:path) => {
        #[unsafe(naked)]
        unsafe extern "system" fn $name() {
            core::arch::naked_asm!(
                "push rbx",
                "sub rsp, 0x40",
                "mov [rsp + 0x20], rcx",
                "mov [rsp + 0x28], rdx",
                "mov [rsp + 0x30], r8",
                "mov [rsp + 0x38], r9",
                "mov r9, [rsp + 0x48]",
                "call {enter}",
                "mov rbx, rax",
                "mov rcx, [rsp + 0x20]",
                "mov rdx, [rsp + 0x28]",
                "mov r8, [rsp + 0x30]",
                "mov r9, [rsp + 0x38]",
                "call {original}",
                "mov [rsp + 0x20], rax",
                "mov rcx, rbx",
                "mov rdx, rax",
                "call {leave}",
                "mov rax, [rsp + 0x20]",
                "add rsp, 0x40",
                "pop rbx",
                "ret",
                enter = sym $enter,
                original = sym $original,
                leave = sym $leave,
            )
        }
    };
}

logged_call_stub!(spawn_request_stub, spawn_request_enter, spawn_request_original, spawn_request_leave);
logged_call_stub!(spawn_build_stub, spawn_build_enter, spawn_build_original, spawn_build_leave);

#[unsafe(naked)]
unsafe extern "system" fn spawn_request_original() {
    core::arch::naked_asm!(
        "push rsi",
        "push rdi",
        "push rbx",
        "sub rsp, 0x920",
        "lea rax, [rsp + 0x60]",
        "jmp qword ptr [rip + {resume}]",
        resume = sym SPAWN_REQUEST_RESUME,
    )
}

#[unsafe(naked)]
unsafe extern "system" fn spawn_build_original() {
    core::arch::naked_asm!(
        "push rsi",
        "push rdi",
        "sub rsp, 0x38",
        "mov rsi, rcx",
        "mov ecx, [rcx + 0x630]",
        "jmp qword ptr [rip + {resume}]",
        resume = sym SPAWN_BUILD_RESUME,
    )
}

fn bytes_at(addr: usize, len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    if mem::read_bytes(addr, &mut buf) { buf } else { Vec::new() }
}

/// Appends a record unless the log is full; returns its sequence number, `u64::MAX` when dropped.
fn record<T>(log: &Mutex<Vec<T>>, make: impl FnOnce(u64) -> T) -> u64 {
    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
    if log.len() >= SPAWN_LOG_CAP {
        SPAWN_LOG_DROPPED.fetch_add(1, Ordering::Relaxed);
        return u64::MAX;
    }
    let seq = SPAWN_SEQ.fetch_add(1, Ordering::Relaxed);
    log.push(make(seq));
    seq
}

fn finish<T>(log: &Mutex<Vec<T>>, seq: u64, matches: impl Fn(&T) -> bool, fill: impl FnOnce(&mut T)) {
    if seq == u64::MAX {
        return;
    }
    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = log.iter_mut().rev().find(|r| matches(r)) {
        fill(r);
    }
}

/// Moves the finished records out; calls still in flight stay to receive their results.
fn take_finished<T>(log: &Mutex<Vec<T>>, finished: impl Fn(&T) -> bool) -> Vec<T> {
    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
    let (done, open) = std::mem::take(&mut *log).into_iter().partition(|r| finished(r));
    *log = open;
    done
}

extern "system" fn spawn_request_enter(request: usize, slot6: u64, slot7: u64, returns_to: usize) -> u64 {
    let base = BASE.load(Ordering::Relaxed);
    record(&SPAWN_REQUESTS, |seq| SpawnRequestCall {
        caller_rva: returns_to.wrapping_sub(base),
        request: bytes_at(request, 48),
        slot6,
        slot7: slot7 as u32,
        result: 0,
        queue: Vec::new(),
        seq,
        finished: false,
    })
}

extern "system" fn spawn_request_leave(seq: u64, result: u64) {
    let manager = mem::ptr(BASE.load(Ordering::Relaxed) + SPAWN_QUEUE_MANAGER_RVA);
    let queue = manager.map_or_else(Vec::new, |m| bytes_at(m + 0x60, 0x50));
    finish(
        &SPAWN_REQUESTS,
        seq,
        |r| r.seq == seq,
        |r| {
            r.result = result;
            r.queue = queue;
            r.finished = true;
        },
    );
}

extern "system" fn spawn_build_enter(request: usize, _: u64, _: u64, _: usize) -> u64 {
    record(&SPAWN_BUILDS, |seq| SpawnBuildCall {
        request,
        fields: bytes_at(request + 0x630, 0x70),
        vehicle: 0,
        vehicle_vtable_rva: 0,
        seq,
        finished: false,
    })
}

extern "system" fn spawn_build_leave(seq: u64, vehicle: usize) {
    let base = BASE.load(Ordering::Relaxed);
    let vtable_rva = mem::ptr(vehicle).map_or(0, |v| v.wrapping_sub(base));
    finish(
        &SPAWN_BUILDS,
        seq,
        |r| r.seq == seq,
        |r| {
            r.vehicle = vehicle;
            r.vehicle_vtable_rva = vtable_rva;
            r.finished = true;
        },
    );
}

/// Test runs only: checks this build, pins this DLL and wraps the spawn-request builder 0x4AB94C0 and the
/// request processor 0xF3DE40 so every call is logged; `take_spawn_log` hands the records over. Once per
/// process; later calls return the first result.
pub fn install_spawn_log(image: &Image) -> Result<(), String> {
    SPAWN_LOG_INSTALLED
        .get_or_init(|| {
            for c in COMMANDS {
                verify(image, c)?;
            }
            let sites: [(&str, usize, [u8; 15], unsafe extern "system" fn(), &AtomicUsize); 2] = [
                (
                    "spawn-request builder",
                    SPAWN_REQUEST_RVA,
                    SPAWN_REQUEST_PROLOGUE,
                    spawn_request_stub,
                    &SPAWN_REQUEST_RESUME,
                ),
                (
                    "spawn-request processor",
                    SPAWN_BUILD_RVA,
                    SPAWN_BUILD_PROLOGUE,
                    spawn_build_stub,
                    &SPAWN_BUILD_RESUME,
                ),
            ];
            for (name, rva, expected, ..) in sites {
                let mut prologue = [0u8; 15];
                if !mem::read_bytes(image.at(rva), &mut prologue) || prologue != expected {
                    return Err(format!("{name} at RVA {rva:#X}: prologue is {prologue:02X?}, not the expected one"));
                }
            }
            pin_this_module()?;
            BASE.store(image.base, Ordering::Relaxed);
            for (name, rva, _, stub, resume) in sites {
                let site = image.at(rva);
                resume.store(site + 15, Ordering::Release);
                let mut patch = [0x90u8; 15];
                patch[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
                patch[6..14].copy_from_slice(&(stub as usize).to_le_bytes());
                patch_code(site, patch).map_err(|e| format!("{name} hook: {e}"))?;
            }
            Ok(())
        })
        .clone()
}

/// The spawn calls finished since the last take, oldest first.
pub fn take_spawn_log() -> (Vec<SpawnRequestCall>, Vec<SpawnBuildCall>) {
    (take_finished(&SPAWN_REQUESTS, |r| r.finished), take_finished(&SPAWN_BUILDS, |r| r.finished))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_keys_match_the_keys_the_game_uses() {
        assert_eq!(model_key("yosemite"), 0x3A3B_70BC_9FAE_DEE9);
        assert_eq!(model_key("swamp"), 0x1064_EA86_4C37_F874);
        assert_eq!(model_key("Digger"), 0xC5D7_B9CD_1CA9_D5DE);
        assert_eq!(model_key("caracara4x4"), 0x72FF_33CB_56CB_AFCB);
    }

    #[test]
    fn weather_names_hash_to_the_entry_hashes_the_game_holds() {
        // Entry hashes read from the weather table at run time (gta6-evidence 7.1), named in common.rpf/#414.
        assert_eq!(crate::probe::joaat("AM_Shower_Clear_Sp"), 0x8A19_0DDB);
        assert_eq!(crate::probe::joaat("HIGHPRESSURE"), 0xF5A8_7B65);
    }

    #[test]
    fn a_spawn_call_in_flight_during_a_take_keeps_its_result() {
        let seq = spawn_request_enter(0, 7, 3, 0);
        assert!(take_spawn_log().0.is_empty(), "an unfinished call was handed over");
        spawn_request_leave(seq, 0x1234);
        let (requests, _) = take_spawn_log();
        assert_eq!(requests.len(), 1);
        assert_eq!((requests[0].slot6, requests[0].slot7, requests[0].result), (7, 3, 0x1234));
    }

    /// The job tests share the one job queue.
    static QUEUE: Mutex<()> = Mutex::new(());

    #[test]
    fn a_started_job_that_does_not_finish_in_time_is_reported_unfinished() {
        let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let script_thread = std::thread::spawn(|| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !PENDING.load(Ordering::Acquire) {
                assert!(std::time::Instant::now() < deadline, "the job was never queued");
                std::thread::yield_now();
            }
            drain();
        });
        let timeout = Duration::from_millis(500);
        let result = run(move |_| release_rx.recv().is_ok(), timeout);
        release_tx.send(()).unwrap();
        script_thread.join().unwrap();
        assert_eq!(result, Err(RunError::Unfinished { timeout }));
    }

    #[test]
    fn a_reading_waits_for_its_one_queued_read_and_keeps_the_last_value_read() {
        let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        static READING: Reading<u32> = Reading::new();
        static READS: AtomicU64 = AtomicU64::new(0);
        static READABLE: AtomicBool = AtomicBool::new(true);
        fn read(_: &OnScriptThread) -> Option<u32> {
            READS.fetch_add(1, Ordering::SeqCst);
            READABLE.load(Ordering::SeqCst).then_some(7)
        }
        assert_eq!(READING.take(read), None);
        // Asked every tick while no script call came: still one read.
        assert_eq!(READING.take(read), None);
        drain();
        assert_eq!(READS.load(Ordering::SeqCst), 1);
        assert_eq!(READING.take(read).map(|r| r.0), Some(7));
        READABLE.store(false, Ordering::SeqCst);
        drain();
        assert_eq!(READS.load(Ordering::SeqCst), 2);
        let (value, age) = READING.take(read).unwrap();
        assert_eq!(value, 7, "a failed read replaced the last value");
        assert!(age < Duration::from_secs(5));
        drain();
    }

    #[test]
    fn a_job_that_timed_out_never_runs_later() {
        let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        let ran = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&ran);
        let result = run(move |_| flag.store(true, Ordering::SeqCst), Duration::from_millis(20));
        assert!(result.is_err());
        drain();
        assert!(!ran.load(Ordering::SeqCst), "the cancelled job ran when a script call came after its timeout");
    }
}
