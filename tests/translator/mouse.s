/* A resident INT 33h handler reached only through the mouse driver. */
.code16
.intel_syntax noprefix
.text
    xor ax, ax
    int 0x33
    mov ax, 0x0c
    mov cx, 0x1f
    mov dx, cs
    mov es, dx
    lea dx, [handler]
    int 0x33
    mov dl, '!'
    mov ah, 2
    int 0x21
    mov bp, 0x1234
    std
wait_for_click:
    cmp word ptr cs:[events], 7       /* moved, left down and left up */
    jne wait_for_click
    pushf
    pop ax
    test ax, 0x400
    jz fail
    cmp bp, 0x1234
    jne fail
    cmp sp, 0x1000
    jne fail
    mov ax, 0x14
    xor cx, cx
    int 0x33
    cmp cx, 0x1f
    jne fail
    cmp dx, offset handler
    jne fail
    mov ax, es
    mov bx, cs
    cmp ax, bx
    jne fail
    xor al, al
    mov ah, 0x4c
    int 0x21
fail:
    mov al, 1
    mov ah, 0x4c
    int 0x21
handler:
    cmp cx, 80
    jne fail
    cmp dx, 40
    jne fail
    mov bp, ax
    and bp, 2
    shr bp, 1
    cmp bp, bx
    jne fail
    or cs:[events], ax
    cld
    retf
events:
    .word 0
