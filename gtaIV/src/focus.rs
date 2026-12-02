//! Background test runs: no window of the game becomes active, from the moment the plugin loads until the game
//! exits, so the game never takes the user's foreground or keyboard.

use crate::mem;
use pqpnavi_core::log;
use std::mem::size_of;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CBT_CREATEWNDW, CallNextHookEx, GWL_EXSTYLE, GetWindowLongW, HCBT_ACTIVATE, HCBT_CREATEWND, SetWindowLongW,
    SetWindowsHookExW, WH_CBT, WS_CHILD, WS_EX_NOACTIVATE,
};

static BLOCKING: AtomicBool = AtomicBool::new(false);
static LAST_BLOCKED: AtomicUsize = AtomicUsize::new(0);

/// The user32 calls that hand a window the foreground, each replaced by a stub that fails at once:
/// `xor eax, eax; ret 4` returns FALSE, `ret 8` returns from the void call.
const FOREGROUND_CALLS: [(&str, &[u8]); 3] = [
    ("SetForegroundWindow\0", &[0x31, 0xC0, 0xC2, 0x04, 0x00]),
    ("BringWindowToTop\0", &[0x31, 0xC0, 0xC2, 0x04, 0x00]),
    ("SwitchToThisWindow\0", &[0xC2, 0x08, 0x00]),
];

unsafe extern "system" fn cbt(code: i32, window: WPARAM, data: LPARAM) -> LRESULT {
    match code as u32 {
        HCBT_CREATEWND => {
            let create = unsafe { &*(*(data as *const CBT_CREATEWNDW)).lpcs };
            if create.style as u32 & WS_CHILD == 0 {
                let w = window as HWND;
                let style = unsafe { GetWindowLongW(w, GWL_EXSTYLE) } as u32;
                unsafe { SetWindowLongW(w, GWL_EXSTYLE, (style | WS_EX_NOACTIVATE) as i32) };
            }
        }
        HCBT_ACTIVATE => {
            if LAST_BLOCKED.swap(window, Ordering::Relaxed) != window {
                log!("WINDOW {window:#x} kept from becoming active");
            }
            return 1;
        }
        _ => {}
    }
    unsafe { CallNextHookEx(null_mut(), code, window, data) }
}

fn hook(thread: u32) -> bool {
    !unsafe { SetWindowsHookExW(WH_CBT, Some(cbt), null_mut(), thread) }.is_null()
}

fn disable_foreground_calls() {
    let user32: Vec<u16> = "user32.dll\0".encode_utf16().collect();
    let user32 = unsafe { GetModuleHandleW(user32.as_ptr()) };
    for (name, stub) in FOREGROUND_CALLS {
        match unsafe { GetProcAddress(user32, name.as_ptr()) } {
            Some(f) => unsafe { mem::write_code(f as usize, stub) },
            None => log!("focus: user32 {} not found", name.trim_end_matches('\0')),
        }
    }
}

/// Keeps the game from taking the foreground: the user32 calls that hand it over fail, top-level windows are
/// created unable to activate, and activation is refused on every thread, those running now and those started later.
pub fn block_activation() {
    disable_foreground_calls();
    BLOCKING.store(true, Ordering::Relaxed);
    let (mut hooked, mut failed, mut error) = (0, 0, 0);
    let threads = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if threads != INVALID_HANDLE_VALUE {
        let pid = unsafe { GetCurrentProcessId() };
        let mut entry = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut more = unsafe { Thread32First(threads, &mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                if hook(entry.th32ThreadID) {
                    hooked += 1
                } else {
                    failed += 1;
                    error = unsafe { GetLastError() };
                }
            }
            more = unsafe { Thread32Next(threads, &mut entry) } != 0;
        }
        unsafe { CloseHandle(threads) };
    }
    log!("focus: window activation blocked on {hooked} thread(s), {failed} failed (last error {error})");
}

/// Called on each thread the game starts.
pub fn thread_started() {
    if BLOCKING.load(Ordering::Relaxed) && !hook(unsafe { GetCurrentThreadId() }) {
        log!("focus: thread {} could not be kept from activating windows", unsafe { GetCurrentThreadId() });
    }
}
