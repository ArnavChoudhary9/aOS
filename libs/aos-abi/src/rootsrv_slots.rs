//! What is in rootsrv's capability table when it starts. rootsrv is special:
//! the layout every other process gets comes with `libaos` (phase 3.2).

use core::ops::Range;

/// The table itself.
pub const CAPTABLE: u32 = 0;
pub const ADDRSPACE: u32 = 1;
/// rootsrv's first thread. Deleting this ends it.
pub const THREAD: u32 = 2;
/// The boot information's frame, read-only. Empty until phase 2.5.
pub const BOOTINFO: u32 = 3;
/// Empty until phase 2.8.
pub const IRQ_CONTROL: u32 = 5;
/// Empty until phase 2.8.
pub const IOPORT_CONTROL: u32 = 6;
/// Frames covering free RAM. Empty until phase 2.5.
pub const RAM_FRAMES: Range<u32> = 16..80;
/// Frames of device memory. Empty until phase 2.5.
pub const DEVICE_FRAMES: Range<u32> = 80..96;
/// Empty until phase 2.5.
pub const FRAMEBUFFER: u32 = 96;
/// From here on, the slots are rootsrv's to use.
pub const FIRST_FREE: u32 = 128;
/// How many slots the table has.
pub const SIZE: u32 = 512;
