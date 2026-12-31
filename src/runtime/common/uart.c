/* MPU-401 UART, output only. Keep running status across real-time bytes. */
#include "backend.h"
#include "devices.h"
#include <stdlib.h>
#include <string.h>

static struct {
    uint8_t tried, ready, ack, uart, status, first, partial;
    unsigned channels;
    unsigned used;
    uint8_t packet[266]; /* Roland DT1 header, address, 256 bytes, checksum, EOX */
} midi;

static void mt32_upload(void)
{
    const uint8_t *p = midi.packet;
    unsigned n = midi.used;
    const char *enabled = getenv("STADO_MT32");
    if (!enabled || strcmp(enabled, "1") || n < 10 || p[1] != 0x41 ||
        p[2] > 0x10 || p[3] != 0x16 || p[4] != 0x12)
        return;
    unsigned sum = 0;
    for (unsigned i = 5; i < n; ++i)
        sum += p[i];
    if (!(sum & 127)) {
        midi.packet[n] = 0xf7;
        backend_midi_sysex(midi.packet, n + 1);
    }
}

void midi_reset(void)
{
    for (unsigned i = 0; i < 16; ++i)
        if (midi.channels & (1u << i)) {
            backend_midi_send((0xb0 | i) | (64 << 8));  /* sustain off */
            backend_midi_send((0xb0 | i) | (123 << 8)); /* all notes off */
        }
    midi.used = midi.channels = midi.status = midi.partial = midi.uart = midi.ack = 0;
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
    if (midi.used) {
        if (value < 0x80 && midi.used < sizeof midi.packet - 1) {
            midi.packet[midi.used++] = value;
            return;
        }
        if (value == 0xf7)
            mt32_upload();
        midi.used = 0;
    }
    if (value & 0x80) {
        if (value == 0xf0)
            midi.packet[midi.used++] = value;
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
