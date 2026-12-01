//! `xinput1_4.dll`: victory.exe imports XInputGetState and XInputSetState from it, so the game loads this DLL
//! from its own folder. Every XInput export forwards to the system's DLL, loaded on first use, and DllMain only
//! starts the worker thread.

use crate::game;
use core::ffi::c_void;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{ERROR_DEVICE_NOT_CONNECTED, HMODULE};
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

macro_rules! forward {
    ($name:ident($($arg:ident: $ty:ty),* $(,)?)) => {
        /// # Safety
        ///
        /// The XInput contract: the caller passes what the system's export of the same name takes.
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn $name($($arg: $ty),*) -> u32 {
            static REAL: OnceLock<usize> = OnceLock::new();
            match *REAL.get_or_init(|| resolve(concat!(stringify!($name), "\0"))) {
                0 => ERROR_DEVICE_NOT_CONNECTED,
                f => {
                    let f: unsafe extern "system" fn($($ty),*) -> u32 = unsafe { core::mem::transmute(f) };
                    unsafe { f($($arg),*) }
                }
            }
        }
    };
}

forward!(XInputGetState(user: u32, state: *mut c_void));
forward!(XInputSetState(user: u32, vibration: *mut c_void));
forward!(XInputGetCapabilities(user: u32, flags: u32, caps: *mut c_void));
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
    game::run(module as usize);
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
