/* The console backends have no sound card. */
int backend_audio(void) { return 0; }
void backend_opl(uint8_t reg, uint8_t value) { (void)reg; (void)value; }
