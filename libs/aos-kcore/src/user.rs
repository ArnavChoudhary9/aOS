//! The bounds of user memory.

/// The lowest address a user mapping may have. Everything below stays
/// unmapped, so a null (or nearly null) pointer always faults.
pub const USER_MIN: u64 = 0x1_0000;
/// One past the highest user address. The last page of the lower half is left
/// out: a `syscall` instruction ending there would make the CPU return to a
/// non-canonical address.
pub const USER_TOP: u64 = 0x0000_7fff_ffff_f000;

/// Whether `len` bytes at `address` lie entirely below [`USER_TOP`]. This
/// says nothing about whether they are mapped, only that touching them can't
/// reach kernel memory.
pub fn is_user_range(address: u64, len: u64) -> bool {
    address <= USER_TOP && len <= USER_TOP - address
}

/// Whether `page` is a page address that may be mapped for a user.
pub fn is_user_page(page: u64) -> bool {
    page.is_multiple_of(crate::FRAME_SIZE) && (USER_MIN..USER_TOP).contains(&page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_stop_at_the_top() {
        assert!(is_user_range(0, 0));
        assert!(is_user_range(0x40_0000, 4096));
        assert!(is_user_range(USER_TOP - 1, 1));
        assert!(is_user_range(USER_TOP, 0));
        assert!(!is_user_range(USER_TOP - 1, 2));
        assert!(!is_user_range(USER_TOP, 1));
        assert!(!is_user_range(USER_TOP + 1, 0));
    }

    #[test]
    fn kernel_addresses_and_overflow_are_refused() {
        assert!(!is_user_range(0xffff_8000_0000_0000, 1));
        assert!(!is_user_range(0xffff_ffff_8000_0000, 8));
        assert!(!is_user_range(0x1000, u64::MAX), "address + len overflows");
        assert!(!is_user_range(u64::MAX, u64::MAX));
    }

    #[test]
    fn pages() {
        assert!(is_user_page(USER_MIN));
        assert!(is_user_page(USER_TOP - 4096));
        assert!(!is_user_page(0), "the null page");
        assert!(!is_user_page(USER_MIN - 4096));
        assert!(!is_user_page(USER_MIN + 1));
        assert!(!is_user_page(USER_TOP));
        assert!(!is_user_page(0xffff_ffff_8000_0000));
    }
}
