//! A stand-in for the game's `libHttpClient.GDK.dll` in `abi-test`: every export has the original's name, records the
//! four integer argument registers, the fifth and sixth (stack) arguments and the four float argument registers it
//! received, and returns its slot, so a test sees which export a call reached and with what.
#![cfg_attr(not(test), no_std)]

#[cfg(not(test))]
#[path = "../../src/crt.rs"]
mod crt;

static mut RECORD: [u64; 10] = [0; 10];

macro_rules! exports {
    ($($slot:literal $name:ident,)*) => {
        $(
            /// # Safety
            ///
            /// Any arguments; it only records them.
            #[unsafe(naked)]
            #[unsafe(no_mangle)]
            pub unsafe extern "system" fn $name() {
                core::arch::naked_asm!(
                    "lea r10, [rip + {record}]",
                    "mov [r10], rcx",
                    "mov [r10 + 8], rdx",
                    "mov [r10 + 16], r8",
                    "mov [r10 + 24], r9",
                    "mov r11, [rsp + 0x28]",
                    "mov [r10 + 32], r11",
                    "mov r11, [rsp + 0x30]",
                    "mov [r10 + 40], r11",
                    "movq qword ptr [r10 + 48], xmm0",
                    "movq qword ptr [r10 + 56], xmm1",
                    "movq qword ptr [r10 + 64], xmm2",
                    "movq qword ptr [r10 + 72], xmm3",
                    "mov eax, {slot}",
                    "ret",
                    record = sym RECORD,
                    slot = const $slot,
                );
            }
        )*
    };
}

include!("../../src/exports.rs");

/// The registers and stack arguments of the last call.
#[unsafe(no_mangle)]
pub extern "system" fn fake_record() -> *const u64 {
    &raw const RECORD as *const u64
}

/// # Safety
///
/// Only the loader calls this.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn fake_entry(
    _module: *mut core::ffi::c_void,
    _reason: u32,
    _reserved: *mut core::ffi::c_void,
) -> i32 {
    1
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
