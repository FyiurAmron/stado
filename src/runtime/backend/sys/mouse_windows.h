/* Console mouse records share one queue with keys. While enabled, this
   reader replaces conio, whose _getch discards mouse records. */
#include <stdbool.h>
#include "../mouse_queue.h"

static HANDLE console_input;
static DWORD console_mode;
static uint16_t keys[256];
static unsigned key_head, key_count;

static void mouse_restore(void) { SetConsoleMode(console_input, console_mode); }

static BOOL WINAPI mouse_break(DWORD event)
{
    (void)event;
    mouse_restore();
    return FALSE;
}

static LONG WINAPI mouse_crash(EXCEPTION_POINTERS *info)
{
    (void)info;
    mouse_restore();
    return EXCEPTION_CONTINUE_SEARCH;
}

static void mouse_enable(void)
{
    /* Quick edit would keep the clicks for text selection. */
    DWORD mode = (console_mode | ENABLE_MOUSE_INPUT | ENABLE_EXTENDED_FLAGS) &
                 ~(DWORD)(ENABLE_QUICK_EDIT_MODE | 0x200 /* VT input */);
    if (!SetConsoleMode(console_input, mode))
        return;
    atexit(mouse_restore);
    SetConsoleCtrlHandler(mouse_break, TRUE);
    SetUnhandledExceptionFilter(mouse_crash);
    mouse.on = true;
}

/* The values host_bios_key builds from _getch: a character, or a BIOS
   scan code in the high byte. */
static int console_key(const KEY_EVENT_RECORD *key)
{
    static const struct { uint8_t vk, plain, ctrl; } table[] = {
        {VK_HOME, 0x47, 0x77}, {VK_UP, 0x48, 0x8d}, {VK_PRIOR, 0x49, 0x84},
        {VK_LEFT, 0x4b, 0x73}, {VK_RIGHT, 0x4d, 0x74}, {VK_END, 0x4f, 0x75},
        {VK_DOWN, 0x50, 0x91}, {VK_NEXT, 0x51, 0x76}, {VK_INSERT, 0x52, 0x92},
        {VK_DELETE, 0x53, 0x93},
    };
    DWORD state = key->dwControlKeyState;
    bool ctrl = state & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED);
    bool alt = state & LEFT_ALT_PRESSED;
    unsigned vk = key->wVirtualKeyCode;
    if (!key->bKeyDown)
        return 0;
    if (vk >= VK_F1 && vk <= VK_F10) {
        unsigned base = alt ? 0x68 : ctrl ? 0x5e : state & SHIFT_PRESSED ? 0x54 : 0x3b;
        return (base + vk - VK_F1) << 8;
    }
    for (unsigned i = 0; i < sizeof table / sizeof *table; ++i)
        if (table[i].vk == vk)
            return (ctrl ? table[i].ctrl : table[i].plain) << 8;
    if (alt && !ctrl && vk >= 'A' && vk <= 'Z')
        return key->wVirtualScanCode << 8;
    return (uint8_t)key->uChar.AsciiChar;
}

static void mouse_pump(void)
{
    DWORD waiting, count;
    INPUT_RECORD record;
    while (GetNumberOfConsoleInputEvents(console_input, &waiting) && waiting &&
           ReadConsoleInputA(console_input, &record, 1, &count) && count) {
        if (record.EventType == MOUSE_EVENT) {
            const MOUSE_EVENT_RECORD *event = &record.Event.MouseEvent;
            if (event->dwEventFlags & ~(DWORD)(MOUSE_MOVED | DOUBLE_CLICK))
                continue; /* the wheel reuses the button field */
            COORD at = event->dwMousePosition;
            mouse_move((2 * at.X + 1) * 32768 / COLS, (2 * at.Y + 1) * 32768 / ROWS,
                       event->dwButtonState & 7);
        } else if (record.EventType == KEY_EVENT) {
            int key = console_key(&record.Event.KeyEvent);
            for (unsigned i = 0; key && i < record.Event.KeyEvent.wRepeatCount; ++i)
                if (key_count < 256)
                    keys[(key_head + key_count++) % 256] = key;
        }
    }
}

/* As host_bios_key: a peek consumes the key too, and dos.c keeps it. */
static int mouse_key(int peek)
{
    mouse_pump();
    while (!key_count) {
        if (peek || WaitForSingleObject(console_input, INFINITE) != WAIT_OBJECT_0)
            return EOF;
        mouse_pump();
    }
    int key = keys[key_head];
    if (key == 3)
        exit(130);
    key_head = (key_head + 1) % 256;
    --key_count;
    return key;
}

int backend_mouse(struct backend_mouse *state)
{
    static int available = -1;
    if (available < 0) {
        CONSOLE_SCREEN_BUFFER_INFO info;
        console_input = GetStdHandle(STD_INPUT_HANDLE);
        available = GetConsoleMode(console_input, &console_mode) &&
                    GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &info);
    }
    if (!available || !state)
        return available;
    if (!mouse.on)
        mouse_enable();
    if (!mouse.on)
        return available = 0;
    mouse_pump();
    mouse_next(state);
    return 1;
}
