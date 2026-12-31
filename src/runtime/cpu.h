#ifndef STADO_CPU_H
#define STADO_CPU_H

#include <stddef.h>
#include <stdint.h>

#define TPC_LOAD 0x1010u
#define TPC_PSP 0x1000u

extern const uint8_t tpc_image[];
extern const size_t tpc_image_size;
extern const uint16_t tpc_cs, tpc_ip, tpc_ss, tpc_sp;
extern const char tpc_dir[];

enum { AX, CX, DX, BX, SP, BP, SI, DI };
enum { ES, CS, SS, DS, FS, GS };

extern uint16_t wregs[8], sregs[6], ip;
extern uint16_t high_words[8]; /* upper halves of EAX..EDI */
extern uint16_t flags_high; /* IOPL and NT, see i386.h */
uint8_t port_in(uint16_t port);
void port_out(uint16_t port, uint8_t value);
void video_init(void);
int video_service(uint8_t ah);
void video_write(unsigned cell, uint16_t value);
void video_byte(unsigned offset);
extern unsigned irq_budget;
extern int irq_image; /* set by images whose blocks call service_irq */
int service_irq(void);
int wait_irq(void);
extern uint8_t mem[1u << 20];
extern int CF, AF, ZF, SF, TF, IF, DF, OF;
extern uint8_t parity_byte;
extern uint16_t dta_seg, dta_off;

void tpc_run(void);
_Noreturn void tpc_trap(const char *reason, uint32_t site);
void dos_init(int argc, char **argv);
void dos_interrupt(uint8_t n);
int dos_vector(void);
void dos_overlay(uint32_t name, uint32_t args);
int dos_files(uint8_t ah);
int dos_key_ready(void);
int dos_line(int fd, uint16_t count);
int dos_system(uint8_t ah);
void bios_refresh_ticks(void);
uint16_t bios_timer(void);
void bios_keyboard(void);
void bios_shift(void);
int bios_buffer(int peek);
int keyboard_hooked(void);
int dos_path(char *out, size_t cap, const char *guest, int create);
int dos_paths(uint8_t ah);

/* The lowerer supplies a constant selector: 0,8,...,24 for AL..BL,
   32,40,...,56 for AH..BH. Keep the aliases independent of host byte order. */
static inline uint8_t GetModRMRegB(unsigned selector)
{
    unsigned shift = selector & 32 ? 8 : 0;
    return (uint8_t)(wregs[(selector >> 3) & 3] >> shift);
}

static inline void SetModRMRegB(unsigned selector, uint8_t value)
{
    uint16_t *reg = &wregs[(selector >> 3) & 3];
    unsigned shift = selector & 32 ? 8 : 0;
    *reg = (*reg & ~(0xffu << shift)) | ((unsigned)value << shift);
}

/* Offsets wrap before segment addition. A word spans consecutive physical
   bytes, including at offset ffff and across the 20-bit bus boundary. */
static inline uint32_t cpu_address(uint16_t segment, uint16_t offset)
{
    return (segment * 16u + offset) & 0xfffffu;
}

#ifdef STADO_VGA
#include "vga.h"
/* This image programs planes or banks. Bytes go through in bus order, as
   latches and read-modify-write sequences depend on it. */
static inline uint8_t GetMemAbsB(uint32_t addr)
{
    addr &= 0xfffffu;
    if (__builtin_expect(addr >> 16 == 0xa, 0) && vga_hook)
        return vga_read((uint16_t)addr);
    return mem[addr];
}

static inline void SetMemAbsB(uint32_t addr, uint8_t value)
{
    addr &= 0xfffffu;
    if (__builtin_expect(addr >> 16 == 0xa, 0) && vga_hook)
        vga_write((uint16_t)addr, value);
    else
        mem[addr] = value;
}

static inline uint16_t GetMemAbsW(uint32_t addr)
{
    uint8_t low = GetMemAbsB(addr);
    return low | (GetMemAbsB(addr + 1) << 8);
}
#else
static inline uint8_t GetMemAbsB(uint32_t addr)
{
    return mem[addr & 0xfffffu];
}

static inline void SetMemAbsB(uint32_t addr, uint8_t value)
{
    mem[addr & 0xfffffu] = value;
}

static inline uint16_t GetMemAbsW(uint32_t addr)
{
    return GetMemAbsB(addr) | (GetMemAbsB(addr + 1) << 8);
}
#endif

static inline void SetMemAbsW(uint32_t addr, uint16_t value)
{
    SetMemAbsB(addr, (uint8_t)value);
    SetMemAbsB(addr + 1, (uint8_t)(value >> 8));
}

static inline uint8_t GetMemB(unsigned seg, uint16_t off)
{
    return GetMemAbsB(cpu_address(sregs[seg], off));
}

static __attribute__((noinline)) uint16_t read_upper_word(uint32_t addr)
{
    return GetMemAbsW(addr);
}

/* The VGA fallback is large. Share the accessors across a translation
   unit instead of duplicating both paths at every memory operand. */
#ifdef STADO_VGA
#define WORD_ACCESS static __attribute__((noinline))
#else
#define WORD_ACCESS static inline
#endif

WORD_ACCESS uint16_t GetMemW(unsigned seg, uint16_t off)
{
    uint32_t addr = cpu_address(sregs[seg], off);
    if (__builtin_expect(addr >= 0x9ffffu, 0))
        return read_upper_word(addr);
    /* x86-64 is little endian; memcpy permits unaligned guest words. */
    uint16_t value;
    __builtin_memcpy(&value, mem + addr, sizeof value);
    return value;
}

static inline void SetMemB(unsigned seg, uint16_t off, uint8_t value)
{
    uint32_t addr = cpu_address(sregs[seg], off);
    SetMemAbsB(addr, value);
#ifdef STADO_VIDEO_BYTES
    if (addr - 0xb8000u < 80 * 25 * 2)
        video_byte(addr - 0xb8000u);
#endif
}

static __attribute__((noinline)) void write_upper_word(uint32_t addr, uint16_t value)
{
    SetMemAbsW(addr, value);
    if (addr - 0xb8000u < 80 * 25 * 2 && !(addr & 1))
        video_write((addr - 0xb8000u) / 2, value);
}

WORD_ACCESS void SetMemW(unsigned seg, uint16_t off, uint16_t value)
{
    uint32_t addr = cpu_address(sregs[seg], off);
    /* A word at 9ffffh already touches the VGA window. Higher addresses
       can also reach the text display or wrap across the 20-bit bus. */
    if (__builtin_expect(addr >= 0x9ffffu, 0))
        write_upper_word(addr, value);
    else
        __builtin_memcpy(mem + addr, &value, sizeof value);
}

#undef WORD_ACCESS

static inline void PushWord(uint16_t value)
{
    wregs[SP] -= 2;
    SetMemW(SS, wregs[SP], value);
}

static inline uint16_t PopWord(void)
{
    uint16_t value = GetMemW(SS, wregs[SP]);
    wregs[SP] += 2;
    return value;
}

static inline void i_pusha(void)
{
    uint16_t original_sp = wregs[SP];
    for (int r = AX; r <= DI; ++r)
        PushWord(r == SP ? original_sp : wregs[r]);
}

static inline void i_popa(void)
{
    for (int r = DI; r >= AX; --r) {
        uint16_t value = PopWord();
        if (r != SP)
            wregs[r] = value;
    }
}

static inline void i_leave(void)
{
    wregs[SP] = wregs[BP];
    wregs[BP] = PopWord();
}

/* PF is rarely read. Retain the low result byte until a branch or flags
   export actually needs its parity. */
#define PF (!__builtin_parity(parity_byte))

/* Some emitted operations store a bit mask in a flag. Normalize on export. */
static inline uint16_t CompressFlags(void)
{
    return 2u | !!CF | (!!PF << 2) | (!!AF << 4) | (!!ZF << 6) | (!!SF << 7)
        | (!!TF << 8) | (!!IF << 9) | (!!DF << 10) | (!!OF << 11)
#ifdef STADO_EFLAGS
        | flags_high
#endif
        ;
}

static inline void set_status_byte(uint8_t flags)
{
    CF = flags & 1;
    parity_byte = !(flags & 4);
    AF = (flags >> 4) & 1;
    ZF = (flags >> 6) & 1;
    SF = flags >> 7;
}

#ifdef STADO_RASTER_CLOCK
/* A masked VGA timing loop ends on STI or a flags restore that enables IRQs. */
extern uint64_t raster_ns;

/* Calibrate delay loops against a nominal 20 MIPS CPU. */
static inline void raster_step(unsigned instructions)
{
    if (raster_ns)
        raster_ns += 50 * instructions;
}

/* Enabling interrupts stops the raster clock. Most blocks therefore
   only decrement the IRQ budget. A masked block never spends it. */
int service_timed_block(unsigned instructions);
static inline int timed_block(unsigned instructions)
{
    if (__builtin_expect(!IF || !--irq_budget, 0))
        return service_timed_block(instructions);
    return 0;
}
#endif

static inline void set_if(int enabled)
{
    IF = enabled;
#ifdef STADO_RASTER_CLOCK
    if (IF)
        raster_ns = 0;
#endif
}

static inline void ExpandFlags(uint16_t flags)
{
    set_status_byte((uint8_t)flags);
    TF = (flags >> 8) & 1;
    set_if((flags >> 9) & 1);
    DF = (flags >> 10) & 1;
    OF = (flags >> 11) & 1;
}

static inline void do_popf(void)
{
    uint16_t flags = PopWord();
    ExpandFlags(flags);
#ifdef STADO_EFLAGS
    flags_high = flags & 0x7000;
#endif
}

static inline void i_lahf(void) { SetModRMRegB(32, (uint8_t)CompressFlags()); }
static inline void i_sahf(void) { set_status_byte(GetModRMRegB(32)); }
static inline void i_sti(void) { set_if(1); }

#include "arith.h"
#include "strings.h"
#include "i386.h"

#endif
