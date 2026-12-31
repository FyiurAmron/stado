/* Only linked by pop2.sh. Drive the real SDL keyboard and observe the video
   and DOS interfaces without modifying guest registers, data or control flow. */
#include "cpu.h"
#include "backend.h"
#include <SDL3/SDL.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

int __real_backend_scan(void);
void __real_backend_frame(const uint8_t *, unsigned, unsigned, const uint32_t *);
void __real_dos_interrupt(uint8_t n);
void __real_port_out(uint16_t port, uint8_t value);

struct event {
    unsigned ms;
    SDL_Scancode code;
    bool up;
};

#define KEY(t, k) {t, SDL_SCANCODE_##k, false}, {(t) + 105, SDL_SCANCODE_##k, true}
#define ALT(t, k) {t, SDL_SCANCODE_LALT, false}, KEY((t) + 95, k), {(t) + 305, SDL_SCANCODE_LALT, true}
static const struct event save[] = {
    KEY(1550, SPACE), KEY(2500, SPACE),
    ALT(4600, G), KEY(7300, A), KEY(7750, B), KEY(8300, RETURN),
    ALT(10800, G), KEY(13500, TAB), KEY(13950, C), KEY(14500, RETURN),
    ALT(16700, Q), {0}
};
static const struct event load[] = {
    KEY(1550, SPACE), KEY(2500, SPACE),
    ALT(4600, L), KEY(7400, TAB), KEY(7850, RETURN),
    ALT(11100, Q), {0}
};

static bool mode13, palette_set, pit, timer, keyboard, roofs, prompt, quit;
static unsigned transfers, installations;

int __wrap_backend_scan(void)
{
    static const struct event *next;
    static Uint64 start;
    if (!next) {
        start = SDL_GetTicks();
        next = getenv("POP2_RELOAD") ? load : save;
    }
    if (next->ms && SDL_GetTicks() - start >= next->ms) {
        SDL_Event event;
        SDL_zero(event);
        event.key.type = next->up ? SDL_EVENT_KEY_UP : SDL_EVENT_KEY_DOWN;
        event.key.down = !next->up;
        event.key.scancode = next->code;
        if (next->code == SDL_SCANCODE_Q)
            quit = true;
        assert(SDL_PushEvent(&event));
        ++next;
    }
    return __real_backend_scan();
}

/* Hash RGB scanlines unaffected by moving sprites or the requested page. */
static uint32_t rows(const uint8_t *pixels, const uint32_t *palette, int first, int end)
{
    uint32_t hash = 2166136261u;
    for (int i = first * 320; i < end * 320; ++i) {
        uint32_t c = palette[pixels[i]];
        for (int shift = 16; shift >= 0; shift -= 8)
            hash = (hash ^ ((c >> shift) & 255)) * 16777619u;
    }
    return hash;
}

void __wrap_backend_frame(const uint8_t *pixels, unsigned width, unsigned height,
                          const uint32_t *palette)
{
    if (pixels && width == 320 && height == 200) {
        if (!roofs && rows(pixels, palette, 0, 20) == 0xc6844259)
            roofs = true;
        if (transfers == 2 && !prompt &&
            rows(pixels, palette, 152, 200) == (getenv("POP2_ALT") ? 0x0c739a40 : 0x9bcdf367))
            prompt = true;
    }
    __real_backend_frame(pixels, width, height, palette);
}

void __wrap_port_out(uint16_t port, uint8_t value)
{
    if (port == 0x40)
        pit = true;
    __real_port_out(port, value);
}

void __wrap_dos_interrupt(uint8_t n)
{
    static uint16_t calls[TRACE_CAPACITY][4];
    static size_t count;
    uint16_t ax = wregs[AX];
    bool slot = n == 0x21 && (ax >> 8 == 0x3f || ax >> 8 == 0x40) && wregs[CX] == SLOT_SIZE;
    if (n == 0x10 && ax == 0x13)
        mode13 = true;
    if (n == 0x10 && ax == 0x1012)
        palette_set = true;
    if (n == 8)
        timer = true;
    if (n == 9)
        keyboard = true;
    if (n == 0x33 && ax == 12 && wregs[CX])
        ++installations;
    if (n == 0x21 && (ax == 0x4200 || slot)) {
        assert(count < TRACE_CAPACITY);
        calls[count][0] = ax;
        calls[count][1] = wregs[BX];
        calls[count][2] = wregs[CX];
        calls[count++][3] = wregs[DX];
    }
    if (n == 0x21 && ax == 0x4c00) {
        assert(mode13 && palette_set && pit && timer && keyboard && roofs && quit);
        assert((installations != 0) == (getenv("STADO_MOUSE_ENABLED") != NULL));
        assert(!getenv("POP2_RELOAD") || prompt);
        assert(fwrite(calls, sizeof *calls, count, stdout) == count);
    }
    __real_dos_interrupt(n);
    if (slot) {
        assert(!CF && wregs[AX] == SLOT_SIZE);
        ++transfers;
    }
}
