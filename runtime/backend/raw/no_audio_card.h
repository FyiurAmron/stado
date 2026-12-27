/* The console backends have no sound card or game port. */
int backend_audio(void) { return 0; }
void backend_opl(uint8_t reg, uint8_t value) { (void)reg; (void)value; }
void backend_pcm(const uint8_t *data, unsigned length, unsigned rate)
{
    (void)data;
    (void)length;
    (void)rate;
}
int backend_pcm_done(void) { return 1; }
void backend_pcm_control(int paused, int muted) { (void)paused; (void)muted; }
int backend_joystick(int16_t axes[2], uint8_t *buttons)
{
    (void)axes;
    (void)buttons;
    return 0;
}
