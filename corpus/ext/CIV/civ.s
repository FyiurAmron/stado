# DOSBox-X input for civ.py. Deliver BIOS keystrokes on guest
# timer ticks so host load and fast-forward do not change their timing.
.intel_syntax noprefix
.code16
.global _start
_start:
    mov ax, 0x351c
    int 0x21
    mov [previous], bx
    mov [previous+2], es
    mov dx, offset tick
    mov ax, 0x251c
    int 0x21
    mov dx, (end - _start + 0x100 + 15) / 16  # paragraphs including PSP
    mov ax, 0x3100
    int 0x21

tick:
    pushf
    push ax
    push cx
    push si
    push ds
    push cs
    pop ds
    mov si, [position]
    cmp byte ptr [si], 0
    je done
    dec byte ptr [si]
    jnz done
    mov cx, [si+1]
    add word ptr [position], 3
    mov ah, 5                 # store CX in BIOS keyboard buffer
    int 0x16
done:
    pop ds
    pop si
    pop cx
    pop ax
    popf
    ljmp cs:[previous]

previous: .long 0
position: .word events

.macro key delay, scan_ascii
    .byte \delay
    .word \scan_ascii
.endm
.equ return_key, 0x1c0d
.equ down, 0x5000
.equ space, 0x3920

events:
    key 36, 0x0130+graphics*0x101
    key 10, 0x0231            # 1: no sound
    key 10, 0x0332            # 2: keyboard only
.if reload
    key 28, 0x266c            # L: load
    key 64, return_key        # drive C
    key 10, return_key        # slot 0
    key 64, return_key        # center on settlers
    key 28, 0x1f53            # Shift-S
    key 10, return_key
    key 10, down              # slot 1
.else
    key 28, 0x1265            # E: Earth
    key 46, space
    key 28, space
    key 28, space
    key 160, down             # allow the EGA introduction to finish
    key 10, return_key
    key 10, return_key        # seven civilizations
    key 10, return_key        # Romans
    key 10, return_key        # Caesar
    key 100, return_key
    key 100, space            # pass both settlers' turns
    key 28, space
    key 46, 0x1f53            # Shift-S (disabled on turn zero)
    key 10, return_key        # drive C, default slot 0
.endif
    key 10, return_key        # save
    key 46, return_key        # dismiss confirmation
    key 28, 0x1000            # Alt-Q
    key 10, down
    key 10, return_key        # Yes, Quit
    .byte 0
end:
