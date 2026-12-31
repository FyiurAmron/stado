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
    assert(port_in(0xa1) == 0xff);
    port_out(0xa1, 0xfb);
    assert(port_in(0xa1) == 0xfb);
    port_out(0xa1, 0xff);
    /* OUTSB uses DX, the source segment and DF. Only REP consumes CX. */
    sregs[DS] = 0x3000;
    wregs[DX] = 0x21;
    wregs[SI] = 0;
    wregs[CX] = 2;
    DF = 1;
    SetMemB(DS, 0, 0x12);
    SetMemB(DS, 0xffff, 0x34);
    str_outsb(DS, 1);
    assert(port_in(0x21) == 0x34 && wregs[SI] == 0xfffe && !wregs[CX]);
    DF = 0;
    str_outsb(DS, 1);
    assert(wregs[SI] == 0xfffe);
    SetMemB(DS, 0xfffe, 0);
    str_outsb(DS, 0);
    assert(!port_in(0x21) && wregs[SI] == 0xffff && !wregs[CX]);
    port_out(0x61, 3);
    port_out(0x43, 0xb6);
    port_out(0x42, 0x98);
    port_out(0x42, 0x0a);
    assert(port_in(0x61) == 3);
    port_out(0x61, 0);
    assert(!port_in(0x61));
    port_out(0x43, 0xb4);
    port_out(0x42, 0x34);
    port_out(0x42, 0x12);
    port_out(0x43, 0x80);
    port_out(0x61, 1);
    assert(port_in(0x42) == 0x34 && port_in(0x42) == 0x12);
    port_out(0x61, 0);
    /* Redirected output bypasses tone dispatch, so test the backend too. */
    backend_tone(0x0a98);
    backend_tone(0);
    wregs[AX] = 0x0200;
    wregs[DX] = 7;
    dos_interrupt(0x21);
    exit(0);
}
