//! What `core` takes from a C runtime, for a DLL linked without one. The copies are `rep movsb`/`stosb` in assembly,
//! so the compiler cannot turn them back into calls to themselves.

use core::ffi::c_void;

#[unsafe(no_mangle)]
static _fltused: i32 = 0;

/// `core` is built for unwinding and names this personality in its unwind tables; with `panic = "abort"` no Rust
/// frame unwinds, so only a fault passing through such a frame reaches it.
#[unsafe(no_mangle)]
extern "C" fn __CxxFrameHandler3() -> ! {
    unsafe { core::arch::asm!("int 0x29", in("ecx") 7, options(noreturn, nostack)) }
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
unsafe extern "C" fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    core::arch::naked_asm!(
        "mov rax, rcx",
        "push rdi",
        "push rsi",
        "mov rdi, rcx",
        "mov rsi, rdx",
        "mov rcx, r8",
        "rep movsb",
        "pop rsi",
        "pop rdi",
        "ret",
    );
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
unsafe extern "C" fn memmove(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
    core::arch::naked_asm!(
        "mov rax, rcx",
        "push rdi",
        "push rsi",
        "mov rdi, rcx",
        "mov rsi, rdx",
        "mov rcx, r8",
        "cmp rdi, rsi",
        "jbe 2f",
        "lea r9, [rsi + rcx]",
        "cmp rdi, r9",
        "jae 2f",
        "lea rsi, [rsi + rcx - 1]",
        "lea rdi, [rdi + rcx - 1]",
        "std",
        "rep movsb",
        "cld",
        "jmp 3f",
        "2:",
        "rep movsb",
        "3:",
        "pop rsi",
        "pop rdi",
        "ret",
    );
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
unsafe extern "C" fn memset(dst: *mut c_void, c: i32, n: usize) -> *mut c_void {
    core::arch::naked_asm!(
        "mov r9, rcx",
        "push rdi",
        "mov rdi, rcx",
        "mov eax, edx",
        "mov rcx, r8",
        "rep stosb",
        "pop rdi",
        "mov rax, r9",
        "ret",
    );
}

#[unsafe(naked)]
#[unsafe(no_mangle)]
unsafe extern "C" fn memcmp(a: *const c_void, b: *const c_void, n: usize) -> i32 {
    core::arch::naked_asm!(
        "xor eax, eax",
        "test r8, r8",
        "jz 3f",
        "2:",
        "movzx eax, byte ptr [rcx]",
        "movzx r9d, byte ptr [rdx]",
        "sub eax, r9d",
        "jnz 3f",
        "inc rcx",
        "inc rdx",
        "dec r8",
        "jnz 2b",
        "3:",
        "ret",
    );
}
