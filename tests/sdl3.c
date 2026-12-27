/* Use the public seam and SDL event queue, including the BIOS peek path. */
#include "cpu.h"
#include "backend.h"
#include <SDL3/SDL.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

static int key(int peek)
{
    wregs[AX] = peek << 8;
    dos_interrupt(0x16);
    return peek && ZF ? -1 : wregs[AX];
}

void tpc_run(void)
{
    /* A console-only compiler must not create an SDL window at startup. */
    assert(!SDL_WasInit(SDL_INIT_VIDEO));
    sregs[ES] = 0xb800;
    SetMemW(ES, 0, 0x1f41);
    int count = 0;
    SDL_Window **windows = SDL_GetWindows(&count);
    assert(windows && count == 1 && SDL_GetRenderer(windows[0]));
    SDL_free(windows);
    assert(key(1) == -1);
    SDL_Event text = {.type = SDL_EVENT_TEXT_INPUT};
    text.text.text = "X\xc5\x81";
    assert(SDL_PushEvent(&text));
    assert(key(1) == 'X' && key(1) == 'X' && key(0) == 'X');
    assert(key(0) == 0x9d);
    SDL_Event arrow = {.type = SDL_EVENT_KEY_DOWN};
    arrow.key.key = SDLK_UP;
    assert(SDL_PushEvent(&arrow));
    assert(key(0) == 0x4800);
    wregs[AX] = 0x13;
    dos_interrupt(0x10);
    assert(mem[0x449] == 0x13 && GetMemAbsW(0x44a) == 40);
    port_out(0x3c8, 255);
    port_out(0x3c9, 63);
    port_out(0x3c9, 32);
    port_out(0x3c9, 0);
    port_out(0x3c7, 255);
    assert(port_in(0x3c9) == 63 && port_in(0x3c9) == 32 && !port_in(0x3c9));
    assert(!service_irq());
    arrow.key.scancode = SDL_SCANCODE_UP;
    assert(SDL_PushEvent(&arrow));
    arrow.type = SDL_EVENT_KEY_UP;
    assert(SDL_PushEvent(&arrow));
    int down = backend_scan();
    int up = backend_scan();
    if (down != 0x48 || up != 0xc8)
        fprintf(stderr, "Unexpected scan codes: %x %x\n", down, up);
    assert(down == 0x48 && up == 0xc8);
    wregs[AX] = 3;
    dos_interrupt(0x10);
    assert(mem[0x449] == 3);
    port_out(0x61, 3);
    port_out(0x43, 0xb6);
    port_out(0x42, 0x98);
    port_out(0x42, 0x0a);
    assert(SDL_WasInit(SDL_INIT_AUDIO));
    port_out(0x61, 0);
    puts("SDL3 display, BIOS keyboard and speaker passed");
    exit(0);
}
