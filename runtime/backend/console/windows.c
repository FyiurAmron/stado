#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include "backend.h"
#include "host.h"
#include "console_devices.h"

static HANDLE console;
static CONSOLE_SCREEN_BUFFER_INFO saved;

static void reset(void)
{
    SetConsoleTextAttribute(console, saved.wAttributes);
}

int backend_init(void)
{
    console = GetStdHandle(STD_OUTPUT_HANDLE);
    if (!GetConsoleScreenBufferInfo(console, &saved))
        return 0;
    atexit(reset);
    return 1;
}

static COORD position(unsigned cell)
{
    return (COORD){cell % COLS, cell / COLS};
}

void backend_cursor(unsigned cell)
{
    SetConsoleCursorPosition(console, position(cell));
}

void backend_cell(unsigned cell, uint16_t value)
{
    char ch = value;
    WCHAR wc = L' ';
    if ((unsigned char)ch >= 32 && ch != 127)
        MultiByteToWideChar(852, 0, &ch, 1, &wc, 1);
    DWORD count;
    FillConsoleOutputAttribute(console, (value >> 8) & 127, 1, position(cell), &count);
    WriteConsoleOutputCharacterW(console, &wc, 1, position(cell), &count);
}

#ifdef STADO_SYS
void backend_tone(uint16_t divisor)
{
    /* No asynchronous PC speaker on Win32. Use the console bell. */
    if (divisor)
        MessageBeep((UINT)-1);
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
