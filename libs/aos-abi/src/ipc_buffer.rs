//! The IPC buffer: the page each thread shares with the kernel for what
//! doesn't fit in registers.

use crate::{MAX_CAPS, MAX_PAYLOAD};

/// At the start of a thread's 4 KiB IPC buffer page.
///
/// | Offset | Field |
/// | --- | --- |
/// | 0 | `deadline_ns` |
/// | 8 | `send_caps` |
/// | 24 | `recv_cap_slots` |
/// | 40 | `recv_caps_got` |
/// | 41 | reserved |
/// | 48 | `payload` |
///
/// `payload` is the whole message's: byte `n` of the message is
/// `payload[n]`. The first [`FAST_PAYLOAD`](crate::FAST_PAYLOAD) bytes travel
/// in registers, so the kernel copies only `payload[48..len]` and neither
/// reads nor writes the bytes before.
#[derive(Clone, Copy, Debug)]
#[repr(C, align(8))]
pub struct IpcBuffer {
    /// When to give up, in nanoseconds since the time-stamp counter's zero.
    /// Read if the message has `HAS_DEADLINE`.
    pub deadline_ns: u64,
    /// The sender's slots holding the capabilities to send.
    pub send_caps: [u32; MAX_CAPS],
    /// The receiver's empty slots to put arriving capabilities in.
    pub recv_cap_slots: [u32; MAX_CAPS],
    /// How many capabilities arrived. Written by the kernel.
    pub recv_caps_got: u8,
    pub reserved: [u8; 7],
    pub payload: [u8; MAX_PAYLOAD],
}

impl IpcBuffer {
    pub const ZERO: IpcBuffer = IpcBuffer {
        deadline_ns: 0,
        send_caps: [0; MAX_CAPS],
        recv_cap_slots: [0; MAX_CAPS],
        recv_caps_got: 0,
        reserved: [0; 7],
        payload: [0; MAX_PAYLOAD],
    };
}

#[cfg(test)]
mod tests {
    use core::mem::{align_of, offset_of, size_of};

    use super::*;

    /// kabi 1.0, frozen.
    #[test]
    fn layout() {
        assert_eq!(offset_of!(IpcBuffer, deadline_ns), 0);
        assert_eq!(offset_of!(IpcBuffer, send_caps), 8);
        assert_eq!(offset_of!(IpcBuffer, recv_cap_slots), 24);
        assert_eq!(offset_of!(IpcBuffer, recv_caps_got), 40);
        assert_eq!(offset_of!(IpcBuffer, reserved), 41);
        assert_eq!(offset_of!(IpcBuffer, payload), 48);
        // No hidden padding, and it fits its page.
        assert_eq!(size_of::<IpcBuffer>(), 48 + MAX_PAYLOAD);
        assert_eq!(align_of::<IpcBuffer>(), 8);
        assert!(size_of::<IpcBuffer>() <= 4096);
    }
}
