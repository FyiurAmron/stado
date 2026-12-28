/* Three-way replacement and DOS path handling without original MZ files. */
#include "cpu.h"
#include "linked.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

const char tpc_dir[] = ".";
static const uint8_t images[] = {1, 2, 3};
static void second(void), third(void);
const struct dos_image dos_images[] = {
    {"C:\\J1.EXE", 101, images, 1, TPC_LOAD, 0, TPC_LOAD, 1024, tpc_run},
    {"C:\\J2.EXE", 102, images + 1, 1, TPC_LOAD, 0, TPC_LOAD, 2048, second},
    {"C:\\J3.EXE", 103, images + 2, 1, TPC_LOAD, 0, TPC_LOAD, 3072, third},
};
const size_t dos_image_count = sizeof dos_images / sizeof dos_images[0];

static void check_image(unsigned index)
{
    unsigned env = GetMemAbsW(TPC_PSP * 16 + 0x2c) * 16;
    const char *path = (char *)mem + env + sizeof("PATH=C:\\\0\0\1\0") - 1;
    assert(!strcmp(path, dos_images[index].path));
    assert(mem[TPC_LOAD * 16] == index + 1 && wregs[SP] == dos_images[index].sp);
}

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
    dos_overlay(0x30000, 0x30080);
    abort();
}

static void second(void)
{
    check_image(1);
    assert(!irq_image);
    assert(!memcmp(mem + TPC_PSP * 16 + 0x80, "\3abc\r", 5));
    assert(mem[0xa0000] == 42);
    replace("./j3.exe");
}

static void third(void)
{
    check_image(2);
    mem[0xa0000]++;
    replace("J1.EXE");
}

static void check_lookup(void)
{
    sregs[DS] = 0x3000;
    char *file = (char *)mem + 0x30000;
    strcpy(file, "J*.EXE");
    wregs[DX] = wregs[CX] = 0;
    for (unsigned i = 0; i < dos_image_count; ++i) {
        wregs[AX] = i ? 0x4f00 : 0x4e00;
        dos_interrupt(0x21);
        unsigned dta = TPC_PSP * 16 + 0x80;
        assert(!CF && GetMemAbsW(dta + 26) == dos_images[i].file_size);
        assert(!strcmp((char *)mem + dta + 30, dos_images[i].path + 3));
    }
    wregs[AX] = 0x4f00;
    dos_interrupt(0x21);
    assert(CF && wregs[AX] == 18);
    const char *bad[] = {"D:\\J2.EXE", "SUB\\J2.EXE", "MISSING.EXE"};
    for (unsigned i = 0; i < sizeof bad / sizeof bad[0]; ++i) {
        strcpy(file, bad[i]);
        dos_overlay(0x30000, 0x30080);
        assert(wregs[AX] == 0xffff);
    }
    strcpy(file, "J2.EXE");
    wregs[AX] = 0x3c00;
    dos_interrupt(0x21);
    assert(CF && wregs[AX] == 5);
    mem[0x30080] = 127;
    dos_overlay(0x30000, 0x30080);
    assert(wregs[AX] == 0xffff);
}

void tpc_run(void)
{
    static int resumed;
    check_image(0);
    if (!resumed++) {
        check_lookup();
        mem[0xa0000] = 42;
        irq_image = 1;
        replace("C:\\j2.exe");
    }
    assert(resumed == 2 && mem[0xa0000] == 43);
    puts("Linked DOS program replacement passed");
    exit(0);
}
