/* The terminal is the only screen. */
int backend_window(void) { return 0; }
void backend_update(void) {}

/* No FM synthesis or game port on either console backend. */
void backend_opl(uint8_t reg, uint8_t value) { (void)reg; (void)value; }
int backend_joystick(int16_t axes[2], uint8_t *buttons)
{
    (void)axes;
    (void)buttons;
    return 0;
}

#if defined(STADO_SYS) && defined(_WIN32)
#include "../sys/winmm.h"
#include "../sys/mouse_windows.h"
#elif defined(STADO_SYS)
#include "../sys/alsa.h"
#include "../sys/mouse_linux.h"
#else
void backend_tone(uint16_t divisor) { (void)divisor; }
void backend_speaker(const int16_t *samples, unsigned count)
{
    (void)samples;
    (void)count;
}
int backend_audio(void) { return 0; }
int backend_mouse(struct backend_mouse *state) { (void)state; return 0; }
int backend_midi_open(void) { return 0; }
void backend_midi_send(uint32_t message) { (void)message; }
void backend_midi_sysex(uint8_t *bytes, unsigned size) { (void)bytes; (void)size; }
void backend_pcm(const uint8_t *data, unsigned length, unsigned rate)
{
    (void)data;
    (void)length;
    (void)rate;
}
int backend_pcm_done(void) { return 1; }
void backend_pcm_control(int paused, int muted) { (void)paused; (void)muted; }
#endif
