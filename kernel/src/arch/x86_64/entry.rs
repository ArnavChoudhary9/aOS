//! Assembly entry stubs for all 256 interrupt vectors.
//!
//! The stubs are 16 bytes apart, so vector `v` starts at
//! `trap_stubs + 16 * v`; no address table (or relocations) needed.
//!
//! Each stub makes the stack look the same for every vector: the CPU pushes
//! an error code for some exceptions only, so the others push a dummy 0.
//! Then comes the vector number, and a jump to `trap_common`, which saves the
//! general registers, completing a [`TrapFrame`](super::trap::TrapFrame).
//!
//! Stack alignment: in long mode the CPU aligns RSP to 16 bytes before it
//! pushes. The frame is 22 words (176 bytes, a multiple of 16), so RSP is
//! correctly aligned at the `call` with no adjustment.
//!
//! `swapgs`: see the invariant in [`percpu`](super::percpu). It runs on
//! entry and exit only when the interrupted CS has RPL 3. Nothing runs in
//! user mode until phase 1.6. (An NMI landing between a user entry and its
//! `swapgs` is not yet handled; it matters once user mode exists.)

use core::arch::global_asm;

use super::trap::trap_dispatch;

/// Bytes between consecutive stubs.
pub const STUB_STRIDE: u64 = 16;

global_asm!(
    r#"
    .section .text.trap_stubs, "ax"
    .balign 16
    .global trap_stubs
trap_stubs:
    .set vector, 0
    .rept 256
    .balign 16
    // Vectors for which the CPU pushes an error code itself.
    .if !(vector == 8 || (vector >= 10 && vector <= 14) || vector == 17 || vector == 21 || vector == 29 || vector == 30)
    pushq $0
    .endif
    pushq $vector
    jmp trap_common
    .set vector, vector + 1
    .endr

trap_common:
    // [rsp] vector, +8 error code, +16 rip, +24 cs
    testb $3, 24(%rsp)
    jz 1f
    swapgs
1:
    pushq %rax
    pushq %rbx
    pushq %rcx
    pushq %rdx
    pushq %rsi
    pushq %rdi
    pushq %rbp
    pushq %r8
    pushq %r9
    pushq %r10
    pushq %r11
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15
    cld                     // the SysV ABI requires DF clear
    movq %rsp, %rdi         // &mut TrapFrame
    call {dispatch}
    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %r11
    popq %r10
    popq %r9
    popq %r8
    popq %rbp
    popq %rdi
    popq %rsi
    popq %rdx
    popq %rcx
    popq %rbx
    popq %rax
    testb $3, 24(%rsp)
    jz 2f
    swapgs
2:
    addq $16, %rsp          // drop vector and error code
    iretq
    "#,
    dispatch = sym trap_dispatch,
    options(att_syntax)
);

unsafe extern "C" {
    static trap_stubs: u8;
}

/// The address of the stub for `vector`.
pub fn stub_address(vector: u8) -> u64 {
    // Only the address is taken; the symbol is never read.
    let base = &raw const trap_stubs as u64;
    base + STUB_STRIDE * u64::from(vector)
}
