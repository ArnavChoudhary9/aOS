//! Physical memory ownership.
//!
//! The kernel keeps two things apart:
//!
//! - the **kernel pool** ([`phys`]), allocated from by the kernel itself;
//! - [`FreeRam`], the rest of usable RAM. The kernel only remembers it, to
//!   hand it to userspace (phases 1.7 and 2.5).
//!
//! TODO(phase 1.2): once the kernel has its own page tables and has stopped
//! using Limine's stack and responses, add the bootloader-reclaimable
//! regions to `FreeRam`, clipped to 1 MiB and up like the rest (some of them
//! lie in low memory).

pub mod phys;

use aos_kcore::memmap::FreeRam;

use crate::sync::SpinLock;

static FREE_RAM: SpinLock<FreeRam> = SpinLock::new(FreeRam::new());
