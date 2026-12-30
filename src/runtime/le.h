#ifndef STADO_LE_H
#define STADO_LE_H

#include "cpu.h"
#include "vga.h"

#if !__has_attribute(musttail)
#error Compiler must support enforced tail calls
#endif

/* LE memory is separate from the real-mode DOS service area. */
struct pm_object {
    uint32_t base, size, flags;
    const uint8_t *initial;
    size_t initialized;
    uint8_t *bytes;
};

extern struct pm_object pm_objects[];
extern const size_t pm_count;
extern const char pm_name[16];
extern uint32_t pm_eip;
typedef void (*pm_block)(void);
void pm_start(uint32_t stack);
void pm_return(void);
void pm_callback(void);
pm_block pm_handler(uint32_t at);
pm_block pm_poll(uint32_t at, pm_block resume);
void pm_idle(void);
pm_block pm_iret(void);
void pm_chain(unsigned seg, uint32_t at);
void pm_int_table(uint32_t base);
int pm_hooked(uint8_t n);
void pm_deliver(uint8_t n);
void pm_vector(uint8_t ah);
void pm_interrupt(unsigned n);
void pm_dos(void);
void pm_bios(uint8_t n);
void pm_setseg(unsigned seg, uint16_t selector);
void pm_patch(uint32_t field, uint32_t value);
void pm_save_ds(unsigned seg, uint32_t addr);
uint32_t pm_far_load(unsigned dst, unsigned seg, uint32_t addr);
int pm_limit(uint16_t selector, uint32_t *limit);
uint8_t *pm_pointer(unsigned seg, uint32_t offset, size_t count, int writing);

static inline uint32_t pm_read(unsigned seg, uint32_t offset, unsigned width)
{
    const uint8_t *p = pm_pointer(seg, offset, width, 0);
    uint32_t result = 0;
    for (unsigned i = 0; i < width; ++i) {
        uint8_t byte = p[i];
        if (offset + i - 0xa0000u < 65536 && vga_hook)
            byte = vga_read(offset + i);
        result |= (uint32_t)byte << (8 * i);
    }
    return result;
}

static inline void pm_write(unsigned seg, uint32_t offset, unsigned width, uint32_t value)
{
    uint8_t *p = pm_pointer(seg, offset, width, 1);
    for (unsigned i = 0; i < width; ++i) {
        if (offset + i - 0xa0000u < 65536 && vga_hook)
            vga_write(offset + i, value >> (8 * i));
        else
            p[i] = value >> (8 * i);
    }
}

static inline void pm_push(uint32_t value, unsigned width)
{
    set32(SP, reg32(SP) - width);
    pm_write(SS, reg32(SP), width, value);
}

static inline uint32_t pm_pop(unsigned width)
{
    uint32_t value = pm_read(SS, reg32(SP), width);
    set32(SP, reg32(SP) + width);
    return value;
}

static inline void pm_pusha(unsigned width)
{
    uint32_t sp = reg32(SP);
    for (int r = AX; r <= DI; ++r)
        pm_push(r == SP ? sp : reg32(r), width);
}

static inline void pm_popa(unsigned width)
{
    for (int r = DI; r >= AX; --r) {
        uint32_t v = pm_pop(width);
        if (r != SP) {
            if (width == 4)
                set32(r, v);
            else
                wregs[r] = v;
        }
    }
}

static inline uint32_t pm_loop(void)
{
    set32(CX, reg32(CX) - 1);
    return reg32(CX);
}

#endif
