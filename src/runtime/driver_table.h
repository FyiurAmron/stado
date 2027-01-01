/* Included in the generated dispatcher after the static driver registry. */
#include <stdio.h>
#include <string.h>

#define DRIVER_COUNT (sizeof drivers / sizeof drivers[0])
#ifdef STADO_FLAT_DRIVERS
#include "flat_driver.h"
#else

void driver_release(unsigned start, unsigned end)
{
    for (unsigned j = 0; j < DRIVER_COUNT; ++j) {
        struct dos_driver *d = drivers + j;
        if (d->address < end && d->address + (d->size - d->header) > start)
            d->address = 0;
    }
}

static unsigned driver_destination(unsigned address)
{
    for (unsigned j = 0; j < DRIVER_COUNT; ++j) {
        const struct dos_driver *d = drivers + j;
        unsigned off = address - d->address;
        /* Code is discovered in one segment; a CS alias could change a
           near transfer or the target of an opcode patch. */
        if (d->address && off == ip && off < d->size - d->header)
            return d->base + off;
    }
    return UINT32_MAX;
}
#endif

/* A corrupt slot must not redirect a call to another compiled block, even
   if that block is a valid destination for a different slot. */
void driver_check(const unsigned *targets, unsigned count, unsigned site)
{
    unsigned actual = driver_destination(sregs[CS] * 16u + ip);
    for (unsigned j = 0; j < count; ++j)
        if (targets[j] == actual)
            return;
    tpc_trap("unknown indirect destination in driver slot", site);
}

/* Compare the complete DOS file, including its fixup table, before loading
   the bytes that the translator inspected. This also handles renamed files. */
#ifndef STADO_FLAT_DRIVERS
static struct dos_driver *match_driver(FILE *file)
{
    uint8_t buf[4096];
    for (unsigned j = 0; j < DRIVER_COUNT; ++j) {
        struct dos_driver *d = drivers + j;
        if (fseek(file, 0, SEEK_SET))
            return NULL;
        unsigned pos = 0;
        while (pos < d->size) {
            unsigned n = d->size - pos;
            if (n > sizeof buf)
                n = sizeof buf;
            if (fread(buf, 1, n, file) != n || memcmp(buf, d->file + pos, n))
                break;
            pos += n;
        }
        if (pos == d->size && fgetc(file) == EOF && !ferror(file))
            return d;
    }
    return NULL;
}

/* EXEC load overlay: DS:DX is the filename, ES:BX points at the address
   and relocation factor. No new PSP or stack, and DOS keeps the caller. */
int driver_load(void)
{
    char name[128], path[4096];
    for (unsigned i = 0; ; ++i) {
        if (i == sizeof name)
            return 3;
        name[i] = GetMemB(DS, wregs[DX] + i);
        if (!name[i])
            break;
    }
    int error = dos_path(path, sizeof path, name, 0);
    if (error)
        return error;
    FILE *file = fopen(path, "rb");
    if (!file)
        return 2;
    struct dos_driver *d = match_driver(file);
    fclose(file);
    if (!d)
        return 11; /* invalid format or uncompiled module */
    unsigned dest = GetMemW(ES, wregs[BX]) * 16u;
    uint16_t factor = GetMemW(ES, wregs[BX] + 2);
    unsigned size = d->size - d->header;
    if (dest < TPC_LOAD * 16u + link_resident ||
        (dest < link_cs * 16u + link_window && dest + size > link_cs * 16u) ||
        !driver_allocated(dest, size))
        return 8;
    if (d->address && d->address != dest)
        return 11; /* one live instance per compiled module */
    driver_release(dest, dest + size);
    memcpy(mem + dest, d->file + d->header, size);
    for (unsigned j = 0; j < d->count; ++j) {
        unsigned p = dest + d->fixups[j];
        SetMemAbsW(p, GetMemAbsW(p) + factor);
    }
    d->address = dest;
    return 0;
}
#endif
