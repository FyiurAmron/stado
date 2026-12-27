/* The console must pass an explicit BEL through, even with no tone output. */
#include "backend.h"
#include "cpu.h"
#include <assert.h>
#include <stdlib.h>

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

void tpc_run(void)
{
    assert(!backend_audio());
    port_out(0x61, 3);
    port_out(0x43, 0xb6);
    port_out(0x42, 0x98);
    port_out(0x42, 0x0a);
    assert(port_in(0x61) == 3);
    port_out(0x61, 0);
    assert(!port_in(0x61));
    /* Redirected output bypasses tone dispatch, so test the backend too. */
    backend_tone(0x0a98);
    backend_tone(0);
    wregs[AX] = 0x0200;
    wregs[DX] = 7;
    dos_interrupt(0x21);
    exit(0);
}
