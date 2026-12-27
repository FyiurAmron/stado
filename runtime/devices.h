#ifndef STADO_DEVICES_H
#define STADO_DEVICES_H

#include <stdint.h>

uint8_t device_read(uint16_t port);
void device_write(uint16_t port, uint8_t value);
int sound_irq(void);

#endif
