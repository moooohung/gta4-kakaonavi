use core::ffi::c_void;
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

pub fn base() -> usize {
    image().0 as usize
}

fn image() -> (*const u8, usize) {
    unsafe {
        let base = GetModuleHandleW(core::ptr::null()) as *const u8;
        let nt = base.add((base.add(0x3C) as *const u32).read_unaligned() as usize);
        let size_of_image = (nt.add(0x50) as *const u32).read_unaligned() as usize;
        (base, size_of_image)
    }
}

/// Addresses of every match of an IDA-style pattern ("E8 ? ? ? ? 8B") in the game's image.
pub fn find_all(pattern: &str) -> Vec<usize> {
    let pat: Vec<Option<u8>> = pattern
        .split_whitespace()
        .map(|t| if t == "?" { None } else { Some(u8::from_str_radix(t, 16).expect("pattern byte")) })
        .collect();
    let (base, len) = image();
    let mut hits = Vec::new();
    for i in 0..=len - pat.len() {
        let matched = pat.iter().enumerate().all(|(j, p)| match p {
            Some(b) => *b == unsafe { base.add(i + j).read_volatile() },
            None => true,
        });
        if matched {
            hits.push(base as usize + i);
        }
    }
    hits
}

pub fn read_u32(addr: usize) -> u32 {
    unsafe { (addr as *const u32).read_unaligned() }
}

/// Target of the `E8 rel32` call at `site`.
pub fn call_target(site: usize) -> usize {
    site.wrapping_add(5).wrapping_add(read_u32(site + 1) as usize)
}

/// Points the `E8 rel32` call at `site` to `target`; returns the previous target so the caller can chain to it.
pub unsafe fn redirect_call(site: usize, target: usize) -> usize {
    let prev = call_target(site);
    let rel = (site + 1) as *mut u32;
    let mut old = 0u32;
    unsafe {
        VirtualProtect(rel as *const c_void, 4, PAGE_EXECUTE_READWRITE, &mut old);
        rel.write_unaligned(target.wrapping_sub(site.wrapping_add(5)) as u32);
        VirtualProtect(rel as *const c_void, 4, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), rel as *const c_void, 4);
    }
    prev
}
