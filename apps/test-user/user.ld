/*
 * A flat image: code and constants only, loaded read-execute at CODE (see
 * kernel/src/user_test.rs). Writable data lives on separate pages that the
 * kernel maps, so the program must have no .data or .bss.
 */
ENTRY(_start)

SECTIONS
{
    . = 0x400000;
    .text : {
        KEEP(*(.text.start))
        *(.text .text.*)
        *(.rodata .rodata.*)
        *(.data.rel.ro .data.rel.ro.*)
        *(.got .got.*)
    }
    .data : { *(.data .data.*) }
    .bss : { *(.bss .bss.*) *(COMMON) }

    ASSERT(SIZEOF(.data) + SIZEOF(.bss) == 0, "test-user must not have writable statics")

    /DISCARD/ : { *(.eh_frame*) *(.note .note.*) *(.comment) }
}
