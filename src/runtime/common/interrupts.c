/* PIT, PIC and the hardware interrupt schedule, and port routing. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include "host.h"
#include "vga.h"
#ifdef STADO_LE
#include "le.h"
static uint8_t slave_mask = 0xff;
#define HOOKED(n) pm_hooked(n)
#define DELIVER(n) pm_deliver(n)
#else
#define HOOKED(n) GetMemAbsW(4 * (n) + 2)
#define DELIVER(n) dos_interrupt(n)
#endif

static uint8_t pic_mask, scan, timer_in_service;
static uint16_t pit_latch, timer;
#ifdef STADO_RASTER_CLOCK
static int square_wave = 1;
static uint64_t timer_origin;
uint64_t raster_ns;
#endif
static int pit_high, pit_read_high, latched;
static uint64_t tick; /* due time of the next one */
static uint64_t handling; /* scheduled time of the last tick, until the next poll */
unsigned irq_budget = 256;
int irq_image;
static int scans; /* the keyboard poll below has a scan code source */

uint64_t clock_ns(void)
{
    struct timespec now;
    if (host_clock(&now))
        tpc_trap("host clock unavailable", (sregs[CS] - TPC_LOAD) * 16u + ip);
    return now.tv_sec * 1000000000ULL + now.tv_nsec;
}

uint64_t guest_ns(void)
{
    return handling ? handling : clock_ns();
}

/* Translations that install hardware handlers poll at block boundaries.
   The interrupted CS:IP is a dispatch root, so guest IRET resumes there. */
int service_irq(void)
{
    static uint64_t clock, keyboard;
    irq_budget = 256;
    handling = 0;
    uint64_t ns = clock_ns();
    /* A timer handler can enable interrupts before chaining to the BIOS.
       IRQ0 remains in service until the master PIC gets its EOI. */
    if (timer_in_service)
        return 0;
    /* The default INT 8 only counts ticks, done below, and calls INT 1Ch. */
    int vector = HOOKED(8) ? 8 : HOOKED(0x1c) ? 0x1c : 0;
    speaker_advance(vector && tick < ns ? tick : ns);
    if (!HOOKED(9)) {
        scans = 0;
    } else if (ns >= keyboard && !(pic_mask & 2)) {
        keyboard = ns + 1000000;
        if (!scans)
            bios_shift(); /* the handler tracks changes from here */
        int key = backend_scan();
        scans = key >= 0;
        if (key > 0) {
            scan = key;
            DELIVER(9);
            return 1;
        }
    }
    video_refresh();
    voice_poll();
    /* Keep 0040:006C current for programs that poll it between ticks. */
    if (ns >= clock) {
        clock = ns + 5000000;
        bios_refresh_ticks();
    }
    if (!(pic_mask & 0x80) && HOOKED(15) && sound_irq()) {
        DELIVER(15); /* master PIC IRQ7 */
        return 1;
    }
    if (vector && ns >= tick && !(pic_mask & 1)) {
        uint64_t period = (timer ? timer : 65536ULL) * 1000000000ULL / 1193182;
        /* Hold the rate, but drop ticks rather than deliver a burst. Only
           speaker samples need every tick. Their time is that of the tick. */
        enum { LATE = 200000000 };
        handling = tick;
        tick += period;
        if (tick < ns && !(speaker_active() && ns - tick < LATE)) {
            handling = ns;
            tick = ns + period;
        }
        timer_in_service = vector == 8;
        DELIVER(vector);
        return 1;
    }
#ifdef STADO_MOUSE_CALLBACKS
    if (!(pic_mask & 0x10) && mouse_irq(ns)) /* serial mouse on IRQ4 */
        return 1;
#endif
    return 0;
}

/* Sleep between polls of native code that waits for input, unless a tick is
   due sooner. Return zero at the end of the input. */
int wait_irq(void)
{
    return tick - clock_ns() < 1000000 || backend_wait();
}

/* A guest INT 9 handler sees every key first and passes it to the BIOS by
   chaining. Reading backend_key() as well would steal keys from it. */
int keyboard_hooked(void)
{
    return scans && HOOKED(9);
}

#ifdef STADO_RASTER_CLOCK
int service_timed_block(unsigned instructions)
{
    if (IF)
        return service_irq();
    raster_step(instructions);
    return 0;
}

/* Programs latch channel 0 at successive retraces to measure the frame.
   Keep the counter and raster on the same clock during that measurement. */
static uint64_t pit_time(void)
{
    return raster_ns ? raster_ns : clock_ns();
}
#endif

static uint16_t pit_count(void)
{
#ifdef STADO_RASTER_CLOCK
    /* Mode 3 counts down twice per input cycle, reloading for each half
       of the square wave. IRQ0 still fires once per complete period. */
    uint64_t now = pit_time();
    uint64_t ns = now > timer_origin ? now - timer_origin : 0;
    uint64_t ticks = ns / 1000000000 * 1193182 + ns % 1000000000 * 1193182 / 1000000000;
    unsigned divisor = timer ? timer : 65536;
    unsigned phase = ticks % divisor;
    if (square_wave) {
        unsigned high = (divisor + 1) / 2;
        if (phase >= high)
            return (divisor & ~1u) - 2 * (phase - high);
        return divisor - 2 * phase + ((divisor & 1) && phase);
    }
    return divisor - phase;
#else
    if (!timer)
        return bios_timer();
    uint64_t ns = clock_ns();
    uint64_t ticks = ns / 1000000000 * 1193182 + ns % 1000000000 * 1193182 / 1000000000;
    return timer - ticks % timer;
#endif
}

static int device_port(uint16_t port)
{
    /* Allow probing reset, data and status at alternative SB bases. */
    if (port >= 0x210 && port < 0x300) {
        switch (port & 15) {
        case 6: case 10: case 12: case 14: return 1;
        }
    }
    return port == 0x330 || port == 0x331 ||
           (port >= 0x220 && port <= 0x22f) || port == 0x201 ||
           port == 0x388 || port == 0x389;
}

static inline void bus_cycle(void)
{
#ifdef STADO_RASTER_CLOCK
    if (raster_ns)
        raster_ns += 500; /* four ISA clocks at 8 MHz */
#endif
}

uint8_t port_in(uint16_t port)
{
    bus_cycle();
    if (device_port(port))
        return device_read(port);
    if (vga_port(port))
        return vga_in(port);
    switch (port) {
    case 0xb8a: case 0xb8b: return 0xff; /* absent auxiliary FM ports */
    case 0x20: return 0; /* no request waits, no service is marked */
    case 0x21: return pic_mask;
#ifdef STADO_LE
    case 0xa0: return 0;
    case 0xa1: return slave_mask;
#endif
    case 0x60: return scan;
    case 0x40: {
        uint16_t count = latched ? pit_latch : pit_count();
        pit_read_high ^= 1;
        if (!pit_read_high)
            latched = 0;
        return pit_read_high ? count : count >> 8;
    }
    case 0x42: return speaker_counter();
    case 0x61: return speaker_read();
    default: tpc_trap("unsupported input port", (sregs[CS] - TPC_LOAD) * 16u + ip);
    }
}

void port_out(uint16_t port, uint8_t value)
{
    bus_cycle();
    if (device_port(port)) {
        device_write(port, value);
        return;
    }
    if (vga_port(port)) {
        vga_out(port, value);
        return;
    }
    switch (port) {
    case 0xb8a: case 0xb8b: return;
    case 0x20:
        if (value == 0x20 || value == 0x60)
            timer_in_service = 0;
        return;
    case 0xf0: case 0xf1: return; /* coprocessor reset */
    case 0x21: pic_mask = value; return;
#ifdef STADO_LE
    case 0xa0: return;
    case 0xa1: slave_mask = value; return;
#endif
    case 2: case 3: case 0x0a: case 0x0b: case 0x0c: case 0x83:
        device_write(port, value);
        return;
    case 0x40:
        if (pit_high) {
            timer = (timer & 255) | value << 8;
#ifdef STADO_RASTER_CLOCK
            timer_origin = pit_time();
#endif
        } else
            timer = value;
        pit_high = !pit_high;
        return;
    case 0x61: speaker_write(value); return;
    case 0x43:
        if (value == 0x36 || value == 0x34) {
#ifdef STADO_RASTER_CLOCK
            square_wave = value == 0x36;
#endif
            pit_high = pit_read_high = latched = 0;
            return;
        }
        if (value == 0) {
#ifdef STADO_RASTER_CLOCK
            /* A masked delay calibration can start with a PIT latch
               before the first VGA status read. */
            if (!IF && !raster_ns)
                raster_ns = clock_ns();
#endif
            pit_latch = pit_count();
            latched = 1;
            pit_read_high = 0;
            return;
        }
        if (value >> 6 == 2)
            speaker_control(value);
        return;
    case 0x42: speaker_count(value); return;
    default: tpc_trap("unsupported output port", (sregs[CS] - TPC_LOAD) * 16u + ip);
    }
}
