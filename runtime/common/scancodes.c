/* BIOS keyboard interrupt: shift state and key buffer in the data area.
   Reached when an INT 9 handler chains to the default vector. */
#include "cpu.h"
#include "backend.h"
#include <stdio.h>

enum { FLAGS = 0x417, EXTENDED = 0x418, KEYPAD = 0x419, HEAD = 0x41a, TAIL = 0x41c,
       START = 0x480, END = 0x482, BDA = 0x400 };
enum { RSHIFT = BIOS_RSHIFT, LSHIFT = BIOS_SHIFT, CTRL = BIOS_CTRL, ALT = BIOS_ALT,
       SCROLL = BIOS_SCROLL, NUM = BIOS_NUM, CAPS = BIOS_CAPS };

static const char plain[] = "\0\0331234567890-=\b\tqwertyuiop[]\r\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
static const char shifted[] = "\0\033!@#$%^&*()_+\b\0QWERTYUIOP{}\r\0ASDFGHJKL:\"~\0|ZXCVBNM<>?\0*\0 ";
static const char keypad[] = "789-456+1230.";

static uint16_t advance(uint16_t at)
{
    at += 2;
    return at == GetMemAbsW(END) ? GetMemAbsW(START) : at;
}

/* INT 16h word: scan code in the high byte, character in the low byte. */
unsigned bios_translate(unsigned scan, unsigned flags)
{
    unsigned shift = (flags & (LSHIFT | RSHIFT)) != 0;
    switch (scan) { /* shift and lock keys */
    case 0x1d: case 0x2a: case 0x36: case 0x38: case 0x3a: case 0x45: case 0x46:
        return 0;
    }
    if (flags & ALT) {
        if (scan >= 2 && scan <= 13)
            return (scan + 0x76) << 8;
        if (scan >= 0x3b && scan <= 0x44)
            return (scan + 0x2d) << 8;
        return scan == 0x39 ? 0x3920 : scan < sizeof plain ? scan << 8 : 0;
    }
    if (scan >= 0x3b && scan <= 0x44)
        return (scan + (flags & CTRL ? 0x23 : shift ? 0x19 : 0)) << 8;
    if (scan >= 0x47 && scan <= 0x53) {
        static const uint8_t control[] = {0x77, 0x8d, 0x84, 0, 0x73, 0, 0x74, 0,
                                          0x75, 0x91, 0x76, 0x92, 0x93};
        char c = keypad[scan - 0x47];
        if (flags & CTRL)
            return control[scan - 0x47] << 8;
        if (c == '-' || c == '+' || shift != !!(flags & NUM))
            return scan << 8 | c;
        return scan << 8;
    }
    if (scan >= sizeof plain - 1)
        return 0;
    unsigned c = (uint8_t)plain[scan];
    if (flags & CTRL) {
        if (c >= 'a' && c <= 'z')
            return scan << 8 | (c - 'a' + 1);
        switch (scan) {
        case 0x01: return 0x011b;
        case 0x03: return 0x0300;
        case 0x07: return 0x071e;
        case 0x0c: return 0x0c1f;
        case 0x0e: return 0x0e7f;
        case 0x1a: return 0x1a1b;
        case 0x1b: return 0x1b1d;
        case 0x1c: return 0x1c0a;
        case 0x2b: return 0x2b1c;
        case 0x39: return 0x3920;
        default: return 0;
        }
    }
    if (c >= 'a' && c <= 'z' && (flags & CAPS))
        shift ^= 1;
    if (shift && scan == 0x0f)
        return 0x0f00;
    c = (uint8_t)(shift ? shifted : plain)[scan];
    return c ? scan << 8 | c : 0;
}

void bios_keyboard(void)
{
    static const struct { uint8_t scan, flag; } held[] = {
        {0x36, RSHIFT}, {0x2a, LSHIFT}, {0x1d, CTRL}, {0x38, ALT},
    };
    static const struct { uint8_t scan, flag; } toggles[] = {
        {0x46, SCROLL}, {0x45, NUM}, {0x3a, CAPS},
    };
    uint8_t scan = port_in(0x60), code = scan & 0x7f;
    uint8_t flags = GetMemAbsB(FLAGS), down = GetMemAbsB(EXTENDED);
    if (scan >= 0xe0) /* prefixes; the following code acts on its own */
        return;
    for (unsigned i = 0; i < sizeof held / sizeof *held; ++i)
        if (code == held[i].scan) {
            flags = scan & 0x80 ? flags & ~held[i].flag : flags | held[i].flag;
            SetMemAbsB(FLAGS, flags);
            return;
        }
    for (unsigned i = 0; i < sizeof toggles / sizeof *toggles; ++i)
        if (code == toggles[i].scan) {
            /* Typematic repeats do not toggle again. */
            if (scan & 0x80) {
                down &= ~toggles[i].flag;
            } else if (!(down & toggles[i].flag)) {
                down |= toggles[i].flag;
                SetMemAbsB(FLAGS, flags ^ toggles[i].flag);
            }
            SetMemAbsB(EXTENDED, down);
            return;
        }
    unsigned key = scan & 0x80 ? 0 : bios_translate(code, flags);
    uint16_t tail = GetMemAbsW(TAIL), next = advance(tail);
    if (!key || next == GetMemAbsW(HEAD))
        return;
    SetMemAbsW(BDA + tail, key);
    SetMemAbsW(TAIL, next);
}

/* A hooked INT 9 keeps the shift state itself. */
void bios_shift(void)
{
    int flags = keyboard_hooked() ? -1 : backend_shift();
    if (flags >= 0)
        SetMemAbsB(FLAGS, flags);
}

int bios_buffer(int peek)
{
    uint16_t head = GetMemAbsW(HEAD);
    if (head == GetMemAbsW(TAIL))
        return EOF;
    int key = GetMemAbsW(BDA + head);
    if (!peek)
        SetMemAbsW(HEAD, advance(head));
    return key;
}
