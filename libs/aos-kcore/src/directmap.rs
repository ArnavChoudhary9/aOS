//! Planning the direct map: which physical ranges to map, with what
//! permission, and in which page sizes.

use crate::FRAME_SIZE;

/// Bytes in a large page.
pub const LARGE_PAGE: u64 = 2 << 20;

/// A page-aligned physical range to map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Region {
    pub base: u64,
    pub end: u64,
    pub writable: bool,
}

/// Turn `(base, len, writable)` entries, sorted by base, into disjoint
/// page-aligned regions in `out`, and return how many there are. `None` if
/// `out` is too small.
///
/// Entries are rounded *outward* to whole pages, so nothing in them is left
/// unmapped. Neighbours with the same permission merge. If rounding makes two
/// entries with different permissions share a page, that page is read-only.
pub fn normalize<I>(entries: I, out: &mut [Region]) -> Option<usize>
where
    I: Iterator<Item = (u64, u64, bool)>,
{
    let mut n = 0;
    for (base, len, writable) in entries {
        if len == 0 {
            continue;
        }
        let end = (base + len).next_multiple_of(FRAME_SIZE);
        let mut base = base / FRAME_SIZE * FRAME_SIZE;
        if n > 0 {
            let last: &mut Region = &mut out[n - 1];
            if base <= last.end && last.writable == writable {
                last.end = last.end.max(end);
                continue;
            }
            if base < last.end {
                if writable {
                    // The earlier read-only region keeps the shared page.
                    base = last.end;
                } else {
                    last.end = base;
                    if last.end == last.base {
                        n -= 1;
                    }
                }
            }
        }
        if end > base {
            *out.get_mut(n)? = Region {
                base,
                end,
                writable,
            };
            n += 1;
        }
    }
    Some(n)
}

/// The pages covering `region`, as `(address, is_large)`: large pages where a
/// whole aligned 2 MiB lies inside it, 4 KiB pages at the edges.
pub fn pages(region: Region) -> impl Iterator<Item = (u64, bool)> {
    let mut next = region.base;
    core::iter::from_fn(move || {
        if next >= region.end {
            return None;
        }
        let at = next;
        let large = at.is_multiple_of(LARGE_PAGE) && region.end - at >= LARGE_PAGE;
        next += if large { LARGE_PAGE } else { FRAME_SIZE };
        Some((at, large))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: u64 = FRAME_SIZE;

    fn run(entries: &[(u64, u64, bool)]) -> Vec<Region> {
        let mut out = [Region::default(); 8];
        let n = normalize(entries.iter().copied(), &mut out).unwrap();
        out[..n].to_vec()
    }

    fn region(base: u64, end: u64, writable: bool) -> Region {
        Region {
            base,
            end,
            writable,
        }
    }

    #[test]
    fn rounds_outward_and_merges_neighbours() {
        let got = run(&[(K + 5, 10, true), (2 * K, K, true), (8 * K, K, true)]);
        assert_eq!(got, [region(K, 3 * K, true), region(8 * K, 9 * K, true)]);
    }

    #[test]
    fn different_permissions_stay_apart() {
        let got = run(&[(0, K, true), (K, K, false), (2 * K, K, true)]);
        assert_eq!(
            got,
            [
                region(0, K, true),
                region(K, 2 * K, false),
                region(2 * K, 3 * K, true)
            ]
        );
    }

    #[test]
    fn a_shared_page_is_read_only_from_either_side() {
        let half = K / 2;
        assert_eq!(
            run(&[(0, K + half, true), (K + half, K, false)]),
            [region(0, K, true), region(K, 3 * K, false)]
        );
        assert_eq!(
            run(&[(0, K + half, false), (K + half, K, true)]),
            [region(0, 2 * K, false), region(2 * K, 3 * K, true)]
        );
        // The writable entry shrinks to nothing.
        assert_eq!(
            run(&[(0, half, true), (half, half, false)]),
            [region(0, K, false)]
        );
    }

    #[test]
    fn a_full_output_is_reported() {
        let mut out = [Region::default(); 1];
        let entries = [(0, K, true), (4 * K, K, true)];
        assert_eq!(normalize(entries.into_iter(), &mut out), None);
    }

    #[test]
    fn large_pages_only_where_aligned_and_whole() {
        let r = region(LARGE_PAGE - 2 * K, 3 * LARGE_PAGE + K, true);
        let all: Vec<_> = pages(r).collect();
        assert_eq!(all.iter().filter(|p| p.1).count(), 2);
        assert_eq!(all.iter().filter(|p| !p.1).count(), 3);
        // Contiguous and exactly covering the region.
        let mut at = r.base;
        for (addr, large) in all {
            assert_eq!(addr, at);
            at += if large { LARGE_PAGE } else { K };
        }
        assert_eq!(at, r.end);
    }
}
