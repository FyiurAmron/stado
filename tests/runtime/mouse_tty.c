/* Console mouse input. Linux: driven by mouse_tty.py on a pseudoterminal.
   Windows: records written to a private console. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#endif

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

static void call(unsigned n, unsigned function)
{
    wregs[AX] = function;
    dos_interrupt(n);
}

#ifdef _WIN32
static HANDLE input;
static DWORD before;

static void send_mouse(int x, int y, DWORD buttons, DWORD flags)
{
    INPUT_RECORD r = {.EventType = MOUSE_EVENT};
    r.Event.MouseEvent.dwMousePosition = (COORD){x, y};
    r.Event.MouseEvent.dwButtonState = buttons;
    r.Event.MouseEvent.dwEventFlags = flags;
    DWORD count;
    assert(WriteConsoleInputA(input, &r, 1, &count) && count == 1);
}

static void send_key(WORD vk, WORD scan, char c)
{
    DWORD count;
    for (int down = 1; down >= 0; --down) {
        INPUT_RECORD r = {.EventType = KEY_EVENT};
        r.Event.KeyEvent.bKeyDown = down;
        r.Event.KeyEvent.wRepeatCount = 1;
        r.Event.KeyEvent.wVirtualKeyCode = vk;
        r.Event.KeyEvent.wVirtualScanCode = scan;
        r.Event.KeyEvent.uChar.AsciiChar = c;
        assert(WriteConsoleInputA(input, &r, 1, &count) && count == 1);
    }
}

static void restored(void)
{
    DWORD mode;
    if (!GetConsoleMode(input, &mode) || mode != before)
        _exit(1);
}

static void expect(unsigned buttons, unsigned x, unsigned y)
{
    call(0x33, 3);
    if (wregs[BX] != buttons || wregs[CX] != x || wregs[DX] != y)
        fprintf(stderr, "mouse %u %u %u, expected %u %u %u\n",
                wregs[BX], wregs[CX], wregs[DX], buttons, x, y);
    assert(wregs[BX] == buttons && wregs[CX] == x && wregs[DX] == y);
}

static unsigned key(unsigned function)
{
    call(0x16, function);
    return wregs[AX];
}

/* Before the runtime starts, move the standard handles to a new console. */
__attribute__((constructor)) static void console(void)
{
    FreeConsole();
    if (!AllocConsole())
        return;
    input = CreateFileA("CONIN$", GENERIC_READ | GENERIC_WRITE,
                        FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING, 0, NULL);
    HANDLE output = CreateFileA("CONOUT$", GENERIC_READ | GENERIC_WRITE,
                                FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING, 0, NULL);
    SetStdHandle(STD_INPUT_HANDLE, input);
    SetStdHandle(STD_OUTPUT_HANDLE, output);
    SetConsoleMode(input, ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT |
                          ENABLE_EXTENDED_FLAGS | ENABLE_QUICK_EDIT_MODE);
    GetConsoleMode(input, &before);
    /* Registered first, so it runs after the backend's own handler. */
    atexit(restored);
}

void tpc_run(void)
{
    if (!input || input == INVALID_HANDLE_VALUE) {
        fputs("Windows console mouse skipped: no console\n", stderr);
        exit(0);
    }
    call(0x33, 0);
    assert(wregs[AX] == 0xffff);
    DWORD mode;
    assert(GetConsoleMode(input, &mode) && (mode & ENABLE_MOUSE_INPUT) &&
           !(mode & ENABLE_QUICK_EDIT_MODE));
    FlushConsoleInputBuffer(input);
    send_mouse(10, 5, 0, MOUSE_MOVED);
    send_key('A', 30, 'a');
    send_mouse(11, 5, 1, 0);
    send_mouse(11, 5, 0, 0);
    send_key(VK_UP, 72, 0);
    send_mouse(79, 24, 2, 0);
    send_mouse(79, 24, 0x780002, 4 /* wheel */);
    expect(1, 88, 40);
    assert(key(0x100) == 'a' && key(0) == 'a');
    expect(0, 88, 40);
    assert(key(0x100) == 0x4800 && key(0) == 0x4800);
    key(0x100);
    assert(ZF);
    expect(2, 632, 192);
    send_key('Z', 44, 'z');
    call(0x21, 0x800);
    assert((wregs[AX] & 255) == 'z');
    fputs("Console mouse passed\n", stderr);
    exit(0);
}
#else
void tpc_run(void)
{
    call(0x33, 0);
    if (!wregs[AX]) {
        puts("absent");
        exit(0);
    }
    for (;;) {
        static uint16_t last[3] = {0xffff};
        call(0x33, 3);
        if (wregs[BX] != last[0] || wregs[CX] != last[1] || wregs[DX] != last[2]) {
            printf("[mouse %u %u %u]", wregs[BX], wregs[CX], wregs[DX]);
            fflush(stdout);
            last[0] = wregs[BX];
            last[1] = wregs[CX];
            last[2] = wregs[DX];
        }
        call(0x16, 0x100);
        if (ZF)
            continue;
        call(0x16, 0);
        printf("[key %u]", wregs[AX]);
        fflush(stdout);
        if (wregs[AX] == 'q')
            exit(0);
        if (wregs[AX] == 'c')
            abort();
        if (wregs[AX] == 'w') { /* wait in a blocking read, DOS side */
            call(0x21, 0x800);
            printf("[dos %u]", wregs[AX] & 255);
            fflush(stdout);
        }
    }
}
#endif
