@ Where the stock firmware comes in and goes back. patch.py puts a branch to
@ each of these over the stock instructions named here; what they did is done
@ here in their place.

    .syntax unified
    .cpu cortex-m3
    .thumb

    .section .text.hooks, "ax", %progbits

@ In the handler of the scope read commands, at the start of command 0x16,
@ 0x080324ca, in place of
@     movs r0, #0
@     ldr  r0, =0x2000cb8c
@ The handler's epilogue is at 0x08032686.
    .global hook_read_capture
    .thumb_func
hook_read_capture:
    bl      patch_read_capture
    cbnz    r0, 1f
    ldr     r0, =0x2000cb8c
    ldr     r1, =0x080324cf
    bx      r1
1:  ldr     r1, =0x08032687
    bx      r1

@ In the handler of the device read commands, at the end of its switch,
@ 0x08033c96, right after "cmp r0, #14", r0 being the command, in place of
@     beq.w 0x08034126        @ command 14
@     b.n   0x08034166        @ any other: send what is in the reply buffer
    .global hook_device_read
    .thumb_func
hook_device_read:
    beq     2f
    cmp     r0, #0x50
    bne     3f
    bl      patch_info
    b       1f
3:  cmp     r0, #0x51
    bne     4f
    bl      patch_restart
    b       1f
4:  cmp     r0, #0x52
    bne     1f
    bl      patch_drops
1:  ldr     r1, =0x08034167
    bx      r1
2:  ldr     r1, =0x08034127
    bx      r1

    .ltorg
