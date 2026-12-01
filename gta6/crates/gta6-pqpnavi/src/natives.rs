//! Calls the title's own script command handlers (the functions its scripts call to move entities, set the
//! waypoint, seat peds and give driving tasks) from inside a script command call on a script thread, as GTA IV
//! and V natives are called. Handler RVAs, ids and argument layouts: docs/gta6-natives.md.

use crate::mem::{self, Image};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;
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
/// `(ped reference, vehicle reference, position, f32 speed, i32 driving style, f32)`; 0x44D8FA0 fills vehicle
/// mission parameters (target `+0x110`, style `+0x40`, default `0x104083`, cruise speed `+0xD4` when > 0) and
/// gives the ped a vehicle task (0x5749280 under 0x1854450, 0x1B7E490).
pub const TASK_VEHICLE_DRIVE_TO_COORD: Command =
    Command { name: "TASK_VEHICLE_DRIVE_TO_COORD", rva: 0x44C_9870, id: 0xC310_1D11_E6A5_114E, id_at: 0x7C };
/// `(ped reference, vehicle reference, f32 speed, i32 driving style, bool)`; 0x1B7E0E0 builds the same vehicle
/// task with mission 7 (0x1B7E470) and no target.
pub const TASK_VEHICLE_DRIVE_WANDER: Command =
    Command { name: "TASK_VEHICLE_DRIVE_WANDER", rva: 0x44C_9430, id: 0x62CC_82FF_B7FE_BD6A, id_at: 0x69 };

/// The driving style the title's own drive tasks default to.
pub const DEFAULT_DRIVING_STYLE: u32 = 0x10_4083;
/// `SET_PED_INTO_VEHICLE` seats.
pub const SEAT_DRIVER: i32 = -1;
pub const SEAT_ANY_FREE: i32 = -2;

const COMMANDS: [Command; 7] = [
    GET_PLAYER_PED,
    SET_ENTITY_COORDS,
    SET_WAYPOINT,
    GET_PLAYERS_LAST_VEHICLE,
    SET_PED_INTO_VEHICLE,
    TASK_VEHICLE_DRIVE_TO_COORD,
    TASK_VEHICLE_DRIVE_WANDER,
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
    {
        let mut queue = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        queue.push(Box::new(move |t| {
            if claim.compare_exchange(QUEUED, STARTED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                let _ = tx.send(job(t));
            }
        }));
        PENDING.store(true, Ordering::Release);
    }
    match rx.recv_timeout(timeout) {
        Ok(result) => Ok(result),
        Err(_) if state.compare_exchange(QUEUED, CANCELLED, Ordering::AcqRel, Ordering::Acquire).is_ok() => {
            Err(RunError::NotStarted { timeout, hook_hits: HOOK_HITS.load(Ordering::Relaxed) })
        }
        Err(_) => rx.recv_timeout(timeout).map_err(|_| RunError::Unfinished { timeout }),
    }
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

    /// `speed` in m/s; `style` is a driving-style bit set (`DEFAULT_DRIVING_STYLE`); the last argument's use is
    /// unknown and passed as `arrive_m`.
    pub fn task_vehicle_drive_to_coord(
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
        self.call(TASK_VEHICLE_DRIVE_TO_COORD, &mut args);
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
