#ifndef STADO_DEVICES_H
#define STADO_DEVICES_H

#include <stdint.h>

uint8_t device_read(uint16_t port);
void device_write(uint16_t port, uint8_t value);
int sound_irq(void);
void devices_reset(void);
/* Address of an IRET, as in the PC BIOS, for vectors without a handler. */
enum { DUMMY_SEG = 0xf000, DUMMY_OFF = 0xff53 };
/* Expanded memory manager entry point, below its page frame. */
enum { EMS_SEG = 0xd000, EMS_OFF = 0x20 };
#define EMS_DEVICE "EMMXXXX0"
void ems_init(void);
void ems_service(void);
/* Time at which the guest acts: that of the timer tick being handled. */
uint64_t guest_ns(void);
void speaker_advance(uint64_t ns);
int speaker_active(void); /* playing samples */
uint8_t speaker_read(void);
uint8_t speaker_counter(void);
void speaker_write(uint8_t value);    /* port 61h */
void speaker_control(uint8_t value);  /* port 43h, counter 2 */
void speaker_count(uint8_t value);    /* port 42h */
void speaker_beep(void);              /* for BEL */
/* Built-in Sound Blaster voice driver. */
#define VOICE_DRIVER "CT-VOICE.DRV"
enum { VOICE_SIZE = 64 };
extern const uint8_t voice_file[VOICE_SIZE];
int voice_call(void); /* far call to a loaded copy, for tpc_dispatch */
void voice_poll(void);
void voice_reset(void);
void mouse_init(void);
int mouse_service(void);
int mouse_overlay(uint16_t *value); /* text cell under the cursor, or -1 */
int mouse_active(void); /* the guest has called the driver */
/* The active translation supplies the resident far entries it discovered. */
struct mouse_handler { uint16_t cs, ip; };
extern const struct mouse_handler *mouse_handlers;
int mouse_irq(uint64_t ns);
int mouse_return(void);
/* Displayed pixels, for modes BIOS does not describe. Zero: BIOS mode. */
void mouse_display(unsigned width, unsigned height);
void midi_reset(void);
uint8_t midi_read(uint16_t port);
void midi_write(uint16_t port, uint8_t value);

#endif
