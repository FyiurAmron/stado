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
static unsigned pcm, notes;
static unsigned midi, uploads, tones;
void __real_backend_tone(uint16_t);
void __wrap_backend_tone(uint16_t divisor)
{
    if (divisor)
        ++tones;
    __real_backend_tone(divisor);
}

/* Collect UART output locally, without sending to a physical synthesizer. */
int __wrap_backend_midi_open(void) { return 1; }
void __wrap_backend_midi_send(uint32_t message)
{
    if ((message & 0xf0) == 0x90 && (message >> 16))
        ++midi;
}
void __wrap_backend_midi_sysex(uint8_t *bytes, unsigned size)
{
    assert(size >= 11 && bytes[0] == 0xf0 && bytes[size - 1] == 0xf7);
    ++uploads;
}
void __real_backend_pcm(const uint8_t *, unsigned, unsigned);
void __real_backend_opl(uint8_t, uint8_t);

void __wrap_backend_pcm(const uint8_t *data, unsigned length, unsigned rate)
{
    if (length)
        ++pcm;
    __real_backend_pcm(data, length, rate);
}

void __wrap_backend_opl(uint8_t reg, uint8_t value)
{
    if (reg >= 0xb0 && reg <= 0xb8 && (value & 32))
        ++notes;
    __real_backend_opl(reg, value);
}

int __wrap_backend_scan(void)
{
    static const struct event *next;
    static Uint64 start, ready;
    if (!next) {
        start = SDL_GetTicks();
        next = getenv("POP2_RELOAD") ? load : save;
    }
    Uint64 now = SDL_GetTicks();
    if (roofs && !ready)
        ready = now;
    if (!roofs && next->ms >= 4600 && now - start >= 3550) {
        start = now - 2500;
        next -= 2; /* Retry Space while the synthesizer initializes. */
    }
    bool waiting = next->ms == 11100 && !prompt;
    if (!waiting && next->ms && now - start >= next->ms &&
        (next->ms < 4600 || (ready && now - ready + 3400 >= next->ms))) {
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
        fprintf(stderr, "PCM: %u, OPL: %u, MIDI: %u, uploads: %u, tones: %u\n",
                pcm, notes, midi, uploads, tones);
        if (getenv("POP2_MUSIC")) {
            int music = atoi(getenv("POP2_MUSIC"));
            assert((pcm != 0) == (atoi(getenv("POP2_DIGITAL")) != 0));
            assert((notes != 0) == (music == 33));
            assert((midi != 0) == (music == 40 || music == 41));
            assert((uploads != 0) == (music == 40));
            if (!music)
                assert(tones);
        } else {
            assert(!pcm && !notes && !midi && !uploads && !tones);
        }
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
