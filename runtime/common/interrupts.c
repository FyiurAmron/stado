/* PIT, PIC and the hardware interrupt schedule, and port routing. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include "host.h"
#include "vga.h"

static uint8_t speaker, pic_mask, scan;
static uint16_t divisor, pit_latch, timer;
static int pit_high, pit_read_high, latched, speaker_high;
static uint64_t tick; /* due time of the next one */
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

/* Translations that install hardware handlers poll at block boundaries.
   The interrupted CS:IP is a dispatch root, so guest IRET resumes there. */
int service_irq(void)
{
    static uint64_t clock, keyboard;
    irq_budget = 256;
    uint64_t ns = clock_ns();
    if (!GetMemAbsW(38)) {
        scans = 0;
    } else if (ns >= keyboard && !(pic_mask & 2)) {
        keyboard = ns + 1000000;
        if (!scans)
            bios_shift(); /* the handler tracks changes from here */
        int key = backend_scan();
        scans = key >= 0;
        if (key > 0) {
            scan = key;
            dos_interrupt(9);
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
    if (!(pic_mask & 0x80) && GetMemAbsW(4 * 15 + 2) && sound_irq()) {
        dos_interrupt(15); /* master PIC IRQ7 */
        return 1;
    }
    /* The default INT 8 only counts ticks, done above, and calls INT 1Ch. */
    int vector = GetMemAbsW(4 * 8 + 2) ? 8 : GetMemAbsW(4 * 0x1c + 2) ? 0x1c : 0;
    if (vector && ns >= tick && !(pic_mask & 1)) {
        uint64_t period = (timer ? timer : 65536ULL) * 1000000000ULL / 1193182;
        /* Hold the rate, but drop ticks rather than deliver a burst. */
        tick += period;
        if (tick < ns)
            tick = ns + period;
        dos_interrupt(vector);
        return 1;
    }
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
    return scans && GetMemAbsW(38);
}

static uint16_t pit_count(void)
{
    if (!timer)
        return bios_timer();
    uint64_t ns = clock_ns();
    uint64_t ticks = ns / 1000000000 * 1193182 + ns % 1000000000 * 1193182 / 1000000000;
    return timer - ticks % timer;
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

uint8_t port_in(uint16_t port)
{
    if (device_port(port))
        return device_read(port);
    if (vga_port(port))
        return vga_in(port);
    switch (port) {
    case 0x20: return 0; /* no request waits, no service is marked */
    case 0x21: return pic_mask;
    case 0x60: return scan;
    case 0x40: {
        uint16_t count = latched ? pit_latch : pit_count();
        pit_read_high ^= 1;
        if (!pit_read_high)
            latched = 0;
        return pit_read_high ? count : count >> 8;
    }
    case 0x61: return speaker;
    default: tpc_trap("unsupported input port", (sregs[CS] - TPC_LOAD) * 16u + ip);
    }
}

void port_out(uint16_t port, uint8_t value)
{
    if (device_port(port)) {
        device_write(port, value);
        return;
    }
    if (vga_port(port)) {
        vga_out(port, value);
        return;
    }
    switch (port) {
    case 0x20: case 0xf0: case 0xf1: return; /* EOI, coprocessor reset */
    case 0x21: pic_mask = value; return;
    case 2: case 3: case 0x0a: case 0x0b: case 0x0c: case 0x83:
        device_write(port, value);
        return;
    case 0x40:
        if (pit_high)
            timer = (timer & 255) | value << 8;
        else
            timer = value;
        pit_high = !pit_high;
        return;
    case 0x61:
        if (video_terminal && (speaker & 3) == 3 && (value & 3) != 3)
            backend_tone(0);
        speaker = value;
        return;
    case 0x43:
        if (value == 0x36 || value == 0x34) {
            pit_high = pit_read_high = latched = 0;
            return;
        }
        if (value == 0) {
            pit_latch = pit_count();
            latched = 1;
            pit_read_high = 0;
            return;
        }
        speaker_high = 0;
        return;
    case 0x42:
        if (!speaker_high) {
            divisor = value;
        } else {
            divisor |= value << 8;
            if (video_terminal && (speaker & 3) == 3)
                backend_tone(divisor);
        }
        speaker_high = !speaker_high;
        return;
    default: tpc_trap("unsupported output port", (sregs[CS] - TPC_LOAD) * 16u + ip);
    }
}
