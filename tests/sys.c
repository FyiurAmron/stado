/* Exercise console audio without a physical MIDI destination. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#endif

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

static unsigned sent;
static uint32_t events[8];
int __real_backend_midi_open(void);
int __wrap_backend_midi_open(void) { return 1; }
void __wrap_backend_midi_send(uint32_t message)
{
    assert(sent < 8);
    events[sent++] = message;
}

static void uart(void)
{
    assert(!__real_backend_midi_open()); /* no configured destination */
    port_out(0x331, 0xff);
    assert(!(port_in(0x331) & 0xc0) && port_in(0x330) == 0xfe);
    assert((port_in(0x331) & 0xc0) == 0x80);
    port_out(0x330, 0xc0);
    port_out(0x330, 5);
    assert(!sent);
    port_out(0x331, 0x3f);
    assert(port_in(0x330) == 0xfe);
    const uint8_t data[] = {0xc2, 1, 2, 0xb2, 7, 0xf8, 63, 10, 64,
                            0xf0, 1, 2, 0xf7, 7, 12};
    for (unsigned i = 0; i < sizeof data; ++i)
        port_out(0x330, data[i]);
    assert(sent == 4 && events[0] == 0x01c2 && events[1] == 0x02c2);
    assert(events[2] == 0x3f07b2 && events[3] == 0x400ab2);
    devices_reset();
    assert(sent == 6 && events[4] == 0x40b2 && events[5] == 0x7bb2);
}

void tpc_run(void)
{
    uart();
    assert(port_in(0x388) == 0xff && port_in(0x228) == 0xff);
    port_out(0x226, 1);
    port_out(0x226, 0);
    if (getenv("STADO_PCM") && !strcmp(getenv("STADO_PCM"), "off")) {
        assert(port_in(0x22a) == 0xff && port_in(0x22c) == 0xff);
        puts("MPU-401 UART with PCM disabled passed");
        exit(0);
    }
    assert(port_in(0x22a) == 0xaa);
    for (unsigned i = 0; i < 16384; ++i)
        mem[0x30000 + ((0xff80 + i) & 0xffff)] = (uint8_t)i;
    port_out(0x0c, 0);
    port_out(0x0b, 0x49);
    port_out(2, 0x80);
    port_out(2, 0xff);
    port_out(0x83, 3);
    port_out(3, 0xff);
    port_out(3, 0x3f);
    port_out(0x0a, 1);
    port_out(0x22c, 0xd1);
    port_out(0x22c, 0x40);
    port_out(0x22c, 156); /* 10000 Hz */
    port_out(0x22c, 0x14);
    port_out(0x22c, 0xff);
    port_out(0x22c, 0x3f);
    time_t deadline = time(NULL) + 5;
    while (!backend_pcm_done() && time(NULL) < deadline) {
#ifdef _WIN32
        Sleep(1);
#else
        nanosleep(&(struct timespec){.tv_nsec = 1000000}, NULL);
#endif
    }
    assert(backend_pcm_done() && sound_irq() && !sound_irq());
    port_in(0x22e);
    backend_pcm_control(1, 0);
    backend_pcm(mem + 0x30000, 256, 10000);
    assert(!backend_pcm_done());
    backend_pcm(NULL, 0, 0);
    assert(backend_pcm_done());
    puts("Native PCM, IRQ7 and MPU-401 UART passed");
    exit(0);
}
