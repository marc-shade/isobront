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
        .globl joy_install,joy_remove,joy_take,joy_state,mouse_queue,mouse_buttons,keyboard
joy_install:
        movem.l %d2/%a2,-(%sp)
        .short 0xa000            | Line-A: the address of its variables
        movem.l (%sp)+,%d2/%a2
        lea line_a(%pc),%a1
        move.l %a0,(%a1)
        move.w #1,-(%sp)
        move.w #14,-(%sp)        | Iorec: TOS's ring for the keys
        trap #14
        addq.l #4,%sp
        lea keyboard(%pc),%a1
        move.l %d0,(%a1)
        move.w #2,-(%sp)
        move.w #14,-(%sp)        | and its ring for the MIDI input
        trap #14
        addq.l #4,%sp
        lea midi_ring(%pc),%a1
        move.l %d0,(%a1)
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
        lea previous_term(%pc),%a1
        move.l 0x408.w,(%a1)     | etv_term, called when a program ends
        lea studio_term(%pc),%a1
        move.l %a1,0x408.w
        move.l midi_ring(%pc),%a0
        lea midi_ring+4(%pc),%a1
        move.l (%a0),(%a1)+
        move.w 4(%a0),(%a1)
        move.l #midi_room,(%a0)  | TOS fills this one now, and it is empty
        move.w #8192,4(%a0)
        clr.l 6(%a0)
        move.w (%sp)+,%sr
        rts
| TOS 1.00 can lose a button release that arrives while the AES shows the
| pointer again after a repaint. Its button then stays down until the next
| mouse packet. Every packet carries both buttons in its first byte. A repaint
| can last longer than several clicks, so each press and each release of the
| left button and each press of the right one waits in mouse_queue for the main
| loop: with the place of the arrow, and with how far the keys had come, which
| tells the order of clicks and keys. A packet can carry a movement too, which
| led to the place where the button came up. For a button that goes down it does
| not count, because it does not for the button routine of TOS either.
| Most packets are movements. A MIDI byte that is not fetched within 320
| microseconds is lost, and this runs in the same interrupt. So a packet with
| the buttons of the one before leaves at once.
| remember puts an event into the ring: what happened in the top three bits,
| Line-A GCURX and GCURY, and TOS's place for the next key. One entry stays
| free, and a press leaves another one for its release: no release of a press
| in the ring is lost.
        .macro remember what,room
        lea mouse_queue(%pc),%a1
        move.w (%a1),%d1
        move.b 3(%a1),%d0
        sub.b %d1,%d0            | free bytes, 0 for all 256
        subq.b #1,%d0
        cmp.b #\room,%d0
        bcs.s 9f
        move.l line_a(%pc),%a2
        move.l #\what,%d0
        or.l -602(%a2),%d0
        move.l %d0,4(%a1,%d1.w)
        move.l keyboard(%pc),%a2
        move.w 8(%a2),8(%a1,%d1.w)
        addq.b #8,%d1            | 32 entries of 8 bytes
        move.w %d1,(%a1)
9:
        .endm
studio_buttons:
        move.l %d0,-(%sp)
        move.b (%a0),%d0
        cmp.b mouse_buttons(%pc),%d0
        bne.s 1f
        move.l (%sp)+,%d0
        move.l previous_mouse(%pc),-(%sp)
        rts
1:      movem.l %d1/%a1-%a2,-(%sp)
        lea mouse_buttons(%pc),%a1
        move.b (%a1),%d1
        move.b %d0,(%a1)
        eor.b %d0,%d1            | what changed
        lsr.b #1,%d1
        bcs.w 5f
2:      lsr.b #1,%d1
        bcc.s 3f
        btst #1,(%a0)
        beq.s 4f
        remember 0x80000000,16   | the left button went down
3:      movem.l (%sp)+,%d1/%a1-%a2
        move.l (%sp)+,%d0
        move.l previous_mouse(%pc),-(%sp)
        rts
4:      move.l %a0,-(%sp)        | the left button came up
        move.l previous_mouse(%pc),%a1
        jsr (%a1)
        addq.l #4,%sp
        remember 0xa0000000,8
        movem.l (%sp)+,%d1/%a1-%a2
        move.l (%sp)+,%d0
        rts
5:      lsr.b #1,%d0             | the right button
        bcc.w 2b
        tst.b -2(%a1)            | joy_state: a joystick packet told of it before
        bmi.w 2b
        move.w %d1,-(%sp)
        remember 0xc0000000,16
        move.w (%sp)+,%d1
        bra.w 2b
studio_joy:
        movem.l %d0/%a1,-(%sp)
        lea joy_state(%pc),%a1
        move.b (%a1),%d0
        not.b %d0
        and.b 2(%a0),%d0
        bpl.s 1f
        btst #0,2(%a1)           | Fire, but the right button told of it before
        beq.s 1f
        bclr #7,%d0
1:      or.b %d0,1(%a1)
        move.b 2(%a0),(%a1)
        movem.l (%sp)+,%d0/%a1
        move.l previous_joy(%pc),-(%sp)
        rts
| For a disk error TOS shows an alert of its own, in the middle of a file call.
| A click on that alert is not meant for the page below it.
studio_critic:
        move.w mouse_queue(%pc),alert_from
        move.l 4(%sp),-(%sp)     | error number, drive
        move.l previous_critic(%pc),%a0
        jsr (%a0)
        addq.l #4,%sp
        movem.l %d0-%d2/%a0-%a2,-(%sp)
        jsr mouse_forget
        movem.l (%sp)+,%d0-%d2/%a0-%a2
        rts
| GEMDOS calls this for every program that ends, also after bombs. The routines
| above must not stay in the vectors when their memory is free again.
studio_term:
        bsr joy_remove
        move.l previous_term(%pc),%a0
        jmp (%a0)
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
3:      lea studio_term(%pc),%a1
        cmpa.l 0x408.w,%a1
        bne 4f
        move.l previous_term(%pc),0x408.w
4:      move.l midi_ring(%pc),%a0
        cmpi.l #midi_room,(%a0)
        bne 5f
        move.l midi_ring+4(%pc),(%a0)
        move.w midi_ring+8(%pc),4(%a0)
        clr.l 6(%a0)
5:      move.w (%sp)+,%sr
        rts
        .bss
        .even
previous_joy: .space 4
previous_mouse: .space 4
previous_critic: .space 4
previous_term: .space 4
midi_ring: .space 4+4+2          | TOS's record of the ring, its old buffer and size
line_a: .space 4
keyboard: .space 4
mouse_queue: .space 4+32*8       | bytes to the next free entry and to the oldest
joy_state: .space 2
mouse_buttons: .space 2          | directly after joy_state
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
