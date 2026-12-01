/*
 * How every Rust userspace program is linked: a static position-independent
 * executable, based at 0, which the loader puts wherever it likes (ASLR).
 *
 * One PT_LOAD per permission, each on pages of its own: code RX, constants R,
 * data RW. (The libaos crate itself arrives in phase 3.2.)
 */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

PHDRS
{
    text    PT_LOAD FLAGS(5);
    rodata  PT_LOAD FLAGS(4);
    data    PT_LOAD FLAGS(6);
    dynamic PT_DYNAMIC FLAGS(6);
}

SECTIONS
{
    . = 0;
    .text : {
        /* Inside a section, so it moves with the image. */
        __image_start = .;
        *(.text .text.*)
    } :text

    . = ALIGN(CONSTANT(MAXPAGESIZE));
    .rodata : { *(.rodata .rodata.*) } :rodata
    /* Relocation data must be inside a loaded segment. */
    .dynsym   : { *(.dynsym) }   :rodata
    .dynstr   : { *(.dynstr) }   :rodata
    .gnu.hash : { *(.gnu.hash) } :rodata
    .hash     : { *(.hash) }     :rodata
    .rela.dyn : { *(.rela.dyn .rela.*) } :rodata

    . = ALIGN(CONSTANT(MAXPAGESIZE));
    /* Constants holding addresses are written once, by the loader. */
    .data.rel.ro : { *(.data.rel.ro .data.rel.ro.*) } :data
    .data : { *(.data .data.*) } :data
    .got : { *(.got .got.*) } :data
    .dynamic : { *(.dynamic) } :data :dynamic
    .bss : {
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(CONSTANT(MAXPAGESIZE));
        __image_end = .;
    } :data

    /DISCARD/ : { *(.eh_frame*) *(.note .note.*) *(.interp) }
}
