/* Linux fixture: intercept the ALSA sequencer boundary. Keep the real
   message encoder and never connect the test to a user's MIDI device. */
#include <alsa/asoundlib.h>
#include <stdio.h>

int snd_seq_open(snd_seq_t **seq, const char *name, int streams, int mode)
{
    static int device;
    *seq = (snd_seq_t *)&device;
    return 0;
}
int snd_seq_set_client_name(snd_seq_t *seq, const char *name) { return 0; }
int snd_seq_create_simple_port(snd_seq_t *seq, const char *name, unsigned caps, unsigned type)
{
    return 0;
}
int snd_seq_parse_address(snd_seq_t *seq, snd_seq_addr_t *addr, const char *name)
{
    addr->client = addr->port = 0;
    return 0;
}
int snd_seq_connect_to(snd_seq_t *seq, int port, int client, int dest) { return 0; }
int snd_seq_close(snd_seq_t *seq) { return 0; }

int snd_seq_event_output_direct(snd_seq_t *seq, snd_seq_event_t *event)
{
    static int notes, uploads;
    if (event->type == SND_SEQ_EVENT_NOTEON && event->data.note.velocity && !notes++)
        puts("MIDI: note on");
    if (event->type == SND_SEQ_EVENT_SYSEX && event->data.ext.len > 10) {
        const unsigned char *p = event->data.ext.ptr;
        if (p[5] == 8 && !uploads++)
            puts("MIDI: timbre upload");
    }
    return 0;
}
