/* Verify linked DOS program replacement without either file on disk. */
#include "cpu.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {1}, other_image[] = {2};
const size_t tpc_image_size = sizeof tpc_image, other_image_size = sizeof other_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;
const uint16_t other_cs = TPC_LOAD, other_ss = TPC_LOAD, other_ip = 0, other_sp = 2048;

static void replace(const char *name)
{
    sregs[DS] = 0x3000;
    strcpy((char *)mem + 0x30000, name);
    wregs[DX] = wregs[CX] = 0;
    wregs[AX] = 0x4e00;
    dos_interrupt(0x21);
    assert(!CF);
    wregs[AX] = 0x4300;
    dos_interrupt(0x21);
    assert(!CF && wregs[CX] == 0x21);
    memcpy(mem + 0x30080, "\3abc", 4);
    SetMemW(SS, wregs[SP], 0);
    SetMemW(SS, wregs[SP] + 2, sregs[DS]);
    SetMemW(SS, wregs[SP] + 4, 0x80);
    SetMemW(SS, wregs[SP] + 6, sregs[DS]);
    dos_overlay();
    abort();
}

void other_run(void)
{
    assert(mem[TPC_LOAD * 16] == 2 && wregs[SP] == other_sp);
    assert(!memcmp(mem + TPC_PSP * 16 + 0x80, "\3abc\r", 5));
    assert(mem[0xa0000] == 42);
    replace("FIRST.EXE");
}

void tpc_run(void)
{
    static int resumed;
    assert(mem[TPC_LOAD * 16] == 1 && wregs[SP] == tpc_sp);
    if (!resumed++) {
        mem[0xa0000] = 42;
        replace("C:\\second.exe");
    }
    assert(resumed == 2 && mem[0xa0000] == 42);
    puts("Linked DOS program replacement passed");
    exit(0);
}
