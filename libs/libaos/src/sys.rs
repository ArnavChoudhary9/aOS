//! System calls, on the register convention that [`aos_abi`] documents.
//!
//! [`raw`] has one `unsafe fn` for each call. The functions here are the safe
//! ones, for the calls the kernel implements; the phase that implements a
//! call adds its wrapper.

use core::arch::asm;

use aos_abi::{DebugSyscall, Error};

pub mod raw {
    //! One function per system call, passing every argument register through.

    use core::arch::asm;

    use aos_abi::{MESSAGE_REGISTERS, Syscall};

    /// The registers a system call takes and may give back. The names and
    /// meanings are in [`aos_abi`]'s table.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Registers {
        /// RDI: capability slot going in, badge coming out.
        pub cap: u64,
        /// RSI.
        pub label: u64,
        /// RDX.
        pub info: u64,
        /// MR0–MR5: R10, R8, R9, R12, R13, R14.
        pub mr: [u64; MESSAGE_REGISTERS],
        /// R15.
        pub reply_slot: u64,
    }

    /// Make system call `number`. `regs` is loaded into the registers and
    /// updated from them. Returns RAX, an [`Error`](aos_abi::Error).
    ///
    /// # Safety
    /// Some calls change the caller's memory: they write its IPC buffer, or
    /// map and unmap pages. The caller must ensure that this call, with
    /// these arguments, breaks nothing the program relies on.
    pub unsafe fn syscall(number: u64, regs: &mut Registers) -> u64 {
        let result;
        let [mr0, mr1, mr2, mr3, mr4, mr5] = &mut regs.mr;
        // SAFETY: the kernel's convention: results come back in these
        // registers, the CPU overwrites RCX and R11, and the rest are
        // preserved. The caller answers for what the call does. Not
        // `nomem`: the kernel reads and writes memory.
        unsafe {
            asm!(
                "syscall",
                inlateout("rax") number => result,
                inlateout("rdi") regs.cap,
                inlateout("rsi") regs.label,
                inlateout("rdx") regs.info,
                inlateout("r10") *mr0,
                inlateout("r8") *mr1,
                inlateout("r9") *mr2,
                inlateout("r12") *mr3,
                inlateout("r13") *mr4,
                inlateout("r14") *mr5,
                inlateout("r15") regs.reply_slot,
                lateout("rcx") _,
                lateout("r11") _,
                options(nostack),
            )
        };
        result
    }

    macro_rules! calls {
        ($($function:ident => $call:ident,)*) => {
            $(
                #[doc = concat!("[`Syscall::", stringify!($call), "`].")]
                ///
                /// # Safety
                /// As for [`syscall`].
                pub unsafe fn $function(regs: &mut Registers) -> u64 {
                    // SAFETY: the caller's promise.
                    unsafe { syscall(Syscall::$call as u64, regs) }
                }
            )*

            // A new system call needs a function here.
            const _: () = assert!([$(Syscall::$call,)*].len() == Syscall::ALL.len());
        };
    }

    calls! {
        debug_putc => DebugPutc,
        yield_now => Yield,
        thread_exit => ThreadExit,
        call => Call,
        send => Send,
        recv => Recv,
        reply => Reply,
        reply_recv => ReplyRecv,
        signal => Signal,
        wait => Wait,
        poll => Poll,
        cap_copy => CapCopy,
        cap_mint => CapMint,
        cap_delete => CapDelete,
        cap_revoke => CapRevoke,
        cap_info => CapInfo,
        obj_create => ObjCreate,
        map => Map,
        unmap => Unmap,
        thread_configure => ThreadConfigure,
        thread_resume => ThreadResume,
        thread_suspend => ThreadSuspend,
        thread_info => ThreadInfo,
        irq_ack => IrqAck,
        endpoint_close => EndpointClose,
    }
}

/// Add a byte to this thread's debug output. The kernel logs a line at each
/// newline.
pub fn debug_putc(byte: u8) -> Result<(), Error> {
    let mut regs = raw::Registers {
        cap: byte.into(),
        ..Default::default()
    };
    // SAFETY: it only reads RDI.
    Error::result(unsafe { raw::debug_putc(&mut regs) })
}

/// Let another thread of the same or higher priority run.
pub fn yield_now() -> Result<(), Error> {
    // SAFETY: it changes nothing of ours.
    Error::result(unsafe { raw::yield_now(&mut Default::default()) })
}

/// End the calling thread.
pub fn thread_exit() -> ! {
    // SAFETY: nothing runs afterwards.
    unsafe { raw::thread_exit(&mut Default::default()) };
    // SAFETY: exit doesn't return; fault if it ever does.
    unsafe { asm!("ud2", options(noreturn)) }
}

/// [`debug_putc`] for a buffer of at most [`DebugSyscall::PUTS_MAX`] bytes.
/// Debug only, not part of kabi.
pub fn debug_puts(text: &[u8]) -> Result<(), Error> {
    let mut regs = raw::Registers {
        cap: text.as_ptr() as u64,
        label: text.len() as u64,
        ..Default::default()
    };
    // SAFETY: it only reads the buffer, which is borrowed for the call.
    Error::result(unsafe { raw::syscall(DebugSyscall::Puts as u64, &mut regs) })
}

/// rootsrv only: end a test boot, with success if `status` is 0. Does
/// nothing on a normal boot. Debug only, not part of kabi.
pub fn debug_shutdown(status: u64) -> Result<(), Error> {
    let mut regs = raw::Registers {
        cap: status,
        ..Default::default()
    };
    // SAFETY: it changes nothing of ours; a test boot just ends.
    Error::result(unsafe { raw::syscall(DebugSyscall::Shutdown as u64, &mut regs) })
}
