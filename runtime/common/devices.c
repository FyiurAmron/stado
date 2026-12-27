/* ISA peripherals. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include "host.h"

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

uint8_t device_read(uint16_t port)
{
    if (!backend_audio())
        return 0xff;
    switch (port) {
    case 0x388: return opl_status();
    default: return 0xff;
    }
}

void device_write(uint16_t port, uint8_t value)
{
    if (!backend_audio())
        return;
    switch (port) {
    case 0x388: opl.reg = value; break;
    case 0x389: opl_data(value); break;
    }
}
