/* MPU-401 UART, output only. Keep running status across real-time bytes;
   never forward system commands or device-specific SysEx to the host. */
#include "backend.h"
#include "devices.h"
#include <stdlib.h>

static struct {
    uint8_t tried, ready, ack, uart, status, first, partial;
    unsigned channels;
} midi;

void midi_reset(void)
{
    for (unsigned i = 0; i < 16; ++i)
        if (midi.channels & (1u << i)) {
            backend_midi_send((0xb0 | i) | (64 << 8));  /* sustain off */
            backend_midi_send((0xb0 | i) | (123 << 8)); /* all notes off */
        }
    midi.channels = midi.status = midi.partial = midi.uart = midi.ack = 0;
}

static int midi_available(void)
{
    if (!midi.tried) {
        midi.tried = 1;
        midi.ready = backend_midi_open();
        if (midi.ready)
            atexit(midi_reset);
    }
    return midi.ready;
}

uint8_t midi_read(uint16_t port)
{
    if (!midi_available())
        return 0xff;
    if (port == 0x331)
        return midi.ack ? 0x3f : 0xbf;
    if (!midi.ack)
        return 0xff;
    midi.ack = 0;
    return 0xfe;
}

void midi_write(uint16_t port, uint8_t value)
{
    if (!midi_available())
        return;
    if (port == 0x331) {
        if (value == 0xff || value == 0x3f) {
            midi_reset();
            midi.uart = value == 0x3f;
            midi.ack = 1;
        }
        return;
    }
    if (!midi.uart || value >= 0xf8)
        return;
    if (value & 0x80) {
        midi.status = value < 0xf0 ? value : 0;
        midi.partial = 0;
        return;
    }
    if (!midi.status)
        return;
    unsigned message = midi.status;
    if ((midi.status & 0xe0) == 0xc0) {
        message |= value << 8; /* program change or channel pressure */
    } else if (!midi.partial) {
        midi.first = value;
        midi.partial = 1;
        return;
    } else {
        message |= (midi.first << 8) | (value << 16);
        midi.partial = 0;
    }
    midi.channels |= 1u << (midi.status & 15);
    backend_midi_send(message);
}
