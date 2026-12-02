//! `libHttpClient.GDK.dll` for the GTA 6 title, installed in the game folder by `gta6-install`. The engines map the
//! title's DLLs from the game folder with their own loader and bind each DLL's imports to their own functions or the
//! host's. This DLL imports only `LoadLibraryExW` and `GetProcAddress`, from the API set the title takes them from, so
//! loading the original (kept as `libHttpClient.GDK.orig.dll`) goes the way the title's own loads go. Every export is
//! a jump through a slot the first call fills with the original's export of the same name, so registers and stack
//! reach it as the caller left them. Loading this DLL also starts PqpNavi: a host thread loads `PqpNavi6.dll` from the
//! folder of the title named on the process's command line, with the host's own loader.
#![cfg_attr(not(test), no_std)]

use core::ffi::c_void;
use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

#[cfg(not(test))]
mod crt;

/// What `gta6-install` looks for to tell this DLL from the original (`PROXY_MARKER`).
static MARKER: [u8; 46] = *b"PqpNavi6 title proxy for libHttpClient.GDK.dll";

const ORIGINAL: [u16; 27] = wide("libHttpClient.GDK.orig.dll");
const TITLE_EXE: [u16; 24] = wide_bare("game_scarlett_master.exe");
const CONNECTOR: [u16; 12] = wide_bare("PqpNavi6.dll");

const fn wide<const N: usize>(s: &str) -> [u16; N] {
    let b = s.as_bytes();
    let mut w = [0u16; N];
    let mut i = 0;
    while i < b.len() {
        w[i] = b[i] as u16;
        i += 1;
    }
    w
}

const fn wide_bare<const N: usize>(s: &str) -> [u16; N] {
    assert!(s.len() == N);
    wide(s)
}

#[link(name = "api-ms-win-core-libraryloader-l1-2-0", kind = "raw-dylib")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> usize;
}

macro_rules! exports {
    ($($slot:literal $name:ident,)*) => {
        const NAMES: &[&str] = &[$(concat!(stringify!($name), "\0")),*];
        $(
            /// # Safety
            ///
            /// The original export's contract.
            #[unsafe(naked)]
            #[unsafe(no_mangle)]
            pub unsafe extern "system" fn $name() {
                core::arch::naked_asm!("mov eax, {slot}", "jmp {dispatch}", slot = const $slot, dispatch = sym dispatch);
            }
        )*
    };
}

include!("exports.rs");

static SLOTS: [AtomicUsize; NAMES.len()] = [const { AtomicUsize::new(0) }; NAMES.len()];

/// Jumps to slot `eax`'s function, resolving the slots first while they are empty. Argument registers and the stack
/// are as the caller left them when the jump is made.
#[unsafe(naked)]
unsafe extern "system" fn dispatch() {
    core::arch::naked_asm!(
        "lea r10, [rip + {slots}]",
        "mov r11, qword ptr [r10 + rax * 8]",
        "test r11, r11",
        "jz 2f",
        "jmp r11",
        "2:",
        "sub rsp, 0x88",
        "mov [rsp + 0x20], rcx",
        "mov [rsp + 0x28], rdx",
        "mov [rsp + 0x30], r8",
        "mov [rsp + 0x38], r9",
        "movaps [rsp + 0x40], xmm0",
        "movaps [rsp + 0x50], xmm1",
        "movaps [rsp + 0x60], xmm2",
        "movaps [rsp + 0x70], xmm3",
        "mov ecx, eax",
        "call {resolve}",
        "mov rcx, [rsp + 0x20]",
        "mov rdx, [rsp + 0x28]",
        "mov r8, [rsp + 0x30]",
        "mov r9, [rsp + 0x38]",
        "movaps xmm0, [rsp + 0x40]",
        "movaps xmm1, [rsp + 0x50]",
        "movaps xmm2, [rsp + 0x60]",
        "movaps xmm3, [rsp + 0x70]",
        "add rsp, 0x88",
        "jmp rax",
        slots = sym SLOTS,
        resolve = sym resolve,
    );
}

const UNRESOLVED: u8 = 0;
const RESOLVING: u8 = 1;
const RESOLVED: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(UNRESOLVED);

unsafe extern "system" fn resolve(slot: u32) -> usize {
    match STATE.compare_exchange(UNRESOLVED, RESOLVING, Ordering::Acquire, Ordering::Acquire) {
        Ok(_) => {
            resolve_all();
            STATE.store(RESOLVED, Ordering::Release);
        }
        Err(_) => {
            while STATE.load(Ordering::Acquire) != RESOLVED {
                core::hint::spin_loop();
            }
        }
    }
    SLOTS[slot as usize].load(Ordering::Acquire)
}

/// Without the original or one of its exports no call can go anywhere, so the process ends at once.
fn resolve_all() {
    let original = unsafe { LoadLibraryExW(ORIGINAL.as_ptr(), core::ptr::null_mut(), 0) };
    if original.is_null() {
        fail();
    }
    for (slot, name) in SLOTS.iter().zip(NAMES) {
        match unsafe { GetProcAddress(original, name.as_ptr()) } {
            0 => fail(),
            f => slot.store(f, Ordering::Release),
        }
    }
}

fn fail() -> ! {
    const FAST_FAIL_FATAL_APP_EXIT: u32 = 7;
    unsafe { core::arch::asm!("int 0x29", in("ecx") FAST_FAIL_FATAL_APP_EXIT, options(noreturn, nostack)) }
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    fail()
}

/// The entry point (`/ENTRY`): on process attach, starts the thread that loads the connector.
///
/// # Safety
///
/// Only the loader calls this.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn pqpnavi_entry(_module: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    const DLL_PROCESS_ATTACH: u32 = 1;
    if reason == DLL_PROCESS_ATTACH {
        core::hint::black_box(&MARKER);
        unsafe { host::start(load_connector) };
    }
    1
}

unsafe extern "system" fn load_connector(_: *mut c_void) -> u32 {
    const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x8;
    let mut path = [0u16; 1024];
    if connector_path(unsafe { host::command_line() }, &mut path).is_some() {
        unsafe { host::load_library(&path, LOAD_WITH_ALTERED_SEARCH_PATH) };
    }
    0
}

fn eq_ignore_ascii_case(a: &[u16], b: &[u16]) -> bool {
    let lower = |c: u16| if (b'A' as u16..=b'Z' as u16).contains(&c) { c + 32 } else { c };
    a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| lower(x) == lower(y))
}

/// Writes `<folder of the title exe named on the command line>\PqpNavi6.dll` and a NUL into `out`; returns its
/// length without the NUL. The command line splits at spaces and tabs outside double quotes, and the quotes go.
fn connector_path(command_line: &[u16], out: &mut [u16]) -> Option<usize> {
    const QUOTE: u16 = b'"' as u16;
    let is_separator = |c: u16| c == b'\\' as u16 || c == b'/' as u16;
    let chars = command_line.iter().copied().chain(core::iter::once(b' ' as u16));
    let (mut len, mut quoted, mut too_long) = (0usize, false, false);
    for c in chars {
        if c == QUOTE {
            quoted = !quoted;
            continue;
        }
        if quoted || (c != b' ' as u16 && c != b'\t' as u16) {
            match out.get_mut(len) {
                Some(slot) => *slot = c,
                None => too_long = true,
            }
            len += 1;
            continue;
        }
        let arg_len = len;
        len = 0;
        if too_long || arg_len < TITLE_EXE.len() {
            too_long = false;
            continue;
        }
        let dir = arg_len - TITLE_EXE.len();
        if !eq_ignore_ascii_case(&out[dir..arg_len], &TITLE_EXE) || (dir > 0 && !is_separator(out[dir - 1])) {
            continue;
        }
        let mut at = dir;
        if dir == 0 {
            out.get_mut(..2)?.copy_from_slice(&[b'.' as u16, b'\\' as u16]);
            at = 2;
        }
        out.get_mut(at..at + CONNECTOR.len())?.copy_from_slice(&CONNECTOR);
        *out.get_mut(at + CONNECTOR.len())? = 0;
        return Some(at + CONNECTOR.len());
    }
    None
}

/// The host's own functions, found through the process environment block: this DLL's imports may be the engine's.
mod host {
    use core::ffi::c_void;

    type ThreadStart = unsafe extern "system" fn(*mut c_void) -> u32;

    fn peb() -> *const u8 {
        let peb: *const u8;
        unsafe { core::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, readonly, preserves_flags)) };
        peb
    }

    /// The base of the loaded module named `name` (ASCII, any case).
    pub(crate) unsafe fn module(name: &[u8]) -> Option<*const u8> {
        unsafe {
            let ldr = *(peb().add(0x18) as *const *const u8);
            let head = ldr.add(0x10);
            let mut entry = *(head as *const *const u8);
            while entry != head {
                let len = *(entry.add(0x58) as *const u16) as usize / 2;
                let buf = *(entry.add(0x60) as *const *const u16);
                let base_name = core::slice::from_raw_parts(buf, len);
                if base_name.len() == name.len()
                    && base_name.iter().zip(name).all(|(&w, &n)| w < 0x80 && (w as u8).eq_ignore_ascii_case(&n))
                {
                    return Some(*(entry.add(0x30) as *const *const u8));
                }
                entry = *(entry as *const *const u8);
            }
            None
        }
    }

    /// The export `name` of the module at `base`; a forwarded export gives none.
    pub(crate) unsafe fn export(base: *const u8, name: &[u8]) -> Option<usize> {
        unsafe {
            let at = |rva: u32| base.add(rva as usize);
            let nt = at(*(base.add(0x3C) as *const u32));
            let dir_rva = *(nt.add(0x88) as *const u32);
            let dir_size = *(nt.add(0x8C) as *const u32);
            let dir = at(dir_rva);
            let count = *(dir.add(0x18) as *const u32) as usize;
            let functions = at(*(dir.add(0x1C) as *const u32)) as *const u32;
            let names = at(*(dir.add(0x20) as *const u32)) as *const u32;
            let ordinals = at(*(dir.add(0x24) as *const u32)) as *const u16;
            for i in 0..count {
                let candidate = at(*names.add(i));
                if (0..name.len()).all(|j| *candidate.add(j) == name[j]) && *candidate.add(name.len()) == 0 {
                    let rva = *functions.add(*ordinals.add(i) as usize);
                    return (!(dir_rva..dir_rva + dir_size).contains(&rva)).then(|| at(rva) as usize);
                }
            }
            None
        }
    }

    fn kernelbase(name: &[u8]) -> Option<usize> {
        unsafe { module(b"kernelbase.dll").and_then(|base| export(base, name)) }
    }

    /// Starts `start` on a host thread.
    pub(crate) unsafe fn start(start: ThreadStart) {
        type CreateThread =
            unsafe extern "system" fn(*const c_void, usize, ThreadStart, *mut c_void, u32, *mut u32) -> *mut c_void;
        type CloseHandle = unsafe extern "system" fn(*mut c_void) -> i32;
        let (Some(create), Some(close)) = (kernelbase(b"CreateThread"), kernelbase(b"CloseHandle")) else {
            return;
        };
        unsafe {
            let create: CreateThread = core::mem::transmute(create);
            let close: CloseHandle = core::mem::transmute(close);
            let thread = create(core::ptr::null(), 0, start, core::ptr::null_mut(), 0, core::ptr::null_mut());
            if !thread.is_null() {
                close(thread);
            }
        }
    }

    /// Loads the NUL-terminated path with the host's loader.
    pub(crate) unsafe fn load_library(path: &[u16], flags: u32) {
        type LoadLibraryExW = unsafe extern "system" fn(*const u16, *mut c_void, u32) -> *mut c_void;
        if let Some(load) = kernelbase(b"LoadLibraryExW") {
            unsafe {
                let load: LoadLibraryExW = core::mem::transmute(load);
                load(path.as_ptr(), core::ptr::null_mut(), flags);
            }
        }
    }

    /// The process's command line as the host started it.
    pub(crate) unsafe fn command_line() -> &'static [u16] {
        unsafe {
            let params = *(peb().add(0x20) as *const *const u8);
            let len = *(params.add(0x70) as *const u16) as usize / 2;
            core::slice::from_raw_parts(*(params.add(0x78) as *const *const u16), len)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connector(line: &str) -> Option<String> {
        let line: Vec<u16> = line.encode_utf16().collect();
        let mut out = [0u16; 1024];
        let len = connector_path(&line, &mut out)?;
        assert_eq!(out[len], 0);
        Some(String::from_utf16(&out[..len]).unwrap())
    }

    #[test]
    fn the_connector_is_beside_the_title_the_engines_run() {
        let root = Some(r"G:\Games\GTA.6.Recomp-InsaneRamZes\PqpNavi6.dll".to_owned());
        let foxhound = r#""G:\Games\GTA.6.Recomp-InsaneRamZes\foxhound\victory.exe" run "G:\Games\GTA.6.Recomp-InsaneRamZes\game_scarlett_master.exe" --console series-x --execute"#;
        let mandy = r#""G:\Games\GTA.6.Recomp-InsaneRamZes\mandy\d3d12\target\diag\leonida.exe" run "G:\Games\GTA.6.Recomp-InsaneRamZes\game_scarlett_master.exe" --execute --console series-x "#;
        assert_eq!(connector(foxhound), root);
        assert_eq!(connector(mandy), root);
        assert_eq!(
            connector(r"victory.exe run D:\GTA6\game_scarlett_master.exe"),
            Some(r"D:\GTA6\PqpNavi6.dll".into())
        );
        assert_eq!(
            connector("e.exe run\t\"G:/My Games/GAME_SCARLETT_MASTER.EXE\""),
            Some("G:/My Games/PqpNavi6.dll".into())
        );
        assert_eq!(connector("e.exe run game_scarlett_master.exe"), Some(r".\PqpNavi6.dll".into()));
    }

    #[test]
    fn without_the_title_on_the_command_line_there_is_no_connector() {
        assert_eq!(connector(r#""G:\x\foxhound\victory.exe" shaders --warm"#), None);
        assert_eq!(connector(r"e.exe run G:\x\mygame_scarlett_master.exe"), None);
        assert_eq!(connector(r"e.exe run G:\x\game_scarlett_master.exe.bak"), None);
        assert_eq!(connector(""), None);
    }

    #[test]
    fn a_title_path_longer_than_the_buffer_gives_no_connector() {
        let line: Vec<u16> =
            format!(r"e.exe run C:\{}\game_scarlett_master.exe", "d".repeat(2000)).encode_utf16().collect();
        assert_eq!(connector_path(&line, &mut [0u16; 1024]), None);
    }

    #[link(name = "kernel32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *const u8;
    }

    #[test]
    fn host_functions_are_the_ones_the_host_loader_gives_and_forwarders_are_skipped() {
        let kernelbase = unsafe { GetModuleHandleW(wide::<15>("kernelbase.dll").as_ptr()) };
        let kernel32 = unsafe { GetModuleHandleW(wide::<13>("kernel32.dll").as_ptr()) };
        assert_eq!(unsafe { host::module(b"KernelBase.DLL") }, Some(kernelbase));
        for name in ["CreateThread\0", "CloseHandle\0", "LoadLibraryExW\0"] {
            let expected = unsafe { GetProcAddress(kernelbase as *mut c_void, name.as_ptr()) };
            assert_ne!(expected, 0);
            assert_eq!(unsafe { host::export(kernelbase, name.trim_end_matches('\0').as_bytes()) }, Some(expected));
        }
        assert_ne!(unsafe { GetProcAddress(kernel32 as *mut c_void, c"AcquireSRWLockExclusive".as_ptr().cast()) }, 0);
        assert_eq!(unsafe { host::export(kernel32, b"AcquireSRWLockExclusive") }, None);
        assert_eq!(unsafe { host::export(kernelbase, b"NoSuchExport") }, None);
    }

    #[test]
    fn the_command_line_is_this_processs() {
        let line = String::from_utf16(unsafe { host::command_line() }).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert!(line.contains(exe.file_stem().unwrap().to_str().unwrap()), "{line}");
    }
}
