/* Flat 386 DOS extender services, linked only for a verified LE image. */
#include "le.h"
#include "devices.h"
#include <stdlib.h>
#include <string.h>

enum { CODE_SEL = 8, DATA_SEL = 16, PSP_SEL = 24, ENV_SEL = 32 };
static uint32_t env_base;
uint32_t pm_eip;

void pm_start(uint32_t stack)
{
    for (size_t i = 0; i < pm_count; ++i) {
        struct pm_object *obj = &pm_objects[i];
        obj->bytes = calloc(obj->size, 1);
        if (!obj->bytes || obj->initialized > obj->size)
            tpc_trap("cannot load LE object", obj->base);
        memcpy(obj->bytes, obj->initial, obj->initialized);
    }
    sregs[CS] = CODE_SEL;
    sregs[DS] = sregs[SS] = DATA_SEL;
    env_base = GetMemAbsW(TPC_PSP * 16u + 0x2c) * 16u;
    sregs[ES] = PSP_SEL;
    wregs[AX] = wregs[BX] = 0;
    SetMemAbsW(TPC_PSP * 16u + 0x2c, ENV_SEL);
    vga_hooked_image = 1;
    set32(SP, stack);
}

int pm_limit(uint16_t selector, uint32_t *limit)
{
    switch (selector) {
    case CODE_SEL: case DATA_SEL: *limit = UINT32_MAX; return 1;
    case PSP_SEL: *limit = 255; return 1;
    case ENV_SEL: *limit = (TPC_PSP - 1) * 16u - env_base - 1; return 1;
    default: return 0;
    }
}

void pm_setseg(unsigned seg, uint16_t selector)
{
    uint32_t limit;
    if ((seg == SS && selector != DATA_SEL) || (selector && !pm_limit(selector, &limit)))
        tpc_trap("unknown LE selector", selector);
    sregs[seg] = selector;
}

uint8_t *pm_pointer(unsigned seg, uint32_t offset, size_t count, int writing)
{
    uint16_t selector = sregs[seg];
    uint32_t limit;
    if (!pm_limit(selector, &limit) || (uint64_t)offset + count > (uint64_t)limit + 1)
        tpc_trap("LE selector limit", offset);
    if (selector == PSP_SEL || selector == ENV_SEL)
        return mem + (selector == PSP_SEL ? TPC_PSP * 16u : env_base) + offset;
    if (selector == CODE_SEL && writing)
        tpc_trap("write through LE code selector", offset);
    if ((uint64_t)offset + count <= sizeof mem)
        return mem + offset;
    for (size_t i = 0; i < pm_count; ++i) {
        struct pm_object *obj = &pm_objects[i];
        uint32_t pos = offset - obj->base;
        if (offset >= obj->base && (uint64_t)pos + count <= obj->size) {
            if (!(obj->flags & (writing ? 2 : 1)))
                tpc_trap("LE object access denied", offset);
            return obj->bytes + pos;
        }
    }
    tpc_trap("unmapped LE memory", offset);
}

uint32_t pm_far_load(unsigned dst, unsigned seg, uint32_t addr)
{
    pm_pointer(seg, addr, 6, 0);
    uint32_t offset = pm_read(seg, addr, 4);
    pm_setseg(dst, pm_read(seg, addr + 4, 2));
    return offset;
}

void pm_save_ds(unsigned seg, uint32_t addr)
{
    if (sregs[seg] != DATA_SEL)
        tpc_trap("unexpected LE destination selector", sregs[seg]);
    uint8_t *p = pm_pointer(CS, addr, 2, 0);
    p[0] = sregs[DS];
    p[1] = sregs[DS] >> 8;
}

/* Only emitted for a verified four-byte ADD operand. The field argument
   is a translation-time constant, never a guest-selected address. */
void pm_patch(uint32_t field, uint32_t value)
{
    if (sregs[DS] != DATA_SEL)
        tpc_trap("unexpected LE patch selector", sregs[DS]);
    uint8_t *p = pm_pointer(CS, field, 4, 0);
    for (unsigned i = 0; i < 4; ++i)
        p[i] = value >> (8 * i);
}

void pm_interrupt(unsigned n)
{
    if (n == 0x21) {
        pm_dos();
        return;
    }
    pm_bios(n);
}
