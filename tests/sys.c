/* Exercise native PCM independently of MIDI. */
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

void tpc_run(void)
{
    assert(port_in(0x388) == 0xff && port_in(0x228) == 0xff);
    port_out(0x226, 1);
    port_out(0x226, 0);
    if (getenv("STADO_PCM") && !strcmp(getenv("STADO_PCM"), "off")) {
        assert(port_in(0x22a) == 0xff && port_in(0x22c) == 0xff);
        puts("Disabled PCM passed");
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
    puts("Native PCM and IRQ7 passed");
    exit(0);
}
