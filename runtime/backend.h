#ifndef STADO_BACKEND_H
#define STADO_BACKEND_H

#include <stdint.h>

enum { COLS = 80, ROWS = 25, PAGE = 0xb8000 };

/* A backend returns zero for redirected text (CP852 transcript). */
int backend_init(void);
void backend_cursor(unsigned cell);
void backend_cell(unsigned cell, uint16_t value);
void backend_tone(uint16_t divisor);
int backend_key(int peek);
/* One 8-bit indexed frame, tightly packed and copied before returning.
   The palette is XRGB8888. NULL pixels leave graphics mode. */
void backend_frame(const uint8_t *pixels, unsigned width, unsigned height,
                   const uint32_t *palette);
int backend_scan(void);

/* Optional devices. PCM bytes are unsigned mono and must be copied before
   returning. A zero length stops playback. Only the guest thread calls in. */
enum { AUDIO_PCM = 1, AUDIO_OPL = 2 };
int backend_audio(void); /* available device bits */
int backend_midi_open(void);
void backend_midi_send(uint32_t message); /* status byte first, low to high */
void backend_opl(uint8_t reg, uint8_t value);
void backend_pcm(const uint8_t *data, unsigned length, unsigned rate);
int backend_pcm_done(void);
void backend_pcm_control(int paused, int muted);
int backend_joystick(int16_t axes[2], uint8_t *buttons);

#endif
