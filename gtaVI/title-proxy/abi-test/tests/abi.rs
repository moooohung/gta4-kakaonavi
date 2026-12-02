//! Builds the proxy and the fake original (release, in `target/abi-test`) and drives the proxy as the title does:
//! every export reaches the original's export of the same name with the caller's argument registers and stack, and
//! loading the proxy in a process whose command line names the title loads the connector from the title's folder.

use std::ffi::{OsStr, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gta6_install::{CONNECTOR_DLL, KEPT_DLL, TITLE_DLL, is_proxy, pe};

macro_rules! exports {
    ($($slot:literal $name:ident,)*) => {
        const EXPORTS: &[(u64, &str)] = &[$(($slot, concat!(stringify!($name), "\0"))),*];
    };
}

include!("../../src/exports.rs");

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> usize;
    fn SetDllDirectoryW(dir: *const u16) -> i32;
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn GetModuleFileNameW(module: *mut c_void, buf: *mut u16, len: u32) -> u32;
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

fn workspace() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

fn built() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let target = workspace().join("target").join("abi-test");
        let status = Command::new(env!("CARGO"))
            .current_dir(workspace())
            .args(["build", "--release", "-p", "gta6-title-proxy", "-p", "fake-original", "--target-dir"])
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success(), "cargo build of the proxy and the fake original failed");
        target.join("x86_64-pc-windows-msvc").join("release")
    })
}

/// A game folder with the proxy in, the fake as the kept original and as the connector.
fn game_folder(name: &str) -> PathBuf {
    let dir = workspace().join("target").join("abi-test").join(format!("game-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(built().join("gta6_title_proxy.dll"), dir.join(TITLE_DLL)).unwrap();
    std::fs::copy(built().join("fake_original.dll"), dir.join(KEPT_DLL)).unwrap();
    std::fs::copy(built().join("fake_original.dll"), dir.join(CONNECTOR_DLL)).unwrap();
    dir
}

fn module_file(module: *mut c_void) -> PathBuf {
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]))
}

/// Calls `f` with `v` in rcx, rdx, r8, r9, the fifth and sixth stack slots and xmm0-3, which no Rust signature fills
/// at once.
unsafe fn call_with_every_argument_register(f: usize, v: [u64; 10]) -> u64 {
    let ret: u64;
    unsafe {
        std::arch::asm!(
            "sub rsp, 0x30",
            "mov [rsp + 0x20], {fifth}",
            "mov [rsp + 0x28], {sixth}",
            "call {f}",
            "add rsp, 0x30",
            f = in(reg) f,
            fifth = in(reg) v[4],
            sixth = in(reg) v[5],
            in("rcx") v[0],
            in("rdx") v[1],
            in("r8") v[2],
            in("r9") v[3],
            in("xmm0") f64::from_bits(v[6]),
            in("xmm1") f64::from_bits(v[7]),
            in("xmm2") f64::from_bits(v[8]),
            in("xmm3") f64::from_bits(v[9]),
            lateout("rax") ret,
            clobber_abi("system"),
        );
    }
    ret
}

#[test]
fn every_export_reaches_the_same_named_export_of_the_original_with_the_callers_arguments() {
    let dir = game_folder("abi");
    let proxy_bytes = std::fs::read(dir.join(TITLE_DLL)).unwrap();
    assert!(is_proxy(&proxy_bytes), "the installer does not recognise the built proxy");
    let proxy_exports = pe::exports(&proxy_bytes).unwrap();
    for &(slot, name) in EXPORTS {
        let export = pe::Export { ordinal: slot as u16 + 1, name: name.trim_end_matches('\0').into() };
        assert!(proxy_exports.contains(&export), "the proxy does not export {export:?}");
    }

    assert_ne!(unsafe { SetDllDirectoryW(wide(&dir).as_ptr()) }, 0);
    let proxy = unsafe { LoadLibraryW(wide(dir.join(TITLE_DLL)).as_ptr()) };
    assert!(!proxy.is_null());
    let export = |name: &str| unsafe { GetProcAddress(proxy, name.as_ptr()) };

    type Ints = unsafe extern "system" fn(u64, u64, u64, u64, u64, u64) -> u64;
    type Floats = unsafe extern "system" fn(f64, f64, f64, f64) -> u64;
    let (first_slot, first_name) = EXPORTS[37];
    let sent: [u64; 10] =
        [11, 22, 33, 44, 55, 66, 2.5f64.to_bits(), (-4.25f64).to_bits(), 1e-3f64.to_bits(), 7e7f64.to_bits()];
    let returned = unsafe { call_with_every_argument_register(export(first_name), sent) };
    assert_eq!(returned, first_slot, "the first call, which resolves the slots");
    let original = unsafe { GetModuleHandleW(wide(KEPT_DLL).as_ptr()) };
    assert_eq!(module_file(original), dir.join(KEPT_DLL));
    let record_fn: unsafe extern "system" fn() -> *const u64 =
        unsafe { std::mem::transmute(GetProcAddress(original, c"fake_record".as_ptr().cast())) };
    let record = || unsafe { std::slice::from_raw_parts(record_fn(), 10).to_vec() };
    assert_eq!(record(), sent, "{first_name}: rcx rdx r8 r9, the two stack arguments, xmm0-3");

    for &(slot, name) in EXPORTS {
        assert_ne!(export(name), 0, "{name} is not exported");
        let ints: Ints = unsafe { std::mem::transmute(export(name)) };
        let args = [slot * 100 + 1, slot * 100 + 2, slot * 100 + 3, u64::MAX - slot, 1 << 40 | slot, 7 << 50 | slot];
        assert_eq!(unsafe { ints(args[0], args[1], args[2], args[3], args[4], args[5]) }, slot, "{name}");
        assert_eq!(record()[..6], args, "{name}");
        let floats: Floats = unsafe { std::mem::transmute(export(name)) };
        let args = [slot as f64 + 0.5, -(slot as f64), 1e300, f64::MIN_POSITIVE];
        assert_eq!(unsafe { floats(args[0], args[1], args[2], args[3]) }, slot, "{name}");
        assert_eq!(record()[6..].iter().map(|b| f64::from_bits(*b)).collect::<Vec<_>>(), args, "{name}");
    }
}

#[test]
fn the_connector_loads_from_the_folder_of_the_title_on_the_command_line() {
    let dir = game_folder("connector");
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "connector_child_process", "--ignored", "--nocapture", "run"])
        .arg(dir.join("game_scarlett_master.exe"))
        .env("ABI_TEST_DIR", &dir)
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

#[test]
#[ignore = "run by the_connector_loads_from_the_folder_of_the_title_on_the_command_line"]
fn connector_child_process() {
    let dir = PathBuf::from(std::env::var_os("ABI_TEST_DIR").unwrap());
    let proxy = unsafe { LoadLibraryW(wide(dir.join(TITLE_DLL)).as_ptr()) };
    assert!(!proxy.is_null());
    let deadline = Instant::now() + Duration::from_secs(10);
    let connector = loop {
        let m = unsafe { GetModuleHandleW(wide(CONNECTOR_DLL).as_ptr()) };
        if !m.is_null() || Instant::now() > deadline {
            break m;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!connector.is_null(), "the connector was not loaded within 10 s");
    assert_eq!(module_file(connector), dir.join(CONNECTOR_DLL));
}
