/* Link with the same loader and DOS services as a translated MZ image. */
#include "cpu.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

/* Make every directory case-sensitive, as those of \\wsl.localhost are. */
static DWORD WINAPI attributes(LPCSTR path)
{
    WIN32_FIND_DATAA entry;
    HANDLE find = FindFirstFileA(path, &entry);
    if (find != INVALID_HANDLE_VALUE) {
        FindClose(find);
        const char *slash = strrchr(path, '\\'), *last = slash ? slash + 1 : path;
        if (!_stricmp(last, entry.cFileName) && strcmp(last, entry.cFileName)) {
            SetLastError(ERROR_FILE_NOT_FOUND);
            return INVALID_FILE_ATTRIBUTES;
        }
    }
    WIN32_FILE_ATTRIBUTE_DATA data;
    return GetFileAttributesExA(path, GetFileExInfoStandard, &data) ? data.dwFileAttributes
                                                                    : INVALID_FILE_ATTRIBUTES;
}
DWORD (WINAPI *__wrap___imp_GetFileAttributesA)(LPCSTR) = attributes;
#endif

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

static unsigned call(unsigned ax, unsigned cx, unsigned dx, int carry)
{
    wregs[AX] = ax;
    wregs[CX] = cx;
    wregs[DX] = dx;
    dos_interrupt(0x21);
    assert(!!CF == carry);
    return wregs[AX];
}

static void name(const char *s)
{
    sregs[DS] = 0x3000;
    strcpy((char *)mem + 0x30000, s);
}

/* Borland's fclose(NULL) takes the vectors for an open file, handle 1, unless
   the segment of INT 4 differs from the null offset. */
static void vectors(void)
{
    for (unsigned n = 1; n <= 4; ++n) {
        uint16_t offset = GetMemAbsW(4 * n), segment = GetMemAbsW(4 * n + 2);
        assert(segment && mem[cpu_address(segment, offset)] == 0xcf);
        wregs[AX] = 0x1234;
        dos_interrupt(n);
        assert(wregs[AX] == 0x1234 && sregs[CS] == TPC_LOAD && !ip);
        /* A handler of the program can pass on to the old one. */
        PushWord(CompressFlags());
        PushWord(TPC_LOAD);
        PushWord(0);
        sregs[CS] = segment;
        ip = offset;
        assert(dos_vector() && sregs[CS] == TPC_LOAD && !ip);
    }
}

void tpc_run(void)
{
    vectors();
    name("D:\\DENIED.BIN");
    assert(call(0x3c00, 0, 0, 1) == 5);
    name("..\\BAD.BIN");
    assert(call(0x3c00, 0, 0, 1) == 3);
    name("LINK.BIN");
    assert(call(0x3c00, 0, 0, 1) == 5);
    /* Host names can be lower case. Creating such a file replaces it. */
    name("C:\\LOWER\\CASE.TXT");
    wregs[BX] = call(0x3d00, 0, 0, 0);
    call(0x3e00, 0, 0, 0);
    wregs[BX] = call(0x3c00, 0, 0, 0);
    call(0x3e00, 0, 0, 0);
    name("LOWER\\*.*");
    call(0x4e00, 0, 0, 0);
    assert(!strcmp((char *)mem + TPC_PSP * 16 + 0x80 + 30, "CASE.TXT"));
    assert(call(0x4f00, 0, 0, 1) == 18);
    name("LOWER\\NONE.TXT");
    assert(call(0x3d00, 0, 0, 1) == 2);
    name("NONE\\CASE.TXT");
    assert(call(0x3d00, 0, 0, 1) == 3);
    name("DIR");
    call(0x3900, 0, 0, 0);
    call(0x3b00, 0, 0, 0);
    name("test.bin");
    wregs[BX] = call(0x3c00, 0, 0, 0);
    /* Binary I/O across the 20-bit wrap, including DOS EOF and newline. */
    sregs[DS] = 0xffff;
    SetMemW(DS, 15, 0x0a1a);
    assert(call(0x4000, 2, 15, 0) == 2);
    assert(call(0x4200, 0, 0, 0) == 0);
    SetMemW(DS, 15, 0);
    assert(call(0x3f00, 2, 15, 0) == 2 && GetMemW(DS, 15) == 0x0a1a);
    call(0x5701, 0x1234, 0x5021, 0);
    call(0x5700, 0, 0, 0);
    assert(wregs[CX] == 0x1234 && wregs[DX] == 0x5021);
    /* IOCTL: a file is not a device, and has no input at its end. */
    assert(!(call(0x4400, 0, 0, 0) & 0x80) && wregs[DX] == 2);
    assert(call(0x4401, 0, 0x20, 1) == 1);
    call(0x4200, 0, 0, 0);
    assert((call(0x4406, 0, 0, 0) & 255) == 0xff);
    unsigned copy = call(0x4500, 0, 0, 0), file = wregs[BX];
    wregs[BX] = copy;
    assert(call(0x4202, 0, 0, 0) == 2); /* shared file position */
    call(0x3e00, 0, 0, 0);
    wregs[BX] = file;
    assert((call(0x4406, 0, 0, 0) & 255) == 0);
    wregs[BX] = 1;
    call(0x4400, 0, 0, 0);
    assert(wregs[DX] & 0x80);
    call(0x4401, 0, 0xe0, 0);
    call(0x4400, 0, 0, 0);
    assert(wregs[DX] == 0x80e0);
    wregs[BX] = 1;
    assert(call(0x4408, 0, 0, 1) == 15);
    wregs[BX] = 0;
    assert(call(0x4408, 0, 0, 0) == 1);
    wregs[BX] = file;
    call(0x3e00, 0, 0, 0);
    name("*.BIN");
    call(0x4e00, 0, 0, 0);
    assert(!strcmp((char *)mem + TPC_PSP * 16 + 0x80 + 30, "TEST.BIN"));
    assert(call(0x4f00, 0, 0, 1) == 18);
    name("  C:t*.bin,other");
    sregs[ES] = sregs[DS];
    wregs[SI] = 0;
    wregs[DI] = 128;
    CF = 0;
    assert((call(0x2901, 0, 0, 0) & 255) == 1 && wregs[SI] == 10);
    assert(!memcmp(mem + 0x30080, "\3T???????BIN", 12));
    assert(!(call(0x1100, 0, 128, 0) & 255));
    unsigned dta = TPC_PSP * 16 + 0x80;
    assert(!memcmp(mem + dta, "\3TEST    BIN", 12));
    assert(GetMemAbsW(dta + 29) == 2);
    assert((call(0x1200, 0, 128, 0) & 255) == 0xff);
    name("test;");
    wregs[SI] = 0;
    assert(!(call(0x290a, 0, 0, 0) & 255) && wregs[SI] == 4);
    assert(!memcmp(mem + 0x30080, "\3TEST    BIN", 12)); /* preserve drive and extension */
    assert(!(call(0x1100, 0, 128, 0) & 255));
    assert((call(0x1200, 0, 128, 0) & 255) == 0xff);
    name(".?xt");
    wregs[SI] = 0;
    assert((call(0x2904, 0, 0, 0) & 255) == 1 && wregs[SI] == 4);
    assert(!memcmp(mem + 0x30080, "\0TEST    ?XT", 12)); /* preserve name only */
    assert((call(0x1100, 0, 128, 0) & 255) == 0xff);
    name("Z:test.bin");
    wregs[SI] = 0;
    assert((call(0x2900, 0, 0, 0) & 255) == 0xff);
    name("TEST.BIN");
    call(0x4100, 0, 0, 0);
    name("\\");
    call(0x3b00, 0, 0, 0);
    name("DIR");
    call(0x3a00, 0, 0, 0);
    puts("DOS paths, timestamps and binary file I/O passed");
    exit(0);
}
