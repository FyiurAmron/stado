#ifndef STADO_BACKEND_H
#define STADO_BACKEND_H

#include <stdint.h>

enum { COLS = 80, ROWS = 25, PAGE = 0xb8000 };

/* A backend returns zero for redirected text (CP852 transcript), and more
   than one if it can also show frames. */
int backend_init(void);
void backend_cursor(unsigned cell);
void backend_cell(unsigned cell, uint16_t value);
/* Nonzero once the text page has a window of its own. Console text and keys
   belong there then, unless they are redirected. */
int backend_window(void);
/* Show text that is held back to limit the frame rate. */
void backend_update(void);
void backend_tone(uint16_t divisor);
/* Queue samples of the speaker cone, driven without a tone. A full step of
   the cone is 16384. */
enum { SPEAKER_RATE = 48000 };
void backend_speaker(const int16_t *samples, unsigned count);
int backend_key(int peek);
/* One 8-bit indexed frame, tightly packed and copied before returning.
   The palette is XRGB8888. NULL pixels leave graphics mode. */
void backend_frame(const uint8_t *pixels, unsigned width, unsigned height,
                   const uint32_t *palette);
/* Return the next set 1 scan code, or zero if there is none. Return -1 if the
   backend only has translated or redirected input, which backend_key() reads. */
int backend_scan(void);
/* Sleep for a millisecond or until input arrives. Return zero at its end. */
int backend_wait(void);

/* Shift state bits at 0040:0017. */
enum { BIOS_RSHIFT = 1, BIOS_SHIFT = 2, BIOS_CTRL = 4, BIOS_ALT = 8,
       BIOS_SCROLL = 16, BIOS_NUM = 32, BIOS_CAPS = 64 };
/* Current shift state, or -1 if unknown. */
int backend_shift(void);
/* Common code: INT 16h key for a set 1 press, or zero. */
unsigned bios_translate(unsigned scan, unsigned flags);
/* Common code: CP437 characters B0h-DFh, blocks and lines. Return one row of
   pixels with the leftmost in bit 7, or whether a line leads to the right. */
uint8_t line_pixels(unsigned c, int y, int height);
int line_joins(unsigned c);

/* Optional devices. PCM bytes are unsigned mono and must be copied before
   returning. A zero length stops playback. Only the guest thread calls in. */
enum { AUDIO_PCM = 1, AUDIO_OPL = 2 };
int backend_audio(void); /* available device bits */
int backend_midi_open(void);
void backend_midi_send(uint32_t message); /* status byte first, low to high */
void backend_midi_sysex(uint8_t *bytes, unsigned size);
void backend_opl(uint8_t reg, uint8_t value);
void backend_pcm(const uint8_t *data, unsigned length, unsigned rate);
int backend_pcm_done(void);
void backend_pcm_control(int paused, int muted);
int backend_joystick(int16_t axes[2], uint8_t *buttons);

/* Returns availability. NULL only asks, without side effects; the first
   other call enables reporting. Each call consumes at most one button
   change, so that a click between two polls is not lost. */
struct backend_mouse {
    int pointer;       /* set by the caller: leave the host pointer visible */
    uint16_t x, y;     /* 0..65535 across the guest display */
    int32_t dx, dy;    /* motion since the last call, same scale, unclamped */
    uint8_t buttons;   /* bit 0 left, 1 right, 2 middle */
};
int backend_mouse(struct backend_mouse *state);

#endif
