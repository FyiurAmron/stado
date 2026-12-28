#ifndef STADO_I386_H
#define STADO_I386_H

/* 386 instructions in real mode: 32-bit operands with 16-bit addresses.
   Images that use PUSHFD or POPFD define STADO_EFLAGS and find a 386: IOPL
   and NT are writable, the 486 AC flag and the CPUID flag read as zero. */

static inline uint32_t GetMemL(unsigned seg, uint16_t off)
{
    uint32_t low = GetMemW(seg, off);
    return low | (uint32_t)GetMemW(seg, off + 2) << 16;
}

static inline void SetMemL(unsigned seg, uint16_t off, uint32_t value)
{
    SetMemW(seg, off, value);
    SetMemW(seg, off + 2, value >> 16);
}

static inline void PushLong(uint32_t value)
{
    PushWord(value >> 16);
    PushWord(value);
}

static inline uint32_t PopLong(void)
{
    uint32_t low = PopWord();
    return low | (uint32_t)PopWord() << 16;
}

static inline void i_pushal(void)
{
    uint32_t original = reg32(SP);
    for (int r = AX; r <= DI; ++r)
        PushLong(r == SP ? original : reg32(r));
}

static inline void i_popal(void)
{
    for (int r = DI; r >= AX; --r) {
        uint32_t value = PopLong();
        if (r != SP)
            set32(r, value);
    }
}

static inline void i_popfd(void)
{
    do_popf();
    wregs[SP] += 2;
}

static inline uint32_t logic32(uint32_t value)
{
    CF = OF = AF = 0;
    arith_szp(value, 1u << 31);
    return value;
}

static inline uint32_t add32(uint32_t a, uint32_t b, unsigned carry)
{
    uint64_t sum = (uint64_t)a + b + carry;
    uint32_t result = sum;
    CF = sum >> 32;
    OF = (~(a ^ b) & (a ^ result)) >> 31;
    AF = ((a ^ b ^ result) & 16) != 0;
    arith_szp(result, 1u << 31);
    return result;
}

static inline uint32_t sub32(uint32_t a, uint32_t b, unsigned borrow)
{
    uint32_t result = a - b - borrow;
    CF = a < (uint64_t)b + borrow;
    OF = ((a ^ b) & (a ^ result)) >> 31;
    AF = ((a ^ b ^ result) & 16) != 0;
    arith_szp(result, 1u << 31);
    return result;
}

/* INC and DEC preserve CF. */
static inline uint32_t inc32(uint32_t v, int subtract)
{
    int carry = CF;
    v = subtract ? sub32(v, 1, 0) : add32(v, 1, 0);
    CF = carry;
    return v;
}

/* The selector is ModR/M bits 3..5, as in shifts_w. */
static inline uint32_t shift32(uint32_t v, unsigned op, unsigned n)
{
    n &= 31;
    if (!n)
        return v;
    uint32_t result;
    uint64_t wide;
    switch (op) {
    case 0:
        result = v << n | v >> (32 - n);
        CF = result & 1;
        OF = CF ^ (result >> 31);
        return result;
    case 8:
        result = v >> n | v << (32 - n);
        CF = result >> 31;
        OF = CF ^ ((result >> 30) & 1);
        return result;
    case 16: /* rotate a 33-bit ring with CF above the sign bit */
        wide = (uint64_t)!!CF << 32 | v;
        wide = wide << n | wide >> (33 - n);
        CF = (wide >> 32) & 1;
        OF = CF ^ ((wide >> 31) & 1);
        return wide;
    case 24:
        wide = (uint64_t)!!CF << 32 | v;
        wide = wide >> n | wide << (33 - n);
        CF = (wide >> 32) & 1;
        OF = ((wide >> 31) ^ (wide >> 30)) & 1;
        return wide;
    case 32:
        result = v << n;
        CF = (v >> (32 - n)) & 1;
        OF = CF ^ (result >> 31);
        break;
    case 40:
        result = v >> n;
        CF = (v >> (n - 1)) & 1;
        OF = v >> 31;
        break;
    default:
        result = (int32_t)v >> n;
        CF = (v >> (n - 1)) & 1;
        OF = 0;
    }
    arith_szp(result, 1u << 31);
    return result;
}

/* Shift fill bits from src into dst. Counts above 16 are undefined for
   words on hardware; treat the pair as a 32-bit value. */
static inline uint32_t shld(uint32_t dst, uint32_t src, unsigned n, unsigned bits)
{
    n &= 31;
    if (!n)
        return dst;
    uint64_t pair = (uint64_t)dst << bits | src;
    uint32_t mask = bits == 32 ? UINT32_MAX : 0xffff;
    uint32_t result = (pair << n >> bits) & mask;
    CF = (pair >> (2 * bits - n)) & 1;
    OF = ((dst ^ result) >> (bits - 1)) & 1;
    arith_szp(result, 1u << (bits - 1));
    return result;
}

static inline uint32_t shrd(uint32_t dst, uint32_t src, unsigned n, unsigned bits)
{
    n &= 31;
    if (!n)
        return dst;
    uint64_t pair = (uint64_t)src << bits | dst;
    uint32_t result = (pair >> n) & (bits == 32 ? UINT32_MAX : 0xffff);
    CF = (pair >> (n - 1)) & 1;
    OF = ((dst ^ result) >> (bits - 1)) & 1;
    arith_szp(result, 1u << (bits - 1));
    return result;
}

static inline void mul32(uint32_t factor)
{
    uint64_t product = (uint64_t)reg32(AX) * factor;
    set32(AX, product);
    set32(DX, product >> 32);
    CF = OF = product >> 32 != 0;
}

static inline uint32_t imul32_2(int32_t a, int32_t b)
{
    int64_t product = (int64_t)a * b;
    CF = OF = product != (int32_t)product;
    return product;
}

static inline void div32(uint32_t divisor)
{
    if (reg32(DX) >= divisor)
        arith_fault(!divisor);
    uint64_t n = (uint64_t)reg32(DX) << 32 | reg32(AX);
    set32(AX, n / divisor);
    set32(DX, n % divisor);
}

/* A zero source sets ZF and leaves the destination unchanged. */
static inline uint32_t bit_scan(uint32_t src, uint32_t old, int reverse)
{
    ZF = !src;
    if (!src)
        return old;
    return reverse ? 31 - __builtin_clz(src) : __builtin_ctz(src);
}

static inline void str_movsd(int seg, int rep)
{
    uint16_t step = DF ? -4 : 4;
    for (unsigned count = rep ? wregs[CX] : 1; count; --count) {
        SetMemL(ES, wregs[DI], GetMemL(seg, wregs[SI]));
        wregs[SI] += step;
        wregs[DI] += step;
    }
    if (rep)
        wregs[CX] = 0;
}

static inline void str_stosd(int seg, int rep)
{
    (void)seg;
    uint16_t step = DF ? -4 : 4;
    for (unsigned count = rep ? wregs[CX] : 1; count; --count) {
        SetMemL(ES, wregs[DI], reg32(AX));
        wregs[DI] += step;
    }
    if (rep)
        wregs[CX] = 0;
}

static inline void str_lodsd(int seg, int rep)
{
    uint16_t step = DF ? -4 : 4;
    for (unsigned count = rep ? wregs[CX] : 1; count; --count) {
        set32(AX, GetMemL(seg, wregs[SI]));
        wregs[SI] += step;
    }
    if (rep)
        wregs[CX] = 0;
}

static inline void string_compare32(int seg, int rep, int scan)
{
    uint16_t step = DF ? -4 : 4;
    unsigned count = rep ? wregs[CX] : 1;
    if (!count)
        return;
    uint32_t left = reg32(AX), right;
    do {
        if (!scan) {
            left = GetMemL(seg, wregs[SI]);
            wregs[SI] += step;
        }
        right = GetMemL(ES, wregs[DI]);
        wregs[DI] += step;
        --count;
    } while (count && ((left == right) == (rep == 1)));
    sub32(left, right, 0);
    if (rep)
        wregs[CX] = count;
}

static inline void str_cmpsd(int seg, int rep) { string_compare32(seg, rep, 0); }
static inline void str_scasd(int seg, int rep) { string_compare32(seg, rep, 1); }

#endif
