/* ISA peripherals. Guest memory and interrupt delivery stay on the CPU
   thread; the audio backend only sees copies of completed DMA buffers. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include "host.h"
#include <string.h>

static struct {
    uint8_t reg, reload[2], control, flags;
    uint64_t start[2], time;
} opl;

/* A native IN loop can run much faster than an ISA bus. Account for at
   least one microsecond per status read, including AdLib detection delays. */
static uint64_t opl_time(void)
{
    struct timespec now;
    ++opl.time;
    if (!host_clock(&now)) {
        uint64_t us = now.tv_sec * 1000000ULL + now.tv_nsec / 1000;
        if (us > opl.time)
            opl.time = us;
    }
    return opl.time;
}

static uint8_t opl_status(void)
{
    uint64_t now = opl_time();
    for (unsigned i = 0; i < 2; ++i) {
        unsigned mask = 0x40 >> i;
        unsigned period = (256 - opl.reload[i]) * (i ? 320 : 80);
        if ((opl.control & (1 << i)) && !(opl.control & mask) &&
            now - opl.start[i] >= period)
            opl.flags |= mask;
    }
    return opl.flags ? opl.flags | 0x80 : 0;
}

static void opl_data(uint8_t value)
{
    if (opl.reg == 2 || opl.reg == 3) {
        opl.reload[opl.reg - 2] = value;
    } else if (opl.reg == 4) {
        if (value & 0x80) {
            opl.flags = 0;
            return;
        }
        for (unsigned i = 0; i < 2; ++i)
            if ((value & ~opl.control) & (1 << i))
                opl.start[i] = opl_time();
        opl.flags &= ~value;
        opl.control = value;
    } else {
        backend_opl(opl.reg, value);
    }
}

/* 8237 channel 1: the address wraps inside the selected 64 KiB page. */
static struct {
    uint16_t address, count, base, reload;
    uint8_t page, high, mode, masked, terminal, status;
} dma;

static struct {
    uint8_t reset, command, need, param[2], reply[2], available;
    uint8_t enabled, playing, paused, repeat, pending, asserted, polls;
    unsigned rate, block;
} dsp = {.rate = 8000};

static void play_dma(void)
{
    static uint8_t samples[65536];
    if (dma.masked || !dsp.block)
        return;
    unsigned size = dma.count + 1u;
    if (size > dsp.block)
        size = dsp.block;
    for (unsigned i = 0; i < size; ++i) {
        unsigned addr = ((unsigned)dma.page << 16) | dma.address;
        samples[i] = GetMemAbsB(addr);
        dma.address += (dma.mode & 0x20) ? -1 : 1;
    }
    dma.count -= size;
    dma.terminal = dma.count == 0xffff;
    if (dma.count == 0xffff && (dma.mode & 0x10)) {
        dma.address = dma.base;
        dma.count = dma.reload;
    }
    backend_pcm_control(0, !dsp.enabled);
    backend_pcm(samples, size, dsp.rate);
    dsp.playing = 1;
    dsp.paused = 0;
}

static void finish_dma(void)
{
    if (dsp.playing && !dsp.paused && backend_pcm_done()) {
        if (dma.terminal)
            dma.status |= 2;
        dsp.playing = 0;
        dsp.pending = 1;
        if (dsp.repeat)
            play_dma();
    }
}

int sound_irq(void)
{
    finish_dma();
    if (!dsp.pending || dsp.asserted)
        return 0;
    dsp.asserted = 1;
    return 1;
}

static void dsp_write(uint8_t value)
{
    if (dsp.need) {
        dsp.param[--dsp.need] = value;
        if (dsp.need)
            return;
        switch (dsp.command) {
        case 0x40: dsp.rate = 1000000 / (256 - value); break;
        case 0x41: {
            unsigned rate = (dsp.param[1] << 8) | value;
            if (rate)
                dsp.rate = rate;
            break;
        }
        case 0x14: case 0x48:
            dsp.block = 1u + dsp.param[1] + (value << 8);
            if (dsp.command == 0x14) {
                dsp.repeat = 0;
                play_dma();
            }
            break;
        case 0xe0:
            dsp.reply[0] = ~value;
            dsp.available = 1;
            break;
        }
        return;
    }
    dsp.command = value;
    switch (value) {
    case 0x40: case 0xe0: dsp.need = 1; break;
    case 0x14: case 0x41: case 0x48: dsp.need = 2; break;
    case 0x1c: case 0x90: case 0x91:
        dsp.repeat = value != 0x91;
        play_dma();
        break;
    case 0xd0: case 0xd4:
        dsp.paused = value == 0xd0;
        backend_pcm_control(dsp.paused, !dsp.enabled);
        break;
    case 0xd1: case 0xd3:
        dsp.enabled = value == 0xd1;
        backend_pcm_control(dsp.paused, !dsp.enabled);
        break;
    case 0xd8:
        dsp.reply[0] = dsp.enabled ? 0xff : 0;
        dsp.available = 1;
        break;
    case 0xda: dsp.repeat = 0; break;
    case 0xe1: /* DSP 2.01 */
        dsp.reply[1] = 2;
        dsp.reply[0] = 1;
        dsp.available = 2;
        break;
    case 0xf2: dsp.pending = 1; break;
    }
}

/* A game-port strobe charges both axis capacitors. Model the discharge in
   ISA reads so calibration loops remain independent of native CPU speed. */
static unsigned charge[2];
static uint8_t switches = 0xff;

static void strobe(void)
{
    int16_t axes[2];
    uint8_t buttons;
    if (!backend_joystick(axes, &buttons)) {
        switches = 0xff;
        return;
    }
    switches = 0xfc & ~(buttons << 4);
    for (unsigned i = 0; i < 2; ++i)
        charge[i] = 24 + ((int)axes[i] + 32768) / 128;
}

void devices_reset(void)
{
    midi_reset();
    voice_reset();
    if (dsp.playing)
        backend_pcm(NULL, 0, 0);
    memset(&dsp, 0, sizeof dsp);
    dsp.rate = 8000;
    memset(&dma, 0, sizeof dma);
}

static int opl_port(uint16_t port)
{
    return port == 0x388 || port == 0x389 || port == 0x220 || port == 0x221 ||
           port == 0x228 || port == 0x229;
}

uint8_t device_read(uint16_t port)
{
    if (port == 8) {
        finish_dma();
        uint8_t status = dma.status;
        dma.status = 0;
        return status;
    }
    if (port == 0x330 || port == 0x331)
        return midi_read(port);
    if (port == 0x201) {
        uint8_t value = switches;
        for (unsigned i = 0; i < 2; ++i)
            if (charge[i]) {
                --charge[i];
                value |= 1 << i;
            }
        return value;
    }
    if (!(backend_audio() & (opl_port(port) ? AUDIO_OPL : AUDIO_PCM)))
        return 0xff;
    switch (port) {
    case 0x220: case 0x228: case 0x388: return opl_status();
    case 0x22a: return dsp.available ? dsp.reply[--dsp.available] : 0xff;
    case 0x22c:
        /* The DSP is briefly busy for each sample it fetches. Drivers
           synchronize with that pulse before pausing a transfer. */
        return dsp.playing && (++dsp.polls & 8) ? 0x80 : 0;
    case 0x22e:
        dsp.pending = dsp.asserted = 0;
        return dsp.available ? 0x80 : 0;
    default: return 0xff;
    }
}

void device_write(uint16_t port, uint8_t value)
{
    if (port == 0x330 || port == 0x331) {
        midi_write(port, value);
        return;
    }
    if (port == 0x201) {
        strobe();
        return;
    }
    if (!(backend_audio() & (opl_port(port) ? AUDIO_OPL : AUDIO_PCM)))
        return;
    switch (port) {
    case 0x220: case 0x228: case 0x388: opl.reg = value; break;
    case 0x221: case 0x229: case 0x389: opl_data(value); break;
    case 0x226:
        if (value & 1) {
            backend_pcm(NULL, 0, 0);
            memset(&dsp, 0, sizeof dsp);
            dsp.rate = 8000;
            dsp.reset = 1;
        } else if (dsp.reset) {
            dsp.reset = 0;
            dsp.reply[0] = 0xaa;
            dsp.available = 1;
        }
        break;
    case 0x22c: dsp_write(value); break;
    case 2: case 3: {
        uint16_t *word = port == 2 ? &dma.address : &dma.count;
        if (dma.high)
            *word = (*word & 255) | value << 8;
        else
            *word = (*word & 0xff00) | value;
        dma.high ^= 1;
        if (port == 2)
            dma.base = *word;
        else
            dma.reload = *word;
        break;
    }
    case 0x83: dma.page = value; break;
    case 0x0a: if ((value & 3) == 1) dma.masked = value & 4; break;
    case 0x0b: if ((value & 3) == 1) dma.mode = value; break;
    case 0x0c: dma.high = 0; break;
    }
}
