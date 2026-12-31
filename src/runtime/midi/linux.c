#include "backend.h"
#include <alsa/asoundlib.h>
#include <stdio.h>
#include <stdlib.h>

static snd_seq_t *seq;
static snd_midi_event_t *encoder;
static int source;

static void close_midi(void)
{
    if (encoder)
        snd_midi_event_free(encoder);
    if (seq)
        snd_seq_close(seq);
    seq = NULL;
}

int backend_midi_open(void)
{
    static int tried;
    if (tried)
        return seq != NULL;
    tried = 1;
    const char *name = getenv("STADO_MIDI");
    if (!name || !*name)
        return 0;
    snd_seq_addr_t dest;
    snd_seq_t *device;
    if (snd_seq_open(&device, "default", SND_SEQ_OPEN_OUTPUT, SND_SEQ_NONBLOCK) >= 0) {
        seq = device;
        snd_seq_set_client_name(seq, "stado");
        source = snd_seq_create_simple_port(seq, "MPU-401",
            SND_SEQ_PORT_CAP_READ | SND_SEQ_PORT_CAP_SUBS_READ,
            SND_SEQ_PORT_TYPE_MIDI_GENERIC | SND_SEQ_PORT_TYPE_APPLICATION);
        if (source >= 0 && !snd_seq_parse_address(seq, &dest, name) &&
            !snd_seq_connect_to(seq, source, dest.client, dest.port) &&
            !snd_midi_event_new(16, &encoder)) {
            atexit(close_midi);
            return 1;
        }
        close_midi();
    }
    fprintf(stderr, "stado: cannot open ALSA MIDI destination %s\n", name);
    return 0;
}

void backend_midi_sysex(uint8_t *bytes, unsigned size)
{
    snd_seq_event_t event;
    snd_seq_ev_clear(&event);
    snd_seq_ev_set_sysex(&event, size, bytes);
    snd_seq_ev_set_source(&event, source);
    snd_seq_ev_set_subs(&event);
    snd_seq_ev_set_direct(&event);
    if (snd_seq_event_output_direct(seq, &event) < 0)
        fprintf(stderr, "stado: ALSA MIDI upload failed\n");
}

void backend_midi_send(uint32_t message)
{
    unsigned char bytes[] = {message, message >> 8, message >> 16};
    snd_seq_event_t event;
    snd_seq_ev_clear(&event);
    long count = (message & 0xe0) == 0xc0 ? 2 : 3;
    if (snd_midi_event_encode(encoder, bytes, count, &event) == count) {
        snd_seq_ev_set_source(&event, source);
        snd_seq_ev_set_subs(&event);
        snd_seq_ev_set_direct(&event);
        snd_seq_event_output_direct(seq, &event);
    }
}
