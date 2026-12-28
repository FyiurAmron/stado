/* Built-in CT-VOICE.DRV. Programs read this Sound Blaster driver from disk
   and call its first byte, with the function in BX. The file served here has
   only the header that they check; dispatch brings the calls to native code. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include <string.h>

const uint8_t voice_file[VOICE_SIZE] = {
    0xe9, 0, 0, 'C', 'T', '-', 'V', 'O', 'I', 'C', 'E', '.', 'D', 'R', 'V', 0,
    [0x30] = 0x20, 2, 7, /* default port and IRQ */
};

enum { BUSY = 0xffff, CHUNK = 65536 };

static struct {
    uint32_t at, end;      /* next block; end of the current sound data */
    uint32_t data, repeat;
    unsigned silence, count, rate, extended;
    uint8_t codec, next_codec, step, level, reference;
    int playing, paused, muted;
    uint32_t status;       /* address of the guest's status word, or zero */
} voice;

static void report(uint16_t value)
{
    if (voice.status)
        SetMemAbsW(voice.status, value);
}

static void finish(void)
{
    voice.playing = voice.paused = 0;
    report(0);
}

/* Creative ADPCM: a sign, and a magnitude that also moves the step size. */
static uint8_t adpcm(unsigned code, unsigned bits, unsigned steps)
{
    unsigned top = (1u << (bits - 1)) - 1, size = code & top;
    unsigned grow = bits == 4 ? 5 : top, step = voice.step;
    int delta = !step ? size : step == 4 && bits == 3 ? (2 * size + 1) * 5
                                                      : (2 * size + 1) << (step - 1);
    int level = voice.level + (code > top ? -delta : delta);
    voice.level = level < 0 ? 0 : level > 255 ? 255 : level;
    if (size >= grow && step < steps)
        ++voice.step;
    else if (!size && step)
        --voice.step;
    return voice.level;
}

static unsigned decode(uint8_t *out, uint8_t byte)
{
    if (voice.codec && voice.reference) {
        voice.reference = 0;
        voice.level = byte;
        voice.step = 0;
        return 0;
    }
    switch (voice.codec) {
    case 1:
        out[0] = adpcm(byte >> 4, 4, 3);
        out[1] = adpcm(byte & 15, 4, 3);
        return 2;
    case 2:
        out[0] = adpcm(byte >> 5, 3, 4);
        out[1] = adpcm(byte >> 2 & 7, 3, 4);
        out[2] = adpcm(byte << 1 & 6, 3, 4);
        return 3;
    case 3:
        for (unsigned i = 0; i < 4; ++i)
            out[i] = adpcm(byte >> (6 - 2 * i) & 3, 2, 5);
        return 4;
    default:
        out[0] = byte;
        return 1;
    }
}

/* Enter the next block. Return zero at the end of the sound. */
static int block(void)
{
    uint8_t type = GetMemAbsB(voice.at);
    if (!type)
        return 0;
    uint32_t data = voice.at + 4;
    uint32_t size = GetMemAbsW(voice.at + 1) | GetMemAbsB(voice.at + 3) << 16;
    voice.at = data + size;
    switch (type) {
    case 1: /* sound */
        if (size < 2)
            break;
        voice.rate = voice.extended ? voice.extended : 1000000u / (256 - GetMemAbsB(data));
        voice.codec = voice.extended ? voice.next_codec : GetMemAbsB(data + 1);
        voice.extended = 0;
        voice.reference = 1;
        voice.data = data + 2;
        voice.end = voice.at;
        return voice.codec <= 3;
    case 2: /* more of it */
        voice.data = data;
        voice.end = voice.at;
        break;
    case 3:
        voice.silence = GetMemAbsW(data) + 1u;
        voice.rate = 1000000 / (256 - GetMemAbsB(data + 2));
        break;
    case 4: report(GetMemAbsW(data)); break;
    case 6:
        voice.repeat = voice.at;
        voice.count = GetMemAbsW(data);
        break;
    case 7:
        if (voice.repeat && voice.count) {
            if (voice.count != 0xffff)
                --voice.count;
            voice.at = voice.repeat;
        }
        break;
    case 8: /* replaces the next header; interleaved stereo plays as mono */
        voice.extended = 256000000 / (65536 - GetMemAbsW(data));
        voice.next_codec = GetMemAbsB(data + 2);
        break;
    }
    return 1;
}

static void play(void)
{
    static uint8_t samples[CHUNK];
    unsigned used = 0, blocks = 0, rate = voice.rate;
    while (used < CHUNK - 4) {
        if (voice.data < voice.end) {
            used += decode(samples + used, GetMemAbsB(voice.data++));
        } else if (voice.silence) {
            samples[used++] = 128;
            --voice.silence;
        } else {
            /* A marker takes effect, and a rate changes, between chunks. */
            uint8_t type = GetMemAbsB(voice.at);
            if (used && type != 2 && type != 5 && type != 6 && type != 7)
                break;
            if (++blocks > 1000 || !block())
                break;
            rate = voice.rate;
        }
    }
    if (!used || !rate) {
        finish();
        return;
    }
    backend_pcm_control(0, voice.muted);
    backend_pcm(samples, used, rate);
}

void voice_poll(void)
{
    if (voice.playing && !voice.paused && backend_pcm_done())
        play();
}

void voice_reset(void)
{
    if (voice.playing)
        backend_pcm(NULL, 0, 0);
    memset(&voice, 0, sizeof voice);
}

static void service(void)
{
    uint32_t pointer = cpu_address(sregs[ES], wregs[DI]);
    int active = voice.playing;
    switch (wregs[BX]) {
    case 0: wregs[AX] = 0x20a; return;
    case 3: wregs[AX] = 0; return; /* card present, port and IRQ correct */
    case 4:
        voice.muted = !(uint8_t)wregs[AX];
        backend_pcm_control(voice.paused, voice.muted);
        return;
    case 5: voice.status = pointer; return;
    case 6:
        if (active)
            backend_pcm(NULL, 0, 0);
        voice.at = pointer;
        voice.data = voice.end = voice.repeat = 0;
        voice.silence = voice.rate = voice.extended = 0;
        voice.playing = 1;
        voice.paused = 0;
        report(BUSY);
        play();
        wregs[AX] = 0;
        return;
    case 8: case 9:
        if (active) {
            backend_pcm(NULL, 0, 0);
            finish();
        }
        return;
    case 10: case 11:
        wregs[AX] = !active || voice.paused == (wregs[BX] == 10);
        if (!wregs[AX]) {
            voice.paused = wregs[BX] == 10;
            backend_pcm_control(voice.paused, voice.muted);
        }
        return;
    case 12: /* leave the loop, at once if AX is nonzero */
        wregs[AX] = !active || !voice.repeat;
        voice.count = 0;
        return;
    }
}

/* Return zero unless CS:IP is the entry point of a loaded copy. */
int voice_call(void)
{
    if (ip || memcmp(mem + cpu_address(sregs[CS], 0), voice_file, 16))
        return 0;
    service();
    ip = PopWord();
    sregs[CS] = PopWord();
    return 1;
}
