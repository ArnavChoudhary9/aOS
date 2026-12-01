//! The two words that describe a message: its [`Label`] (what it means) and
//! its [`MsgInfo`] (how big it is, and how to send it).

use crate::Error;

/// The most payload bytes one message carries.
pub const MAX_PAYLOAD: usize = 512;
/// The most capabilities one message carries.
pub const MAX_CAPS: usize = 4;
/// Registers that carry payload: MR0–MR5.
pub const MESSAGE_REGISTERS: usize = 6;
/// Payload bytes that travel in registers.
pub const FAST_PAYLOAD: usize = MESSAGE_REGISTERS * 8;

/// What a message means. The kernel passes it through unchanged.
///
/// | Bits | Field |
/// | --- | --- |
/// | 0–15 | `iface`: which interface |
/// | 16–31 | `method`: which method of it |
/// | 32–63 | `req_id`: which request, so a retry can be recognized |
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct Label(pub u64);

impl Label {
    pub const fn new(iface: u16, method: u16, req_id: u32) -> Label {
        Label(iface as u64 | (method as u64) << 16 | (req_id as u64) << 32)
    }

    pub const fn iface(self) -> u16 {
        self.0 as u16
    }

    pub const fn method(self) -> u16 {
        (self.0 >> 16) as u16
    }

    pub const fn req_id(self) -> u32 {
        (self.0 >> 32) as u32
    }
}

/// How to send or receive a message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct MsgFlags(u8);

impl MsgFlags {
    pub const NONE: MsgFlags = MsgFlags(0);
    /// Fail with [`Error::WouldBlock`] rather than wait.
    pub const NONBLOCK: MsgFlags = MsgFlags(1 << 0);
    /// Give up at [`IpcBuffer::deadline_ns`](crate::IpcBuffer::deadline_ns).
    pub const HAS_DEADLINE: MsgFlags = MsgFlags(1 << 1);

    const ALL_BITS: u8 = Self::NONBLOCK.0 | Self::HAS_DEADLINE.0;

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn contains(self, other: MsgFlags) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn union(self, other: MsgFlags) -> MsgFlags {
        MsgFlags(self.0 | other.0)
    }
}

/// A message's size and options. A value of this type is always valid; the
/// kernel gets one from untrusted registers with [`MsgInfo::decode`].
///
/// | Bits | Field |
/// | --- | --- |
/// | 0–15 | `len`: payload bytes, registers included, at most [`MAX_PAYLOAD`] |
/// | 16–23 | `ncaps`: capabilities, at most [`MAX_CAPS`] |
/// | 24–31 | `flags`: [`MsgFlags`] |
/// | 32–63 | reserved, zero |
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MsgInfo {
    len: u16,
    ncaps: u8,
    flags: MsgFlags,
}

impl MsgInfo {
    /// [`Error::BadArg`] if `len` or `ncaps` is too large.
    pub const fn new(len: usize, ncaps: usize, flags: MsgFlags) -> Result<MsgInfo, Error> {
        if len > MAX_PAYLOAD || ncaps > MAX_CAPS {
            return Err(Error::BadArg);
        }
        Ok(MsgInfo {
            len: len as u16,
            ncaps: ncaps as u8,
            flags,
        })
    }

    /// Check a register's worth. [`Error::BadArg`] if a field is too large,
    /// a flag is unknown or a reserved bit is set.
    pub const fn decode(raw: u64) -> Result<MsgInfo, Error> {
        let flags = (raw >> 24) as u8;
        if raw >> 32 != 0 || flags & !MsgFlags::ALL_BITS != 0 {
            return Err(Error::BadArg);
        }
        MsgInfo::new(
            raw as u16 as usize,
            (raw >> 16) as u8 as usize,
            MsgFlags(flags),
        )
    }

    pub const fn encode(self) -> u64 {
        self.len as u64 | (self.ncaps as u64) << 16 | (self.flags.0 as u64) << 24
    }

    /// Payload bytes, registers included.
    pub const fn len(self) -> usize {
        self.len as usize
    }

    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    pub const fn ncaps(self) -> usize {
        self.ncaps as usize
    }

    pub const fn flags(self) -> MsgFlags {
        self.flags
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_round_trips() {
        for (iface, method, req_id) in [
            (0, 0, 0),
            (1, 2, 3),
            (u16::MAX, 0, 0),
            (0, u16::MAX, 0),
            (0, 0, u32::MAX),
            (0xABCD, 0x1234, 0xDEAD_BEEF),
        ] {
            let label = Label::new(iface, method, req_id);
            assert_eq!(
                (label.iface(), label.method(), label.req_id()),
                (iface, method, req_id)
            );
        }
        // The documented bit positions.
        assert_eq!(
            Label::new(0x1111, 0x2222, 0x3333_4444).0,
            0x3333_4444_2222_1111
        );
    }

    #[test]
    fn info_round_trips() {
        let flags = [
            MsgFlags::NONE,
            MsgFlags::NONBLOCK,
            MsgFlags::HAS_DEADLINE,
            MsgFlags::NONBLOCK.union(MsgFlags::HAS_DEADLINE),
        ];
        for len in 0..=MAX_PAYLOAD {
            for ncaps in 0..=MAX_CAPS {
                for flags in flags {
                    let info = MsgInfo::new(len, ncaps, flags).unwrap();
                    assert_eq!(MsgInfo::decode(info.encode()), Ok(info));
                    assert_eq!(
                        (info.len(), info.ncaps(), info.flags()),
                        (len, ncaps, flags)
                    );
                }
            }
        }
        assert_eq!(
            MsgInfo::new(0x1FF, 3, MsgFlags::HAS_DEADLINE)
                .unwrap()
                .encode(),
            0x0203_01FF
        );
    }

    #[test]
    fn info_refuses_what_it_must() {
        assert_eq!(MsgInfo::new(513, 0, MsgFlags::NONE), Err(Error::BadArg));
        assert_eq!(MsgInfo::new(0, 5, MsgFlags::NONE), Err(Error::BadArg));
        // Too long, and a length that would be fine if cut to 8 bits.
        assert_eq!(MsgInfo::decode(513), Err(Error::BadArg));
        assert_eq!(MsgInfo::decode(0xFFFF), Err(Error::BadArg));
        assert_eq!(MsgInfo::decode(5 << 16), Err(Error::BadArg));
        assert_eq!(MsgInfo::decode(4 << 24), Err(Error::BadArg), "unknown flag");
        for bit in 32..64 {
            assert_eq!(MsgInfo::decode(1 << bit), Err(Error::BadArg), "bit {bit}");
        }
    }
}
