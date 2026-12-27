/* One outstanding Sound Blaster block. WinMM owns the submitted buffer
   until WHDR_DONE or waveOutReset; keep the original for mute changes. */
#include <mmsystem.h>
#include <stdlib.h>
#include <string.h>

static HWAVEOUT wave;
static WAVEHDR header;
static uint8_t samples[65536], silence[65536];
static unsigned frequency, length, offset;
static int paused, muted;

static void stop_wave(void)
{
    if (wave && (header.dwFlags & WHDR_PREPARED)) {
        waveOutReset(wave);
        waveOutUnprepareHeader(wave, &header, sizeof header);
    }
}

static void close_wave(void)
{
    if (wave) {
        stop_wave();
        waveOutClose(wave);
        wave = NULL;
    }
}

static int open_wave(unsigned rate)
{
    if (wave && rate == frequency)
        return 1;
    close_wave();
    WAVEFORMATEX fmt = {WAVE_FORMAT_PCM, 1, rate, rate, 1, 8, 0};
    if (waveOutOpen(&wave, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL)) {
        wave = NULL;
        return 0;
    }
    frequency = rate;
    return 1;
}

int backend_audio(void)
{
    static int tried, available;
    if (!tried) {
        tried = 1;
        const char *name = getenv("STADO_PCM");
        if ((!name || (*name && strcmp(name, "off"))) && open_wave(8000)) {
            available = AUDIO_PCM;
            memset(silence, 128, sizeof silence);
            atexit(close_wave);
        }
    }
    return available;
}

static void submit(void)
{
    header = (WAVEHDR){.lpData = (LPSTR)(muted ? silence : samples + offset),
                       .dwBufferLength = length - offset};
    if (paused)
        waveOutPause(wave);
    else
        waveOutRestart(wave);
    if (waveOutPrepareHeader(wave, &header, sizeof header) ||
        waveOutWrite(wave, &header, sizeof header)) {
        stop_wave();
        length = 0;
        fputs("stado: waveOut playback failed\n", stderr);
    }
}

void backend_pcm(const uint8_t *data, unsigned size, unsigned rate)
{
    stop_wave();
    length = offset = 0;
    if (!size || size > sizeof samples)
        return;
    if (!open_wave(rate)) {
        fprintf(stderr, "stado: waveOut cannot play %u Hz\n", rate);
        return;
    }
    memcpy(samples, data, size);
    length = size;
    submit();
}

int backend_pcm_done(void)
{
    return !length || (header.dwFlags & WHDR_DONE);
}

void backend_pcm_control(int pause, int mute)
{
    paused = pause;
    if (!backend_pcm_done() && muted != mute) {
        MMTIME pos = {.wType = TIME_BYTES};
        waveOutPause(wave);
        if (!waveOutGetPosition(wave, &pos, sizeof pos) &&
            (pos.wType == TIME_BYTES || pos.wType == TIME_SAMPLES))
            offset += pos.u.cb;
        stop_wave();
        muted = mute;
        if (offset < length)
            submit();
        else
            length = 0;
    } else if (!backend_pcm_done()) {
        if (paused)
            waveOutPause(wave);
        else
            waveOutRestart(wave);
    }
    muted = mute;
}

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
