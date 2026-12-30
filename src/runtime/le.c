/* Flat 386 DOS extender services, linked only for a verified LE image. */
#include "le.h"
#include "devices.h"
#include <stdlib.h>
#include <string.h>

enum { CODE_SEL = 8, DATA_SEL = 16, PSP_SEL = 24, ENV_SEL = 32, BIOS_SEL = 40 };
static uint32_t env_base;
uint32_t pm_eip;
static struct descriptor {
    uint32_t base, size;
} conventional[8192];

/* DPMI linear blocks, sorted by base. Use the base as an opaque handle. */
struct block {
    uint32_t base, size;
    uint8_t *bytes;
    struct block *next;
};

static struct block *blocks;
static uint64_t heap_start = 1u << 20;
static uint64_t heap_end;

void pm_start(uint32_t stack)
{
    for (size_t i = 0; i < pm_count; ++i) {
        struct pm_object *obj = &pm_objects[i];
        obj->bytes = calloc(obj->size, 1);
        if (!obj->bytes || obj->initialized > obj->size)
            tpc_trap("cannot load LE object", obj->base);
        memcpy(obj->bytes, obj->initial, obj->initialized);
        uint64_t end = (uint64_t)obj->base + obj->size;
        if (end > heap_start)
            heap_start = end;
    }
    sregs[CS] = CODE_SEL;
    sregs[DS] = sregs[SS] = DATA_SEL;
    heap_start = (heap_start + 4095) & ~UINT64_C(4095);
    /* A 16 MiB DPMI host by default. Allow the full 32-bit linear space. */
    const char *setting = getenv("STADO_LE_MEMORY_MB");
    unsigned long mb = 16;
    if (setting) {
        char *end;
        mb = strtoul(setting, &end, 10);
        if (*end || !mb || mb > 4096)
            tpc_trap("invalid STADO_LE_MEMORY_MB (1..4096)", 0);
    }
    heap_end = (uint64_t)mb << 20;
    if (heap_end < heap_start)
        heap_end = heap_start;
    env_base = GetMemAbsW(TPC_PSP * 16u + 0x2c) * 16u;
    /* Return the conventional area after the PSP to DOS for DPMI 0100h. */
    sregs[ES] = TPC_PSP;
    wregs[BX] = 16;
    dos_system(0x4a);
    if (CF)
        tpc_trap("cannot initialize DOS arena", TPC_PSP);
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
    case PSP_SEL: case BIOS_SEL: *limit = 255; return 1;
    case ENV_SEL: *limit = (TPC_PSP - 1) * 16u - env_base - 1; return 1;
    default:
        if ((selector & 7) || !conventional[selector >> 3].size)
            return 0;
        *limit = conventional[selector >> 3].size - 1;
        return 1;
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
    if (selector == BIOS_SEL)
        tpc_trap("access to LE service selector", selector);
    if (selector > BIOS_SEL)
        return mem + conventional[selector >> 3].base + offset;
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
    for (struct block *b = blocks; b; b = b->next)
        if (offset >= b->base && (uint64_t)(offset - b->base) + count <= b->size)
            return b->bytes + (offset - b->base);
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

static uint32_t pair(unsigned hi, unsigned lo)
{
    return (uint32_t)wregs[hi] << 16 | wregs[lo];
}

static void set_pair(unsigned hi, unsigned lo, uint32_t value)
{
    wregs[hi] = value >> 16;
    wregs[lo] = value;
}

static void dpmi_error(uint16_t error)
{
    CF = 1;
    wregs[AX] = error;
}

static struct block **find_block(uint32_t base)
{
    struct block **link = &blocks;
    while (*link && (*link)->base < base)
        link = &(*link)->next;
    return link;
}

/* Allocate/resize before releasing the old block. A failed resize must
   preserve both the old contents and the old handle. */
static void dpmi_memory(uint16_t function)
{
    uint32_t size = pair(BX, CX);
    struct block *old = NULL;
    if (function != 0x0501) {
        uint32_t handle = pair(SI, DI);
        struct block **link = find_block(handle);
        old = *link;
        if (!old || old->base != handle) {
            dpmi_error(0x8023);
            return;
        }
        if (function == 0x0502) {
            *link = old->next;
            free(old->bytes);
            free(old);
            return;
        }
    }
    if (!size) {
        dpmi_error(0x8021);
        return;
    }
    uint64_t base = heap_start;
    for (struct block *b = blocks; b; b = b->next) {
        if (b == old)
            continue;
        if (base + size <= b->base)
            break;
        base = ((uint64_t)b->base + b->size + 4095) & ~UINT64_C(4095);
    }
    if (base + size > heap_end) {
        dpmi_error(0x8012);
        return;
    }
    struct block *b = old ? old : malloc(sizeof *b);
    uint8_t *p = b ? (old ? realloc(old->bytes, size) : calloc(size, 1)) : NULL;
    if (!p) {
        if (!old)
            free(b);
        dpmi_error(0x8013);
        return;
    }
    uint32_t previous = old ? old->size : 0;
    if (old && size > previous)
        memset(p + previous, 0, size - previous);
    if (old)
        *find_block(old->base) = old->next;
    struct block **link = find_block(base);
    *b = (struct block){base, size, p, *link};
    *link = b;
    set_pair(BX, CX, base);
    set_pair(SI, DI, base);
}

static void memory_info(void)
{
    uint64_t start = heap_start;
    uint32_t largest = 0, pages = 0;
    for (struct block *b = blocks;; b = b->next) {
        uint32_t gap = (b ? b->base : heap_end) - start;
        pages += gap >> 12;
        if (gap > largest)
            largest = gap;
        if (!b)
            break;
        start = ((uint64_t)b->base + b->size + 4095) & ~UINT64_C(4095);
    }
    uint32_t info[12] = {
        largest, pages, pages, (heap_end - heap_start) >> 12, pages, pages,
        heap_end >> 12, pages, 0, UINT32_MAX, UINT32_MAX, UINT32_MAX
    };
    uint32_t addr = reg32(DI);
    pm_pointer(ES, addr, sizeof info, 1);
    for (unsigned i = 0; i < 12; ++i)
        pm_write(ES, addr + 4 * i, 4, info[i]);
}

static void dos_memory(uint16_t function)
{
    uint16_t es = sregs[ES], ax = wregs[AX];
    if (function == 0x0100) {
        unsigned i = BIOS_SEL / 8 + 1;
        while (i < 8192 && conventional[i].size)
            ++i;
        if (i == 8192 || !wregs[BX]) {
            dpmi_error(i == 8192 ? 0x8011 : 0x8021);
            return;
        }
        dos_system(0x48);
        if (CF)
            return;
        conventional[i].base = wregs[AX] * 16u;
        conventional[i].size = wregs[BX] * 16u;
        wregs[DX] = i * 8;
        return;
    }
    uint16_t sel = wregs[DX];
    struct descriptor *desc = &conventional[sel >> 3];
    if ((sel & 7) || !desc->size) {
        dpmi_error(0x8022);
        return;
    }
    sregs[ES] = desc->base >> 4;
    dos_system(0x49);
    sregs[ES] = es;
    if (!CF) {
        wregs[AX] = ax;
        desc->size = 0;
    }
}

void pm_int_table(uint32_t base)
{
    uint32_t slot = pm_pop(4) - base;
    if (slot >= 3 * 256 || slot % 3)
        tpc_trap("unknown LE interrupt stub", slot + base);
    pm_interrupt(slot / 3);
}

/* DPMI 0300h: simulate a real-mode interrupt using the 50-byte register
   frame at ES:EDI. Only the built-in, register-only mouse services are
   available. Never dispatch guest real-mode code or use its stack. */
static void simulate_interrupt(void)
{
    if (wregs[BX] != 0x33 || wregs[CX]) {
        dpmi_error(0x8021);
        return;
    }
    uint32_t addr = reg32(DI);
    pm_pointer(ES, addr, 50, 0);
    pm_pointer(ES, addr, 50, 1);
    uint16_t off = GetMemAbsW(4 * 0x33), seg = GetMemAbsW(4 * 0x33 + 2);
    if (seg == DUMMY_SEG && off == DUMMY_OFF)
        return; /* No mouse driver: the vector points to an IRET. */
    if (seg || off != 0x33)
        tpc_trap("unsupported real-mode interrupt vector", 0x33);

    /* EBX, EDX, ECX and EAX occupy successive dwords at 10h..1fh.
       Preserve their upper halves and all protected-mode registers. */
    uint16_t saved[4];
    for (unsigned r = AX; r <= BX; ++r) {
        saved[r] = wregs[r];
        wregs[r] = pm_read(ES, addr + 28 - 4 * r, 2);
    }
    pm_bios(0x33);
    for (unsigned r = AX; r <= BX; ++r) {
        pm_write(ES, addr + 28 - 4 * r, 2, wregs[r]);
        wregs[r] = saved[r];
    }
}

void pm_interrupt(unsigned n)
{
    if (n == 0x21) {
        pm_dos();
        return;
    }
    if (n != 0x31) {
        pm_bios(n);
        return;
    }
    CF = 0;
    switch (wregs[AX]) {
    case 0x0006: { /* Get Segment Base Address */
        uint32_t limit;
        uint16_t sel = wregs[BX];
        if (!pm_limit(sel, &limit))
            dpmi_error(0x8022);
        else
            set_pair(CX, DX, sel == PSP_SEL ? TPC_PSP * 16u : sel == ENV_SEL ? env_base :
                     conventional[sel >> 3].base);
        return;
    }
    case 0x0100: case 0x0101:
        dos_memory(wregs[AX]);
        return;
    case 0x0200: case 0x0201: {
        unsigned at = 4 * (uint8_t)wregs[BX];
        if (wregs[AX] == 0x0200) {
            wregs[CX] = GetMemAbsW(at + 2);
            wregs[DX] = GetMemAbsW(at);
        } else {
            SetMemAbsW(at + 2, wregs[CX]);
            SetMemAbsW(at, wregs[DX]);
        }
        return;
    }
    case 0x0300:
        simulate_interrupt();
        return;
    case 0x0500:
        memory_info();
        return;
    case 0x0501: case 0x0502: case 0x0503:
        dpmi_memory(wregs[AX]);
        return;
    case 0x0600: case 0x0601:
        /* There is no guest paging. The resident linear range cannot wrap. */
        if ((uint64_t)pair(BX, CX) + pair(SI, DI) > (UINT64_C(1) << 32))
            dpmi_error(0x8021);
        return;
    default:
        tpc_trap("unsupported DPMI function", wregs[AX]);
    }
}
