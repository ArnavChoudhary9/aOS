//! System call numbers.

/// Declares a `u64` enum together with the list of its values, so the list
/// can't fall behind the enum.
macro_rules! numbered {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $($(#[$vmeta:meta])* $variant:ident = $value:literal => $text:literal,)*
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u64)]
        pub enum $name {
            $($(#[$vmeta])* $variant = $value,)*
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant,)*];

            pub const fn from_raw(raw: u64) -> Option<$name> {
                match raw {
                    $($value => Some($name::$variant),)*
                    _ => None,
                }
            }

            pub const fn name(self) -> &'static str {
                match self {
                    $($name::$variant => $text,)*
                }
            }
        }
    };
}

numbered! {
    /// The system calls of kabi 1.0. The numbers are fixed; new calls go at
    /// the end. Calls the kernel doesn't implement yet return
    /// [`Error::BadArg`](crate::Error::BadArg), as unknown numbers do.
    pub enum Syscall {
        /// Add a byte to the caller's debug output (RDI). A line is logged
        /// at each newline.
        DebugPutc = 0 => "debug_putc",
        Yield = 1 => "yield",
        /// End the calling thread. Doesn't return.
        ThreadExit = 2 => "thread_exit",
        Call = 3 => "call",
        Send = 4 => "send",
        Recv = 5 => "recv",
        Reply = 6 => "reply",
        ReplyRecv = 7 => "reply_recv",
        Signal = 8 => "signal",
        Wait = 9 => "wait",
        Poll = 10 => "poll",
        /// Derive a capability: the one in slot (RDI), into the table whose
        /// capability is in slot (RSI), which needs
        /// [`Rights::WRITE`](crate::Rights::WRITE), at its slot (RDX), with
        /// no more rights than (R10).
        CapCopy = 11 => "cap_copy",
        /// [`Syscall::CapCopy`], also setting a badge (R8) if it isn't 0.
        CapMint = 12 => "cap_mint",
        /// Delete the capability in slot (RDI).
        CapDelete = 13 => "cap_delete",
        /// Delete every capability derived from the one in slot (RDI).
        CapRevoke = 14 => "cap_revoke",
        /// What slot (RDI) holds. Returns the object type (RDI), the rights
        /// (RSI) and the badge (RDX).
        CapInfo = 15 => "cap_info",
        /// Create an object of type (RDI) and put its capability, with every
        /// right, in the caller's slot (RSI). For a capability table, (RDX)
        /// is its number of slots; otherwise it must be 0.
        ObjCreate = 16 => "obj_create",
        Map = 17 => "map",
        Unmap = 18 => "unmap",
        ThreadConfigure = 19 => "thread_configure",
        ThreadResume = 20 => "thread_resume",
        ThreadSuspend = 21 => "thread_suspend",
        ThreadInfo = 22 => "thread_info",
        IrqAck = 23 => "irq_ack",
        EndpointClose = 24 => "endpoint_close",
    }
}

numbered! {
    /// Temporary calls for bringing the system up, **outside kabi**: far from
    /// the numbers above, which are therefore free to grow.
    pub enum DebugSyscall {
        /// `debug_putc` for a whole buffer: address (RDI), length (RSI), at
        /// most [`DebugSyscall::PUTS_MAX`].
        Puts = 0x1000 => "debug_puts",
        /// rootsrv only: ends a test boot with a status (RDI), 0 for
        /// success. Does nothing on a normal boot.
        Shutdown = 0x1001 => "debug_shutdown",
    }
}

impl DebugSyscall {
    /// The longest buffer one `debug_puts` takes.
    pub const PUTS_MAX: u64 = 256;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// kabi 1.0, frozen. Extend this list; never edit it.
    #[test]
    fn numbers_are_stable() {
        let names = [
            "debug_putc",
            "yield",
            "thread_exit",
            "call",
            "send",
            "recv",
            "reply",
            "reply_recv",
            "signal",
            "wait",
            "poll",
            "cap_copy",
            "cap_mint",
            "cap_delete",
            "cap_revoke",
            "cap_info",
            "obj_create",
            "map",
            "unmap",
            "thread_configure",
            "thread_resume",
            "thread_suspend",
            "thread_info",
            "irq_ack",
            "endpoint_close",
        ];
        assert_eq!(Syscall::ALL.len(), names.len());
        for (number, name) in names.into_iter().enumerate() {
            let call = Syscall::from_raw(number as u64).unwrap();
            assert_eq!(call.name(), name);
            assert_eq!(call as u64, number as u64);
        }
        assert_eq!(Syscall::from_raw(names.len() as u64), None);
        assert_eq!(Syscall::from_raw(u64::MAX), None);
    }

    #[test]
    fn debug_calls_are_apart() {
        for &call in DebugSyscall::ALL {
            assert_eq!(DebugSyscall::from_raw(call as u64), Some(call));
            assert_eq!(Syscall::from_raw(call as u64), None);
        }
    }
}
