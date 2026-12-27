/* Use the public seam and SDL event queue, including the BIOS peek path. */
#include "cpu.h"
#include "backend.h"
#include <SDL3/SDL.h>
#include "backend/sdl3/nuked/opl3.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

static void opl(uint8_t reg, uint8_t value)
{
    port_out(0x388, reg);
    port_out(0x389, value);
}

/* Observe the actual audio callback, including port routing and resampling. */
static SDL_AtomicInt loud, quiet;
void __real_OPL3_GenerateResampled(opl3_chip *, int16_t *);
void __wrap_OPL3_GenerateResampled(opl3_chip *chip, int16_t *pair)
{
    __real_OPL3_GenerateResampled(chip, pair);
    int sample = (pair[0] + pair[1]) / 2;
    if (abs(sample) > 500)
        SDL_AddAtomicInt(&loud, 1);
    if (abs(sample) < 8)
        SDL_AddAtomicInt(&quiet, 1);
    else
        SDL_SetAtomicInt(&quiet, 0);
}

static void adlib(void)
{
    opl(4, 0x60);
    opl(4, 0x80);
    assert(!(port_in(0x388) & 0xe0));
    opl(2, 255);
    opl(4, 0x21);
    for (int i = 0; i < 100; ++i)
        port_in(0x388);
    assert((port_in(0x388) & 0xe0) == 0xc0);
    opl(4, 0x60);
    opl(4, 0x80);
    assert(!port_in(0x388));

    /* A synthetic key-on/key-off must give a nonconstant signal then decay. */
    const uint8_t writes[][2] = {
        {0x20, 0x21}, {0x23, 0x21}, {0x60, 0xf0}, {0x63, 0xf0},
        {0x80, 15}, {0x83, 15}, {0xa0, 0x44}, {0xb0, 0x32},
    };
    for (unsigned i = 0; i < SDL_arraysize(writes); ++i)
        opl(writes[i][0], writes[i][1]);
    Uint64 deadline = SDL_GetTicks() + 2000;
    while (SDL_GetAtomicInt(&loud) < 256 && SDL_GetTicks() < deadline)
        SDL_Delay(1);
    assert(SDL_GetAtomicInt(&loud) >= 256);
    opl(0xb0, 0);
    deadline = SDL_GetTicks() + 2000;
    while (SDL_GetAtomicInt(&quiet) < 1024 && SDL_GetTicks() < deadline)
        SDL_Delay(1);
    assert(SDL_GetAtomicInt(&quiet) >= 1024);
}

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
    SDL_Event arrow = {.key = {.type = SDL_EVENT_KEY_DOWN}};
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
    adlib();
    puts("SDL3 display, keyboard, speaker and AdLib passed");
    exit(0);
}
