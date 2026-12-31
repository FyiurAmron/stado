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

static uint8_t record[64];
static unsigned played;
void __real_backend_pcm(const uint8_t *, unsigned, unsigned);
void __wrap_backend_pcm(const uint8_t *data, unsigned length, unsigned rate)
{
    if (length && played + length <= sizeof record) {
        memcpy(record + played, data, length);
        played += length;
        assert(rate == 10000);
    }
    __real_backend_pcm(data, length, rate);
}

static unsigned dos(unsigned ax, unsigned bx, unsigned cx, unsigned dx)
{
    wregs[AX] = ax;
    wregs[BX] = bx;
    wregs[CX] = cx;
    wregs[DX] = dx;
    dos_interrupt(0x21);
    assert(!CF);
    return wregs[AX];
}

static unsigned driver(unsigned function, unsigned ax, unsigned di)
{
    wregs[BX] = function;
    wregs[AX] = ax;
    wregs[DI] = di;
    PushWord(sregs[CS]);
    PushWord(ip);
    uint16_t cs = sregs[CS], at = ip;
    sregs[CS] = 0x5000;
    ip = 0;
    assert(dos_vector() && sregs[CS] == cs && ip == at);
    return wregs[AX];
}

/* Load the driver as programs do, then play a sound with every codec. */
static void voice(void)
{
    static const uint8_t sound[] = {
        1, 4, 0, 0, 156, 0, 10, 20,       /* 8-bit samples */
        2, 1, 0, 0, 30,                   /* continued */
        4, 2, 0, 0, 0x34, 0x12,           /* marker */
        1, 4, 0, 0, 156, 1, 100, 0x7f,    /* 4-bit: reference, +7, -15 */
        1, 4, 0, 0, 156, 2, 100, 0x76,    /* 2.6-bit */
        1, 4, 0, 0, 156, 3, 100, 0x5b,    /* 2-bit */
        3, 3, 0, 0, 1, 0, 156,            /* silence */
        0,
    };
    static const uint8_t expected[] = {
        10, 20, 30, 107, 92, 103, 100, 99, 101, 104, 102, 99, 128, 128,
    };
    sregs[DS] = sregs[ES] = sregs[SS] = 0x5000;
    wregs[SP] = 0xf000;
    strcpy((char *)mem + 0x50100, "C:\\SB\\DRV\\ct-voice.drv");
    unsigned handle = dos(0x3d00, 0, 0, 0x100);
    assert(dos(0x4202, handle, 0, 0) == 64 && !dos(0x4200, handle, 0, 0));
    assert(dos(0x3f00, handle, 0x1000, 0) == 64 && !dos(0x3f00, handle, 16, 0x200));
    dos(0x3e00, handle, 0, 0);
    assert(mem[0x50003] == 'C' && mem[0x50004] == 'T' && mem[0x50032] == 7);
    memcpy(mem + 0x50200, sound, sizeof sound);
    driver(1, 0x220, 0);
    driver(2, 7, 0);
    assert(!driver(3, 0, 0));
    driver(5, 0, 0x80);
    driver(4, 1, 0);
    played = 0;
    driver(6, 0, 0x200);
    assert(GetMemW(ES, 0x80) == 0xffff && played == 3);
    int marker = 0;
    time_t deadline = time(NULL) + 5;
    while (GetMemW(ES, 0x80) && time(NULL) < deadline) {
        voice_poll();
        marker |= GetMemW(ES, 0x80) == 0x1234;
    }
    assert(marker && !GetMemW(ES, 0x80));
    assert(played == sizeof expected && !memcmp(record, expected, played));
    /* Stop reports the end at once. */
    driver(6, 0, 0x200);
    driver(8, 0, 0);
    assert(!GetMemW(ES, 0x80) && backend_pcm_done());
}

void tpc_run(void)
{
    if (getenv("STADO_PCM") && !strcmp(getenv("STADO_PCM"), "speaker")) {
        int16_t step[128];
        for (int i = 0; i < 4096; i += 128) {
            for (int j = 0; j < 128; ++j)
                step[j] = (i + j) * 4;
            backend_speaker(step, 128);
        }
        puts("Speaker samples passed");
        exit(0);
    }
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
    assert(port_in(8) == 2 && port_in(8) == 0);
    port_in(0x22e);
    backend_pcm_control(1, 0);
    backend_pcm(mem + 0x30000, 256, 10000);
    assert(!backend_pcm_done());
    backend_pcm(NULL, 0, 0);
    assert(backend_pcm_done());
    voice();
    puts("Native PCM, IRQ7 and voice driver passed");
    exit(0);
}
