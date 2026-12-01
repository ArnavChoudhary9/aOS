//! What a capability lets its holder do.

/// A set of rights. Bits that mean nothing can't be set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct Rights(u32);

impl Rights {
    pub const NONE: Rights = Rights(0);
    pub const READ: Rights = Rights(1 << 0);
    pub const WRITE: Rights = Rights(1 << 1);
    pub const EXEC: Rights = Rights(1 << 2);
    /// Pass capabilities on through it.
    pub const GRANT: Rights = Rights(1 << 3);
    /// Call the endpoint.
    pub const CALL: Rights = Rights(1 << 4);
    pub const ALL: Rights = Rights(0b1_1111);

    /// `None` if a bit has no meaning.
    pub const fn from_bits(bits: u32) -> Option<Rights> {
        if bits & !Self::ALL.0 == 0 {
            Some(Rights(bits))
        } else {
            None
        }
    }

    /// The rights among `bits` that have a meaning.
    pub const fn from_bits_truncate(bits: u32) -> Rights {
        Rights(bits & Self::ALL.0)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every right in `other` is here.
    pub const fn contains(self, other: Rights) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn union(self, other: Rights) -> Rights {
        Rights(self.0 | other.0)
    }

    /// The rights in both: what masking a capability leaves.
    pub const fn intersection(self, other: Rights) -> Rights {
        Rights(self.0 & other.0)
    }
}

impl core::ops::BitOr for Rights {
    type Output = Rights;

    fn bitor(self, other: Rights) -> Rights {
        self.union(other)
    }
}

impl core::ops::BitAnd for Rights {
    type Output = Rights;

    fn bitand(self, other: Rights) -> Rights {
        self.intersection(other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_are_stable() {
        let bits = [
            Rights::READ,
            Rights::WRITE,
            Rights::EXEC,
            Rights::GRANT,
            Rights::CALL,
        ]
        .map(Rights::bits);
        assert_eq!(bits, [1, 2, 4, 8, 16]);
    }

    #[test]
    fn sets() {
        let rw = Rights::READ | Rights::WRITE;
        assert!(rw.contains(Rights::READ) && rw.contains(rw));
        assert!(!rw.contains(Rights::CALL));
        assert!(!Rights::READ.contains(rw), "all of them, not any");
        assert_eq!(rw & (Rights::WRITE | Rights::CALL), Rights::WRITE);
        assert_eq!(Rights::from_bits(31), Some(Rights::ALL));
        assert_eq!(Rights::from_bits(32), None);
        assert_eq!(Rights::from_bits_truncate(33), Rights::READ);
    }
}
