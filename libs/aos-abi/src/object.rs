//! The types of kernel object.

/// The kinds of kernel object. The values index the kernel's quota tables,
/// so they stay dense from 0; new types go at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum ObjType {
    Thread = 0,
    AddrSpace = 1,
    Endpoint = 2,
    Notification = 3,
    CapTable = 4,
    Reply = 5,
    IrqHandler = 6,
    IoPortRange = 7,
}

impl ObjType {
    pub const COUNT: usize = 8;

    pub const ALL: [ObjType; Self::COUNT] = [
        ObjType::Thread,
        ObjType::AddrSpace,
        ObjType::Endpoint,
        ObjType::Notification,
        ObjType::CapTable,
        ObjType::Reply,
        ObjType::IrqHandler,
        ObjType::IoPortRange,
    ];

    pub const fn from_raw(raw: u64) -> Option<ObjType> {
        if raw < Self::COUNT as u64 {
            Some(Self::ALL[raw as usize])
        } else {
            None
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            ObjType::Thread => "thread",
            ObjType::AddrSpace => "aspace",
            ObjType::Endpoint => "endpoint",
            ObjType::Notification => "notification",
            ObjType::CapTable => "captable",
            ObjType::Reply => "reply",
            ObjType::IrqHandler => "irqhandler",
            ObjType::IoPortRange => "ioportrange",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_lists_every_type_in_index_order() {
        for (i, ty) in ObjType::ALL.iter().enumerate() {
            assert_eq!(*ty as usize, i);
            assert_eq!(ObjType::from_raw(i as u64), Some(*ty));
        }
        assert_eq!(ObjType::from_raw(ObjType::COUNT as u64), None);
    }
}
