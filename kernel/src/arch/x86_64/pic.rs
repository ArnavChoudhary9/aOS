//! The legacy 8259 interrupt controllers: moved out of the way and silenced.
//! The I/O APIC replaces them.

use super::port::outb;

const MASTER_COMMAND: u16 = 0x20;
const MASTER_DATA: u16 = 0x21;
const SLAVE_COMMAND: u16 = 0xA0;
const SLAVE_DATA: u16 = 0xA1;

/// Remap to vectors 0x20–0x2F, then mask every line.
///
/// The remap matters even though everything is masked: a PIC can still raise
/// a "spurious" interrupt, and at its power-on vectors (8–15) that would look
/// like a CPU exception.
pub fn disable() {
    // (port, value): the four initialization words, then the mask.
    const SEQUENCE: [(u16, u8); 10] = [
        (MASTER_COMMAND, 0x11), // initialize, expect word 4
        (SLAVE_COMMAND, 0x11),
        (MASTER_DATA, 0x20), // vector offsets
        (SLAVE_DATA, 0x28),
        (MASTER_DATA, 0x04), // the slave sits on line 2
        (SLAVE_DATA, 0x02),
        (MASTER_DATA, 0x01), // 8086 mode
        (SLAVE_DATA, 0x01),
        (MASTER_DATA, 0xFF), // mask everything
        (SLAVE_DATA, 0xFF),
    ];
    for (port, value) in SEQUENCE {
        // SAFETY: the standard 8259 setup, on its own ports. It ends with
        // every line masked.
        unsafe { outb(port, value) };
    }
}
