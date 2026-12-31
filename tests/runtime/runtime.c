/* Native runtime regression cases. Run with tests/runtime/runtime.sh. */
#include "cpu.h"
#include "backend.h"
#include "vga.h"
#include <assert.h>
#include <math.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

uint8_t mem[1 << 20];
uint16_t wregs[8], sregs[6], ip;
uint16_t high_words[8], flags_high;
int CF, AF, ZF, SF, TF, IF, DF, OF;
uint8_t parity_byte = 1;

static void cpu(void)
{
    for (unsigned r = 0; r < 4; ++r) {
        for (unsigned v = 0; v <= 65535; ++v) {
            wregs[r] = v;
            assert(GetModRMRegB(r * 8) == (v & 255));
            assert(GetModRMRegB(r * 8 + 32) == (v >> 8));
            SetModRMRegB(r * 8, 0xab);
            assert(wregs[r] == ((v & 0xff00) | 0xab));
            SetModRMRegB(r * 8 + 32, 0xcd);
            assert(wregs[r] == 0xcdab);
        }
    }
    sregs[DS] = 0x1234;
    sregs[ES] = 0x1235;
    SetMemW(DS, 0xffff, 0xabcd);
    assert(GetMemB(ES, 0xffef) == 0xcd && GetMemB(ES, 0xfff0) == 0xab);
    sregs[DS] = 0xffff;
    SetMemW(DS, 15, 0x3210);
    assert(mem[0xfffff] == 0x10 && mem[0] == 0x32 && GetMemAbsW(0xfffff) == 0x3210);
    assert(GetMemW(DS, 15) == 0x3210);
    sregs[DS] = 0x9fff;
    for (unsigned off = 13; off <= 16; ++off) {
        SetMemW(DS, off, 0xa581);
        assert(mem[0x9fff0 + off] == 0x81 && mem[0x9fff1 + off] == 0xa5);
        assert(GetMemW(DS, off) == 0xa581);
    }
    sregs[SS] = 0x6000;
    wregs[SP] = 1;
    PushWord(wregs[SP]);
    assert(wregs[SP] == 65535 && GetMemW(SS, 65535) == 1);
    assert(PopWord() == 1 && wregs[SP] == 1);
    for (unsigned r = 0; r < 8; ++r)
        wregs[r] = 256 + r;
    i_pusha();
    assert(GetMemW(SS, wregs[SP] + 6) == 260);
    SetMemW(SS, wregs[SP] + 6, 0);
    for (unsigned r = 0; r < 8; ++r)
        if (r != SP) wregs[r] = 0;
    i_popa();
    for (unsigned r = 0; r < 8; ++r)
        assert(wregs[r] == 256 + r);
    for (unsigned f = 0; f <= 65535; ++f) {
        PushWord(f);
        do_popf();
        assert(CompressFlags() == ((f & 0xfd5) | 2));
        i_lahf();
        assert((wregs[AX] >> 8) == ((f & 0xd5) | 2));
        wregs[AX] ^= 0xff00;
        i_sahf();
        assert(CompressFlags() == (((f ^ 0xd5) & 0xfd5) | 2));
    }
    SF = 0x8000;
    OF = 0x800;
    AF = 16;
    assert((CompressFlags() & 0x890) == 0x890);
    IF = 0;
    i_sti();
    assert(IF == 1);
    wregs[BP] = 0xfffe;
    SetMemW(SS, wregs[BP], 0xabcd);
    i_leave();
    assert(wregs[BP] == 0xabcd && wregs[SP] == 0);
}

/* Compare the emitted macro interface with host results and defined flags.
   The runner disables the red zone for the inline pushfq/popq pair. */
#define BINARY(op, bits, macro, mask) do {                                  \
    uint##bits##_t dest = a, src = b, result = dest;                         \
    uint64_t flags;                                                          \
    __asm__ volatile("bt $0,%k3; " #op " %2,%0; pushfq; popq %1"            \
        : "+r"(result), "=r"(flags) : "r"(src), "r"(carry) : "cc");         \
    CF = carry;                                                              \
    macro##_##bits();                                                        \
    assert(dest == result && !((flags ^ CompressFlags()) & (mask)));         \
} while (0)

#define SHIFT(op, selector, type, fn, mask) do {                             \
    type result = i;                                                         \
    uint64_t flags;                                                          \
    __asm__ volatile("bt $0,%k3; " #op " %%cl,%0; pushfq; popq %1"          \
        : "+r"(result), "=r"(flags) : "c"(n), "r"(carry) : "cc");           \
    ExpandFlags(0x8d4 | carry);                                              \
    type got = fn(i, selector, n);                                           \
    unsigned valid = (mask) | ((n & 31) == 1 ? 0x800 : 0);                  \
    if (!(n & 31)) assert(CompressFlags() == (0x8d6 | carry));               \
    else if (mask == 1) assert((CompressFlags() & 0xd4) == 0xd4);           \
    assert(got == result && (!(n & 31) || !((flags ^ CompressFlags()) & valid))); \
} while (0)
#define BOTH(op, selector, mask) \
    SHIFT(op, selector, uint8_t, shifts_b, mask); \
    SHIFT(op, selector, uint16_t, shifts_w, mask)

static void arithmetic(void)
{
    uint32_t seed = 0;
    for (unsigned i = 0; i < 1000000; ++i) {
        seed = 1664525u * seed + 1013904223u;
        unsigned a = seed >> 16, b = seed & 65535, carry = i & 1;
        if (i < 131072) {
            a = i >> 9;
            b = (i >> 1) & 255;
        }
        BINARY(adc, 8, ADC, 0x8d5);
        BINARY(sbb, 8, SBB, 0x8d5);
        BINARY(adc, 16, ADC, 0x8d5);
        BINARY(sbb, 16, SBB, 0x8d5);
        BINARY(and, 8, AND, 0x8c5);
        BINARY(xor, 16, XOR, 0x8c5);
    }
    for (unsigned i = 0; i < 65536; i += 13)
        for (unsigned n = 0; n < 256; ++n)
            for (unsigned carry = 0; carry <= 1; ++carry) {
                BOTH(rol, 0, 1);
                BOTH(ror, 8, 1);
                BOTH(rcl, 16, 1);
                BOTH(rcr, 24, 1);
                BOTH(shl, 32, 0xc5);
                BOTH(shr, 40, 0xc5);
                BOTH(sar, 56, 0xc5);
            }
    for (unsigned i = 0; i < 65536; ++i) {
        uint16_t src = i, dest;
        int16_t mult = (int16_t)((i & 0xff00) - (i & 255));
        IMUL_2;
        int p = (int16_t)src * mult;
        assert(dest == (uint16_t)p && !!CF == (p != (int16_t)p) && !!OF == !!CF);
    }
    for (unsigned byte = 0; byte < 256; ++byte) {
        SetPF(0x100 | byte);
        assert(PF == !(__builtin_popcount(byte) & 1));
        set_status_byte(byte);
        assert(PF == !!(byte & 4));
        assert((CompressFlags() & 0xd5) == (byte & 0xd5));
    }
    /* Decimal adjustments are unavailable in long mode. */
    ExpandFlags(0);
    wregs[AX] = 0x129a;
    i_daa();
    assert(wregs[AX] == 0x1200 && CF && AF && ZF && PF && !SF);
    ExpandFlags(16);
    i_das();
    assert(wregs[AX] == 0x12fa && CF && AF && SF && PF && !ZF);
    i_aaa();
    assert(wregs[AX] == 0x1400 && AF && CF);
    i_aas();
    assert(wregs[AX] == 0x120a && AF && CF);
}

static jmp_buf handler;
_Noreturn void tpc_trap(const char *reason, uint32_t site)
{
    if (site != 19 || (strcmp(reason, "division by zero") && strcmp(reason, "division overflow")))
        abort();
    longjmp(handler, 1);
}

static int divide(int word, int sign, unsigned d)
{
    if (setjmp(handler)) return 0;
    if (word) {
        if (sign) i_idivw(d); else i_divw(d);
    } else {
        if (sign) i_idivb(d); else i_divb(d);
    }
    return 1;
}

static void longint(void)
{
    set32(AX, 0x1234fffe);
    wregs[DX] = 0xffff;
    shift16_left(AX, 0);
    shift16_right(AX, wregs[DX]);
    assert(reg32(AX) == (uint32_t)-2 && SF && !ZF);
    imul32(50000);
    assert(reg32(AX) == (uint32_t)-100000 && reg32(DX) == UINT32_MAX && !OF);
    shift16_left(DX, high_words[AX]);
    assert(wregs[DX] == 0xfffe && wregs[AX] == 0x7960);
    set32(DX, UINT32_MAX);
    idiv32(7);
    assert(reg32(AX) == (uint32_t)-14285 && reg32(DX) == (uint32_t)-5);
    set32(AX, INT32_MAX);
    imul32(2);
    assert(CF && OF && reg32(DX) == 0 && reg32(AX) == 0xfffffffe);
    set32(AX, 0);
    set32(DX, 0x80000000);
    if (!setjmp(handler)) {
        idiv32(-1);
        abort();
    }
}

static void division(void)
{
    sregs[CS] = TPC_LOAD + 1;
    ip = 3;
    longint();
    const uint32_t cases[] = {0, 1, 32767, 32768, 65535, 65536, 0x7fffffff,
                              0x80000000, 0xffff7fff, 0xffff8000, 0xffffffff};
    for (int word = 0; word <= 1; ++word)
    for (int sign = 0; sign <= 1; ++sign) {
        unsigned limit = word ? 65536 : 256;
        unsigned count = word ? sizeof cases / sizeof *cases : 65536;
        for (unsigned i = 0; i < count; ++i)
        for (unsigned j = 0; j < limit; ++j) {
            uint32_t x = word ? cases[i] : i;
            int64_t n = x, d = j;
            if (sign) {
                n = word ? (int32_t)x : (int16_t)x;
                d = word ? (int16_t)j : (int8_t)j;
            }
            int64_t q = d ? n / d : limit;
            int ok = sign ? q >= -(int)limit / 2 && q < limit / 2 : q < limit;
            uint16_t ax = wregs[AX] = x;
            uint16_t dx = wregs[DX] = word ? x >> 16 : 123;
            if (ok) {
                ax = word ? (uint16_t)q : ((uint8_t)(n % d) << 8) | (uint8_t)q;
                if (word) dx = n % d;
            }
            assert(divide(word, sign, j) == ok);
            assert(wregs[AX] == ax && wregs[DX] == dx);
        }
    }
}

/* Independent, element-at-a-time string model. Keep memory between cases
   so overlapping copies feed subsequent reads, including across 1 MiB. */
static uint8_t expected[sizeof mem];

static unsigned load(unsigned addr, int width)
{
    return expected[addr] + (width == 2 ? expected[(addr + 1) & 0xfffff] * 256 : 0);
}

static void string_case(char op, int width, int rep, int df, int i)
{
    uint16_t si = (uint16_t[]){0, 1, 15, 32768, 65535, 65534, 42}[i % 7];
    uint16_t di = i % 4 ? si + i % 5 - 2 : si;
    uint16_t cx = (uint16_t[]){0, 1, 2, 37, 65535, 16, 257}[i / 14];
    uint16_t src = i % 3 ? 0xffff : 0x1111, es = 0xffff;
    if (i >= 70) {
        si = 1025;
        di = si + i % 7 - 3;
        es = 0x3000;
        src = i % 2 ? es : 0x2000;
    }
    uint16_t ax = i % 6 ? 0x81f1 : load((es * 16 + di) & 0xfffff, width);
    uint16_t flags = (df << 10) | ((i & 1) ? 0xad7 : 0x202);
    int single = !rep && (si & 1), seg = single ? DS : SS;
    wregs[AX] = ax;
    wregs[CX] = cx;
    wregs[SI] = si;
    wregs[DI] = di;
    ExpandFlags(flags);
    sregs[DS] = 0x1234;
    sregs[seg] = src;
    sregs[ES] = es;
#define CALL(fn) do { if (single) i_##fn(); else str_##fn(seg, rep); } while (0)
#define STRING(c, name) case c: if (width == 1) CALL(name##b); else CALL(name##w); break
    switch (op) {
        STRING('m', movs);
        STRING('s', stos);
        STRING('a', scas);
        STRING('c', cmps);
        STRING('l', lods);
    }
#undef STRING
#undef CALL
    unsigned mask = width == 2 ? 65535 : 255, sign = (mask + 1) / 2;
    int step = df ? -width : width;
    while (!rep || cx) {
        unsigned dst = (es * 16 + di) & 0xfffff;
        unsigned a = load((src * 16 + si) & 0xfffff, width), b = load(dst, width);
        if (op == 's' || op == 'a') a = ax & mask;
        if (op == 'm' || op == 's') {
            expected[dst] = a;
            if (width == 2) expected[(dst + 1) & 0xfffff] = a >> 8;
        } else if (op == 'l') {
            ax = (ax & ~mask) | a;
        } else {
            unsigned d = (a - b) & mask;
            flags = (flags & ~0x8d5) | (a < b) | (!__builtin_parity(d & 255) << 2)
                | (((a & 15) < (b & 15)) << 4) | (!d << 6) | (!!(d & sign) << 7)
                | (!!((a ^ b) & (a ^ d) & sign) << 11);
        }
        if (op != 's' && op != 'a') si += step;
        if (op != 'l') di += step;
        if (!rep || !--cx) break;
        if ((op == 'c' || op == 'a') && ((a == b) != (rep == 1))) break;
    }
    assert(wregs[AX] == ax && wregs[CX] == cx && wregs[SI] == si && wregs[DI] == di);
    assert(CompressFlags() == flags && !memcmp(mem, expected, sizeof mem));
}

static void strings(void)
{
    for (unsigned i = 0; i < sizeof mem; ++i)
        expected[i] = (i * 17 + i / 5) ^ 0xd8;
    memcpy(mem, expected, sizeof mem);
    for (const char *op = "mcsal"; *op; ++op)
        for (int width = 1; width <= 2; ++width)
            for (int rep = 0; rep <= 2; ++rep)
                for (int df = 0; df <= 1; ++df)
                    for (int i = 0; i < 98; ++i)
                        string_case(*op, width, rep, df, i);
    wregs[BX] = 65535;
    wregs[AX] = 0x8765;
    sregs[DS] = 1;
    mem[116] = 0x22;
    i_xlat();
    assert(wregs[AX] == 0x8722);
}

/* Only the clock services are linked into this DOS fixture. */
int dos_files(uint8_t ah) { (void)ah; return 0; }
int dos_paths(uint8_t ah) { (void)ah; return 0; }
static struct timespec sample = {1735689599, 999999999};

int __wrap_clock_gettime(clockid_t id, struct timespec *now)
{
    assert(id == CLOCK_REALTIME);
    *now = sample;
    return 0;
}

static unsigned ticks(void)
{
    return GetMemAbsW(0x46c) | ((unsigned)GetMemAbsW(0x46e) << 16);
}

static void interrupt_ticks(unsigned count, unsigned midnight)
{
    wregs[AX] = 0xff;
    ExpandFlags(0xfff);
    uint16_t flags = CompressFlags(), sp = wregs[SP];
    dos_interrupt(0x1a);
    assert(wregs[CX] == count >> 16 && wregs[DX] == (count & 65535));
    assert(wregs[AX] == midnight && !mem[0x470]);
    assert(CompressFlags() == flags && wregs[SP] == sp);
}

static void clocks(void)
{
    memset(mem, 0, sizeof mem);
    SetMemAbsW(4 * 0x1a, 0x1a);
    SetMemAbsW(4 * 0x21, 0x21);
    sregs[DS] = 0x40;
    sregs[SS] = 0x2000;
    ip = 0x7890;
    ExpandFlags(0xfd7);
    uint16_t flags = CompressFlags(), old[8], segs[4];
    for (unsigned i = 0; i < 8; ++i) wregs[i] = i + 10;
    memcpy(old, wregs, sizeof old);
    memcpy(segs, sregs, sizeof segs);
    mem[0x46b] = 0xbb;
    mem[0x471] = 0xcc;
    bios_refresh_ticks();
    assert(flags == CompressFlags() && ip == 0x7890);
    assert(!memcmp(old, wregs, sizeof old) && !memcmp(segs, sregs, sizeof segs));
    assert(ticks() == 0x1800af && !mem[0x470] && GetMemW(DS, 0x6c) == 0xaf);
    interrupt_ticks(0x1800af, 0);
    sample = (struct timespec){1735689600, 0};
    bios_refresh_ticks();
    assert(!ticks() && mem[0x470] == 1);
    sample.tv_nsec = 54000000;
    bios_refresh_ticks();
    assert(!ticks() && mem[0x470] == 1);
    sample.tv_nsec = 55000000;
    bios_refresh_ticks();
    assert(ticks() == 1 && mem[0x470] == 1);
    /* Borland's delay() reads tick:count as one number, without interrupts. */
    uint32_t last = 0;
    for (unsigned us = 0; us < 200000; us += 10) {
        sample.tv_nsec = us * 1000;
        port_out(0x43, 0);
        uint16_t count = port_in(0x40);
        count = ~(count | port_in(0x40) << 8);
        uint32_t now = GetMemAbsW(0x46c) << 16 | (uint16_t)(count + 1);
        assert(now >= last && now - (uint32_t)(us * 1193182ull / 1000000) + 2 < 5);
        last = now;
    }
    sample.tv_nsec = 55000000;
    bios_refresh_ticks();
    interrupt_ticks(1, 1);
    interrupt_ticks(1, 0);
    sample.tv_sec += 43200;
    sample.tv_nsec = 0;
    assert(dos_system(0x2c) && wregs[CX] == 0xc00 && !wregs[DX]);
    assert(ticks() == 0xc0058 && !mem[0x470]);
    interrupt_ticks(0xc0058, 0);
    sample.tv_sec -= 3600;
    bios_refresh_ticks();
    assert(!mem[0x470]);
    sample.tv_sec += 86400;
    assert(dos_system(0x2a) && wregs[CX] == 2025 && wregs[DX] == 0x102 && mem[0x470] == 1);
    interrupt_ticks(ticks(), 1);
    sample.tv_sec += 13 * 3600;
    wregs[AX] = 0x2c00;
    dos_interrupt(0x21);
    assert(mem[0x470] == 1);
    ++sample.tv_sec;
    interrupt_ticks(18, 1);
    interrupt_ticks(18, 0);
    assert(mem[0x46b] == 0xbb && mem[0x471] == 0xcc);
}

/* Borland's processor test, as translated with STADO_EFLAGS. */
static void identity(void)
{
    sregs[SS] = 0x2000;
    wregs[SP] = 0x100;
    ExpandFlags(0);
    flags_high = 0;
    PushWord(0xf000);
    ExpandFlags(PopWord());
    flags_high = 0x7000;
    PushLong(CompressFlags() | flags_high);
    assert(PopLong() == 0x7002); /* neither an 8086 nor a 286 */
    set32(SP, 0x12340100);
    for (unsigned r = 0; r < 8; ++r)
        if (r != SP)
            set32(r, 0x10001000u * r + 7);
    i_pushal();
    assert(wregs[SP] == 0xe0 && GetMemL(SS, 0xec) == 0x12340100);
    for (unsigned r = 0; r < 8; ++r)
        if (r != SP)
            set32(r, 0);
    i_popal();
    for (unsigned r = 0; r < 8; ++r)
        assert(reg32(r) == (r == SP ? 0x12340100 : 0x10001000u * r + 7));
}

/* Return through the frame of a handler that chained to a BIOS vector. */
static void chain(unsigned n)
{
    PushWord(CompressFlags());
    PushWord(0x1234);
    PushWord(0x5678);
    sregs[CS] = 0;
    ip = n;
    assert(dos_vector());
    assert(sregs[CS] == 0x1234 && ip == 0x5678 && wregs[SP] == 0x100);
}

static uint8_t scan_code;
uint8_t __real_port_in(uint16_t port);
uint8_t __wrap_port_in(uint16_t port)
{
    return port == 0x60 ? scan_code : __real_port_in(port);
}

static unsigned int16(unsigned ax)
{
    wregs[AX] = ax;
    dos_interrupt(0x16);
    return wregs[AX];
}

static void vectors(void)
{
    for (unsigned n = 0; n < 256; ++n) {
        SetMemAbsW(4 * n, n);
        SetMemAbsW(4 * n + 2, 0);
    }
    dos_init(0, NULL);
    sregs[SS] = 0x2000;
    wregs[SP] = 0x100;
    ExpandFlags(0x202);
    chain(8);
    chain(0x1c);
    assert(IF && bios_buffer(1) == EOF);
    sregs[CS] = 0x1234;
    ip = 8;
    assert(!dos_vector());
    /* A handler that chains INT 9 leaves keys for INT 16h. */
    static const struct { uint8_t scan; uint16_t key; } keys[] = {
        {0x1e, 0x1e61}, {0x9e, 0}, {0x2a, 0}, {0x1e, 0x1e41}, {0x0f, 0x0f00},
        {0x3b, 0x5400}, {0xaa, 0}, {0x3b, 0x3b00}, {0x48, 0x4800}, {0x1d, 0},
        {0x2e, 0x2e03}, {0x9d, 0}, {0x38, 0}, {0x2d, 0x2d00}, {0xb8, 0},
        {0x3a, 0}, {0xba, 0}, {0x10, 0x1051}, {0x02, 0x0231}, {0x3a, 0}, {0x01, 0x011b},
    };
    for (unsigned i = 0; i < sizeof keys / sizeof *keys; ++i) {
        scan_code = keys[i].scan;
        chain(9);
        if (keys[i].key) {
            assert(int16(0x100) == keys[i].key && !ZF);
            assert(int16(0) == keys[i].key);
        }
        assert(bios_buffer(1) == EOF);
    }
    assert((int16(0x200) & 255) == 0) ;
    SetMemAbsB(0x417, 0);
    wregs[AX] = 0x4300;
    dos_interrupt(0x2f); /* XMS */
    assert(wregs[AX] == 0x4300);
    wregs[AX] = 0x8800;
    dos_interrupt(0x15);
    assert(!wregs[AX] && !CF);
    wregs[AX] = 0xc000;
    dos_interrupt(0x15);
    assert(wregs[AX] >> 8 == 0x86 && CF);
}

static unsigned ems(unsigned ax, unsigned bx, unsigned dx)
{
    uint16_t sp = wregs[SP];
    wregs[AX] = ax;
    wregs[BX] = bx;
    wregs[DX] = dx;
    dos_interrupt(0x67);
    assert(wregs[SP] == sp);
    return wregs[AX] >> 8;
}

static void expanded(void)
{
    assert(!memcmp(mem + GetMemAbsW(4 * 0x67 + 2) * 16 + 10, "EMMXXXX0", 8));
    assert(!ems(0x4000, 0, 0) && !ems(0x4600, 0, 0) && (wregs[AX] & 255) == 0x32);
    assert(!ems(0x4100, 0, 0) && wregs[BX] == 0xe000);
    assert(!ems(0x4200, 0, 0) && wregs[BX] == 512 && wregs[DX] == 512);
    assert(ems(0x4300, 0, 0) == 0x89 && ems(0x4300, 513, 0) == 0x87);
    assert(!ems(0x4300, 3, 0));
    unsigned a = wregs[DX];
    assert(a); /* zero is the system handle */
    assert(!ems(0x4300, 509, 0));
    unsigned b = wregs[DX];
    assert(a != b && ems(0x4300, 1, 0) == 0x88);
    assert(!ems(0x4c00, 0, b) && wregs[BX] == 509);
    assert(ems(0x4400, 3, a) == 0x8a && ems(0x4404, 0, a) == 0x8b);
    assert(ems(0x4400, 0, 60) == 0x83 && ems(0x5700, 0, 0) == 0x84);
    /* The last page is usable. */
    assert(!ems(0x4400, 508, b));
    SetMemAbsW(0xe0000, 0x5a5a);
    assert(!ems(0x4400, 0, b) && !GetMemAbsW(0xe0000));
    assert(!ems(0x4400, 508, b) && GetMemAbsW(0xe0000) == 0x5a5a);
    /* Contents survive a change of window, including the last byte. */
    for (unsigned i = 0; i < 3; ++i) {
        assert(!ems(0x4400, i, a));
        SetMemAbsW(0xe0000, 0x1111 * (i + 1));
        mem[0xe3fff] = i;
    }
    assert(!ems(0x4401, 0, a) && !ems(0x4402, 1, a));
    assert(GetMemAbsW(0xe4000) == 0x1111 && mem[0xe7fff] == 0);
    assert(GetMemAbsW(0xe8000) == 0x2222 && mem[0xebfff] == 1);
    assert(!ems(0x4700, 0, a) && ems(0x4700, 0, a) == 0x8d && ems(0x4500, 0, a) == 0x86);
    /* One page in two windows: a write through either is kept. */
    assert(!ems(0x4403, 0, a));
    SetMemAbsW(0xec000, 0x9999);
    assert(!ems(0x4400, 1, a) && GetMemAbsW(0xe4000) == 0x9999);
    assert(!ems(0x4401, 0xffff, a) && GetMemAbsW(0xe4000) == 0xffff);
    assert(!ems(0x4800, 0, a) && ems(0x4800, 0, a) == 0x8e);
    assert(GetMemAbsW(0xe0000) == 0x3333 && GetMemAbsW(0xe4000) == 0x9999);
    sregs[DS] = sregs[ES] = 0x3000;
    wregs[SI] = wregs[DI] = 16;
    assert(!ems(0x4e03, 0, 0) && (wregs[AX] & 255) == 8 && !ems(0x4e00, 0, 0));
    assert(!ems(0x4400, 1, a) && !ems(0x4e01, 0, 0) && GetMemAbsW(0xe0000) == 0x3333);
    assert(!ems(0x4d00, 0, 0) && wregs[BX] == 2 && GetMemAbsW(0x30012) == 3);
    assert(!ems(0x4500, 0, a) && ems(0x4500, 0, a) == 0x83);
    assert(GetMemAbsW(0xe0000) == 0xffff && !ems(0x4500, 0, b));
    assert(!ems(0x4b00, 0, 0) && !wregs[BX] && !ems(0x4200, 0, 0) && wregs[BX] == 512);
    /* Handles 1-254 are free to use, as 0 belongs to the system. */
    for (unsigned i = 1; i < 255; ++i)
        assert(!ems(0x4300, 1, 0) && wregs[DX] == i);
    assert(ems(0x4300, 1, 0) == 0x85);
    for (unsigned i = 1; i < 255; ++i)
        assert(!ems(0x4500, 0, i));
}

static void video(void)
{
    sample.tv_nsec = 0;
    video_init();
    assert(video_service(0x0f) && wregs[AX] == 0x5003);
    wregs[DX] = 0x0301;
    assert(video_service(2));
    wregs[DX] = 0;
    assert(video_service(3) && wregs[DX] == 0x0301);
    sregs[ES] = 0xb800;
    SetMemW(ES, 2 * 241, 0x1f58);
    assert(video_service(8) && wregs[AX] == 0x1f58);
    wregs[CX] = 0x0201;
    wregs[BX] = 0x1200;
    wregs[AX] = 1;
    assert(video_service(6));
    assert(GetMemW(ES, 2 * 161) == 0x1f58 && GetMemW(ES, 2 * 241) == 0x1220);
    assert(GetMemW(ES, 2 * 240) == 0x0720);
    assert(video_service(7) && GetMemW(ES, 2 * 241) == 0x1f58);
    port_out(0x61, 3);
    assert(port_in(0x61) == 3);
    port_out(0x61, 0);
    /* Both retrace edges arrive as the clock advances through a frame. */
    unsigned seen = 0, last = port_in(0x3da), edges = 0;
    for (unsigned i = 0; i < 4000; ++i) {
        sample.tv_nsec = (sample.tv_nsec + 10000) % 1000000000;
        uint8_t now = port_in(0x3da);
        edges += (now & ~last & 8) != 0;
        seen |= 1 << (now & 9);
        last = now;
    }
    assert(seen == (1 | 2 | 1 << 9));
    assert(edges == 2 || edges == 3); /* 40 ms at 70 Hz */
}

/* The default INT 8 service calls a hooked INT 1Ch on return. */
static void ticks_chain(void)
{
    SetMemAbsW(4 * 8, 8);
    SetMemAbsW(4 * 0x1c, 0x123);
    SetMemAbsW(4 * 0x1c + 2, 0x4000);
    sregs[CS] = 0x3000;
    ip = 5;
    sample.tv_sec += 10;
    unsigned before = ticks();
    SetMemAbsB(0x440, 36);
    dos_interrupt(8);
    assert(!GetMemAbsB(0x440));
    assert(sregs[CS] == 0x4000 && ip == 0x123 && ticks() > before);
    ip = PopWord();
    sregs[CS] = PopWord();
    do_popf();
    assert(sregs[CS] == 0x3000 && ip == 5);
    sample.tv_sec += 10;
    before = ticks();
    assert(service_irq() && ip == 0x123 && ticks() > before);
    ip = PopWord();
    sregs[CS] = PopWord();
    do_popf();
    assert(!service_irq());
    SetMemAbsW(4 * 0x1c + 2, 0);
    sample.tv_sec += 10;
    assert(!service_irq());
}

/* A tick interrupts a wait for a key. The service starts again after it. */
static void waits(void)
{
    static const struct { uint8_t n; uint16_t ax, result; } reads[] = {
        {0x16, 0, 0x1e61}, {0x16, 0x1000, 0x1e61}, {0x21, 0x0700, 0x0761}, {0x21, 0x0c07, 0x0c61},
    };
    int input[2];
    assert(!pipe(input) && dup2(input[0], STDIN_FILENO) == STDIN_FILENO);
    irq_image = 1;
    SetMemAbsW(4 * 0x1c, 0x123);
    SetMemAbsW(4 * 0x1c + 2, 0x4000);
    for (unsigned i = 0; i < sizeof reads / sizeof *reads; ++i) {
        sregs[CS] = 0x3000;
        ip = 5;
        IF = 0;
        wregs[AX] = reads[i].ax;
        sample.tv_sec += 10;
        dos_interrupt(reads[i].n);
        assert(sregs[CS] == 0x4000 && ip == 0x123);
        scan_code = 0x1e;
        bios_keyboard(); /* the handler types a key */
        ip = PopWord();
        sregs[CS] = PopWord();
        do_popf();
        assert(IF && dos_vector() && !IF && wregs[AX] == reads[i].result);
        assert(sregs[CS] == 0x3000 && ip == 5 && wregs[SP] == 0x100);
    }
    assert(write(input[1], "x", 1) == 1 && int16(0) == 'x');
    SetMemAbsW(4 * 0x1c + 2, 0);
    irq_image = 0;
}

static int16_t moves[96000];
static unsigned moved;
void __wrap_backend_speaker(const int16_t *samples, unsigned count)
{
    assert(moved + count <= sizeof moves / sizeof *moves);
    memcpy(moves + moved, samples, count * 2);
    moved += count;
}

/* Play a 1 kHz sine one bit per 20 kHz tick, or one pulse width per tick,
   while the host stalls. The PCM must keep every tick at its own time. */
static void cone(int pulses)
{
    enum { DIVISOR = 60, TICKS = 9943 }; /* half a second */
    const double turn = 2 * 3.14159265358979 * 1000;
    int terminal = video_terminal;
    video_terminal = 1;
    moved = 0;
    sample.tv_sec += 10;
    SetMemAbsW(4 * 8, 0);
    SetMemAbsW(4 * 8 + 2, 0x4000);
    port_out(0x43, 0x36);
    port_out(0x40, DIVISOR);
    port_out(0x40, 0);
    if (pulses) {
        port_out(0x43, 0x90);
        port_out(0x61, 3);
    }
    uint16_t sp = wregs[SP];
    double error = 0;
    for (unsigned n = 0, polls = 0; n < TICKS; ++polls) {
        sample.tv_nsec += polls % 5000 ? 5000 : 20000000;
        if (sample.tv_nsec >= 1000000000) {
            ++sample.tv_sec;
            sample.tv_nsec -= 1000000000;
        }
        if (!service_irq())
            continue;
        double value = .5 + .4 * sin(turn * n * DIVISOR / 1193182);
        if (pulses) {
            port_out(0x42, DIVISOR * (1 - value) + .5);
        } else {
            error += value;
            int bit = error >= .5;
            error -= bit;
            port_out(0x61, bit << 1);
        }
        ++n;
        /* Enabling interrupts alone cannot release IRQ0. */
        IF = 1;
        assert(!service_irq());
        port_out(0x20, n & 1 ? 0x20 : 0x60);
        wregs[SP] = sp;
    }
    port_out(0x61, 0);
    SetMemAbsW(4 * 8 + 2, 0);
    sample.tv_sec += 1;
    service_irq();
    assert(moved > 33000 && moved < 40000); /* silence, sound and decay */
    assert(abs(moves[moved - 1]) < 400);
    double re = 0, im = 0, power = 0;
    for (unsigned i = 6000; i < 25200; ++i) {
        re += moves[i] * cos(turn * i / SPEAKER_RATE);
        im += moves[i] * sin(turn * i / SPEAKER_RATE);
        power += (double)moves[i] * moves[i];
    }
    double tone = 2 * (re * re + im * im) / 19200;
    double level = sqrt(tone / 19200 * 2); /* amplitude */
    if (getenv("STADO_VERBOSE"))
        fprintf(stderr, "cone %d: level %.0f, tone share %.3f, %u samples\n", pulses, level,
               tone / power, moved);
    /* One bit per tick leaves audible quantization noise; a pulse does not. */
    assert(level > .4 * 16384 * .8 && level < .4 * 16384 * 1.05);
    assert(tone / power > (pulses ? .9 : .6));
    port_out(0x43, 0xb6);
    port_out(0x43, 0x36);
    port_out(0x40, 0);
    port_out(0x40, 0);
    video_terminal = terminal;
}

/* The BIOS beeps for half a second at 896 Hz and leaves the cursor alone. */
static void bell(void)
{
    uint16_t cursor = GetMemAbsW(0x450);
    unsigned edges = 0;
    moved = 0;
    video_teletype(7, 1);
    for (unsigned i = 1; i < moved; ++i)
        edges += (moves[i] ^ moves[i - 1]) < 0;
    assert(moved >= SPEAKER_RATE / 2 && moved < SPEAKER_RATE / 2 + 200);
    assert(edges >= 895 && edges <= 900 && GetMemAbsW(0x450) == cursor);
}

int main(void)
{
    cpu();
    identity();
    arithmetic();
    division();
    strings();
    clocks();
    vectors();
    expanded();
    video();
    ticks_chain();
    waits();
    cone(0);
    cone(1);
    bell();
    puts("Native CPU, arithmetic, string, clock and video tests passed.");
}
