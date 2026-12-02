//! The title image in this process, and reads and writes that fail instead of faulting: the worker thread
//! races the game, so any pointer it follows may be freed or half-written.

use crate::offsets::{MIN_IMAGE_SIZE, SIGNATURE, SIGNATURE_RVA};
use core::ffi::c_void;
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::ProcessStatus::{
    K32EnumProcessModules, K32GetModuleBaseNameW, K32GetModuleInformation, MODULEINFO,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const USER_MIN: usize = 0x1_0000;
const USER_MAX: usize = 0x7FFF_FFFF_FFFF;

fn user(addr: usize, len: usize) -> bool {
    addr >= USER_MIN && addr.checked_add(len).is_some_and(|end| end - 1 <= USER_MAX)
}

pub fn read_bytes(addr: usize, buf: &mut [u8]) -> bool {
    let mut done = 0usize;
    user(addr, buf.len())
        && unsafe {
            ReadProcessMemory(GetCurrentProcess(), addr as *const c_void, buf.as_mut_ptr().cast(), buf.len(), &mut done)
        } != 0
        && done == buf.len()
}

pub fn read<T: Copy + Default>(addr: usize) -> Option<T> {
    let mut v = T::default();
    let buf = unsafe { core::slice::from_raw_parts_mut((&raw mut v).cast::<u8>(), size_of::<T>()) };
    read_bytes(addr, buf).then_some(v)
}

/// A pointer stored at `addr`, if it points into user space.
pub fn ptr(addr: usize) -> Option<usize> {
    read::<usize>(addr).filter(|&p| user(p, 1))
}

pub fn v3(addr: usize) -> Option<[f32; 3]> {
    read::<[f32; 3]>(addr).filter(|v| v.iter().all(|c| c.is_finite()))
}

pub fn write<T: Copy>(addr: usize, value: T) -> bool {
    let mut done = 0usize;
    user(addr, size_of::<T>())
        && unsafe {
            WriteProcessMemory(
                GetCurrentProcess(),
                addr as *const c_void,
                (&raw const value).cast(),
                size_of::<T>(),
                &mut done,
            )
        } != 0
        && done == size_of::<T>()
}

#[derive(Clone, Debug)]
pub struct Image {
    pub base: usize,
    pub size: usize,
    pub name: String,
}

impl Image {
    pub fn at(&self, rva: usize) -> usize {
        self.base + rva
    }
}

/// The loaded module that is the title image: large enough, with the region name format at its RVA.
pub fn find_image() -> Option<Image> {
    let process = unsafe { GetCurrentProcess() };
    let mut modules: Vec<HMODULE> = vec![core::ptr::null_mut(); 1024];
    let mut needed = 0u32;
    let bytes = (modules.len() * size_of::<HMODULE>()) as u32;
    if unsafe { K32EnumProcessModules(process, modules.as_mut_ptr(), bytes, &mut needed) } == 0 {
        return None;
    }
    modules.truncate(needed as usize / size_of::<HMODULE>());
    modules.into_iter().find_map(|m| {
        let mut info: MODULEINFO = unsafe { core::mem::zeroed() };
        if unsafe { K32GetModuleInformation(process, m, &mut info, size_of::<MODULEINFO>() as u32) } == 0 {
            return None;
        }
        let (base, size) = (info.lpBaseOfDll as usize, info.SizeOfImage as usize);
        let mut sig = [0u8; 8];
        if size < MIN_IMAGE_SIZE || !read_bytes(base + SIGNATURE_RVA, &mut sig) || &sig != SIGNATURE {
            return None;
        }
        let mut name = [0u16; 260];
        let len = unsafe { K32GetModuleBaseNameW(process, m, name.as_mut_ptr(), name.len() as u32) } as usize;
        Some(Image { base, size, name: String::from_utf16_lossy(&name[..len]) })
    })
}
