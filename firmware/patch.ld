/* The patch goes to the first blank page behind the application, which ends
 * at 0x080416f6. The firmware keeps its own data in flash from 0x0804b000 on,
 * and writes nothing below that: see README.md. One page is far more than
 * the patch needs, and patch.py refuses a patch that outgrows it. */

MEMORY
{
    patch (rx) : ORIGIN = 0x08041800, LENGTH = 0x800
}

SECTIONS
{
    .text :
    {
        KEEP(*(.text.hooks))
        *(.text .text.*)
        *(.rodata .rodata.*)
    } > patch

    /* The patch has no memory of its own: the firmware has all of the RAM. */
    .data : { *(.data .data.*) } > patch
    .bss : { *(.bss .bss.* COMMON) } > patch
    ASSERT(SIZEOF(.data) == 0 && SIZEOF(.bss) == 0, "the patch must not have variables")

    /DISCARD/ : { *(.ARM.exidx*) *(.ARM.attributes) *(.comment) *(.note*) }
}
