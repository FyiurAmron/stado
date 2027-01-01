# DOSBox-X fixture for pop2.py. Install once, then run with an argument
# after PRINCE exits to write the recorded DOS calls to redirected stdout.
.intel_syntax noprefix
.code16
.global _start
_start:
    mov ax, 0x3521
    int 0x21
    cmp byte ptr [0x80], 0
    je install
    cmp bx, offset monitor
    jne failed
    push es
    pop ds
    mov dx, offset trace
    mov cx, [next]
    sub cx, dx
    mov bx, 1
    mov ah, 0x40
    int 0x21
    mov ax, 0x4c00
    int 0x21
failed:
    mov ax, 0x4c01
    int 0x21

install:
    mov [dos], bx
    mov [dos+2], es
    mov dx, offset monitor
    mov ax, 0x2521
    int 0x21
    mov ax, 0x351c
    int 0x21
    mov [timer], bx
    mov [timer+2], es
    mov dx, offset tick
    mov ax, 0x251c
    int 0x21
    mov dx, (end - _start + 0x100 + 15) / 16  # paragraphs including PSP
    mov ax, 0x3100
    int 0x21

# Record absolute file seeks and reads/writes the size of one save slot.
# Chain without changing any registers or flags seen by DOS.
monitor:
    pushf
    cmp ax, 0x4200
    je record
    cmp cx, slot_size
    jne resume
    cmp ah, 0x3f
    je record
    cmp ah, 0x40
    jne resume
record:
    push di
    mov di, cs:[next]
    cmp di, offset end
    jae full
    mov cs:[di], ax
    mov cs:[di+2], bx
    mov cs:[di+4], cx
    mov cs:[di+6], dx
    add word ptr cs:[next], 8
full:
    pop di
resume:
    popf
    ljmp cs:[dos]

# The game reads scan codes from port 60h. Feed make and break codes
# through the keyboard controller on guest timer ticks, including Alt.
tick:
    pushf
    push ax
    push si
    push ds
    push cs
    pop ds
    mov si, [position]
    cmp byte ptr [si], 0
    je done
    dec byte ptr [si]
    jnz done
    mov al, 0xd2
    out 0x64, al
    mov al, [si+1]
    out 0x60, al
    add word ptr [position], 2
done:
    pop ds
    pop si
    pop ax
    popf
    ljmp cs:[timer]

dos: .long 0
timer: .long 0
next: .word trace
position: .word events

.macro key delay, code
    .byte \delay, \code, 2, \code | 0x80
.endm
.macro alt delay, code
    .byte \delay, 0x38
    key 2, \code
    .byte 2, 0xb8
.endm

events:
    # Allow for the MT-32 instrument upload before the introduction.
    key (30+mt32*150), 0x39
    key 16, 0x39
.if reload
    alt 38, 0x26             # Alt-L
    key 48, 0x0f             # Tab: second slot
    key 6, 0x1c              # Enter: read slot, stop at the manual prompt
    alt 60, 0x10             # Alt-Q
.else
    alt 38, 0x22             # Alt-G
    key 45, 0x1e             # a
    key 6, 0x30              # b
    key 7, 0x1c              # Enter
    alt 45, 0x22             # Alt-G
    key 45, 0x0f             # Tab: second slot
    key 6, 0x2e              # c
    key 7, 0x1c              # Enter
    alt 37, 0x10             # Alt-Q
.endif
    .byte 0
trace: .space capacity * 8
end:
