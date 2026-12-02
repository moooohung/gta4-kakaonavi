//! `xinput1_4.dll`: victory.exe imports XInputGetState and XInputSetState from it, so the game loads this DLL
//! from its own folder. Every XInput export forwards to the system's DLL, loaded on first use, and DllMain only
//! starts the worker thread.

use crate::{game, testpad};
use core::ffi::c_void;
use pqpnavi_core::log;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{ERROR_DEVICE_NOT_CONNECTED, ERROR_SUCCESS, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{DisableThreadLibraryCalls, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};
use windows_sys::Win32::System::Threading::CreateThread;

fn system_xinput() -> usize {
    static MODULE: OnceLock<usize> = OnceLock::new();
    *MODULE.get_or_init(|| {
        let mut dir = [0u16; 260];
        let len = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
        let mut path: Vec<u16> = dir[..len].to_vec();
        path.extend("\\xinput1_4.dll\0".encode_utf16());
        unsafe { LoadLibraryW(path.as_ptr()) as usize }
    })
}

fn resolve(name: &'static str) -> usize {
    match system_xinput() {
        0 => 0,
        m => unsafe { GetProcAddress(m as HMODULE, name.as_ptr()) }.map_or(0, |f| f as usize),
    }
}

/// Calls the system's export `$export`, or answers that no pad is connected when it has none.
macro_rules! call_system {
    ($export:expr, ($($arg:ident: $ty:ty),*)) => {{
        static REAL: OnceLock<usize> = OnceLock::new();
        match *REAL.get_or_init(|| resolve($export)) {
            0 => ERROR_DEVICE_NOT_CONNECTED,
            f => {
                let f: unsafe extern "system" fn($($ty),*) -> u32 = unsafe { core::mem::transmute(f) };
                unsafe { f($($arg),*) }
            }
        }
    }};
}

macro_rules! forward {
    ($name:ident($($arg:ident: $ty:ty),* $(,)?)) => {
        /// # Safety
        ///
        /// The XInput contract: the caller passes what the system's export of the same name takes.
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn $name($($arg: $ty),*) -> u32 {
            call_system!(concat!(stringify!($name), "\0"), ($($arg: $ty),*))
        }
    };
}

forward!(XInputSetState(user: u32, vibration: *mut c_void));

/// `XINPUT_STATE`.
#[repr(C)]
#[derive(Default)]
struct PadState {
    packet: u32,
    buttons: u16,
    triggers: [u8; 2],
    lx: i16,
    ly: i16,
    right: [i16; 2],
}

/// `XINPUT_CAPABILITIES`.
#[repr(C)]
struct PadCaps {
    kind: u8,
    sub_kind: u8,
    flags: u16,
    rest: [u8; 16],
}

/// # Safety
///
/// The XInput contract: `state` points to an `XINPUT_STATE`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn XInputGetState(user: u32, state: *mut c_void) -> u32 {
    let rc = call_system!("XInputGetState\0", (user: u32, state: *mut c_void));
    let state = state.cast::<PadState>();
    let real = (rc == ERROR_SUCCESS).then(|| unsafe { state.read() });
    let real_active = real.as_ref().is_some_and(|s| testpad::active(s.buttons, s.triggers, [s.lx, s.ly], s.right));
    let Some((pad, packet)) = testpad::poll(user, real_active) else { return rc };
    let base = real.map_or(0, |s| s.packet);
    unsafe {
        state.write(PadState {
            packet: base.wrapping_add(packet),
            buttons: pad.buttons,
            triggers: [0, pad.rt],
            lx: pad.lx,
            ly: pad.ly,
            right: [0, 0],
        })
    };
    ERROR_SUCCESS
}

/// # Safety
///
/// The XInput contract: `caps` points to an `XINPUT_CAPABILITIES`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn XInputGetCapabilities(user: u32, flags: u32, caps: *mut c_void) -> u32 {
    const XINPUT_DEVTYPE_GAMEPAD: u8 = 1;
    let rc = call_system!("XInputGetCapabilities\0", (user: u32, flags: u32, caps: *mut c_void));
    if rc == ERROR_SUCCESS || testpad::read(user).is_none() {
        return rc;
    }
    let pad = PadCaps { kind: XINPUT_DEVTYPE_GAMEPAD, sub_kind: XINPUT_DEVTYPE_GAMEPAD, flags: 0, rest: [0; 16] };
    unsafe { caps.cast::<PadCaps>().write(pad) };
    ERROR_SUCCESS
}
forward!(XInputGetBatteryInformation(user: u32, kind: u8, info: *mut c_void));
forward!(XInputGetKeystroke(user: u32, reserved: u32, keystroke: *mut c_void));
forward!(
    XInputGetAudioDeviceIds(
        user: u32,
        render: *mut u16,
        render_len: *mut u32,
        capture: *mut u16,
        capture_len: *mut u32,
    )
);

/// # Safety
///
/// The XInput contract.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn XInputEnable(enable: i32) {
    static REAL: OnceLock<usize> = OnceLock::new();
    if let f @ 1.. = *REAL.get_or_init(|| resolve("XInputEnable\0")) {
        let f: unsafe extern "system" fn(i32) = unsafe { core::mem::transmute(f) };
        unsafe { f(enable) }
    }
}

unsafe extern "system" fn worker(module: *mut c_void) -> u32 {
    let module = module as usize;
    // A panic unwinding out of a thread the game's process started would end that process.
    if std::panic::catch_unwind(|| game::run(module)).is_err() {
        log!("PqpNavi stopped: it panicked outside the guidance loop");
    }
    0
}

/// # Safety
///
/// Only the Windows loader calls this, with this DLL's module handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    match reason {
        DLL_PROCESS_ATTACH => unsafe {
            DisableThreadLibraryCalls(module);
            CreateThread(core::ptr::null(), 0, Some(worker), module, 0, core::ptr::null_mut());
        },
        DLL_PROCESS_DETACH => game::stop(),
        _ => {}
    }
    1
}
