/* PC speaker. Counter 2 square waves go to the backend as tones. Programs
   also play samples by moving the cone themselves, with bit 1 of port 61h or
   with one-shot pulses of counter 2. Integrate those over guest time. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include "vga.h"

enum {
    CUSHION = 50000000,   /* silence first, as the guest can run late */
    SETTLE = 250000000,   /* stop this long after the last edge */
    SWING = 16384, BATCH = 128,
};

static uint8_t port, access = 3, mode = 3, second;
static uint16_t divisor;
static uint64_t origin;
static uint16_t latch;
static int latched, read_high;

static uint16_t counter(void)
{
    if (!(port & 1))
        return divisor;
    uint64_t ns = clock_ns() - origin;
    uint64_t ticks = ns / 1000000000 * 1193182 + ns % 1000000000 * 1193182 / 1000000000;
    unsigned period = divisor ? divisor : 65536;
    unsigned phase = ticks % period;
    if (mode == 3 || mode == 7) {
        unsigned half = (period + 1) / 2;
        if (phase >= half)
            return (period & ~1u) - 2 * (phase - half);
        return period - 2 * phase + ((period & 1) && phase);
    }
    return mode == 2 || mode == 6 ? period - phase : period - ticks;
}

uint8_t speaker_counter(void)
{
    uint16_t n = latched ? latch : counter();
    int high = access == 2 || read_high;
    if (access == 3)
        read_high ^= 1;
    if (!read_high)
        latched = 0;
    return high ? n >> 8 : n;
}
static struct {
    int active, high;
    uint64_t start, now, edge, rise, stopped; /* ns; rise is zero if unset */
    uint64_t index, sum; /* sample number, and time spent high in it */
    int low[2], mean;
    unsigned used;
    int16_t batch[BATCH];
} cone;

static int tone(void) { return (port & 3) == 3 && mode != 0; }

static void emit(int value)
{
    cone.batch[cone.used++] = value;
    if (cone.used == BATCH) {
        backend_speaker(cone.batch, BATCH);
        cone.used = 0;
    }
}

/* A small speaker passes neither the carrier nor a constant level. */
static void sample(int value)
{
    value *= 256;
    cone.low[0] += (value - cone.low[0]) / 2;
    cone.low[1] += (cone.low[0] - cone.low[1]) / 2;
    cone.mean += (cone.low[1] - cone.mean) / 256;
    emit((cone.low[1] - cone.mean) / 256);
}

static void hold(uint64_t until)
{
    while (cone.now < until) {
        uint64_t end = cone.start + (cone.index + 1) * 1000000000 / SPEAKER_RATE;
        uint64_t next = until < end ? until : end;
        if (cone.high)
            cone.sum += next - cone.now;
        cone.now = next;
        if (next < end)
            return;
        sample(cone.sum * SWING / (1000000000 / SPEAKER_RATE + 1));
        cone.sum = 0;
        ++cone.index;
    }
}

/* Everything before NS is final. */
void speaker_advance(uint64_t ns)
{
    if (!cone.active)
        return;
    uint64_t end = cone.edge + SETTLE;
    if (cone.rise && cone.rise <= ns) {
        hold(cone.rise);
        cone.high = 1;
        cone.rise = 0;
    }
    hold(ns < end ? ns : end);
    if (ns < end)
        return;
    backend_speaker(cone.batch, cone.used);
    cone.used = 0;
    cone.active = 0;
    cone.stopped = end;
}

int speaker_active(void) { return cone.active; }

/* LEVEL now, then high after DELAY unless that is zero. */
static void drive(int level, uint64_t delay)
{
    uint64_t ns = guest_ns();
    if (cone.active && ns < cone.now)
        ns = cone.now;
    speaker_advance(ns);
    if (level == cone.high && !delay && !cone.rise)
        return;
    if (!cone.active) {
        cone.active = 1;
        cone.start = cone.now = ns;
        cone.index = cone.sum = 0;
        cone.low[0] = cone.low[1] = cone.mean = cone.high * SWING * 256;
        uint64_t gap = ns - cone.stopped;
        if (gap > CUSHION)
            gap = CUSHION;
        for (unsigned n = gap * SPEAKER_RATE / 1000000000; n; --n)
            emit(0);
    }
    cone.edge = ns;
    cone.high = level;
    cone.rise = delay ? ns + delay : 0;
}

/* As long as the BIOS beeps, but the program goes on. */
void speaker_beep(void)
{
    int16_t wave[BATCH];
    for (unsigned n = 0; n < SPEAKER_RATE / 2;) {
        for (unsigned i = 0; i < BATCH; ++i, ++n)
            wave[i] = n * 2 * 896 / SPEAKER_RATE & 1 ? SWING / 2 : -SWING / 2;
        backend_speaker(wave, BATCH);
    }
}

uint8_t speaker_read(void) { return port; }

void speaker_write(uint8_t value)
{
    int was = tone(), old = port;
    if ((value & 1) && !(old & 1))
        origin = clock_ns();
    port = value;
    if (!video_terminal || !((old ^ value) & 3))
        return;
    if (was && !tone())
        backend_tone(0);
    /* With its gate closed, counter 2 holds its output high. */
    if (mode)
        drive((value & 3) == 2, 0);
    else if (!(value & 2))
        drive(0, 0);
}

void speaker_control(uint8_t value)
{
    int was = tone();
    if (!(value & 0x30)) {
        if (!latched) {
            latch = counter();
            latched = 1;
        }
        return;
    }
    read_high = latched = 0;
    access = value >> 4 & 3;
    mode = value >> 1 & 7;
    second = 0;
    if (video_terminal && was && !tone())
        backend_tone(0);
}

void speaker_count(uint8_t value)
{
    if (access == 1) {
        divisor = value;
    } else if (access == 2) {
        divisor = value << 8;
    } else {
        second ^= 1;
        if (second) {
            divisor = value;
            return;
        }
        divisor |= value << 8;
    }
    if (mode)
        origin = clock_ns();
    if (!video_terminal)
        return;
    if (tone())
        backend_tone(divisor);
    else if (!mode && (port & 3) == 3)
        drive(0, (divisor ? divisor : 65536) * 1000000000ULL / 1193182);
}
