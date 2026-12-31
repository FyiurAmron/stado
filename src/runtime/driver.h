#ifndef STADO_DRIVER_H
#define STADO_DRIVER_H

#include "cpu.h"

/* Generated from an explicit --driver file. The registry outlives every
   load, but an address is executable only while its allocation is live. */
struct dos_driver {
    unsigned base, size, header, count;
    const uint8_t *file;
    const uint16_t *fixups;
    unsigned address;
};

int driver_load(void);
void driver_release(unsigned start, unsigned end);
int driver_allocated(unsigned start, unsigned size);
void driver_check(const unsigned *targets, unsigned count, unsigned site);

#endif
