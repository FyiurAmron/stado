#include "cpu.h"
#include <iconv.h>
#include <linux/kd.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ioctl.h>
#include <unistd.h>

enum { COLS = 80, ROWS = 25, PAGE = 0xb8000 };
static int terminal, attr = -1, next_cell = -1;
static uint8_t crtc, speaker, retrace;
static uint16_t divisor;
static iconv_t cp852 = (iconv_t)-1;

static void reset_color(void)
{
    if (terminal && (speaker & 3) == 3)
        ioctl(STDOUT_FILENO, KIOCSOUND, 0);
    if (terminal && attr >= 0)
        fputs("\033[0m\n", stdout);
    if (cp852 != (iconv_t)-1)
        iconv_close(cp852);
}

void video_init(void)
{
    terminal = isatty(STDOUT_FILENO);
    atexit(reset_color);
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
        printf("\033[%u;%uH", cell / COLS + 1, cell % COLS + 1);
    fflush(stdout);
}

/* Direct Crt STOSW and BIOS writes share the same color text page.
   Redirected output is a transcript of writes, without terminal escapes. */
void video_write(unsigned cell, uint16_t value)
{
    static const int color[] = {0, 4, 2, 6, 1, 5, 3, 7};
    int a = value >> 8;
    if (terminal) {
        if (attr != a) {
            printf("\033[0;%d;%dm", (a & 8 ? 90 : 30) + color[a & 7],
                   40 + color[(a >> 4) & 7]);
            attr = a;
        }
        if ((int)cell != next_cell || cell % COLS == 0)
            cursor(cell);
    } else if (next_cell >= 0 && ((int)cell != next_cell || cell % COLS == 0)) {
        putchar('\n');
    }
    uint8_t ch = value;
    if (terminal && ch >= 128) {
        if (cp852 == (iconv_t)-1)
            cp852 = iconv_open("UTF-8", "CP852");
        char buf[4], *out = buf, *in = (char *)&ch;
        size_t len = 1, space = sizeof buf;
        if (cp852 == (iconv_t)-1 || iconv(cp852, &in, &len, &out, &space) == (size_t)-1)
            putchar('?');
        else
            fwrite(buf, 1, sizeof buf - space, stdout);
    } else {
        putchar(ch < 32 || ch == 127 ? ' ' : ch);
    }
    next_cell = cell + 1;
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
        wregs[AX] = COLS << 8 | mem[0x449];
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

uint8_t port_in(uint16_t port)
{
    switch (port) {
    case 0x61: return speaker;
    case 0x3da: return retrace ^= 1; /* alternating display-enable phases */
    default: tpc_trap("unsupported input port", (sregs[CS] - TPC_LOAD) * 16u + ip);
    }
}

void port_out(uint16_t port, uint8_t value)
{
    static uint16_t position;
    static int high;
    switch (port) {
    case 0x3d4: crtc = value; return;
    case 0x3d5:
        if (crtc == 14)
            position = value << 8;
        else if (crtc == 15)
            cursor((position & 0xff00) | value);
        return;
    case 0x61:
        if (terminal && (speaker & 3) == 3 && (value & 3) != 3)
            ioctl(STDOUT_FILENO, KIOCSOUND, 0);
        speaker = value;
        return;
    case 0x43:
        high = 0;
        return;
    case 0x42:
        if (!high) {
            divisor = value;
        } else {
            divisor |= value << 8;
            /* Linux virtual consoles accept the PIT divisor directly.
               Bound the tone in case the runner is interrupted. */
            if (terminal && (speaker & 3) == 3 &&
                ioctl(STDOUT_FILENO, KDMKTONE, (2000u << 16) | divisor) < 0) {
                putchar('\a');
                fflush(stdout);
            }
        }
        high = !high;
        return;
    default: tpc_trap("unsupported output port", (sregs[CS] - TPC_LOAD) * 16u + ip);
    }
}
