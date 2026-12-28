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

/* Speaker samples have a stream of their own, a ring of small buffers. */
void backend_speaker(const int16_t *data, unsigned count)
{
    enum { BUFFERS = 128, FRAMES = 256 };
    static int tried;
    static HWAVEOUT speaker;
    static WAVEHDR ring[BUFFERS];
    static int16_t blocks[BUFFERS][FRAMES];
    static unsigned next;
    if (!tried) {
        tried = 1;
        const char *name = getenv("STADO_PCM");
        WAVEFORMATEX fmt = {WAVE_FORMAT_PCM, 1, SPEAKER_RATE, SPEAKER_RATE * 2, 2, 16, 0};
        if ((name && (!*name || !strcmp(name, "off"))) ||
            waveOutOpen(&speaker, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL))
            speaker = NULL;
    }
    if (!speaker || !count || count > FRAMES)
        return;
    WAVEHDR *block = ring + next;
    if (block->dwFlags & WHDR_PREPARED) {
        if (!(block->dwFlags & WHDR_DONE))
            return; /* far ahead: drop */
        waveOutUnprepareHeader(speaker, block, sizeof *block);
    }
    memcpy(blocks[next], data, count * 2);
    *block = (WAVEHDR){.lpData = (LPSTR)blocks[next], .dwBufferLength = count * 2};
    if (!waveOutPrepareHeader(speaker, block, sizeof *block))
        waveOutWrite(speaker, block, sizeof *block);
    next = (next + 1) % BUFFERS;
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
