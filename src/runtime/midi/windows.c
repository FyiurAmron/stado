#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <mmsystem.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "backend.h"

static HMIDIOUT midi;

static void close_midi(void)
{
    midiOutReset(midi);
    midiOutClose(midi);
}

int backend_midi_open(void)
{
    static int tried;
    if (tried)
        return midi != NULL;
    tried = 1;
    const char *name = getenv("STADO_MIDI");
    if (!name || !*name)
        return 0;
    UINT device = MIDI_MAPPER;
    if (strcmp(name, "default")) {
        char *end;
        unsigned long id = strtoul(name, &end, 10);
        if (*end || id >= midiOutGetNumDevs())
            goto failed;
        device = (UINT)id;
    }
    if (!midiOutOpen(&midi, device, 0, 0, CALLBACK_NULL)) {
        atexit(close_midi);
        return 1;
    }
failed:
    midi = NULL;
    fprintf(stderr, "stado: cannot open WinMM MIDI destination %s\n", name);
    return 0;
}

void backend_midi_send(uint32_t message)
{
    midiOutShortMsg(midi, message);
}

void backend_midi_sysex(uint8_t *bytes, unsigned size)
{
    MIDIHDR header = {.lpData = (LPSTR)bytes, .dwBufferLength = size};
    if (midiOutPrepareHeader(midi, &header, sizeof header)) {
        fprintf(stderr, "stado: cannot prepare WinMM MIDI upload\n");
        return;
    }
    if (midiOutLongMsg(midi, &header, sizeof header))
        fprintf(stderr, "stado: WinMM MIDI upload failed\n");
    /* WinMM owns both buffers until playback completes. */
    while (midiOutUnprepareHeader(midi, &header, sizeof header) == MIDIERR_STILLPLAYING)
        Sleep(1);
}
