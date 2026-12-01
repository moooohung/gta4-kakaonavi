//! Calls the title's own script command handlers (the functions its scripts call to move entities, set the
//! waypoint, seat peds and give driving tasks) from inside a script command call on a script thread, as GTA IV
//! and V natives are called. Handler RVAs, ids and argument layouts: docs/gta6-natives.md.

use crate::mem::{self, Image};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;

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

/// Checks every command and the hook site against this build, then routes `HOOK` through `stub`. Once per
/// process; later calls return the first result.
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
            BASE.store(image.base, Ordering::Relaxed);
            RESUME.store(site + HOOK_PROLOGUE.len(), Ordering::Release);
            let mut patch = [0u8; 14];
            patch[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
            patch[6..].copy_from_slice(&(stub as *const () as usize).to_le_bytes());
            if !mem::write(site, patch) {
                return Err(format!("could not write the {} hook", HOOK.name));
            }
            Ok(())
        })
        .clone()
}

/// Runs `job` inside the next script call of `HOOK` and returns its result, or an error after `timeout`.
pub fn run<T: Send + 'static>(
    job: impl FnOnce(&OnScriptThread) -> T + Send + 'static,
    timeout: Duration,
) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    {
        let mut queue = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        queue.push(Box::new(move |t| {
            let _ = tx.send(job(t));
        }));
        PENDING.store(true, Ordering::Release);
    }
    rx.recv_timeout(timeout).map_err(|_| {
        format!(
            "no script called {} within {timeout:?} ({} hook entries so far)",
            HOOK.name,
            HOOK_HITS.load(Ordering::Relaxed)
        )
    })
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

    /// Moves `entity` to `pos` (world metres) facing `heading` (degrees).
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

/// The test-run demo: puts the local player at `at` facing `heading` and sets the map waypoint at `waypoint`.
/// Returns the player reference used, for the log.
pub fn teleport_and_set_waypoint(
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
