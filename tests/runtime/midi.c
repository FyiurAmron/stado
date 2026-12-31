/* Check the default destination policy, then capture UART messages locally. */
#include "cpu.h"
#include "devices.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

static unsigned sent;
static unsigned uploads;
void __wrap_backend_midi_sysex(uint8_t *bytes, unsigned size)
{
    assert(size == 11 && bytes[0] == 0xf0 && bytes[10] == 0xf7);
    ++uploads;
}
static uint32_t events[8];
int __real_backend_midi_open(void);
int __wrap_backend_midi_open(void) { return 1; }
void __wrap_backend_midi_send(uint32_t message)
{
    assert(sent < 8);
    events[sent++] = message;
}

void tpc_run(void)
{
    assert(!__real_backend_midi_open());
    port_out(0x331, 0xff);
    assert(!(port_in(0x331) & 0xc0) && port_in(0x330) == 0xfe);
    assert((port_in(0x331) & 0xc0) == 0x80);
    port_out(0x330, 0xc0);
    port_out(0x330, 5);
    assert(!sent);
    port_out(0x331, 0x3f);
    assert(port_in(0x330) == 0xfe);
    const uint8_t data[] = {0xc2, 1, 2, 0xb2, 7, 0xf8, 63, 10, 64,
                            0xf0, 1, 2, 0xf7, 7, 12};
    for (unsigned i = 0; i < sizeof data; ++i)
        port_out(0x330, data[i]);
    assert(sent == 4 && events[0] == 0x01c2 && events[1] == 0x02c2);
    assert(events[2] == 0x3f07b2 && events[3] == 0x400ab2);
    uint8_t packet[] = {0xf0, 0x41, 0x10, 0x16, 0x12, 8, 0, 0, 1, 119, 0xf7};
    for (int pass = 0; pass < 3; ++pass) {
        putenv(pass ? "STADO_MT32=1" : "STADO_MT32=0");
        if (pass == 2)
            packet[9]++;
        for (unsigned i = 0; i < sizeof packet; ++i)
            port_out(0x330, packet[i]);
        assert(uploads == (pass != 0));
    }
    devices_reset();
    assert(sent == 6 && events[4] == 0x40b2 && events[5] == 0x7bb2);
    puts("MPU-401 UART passed");
    exit(0);
}
