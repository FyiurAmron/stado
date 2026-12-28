#include "backend.h"
#include "host.h"
#include <iconv.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef STADO_SYS
#include <linux/kd.h>
#include <sys/ioctl.h>
#endif
#include "console_devices.h"

static int attr = -1, next_cell = -1;
static iconv_t cp852 = (iconv_t)-1;
#ifdef STADO_SYS
static int sounding;
#endif

static void reset(void)
{
#ifdef STADO_SYS
    if (sounding)
        backend_tone(0);
#endif
    if (attr >= 0)
        fputs("\033[0m\n", stdout);
    if (cp852 != (iconv_t)-1)
        iconv_close(cp852);
}

int backend_init(void)
{
    if (!isatty(STDOUT_FILENO))
        return 0;
    atexit(reset);
    return 1;
}

void backend_cursor(unsigned cell)
{
    printf("\033[%u;%uH", cell / COLS + 1, cell % COLS + 1);
    next_cell = cell;
    fflush(stdout);
}

void backend_cell(unsigned cell, uint16_t value)
{
    static const int color[] = {0, 4, 2, 6, 1, 5, 3, 7};
    int a = value >> 8;
    if (attr != a) {
        printf("\033[0;%d;%dm", (a & 8 ? 90 : 30) + color[a & 7],
               40 + color[(a >> 4) & 7]);
        attr = a;
    }
    if ((int)cell != next_cell || cell % COLS == 0)
        backend_cursor(cell);
    uint8_t ch = value;
    if (ch >= 128) {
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

#ifdef STADO_SYS
void backend_tone(uint16_t divisor)
{
    if (!divisor) {
        if (sounding)
            ioctl(STDOUT_FILENO, KIOCSOUND, 0);
        sounding = 0;
    } else if (ioctl(STDOUT_FILENO, KDMKTONE, (2000u << 16) | divisor) < 0) {
        putchar('\a');
        fflush(stdout);
    } else {
        sounding = 1;
    }
}
#endif

int backend_key(int peek)
{
#ifdef STADO_SYS
    if (mouse.on)
        return mouse_key(peek);
#endif
    return host_bios_key(peek);
}
int backend_scan(void) { return -1; }
int backend_wait(void) { return host_wait(); }
int backend_shift(void) { return -1; }
void backend_frame(const uint8_t *pixels, unsigned width, unsigned height,
                   const uint32_t *palette)
{
    (void)width;
    (void)height;
    (void)palette;
    if (pixels) {
        fputs("stado: VGA graphics requires the sdl3 backend\n", stderr);
        exit(125);
    }
}
