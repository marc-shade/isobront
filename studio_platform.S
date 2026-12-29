#define AES_ONLY
#include "aes.S"
        .text
        .globl studio_font
studio_font:
        movem.l %d2/%a2,-(%sp)
        .word 0xa000
        move.l 4(%a1),%a0
        move.l 76(%a0),%a0
        move.l %a0,%d0
        movem.l (%sp)+,%d2/%a2
        rts
        .globl studio_present
studio_present:
        move.l 4(%sp),%a0
        move.l 8(%sp),%a1
        move.w #1999,%d0
1:      move.l (%a1)+,(%a0)+
        move.l (%a1)+,(%a0)+
        move.l (%a1)+,(%a0)+
        move.l (%a1)+,(%a0)+
        dbra %d0,1b
        rts
        .globl joy_install,joy_remove,joy_take,joy_state,mouse_take,mouse_buttons
joy_install:
        movem.l %d2/%a2,-(%sp)
        .short 0xa000            | Line-A: the address of its variables
        movem.l (%sp)+,%d2/%a2
        lea line_a(%pc),%a1
        move.l %a0,(%a1)
        bsr xb_kbdvbase
        move.l %d0,%a0
        lea previous_joy(%pc),%a1
        move.w %sr,-(%sp)
        ori.w #0x0700,%sr
        move.l 24(%a0),(%a1)
        lea studio_joy(%pc),%a1
        move.l %a1,24(%a0)
        lea previous_mouse(%pc),%a1
        move.l 16(%a0),(%a1)
        lea studio_buttons(%pc),%a1
        move.l %a1,16(%a0)
        lea previous_critic(%pc),%a1
        move.l 0x404.w,(%a1)     | etv_critic, called for a disk error
        lea studio_critic(%pc),%a1
        move.l %a1,0x404.w
        move.w (%sp)+,%sr
        rts
| TOS 1.00 can lose a button release that arrives while the AES shows the
| pointer again after a repaint. Its button then stays down until the next
| click. Every mouse packet carries both buttons in its first byte. A repaint
| can last longer than a click, so the last press of the left button waits for
| mouse_take, with the pointer (Line-A GCURX, GCURY) as it was at that moment.
studio_buttons:
        movem.l %d0/%a1,-(%sp)
        lea mouse_buttons(%pc),%a1
        move.b (%a1),%d0
        not.b %d0
        and.b (%a0),%d0
        move.b (%a0),(%a1)
        btst #1,%d0
        beq.s 1f
        move.l line_a(%pc),%a1
        move.l -602(%a1),%d0
        bset #31,%d0
        lea mouse_press(%pc),%a1
        move.l %d0,(%a1)
1:      movem.l (%sp)+,%d0/%a1
        move.l previous_mouse(%pc),-(%sp)
        rts
studio_joy:
        movem.l %d0/%a1,-(%sp)
        lea joy_state(%pc),%a1
        move.b (%a1),%d0
        not.b %d0
        and.b 2(%a0),%d0
        or.b %d0,1(%a1)
        move.b 2(%a0),(%a1)
        movem.l (%sp)+,%d0/%a1
        move.l previous_joy(%pc),-(%sp)
        rts
| For a disk error TOS shows an alert of its own, in the middle of a file call.
| A click on that alert is not meant for the page below it.
studio_critic:
        move.l 4(%sp),-(%sp)     | error number, drive
        move.l previous_critic(%pc),%a0
        jsr (%a0)
        addq.l #4,%sp
        lea mouse_press(%pc),%a0
        clr.l (%a0)
        rts
| Where the left button went down since the last call: bit 31, x, y. Or 0.
mouse_take:
        lea mouse_press(%pc),%a0
        move.w %sr,-(%sp)
        ori.w #0x0700,%sr
        move.l (%a0),%d0
        clr.l (%a0)
        move.w (%sp)+,%sr
        rts
joy_take:
        move.w %sr,-(%sp)
        ori.w #0x0700,%sr
        moveq #0,%d0
        lea joy_state(%pc),%a0
        move.b 1(%a0),%d0
        clr.b 1(%a0)
        move.w (%sp)+,%sr
        rts
joy_remove:
        bsr xb_kbdvbase
        move.l %d0,%a0
        lea studio_joy(%pc),%a1
        move.w %sr,-(%sp)
        ori.w #0x0700,%sr
        cmpa.l 24(%a0),%a1
        bne 1f
        move.l previous_joy(%pc),24(%a0)
1:      lea studio_buttons(%pc),%a1
        cmpa.l 16(%a0),%a1
        bne 2f
        move.l previous_mouse(%pc),16(%a0)
2:      lea studio_critic(%pc),%a1
        cmpa.l 0x404.w,%a1
        bne 3f
        move.l previous_critic(%pc),0x404.w
3:      move.w (%sp)+,%sr
        rts
        .bss
        .even
previous_joy: .space 4
previous_mouse: .space 4
previous_critic: .space 4
line_a: .space 4
mouse_press: .space 4
joy_state: .space 2
mouse_buttons: .space 2
        .text
        .globl memcpy
memcpy:
        move.l 4(%sp),%a0
        move.l 8(%sp),%a1
        move.l 12(%sp),%d1
        beq 2f
1:      move.b (%a1)+,(%a0)+
        subq.l #1,%d1
        bne 1b
2:      move.l 4(%sp),%d0
        move.l %d0,%a0
        rts
        .globl studio_exit
studio_exit:
        ctl 19,0,1,0,0
        bra aes_trap
        .globl studio_mouse
studio_mouse:
        ctl 78,1,1,1,0
        lea aes_intin(%pc),%a0
        move.w 6(%sp),(%a0)
        lea aes_addrin(%pc),%a0
        clr.l (%a0)
        bra aes_trap
        .globl studio_vdi
studio_vdi:
        move.l 4(%sp),%d1
        moveq #115,%d0
        trap #2
        rts
#include "midi_input.inc"
        .section .note.GNU-stack,"",@progbits


        .text
        .globl memset
memset:
        move.l  4(%sp),%a0
        move.l  8(%sp),%d0
        move.l  12(%sp),%d1
        beq.s   2f
1:      move.b  %d0,(%a0)+
        subq.l  #1,%d1
        bne.s   1b
2:      move.l  4(%sp),%a0
        move.l  %a0,%d0
        rts
