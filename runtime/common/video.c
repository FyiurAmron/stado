#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include "host.h"
#include <stdio.h>
#include <stdlib.h>

static int terminal, next_cell = -1;
static uint8_t crtc, speaker, retrace, pic_mask;
static uint16_t divisor;
static uint16_t pit_latch;
static int pit_high, pit_read_high, latched;
static uint16_t timer;
static uint8_t scan, dac, component;
static uint32_t palette[256];
unsigned irq_budget = 256;

/* Translations that install hardware handlers poll at block boundaries.
   The interrupted CS:IP is a dispatch root, so guest IRET resumes there. */
int service_irq(void)
{
    static uint64_t frame, tick, keyboard;
    struct timespec now;
    irq_budget = 256;
    if (host_clock(&now))
        return 0;
    uint64_t ns = now.tv_sec * 1000000000ULL + now.tv_nsec;
    if (ns >= keyboard && !(pic_mask & 2) && GetMemAbsW(38)) {
        keyboard = ns + 1000000;
        int key = backend_scan();
        if (key) {
            scan = key;
            dos_interrupt(9);
            return 1;
        }
    }
    if (ns >= frame && mem[0x449] == 0x13) {
        frame = ns + 14285714;
        backend_frame(mem + 0xa0000, palette);
    }
    if (!(pic_mask & 0x80) && GetMemAbsW(4 * 15 + 2) && sound_irq()) {
        dos_interrupt(15); /* master PIC IRQ7 */
        return 1;
    }
    if (ns >= tick && !(pic_mask & 1) && GetMemAbsW(34)) {
        tick = ns + (timer ? timer : 65536ULL)*1000000000ULL/1193182;
        dos_interrupt(8);
        return 1;
    }
    return 0;
}

static void silence(void)
{
    if (terminal && (speaker & 3) == 3)
        backend_tone(0);
}

void video_init(void)
{
    terminal = backend_init();
    atexit(silence);
    SetMemAbsB(0x449, 3);
    SetMemAbsW(0x44a, COLS);
    SetMemAbsW(0x450, 0);
    SetMemAbsW(0x460, 0x607);
    SetMemAbsW(0x463, 0x3d4);
    SetMemAbsB(0x484, ROWS - 1);
    for (unsigned i = 0; i < ROWS * COLS; ++i)
        SetMemAbsW(PAGE + i * 2, 0x720);
}

static void cursor(unsigned cell)
{
    if (terminal)
        backend_cursor(cell);
    fflush(stdout);
}

/* Direct Crt STOSW and BIOS writes share the same color text page.
   Redirected output is a transcript of writes, without terminal escapes. */
void video_write(unsigned cell, uint16_t value)
{
    if (terminal) {
        backend_cell(cell, value);
        return;
    }
    if (next_cell >= 0 && ((int)cell != next_cell || cell % COLS == 0))
        putchar('\n');
    uint8_t ch = value;
    putchar(ch < 32 || ch == 127 ? ' ' : ch);
    next_cell = cell + 1;
}

void video_byte(unsigned offset)
{
    if (terminal || !(offset & 1))
        video_write(offset / 2, GetMemAbsW(PAGE + (offset & ~1u)));
}

static void scroll(int down, int count)
{
    int left = wregs[CX] & 255, top = wregs[CX] >> 8;
    int right = wregs[DX] & 255, bottom = wregs[DX] >> 8;
    if (right >= COLS || bottom >= ROWS || left > right || top > bottom)
        return;
    int height = bottom - top + 1;
    if (!count || count > height)
        count = height;
    for (int n = 0; n < height; ++n) {
        int y = down ? bottom - n : top + n;
        int src = down ? y - count : y + count;
        for (int x = left; x <= right; ++x) {
            uint16_t v = (wregs[BX] & 0xff00) | ' ';
            if (src >= top && src <= bottom)
                v = GetMemAbsW(PAGE + 2 * (src * COLS + x));
            int cell = y * COLS + x;
            SetMemAbsW(PAGE + 2 * cell, v);
            if (terminal)
                video_write(cell, v);
        }
    }
    if (terminal)
        cursor(mem[0x451] * COLS + mem[0x450]);
    next_cell = -1;
    if (!terminal)
        putchar('\n');
}

int video_service(uint8_t ah)
{
    unsigned cell = mem[0x451] * COLS + mem[0x450];
    uint8_t al = wregs[AX];
    switch (ah) {
    case 0:
        if ((al & 0x7f) == 0x13) {
            SetMemAbsB(0x449, 0x13);
            SetMemAbsW(0x44a, 40);
            if (!(al & 0x80))
                for (unsigned i = 0; i < 65536; ++i)
                    mem[0xa0000+i] = 0;
            break;
        }
        if ((al & 0x7f) != 3)
            return 0;
        if (mem[0x449] == 0x13)
            backend_frame(NULL, NULL);
        SetMemAbsB(0x449, 3);
        SetMemAbsW(0x44a, COLS);
        SetMemAbsW(0x450, 0);
        if (!(al & 0x80)) {
            for (unsigned i = 0; i < ROWS * COLS; ++i) {
                SetMemAbsW(PAGE + i * 2, 0x720);
                if (terminal)
                    backend_cell(i, 0x720);
            }
        }
        cursor(0);
        break;
    case 0x12:
        if ((uint8_t)wregs[BX] == 0x31) {
            SetModRMRegB(0, 0x12);
            break;
        }
        if ((uint8_t)wregs[BX] != 0x10)
            return 0;
        wregs[BX] = 3; /* color, 256 KiB */
        wregs[CX] = 9;
        break;
    case 0x1a:
        if (al != 0)
            return 0;
        wregs[BX] = 8; /* VGA color */
        SetModRMRegB(0, 0x1a);
        break;
    case 1:
        SetMemAbsW(0x460, wregs[CX]);
        break;
    case 2:
        SetMemAbsW(0x450, wregs[DX]);
        cursor(mem[0x451] * COLS + mem[0x450]);
        break;
    case 3:
        wregs[DX] = GetMemAbsW(0x450);
        wregs[CX] = GetMemAbsW(0x460);
        break;
    case 6: case 7:
        scroll(ah == 7, al);
        break;
    case 8:
        wregs[AX] = GetMemAbsW(PAGE + 2 * cell);
        break;
    case 9:
        for (unsigned i = 0; i < wregs[CX] && cell + i < ROWS * COLS; ++i) {
            uint16_t v = (wregs[BX] << 8) | al;
            SetMemAbsW(PAGE + 2 * (cell + i), v);
            video_write(cell + i, v);
        }
        break;
    case 0x0f:
        wregs[AX] = mem[0x44a] << 8 | mem[0x449];
        SetModRMRegB(56, mem[0x462]);
        break;
    case 0x11:
        if (al != 0x30)
            return 0;
        wregs[CX] = 16;
        SetModRMRegB(16, ROWS - 1);
        break;
    default:
        return 0;
    }
    return 1;
}

static uint16_t pit_count(void)
{
    struct timespec now;
    if (host_clock(&now))
        tpc_trap("PIT clock unavailable", (sregs[CS] - TPC_LOAD) * 16u + ip);
    uint64_t ticks = now.tv_sec * 1193182ULL + now.tv_nsec * 1193182ULL / 1000000000;
    unsigned period = timer ? timer : 65536;
    return period - ticks % period;
}

static int device_port(uint16_t port)
{
    /* Allow probing reset, data and status at alternative SB bases. */
    if (port >= 0x210 && port < 0x300) {
        switch (port & 15) {
        case 6: case 10: case 12: case 14: return 1;
        }
    }
    return (port >= 0x220 && port <= 0x22f) ||
           port == 0x388 || port == 0x389;
}

uint8_t port_in(uint16_t port)
{
    if (device_port(port))
        return device_read(port);
    switch (port) {
    case 0x21: return pic_mask;
    case 0x60: return scan;
    case 0x3c9: {
        uint8_t v = palette[dac] >> (16-8*component);
        if (++component == 3) { component = 0; ++dac; }
        return v >> 2;
    }
    case 0x201: return 0xff; /* open bus: no joystick */
    case 0x40: {
        uint16_t count = latched ? pit_latch : pit_count();
        pit_read_high ^= 1;
        if (!pit_read_high)
            latched = 0;
        return pit_read_high ? count : count >> 8;
    }
    case 0x61: return speaker;
    case 0x3da: return retrace ^= 9; /* alternating display-enable/retrace phases */
    default: tpc_trap("unsupported input port", (sregs[CS] - TPC_LOAD) * 16u + ip);
    }
}

void port_out(uint16_t port, uint8_t value)
{
    static uint16_t position;
    static int high;
    if (device_port(port)) {
        device_write(port, value);
        return;
    }
    switch (port) {
    case 0x3c7: case 0x3c8: dac = value; component = 0; return;
    case 0x3c9: {
        unsigned shift = 16-8*component;
        palette[dac] = (palette[dac] & ~(255u << shift)) | ((value & 63u)*255/63 << shift);
        if (++component == 3) { component = 0; ++dac; }
        return;
    }
    case 0x20: return;
    case 0x21: pic_mask = value; return;
    case 0x201: return;
    case 2: case 3: case 0x0a: case 0x0b: case 0x0c: case 0x83:
        device_write(port, value);
        return;
    case 0x40:
        if (pit_high)
            timer = (timer & 255) | value << 8;
        else
            timer = value;
        pit_high = !pit_high;
        return;
    case 0x3d4: crtc = value; return;
    case 0x3d5:
        if (crtc == 14)
            position = value << 8;
        else if (crtc == 15)
            cursor((position & 0xff00) | value);
        return;
    case 0x61:
        if (terminal && (speaker & 3) == 3 && (value & 3) != 3)
            backend_tone(0);
        speaker = value;
        return;
    case 0x43:
        if (value == 0x36 || value == 0x34) {
            pit_high = pit_read_high = latched = 0;
            return;
        }
        if (value == 0) {
            pit_latch = pit_count();
            latched = 1;
            pit_read_high = 0;
            return;
        }
        high = 0;
        return;
    case 0x42:
        if (!high) {
            divisor = value;
        } else {
            divisor |= value << 8;
            if (terminal && (speaker & 3) == 3)
                backend_tone(divisor);
        }
        high = !high;
        return;
    default: tpc_trap("unsupported output port", (sregs[CS] - TPC_LOAD) * 16u + ip);
    }
}
