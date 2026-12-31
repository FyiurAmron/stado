/* x87 runtime against long double arithmetic and known encodings. Run with
   tests/runtime/runtime.sh. */
#include "fpu.h"
#include <assert.h>
#include <math.h>
#include <setjmp.h>
#include <stdio.h>
#include <string.h>

uint8_t mem[1 << 20];
uint16_t wregs[8], sregs[6], ip;
uint16_t high_words[8], flags_high;
int CF, AF, ZF, SF, TF, IF, DF, OF;
uint8_t parity_byte = 1;
static jmp_buf trapped;
static char trap_reason[64];

void video_write(unsigned cell, uint16_t value) { (void)cell; (void)value; }

_Noreturn void tpc_trap(const char *reason, uint32_t site)
{
    (void)site;
    snprintf(trap_reason, sizeof trap_reason, "%s", reason);
    longjmp(trapped, 1);
}

#define EXEC(...) do { fpu_begin(0, 2); FPU_HOST(__VA_ARGS__); } while (0)

enum { DATA = 0x100 };

static void put(const void *value, unsigned size) { memcpy(mem + 0x20000 + DATA, value, size); }
static void get(void *value, unsigned size) { memcpy(value, mem + 0x20000 + DATA, size); }

static void push(long double v)
{
    put(&v, 10);
    fpu_begin(0, 2);
    fpu_load(DS, DATA, 10);
    FPU_HOST(0xdb, 0x28);
}

static long double pop(void)
{
    long double v = 0;
    fpu_begin(0, 2);
    FPU_HOST(0xdb, 0x38);
    fpu_store(DS, DATA, 10);
    get(&v, 10);
    return v;
}

static int same(long double a, long double b) { return !memcmp(&a, &b, 10); }
static unsigned top(void) { return fpu.status >> 11 & 7; }

/* The host must see an empty stack and its own control word at any time. */
static void host_clean(void)
{
    struct { uint32_t control, status, tag, rest[4]; } env;
    __asm__ volatile("fnstenv %0; fldenv %0" : "+m"(env));
    assert((uint16_t)env.control == 0x37f && (uint16_t)env.tag == 0xffff);
}

/* Reversed and popping forms, from raw encodings: A in ST1, B in ST0. */
#define BINARY(esc, modrm, expected, pops) do {                              \
    fpu_fninit();                                                            \
    push(a);                                                                 \
    push(b);                                                                 \
    EXEC(esc, modrm);                                                        \
    if (!(pops) && (esc) == 0xdc)                                            \
        EXEC(0xdd, 0xd8);                                                    \
    long double e_ = (expected);                                             \
    assert(same(pop(), e_));                                                 \
    assert(top() == ((pops) || (esc) == 0xdc ? 0 : 7));                      \
    host_clean();                                                            \
} while (0)

static void arithmetic(void)
{
    static const long double values[] = {1, -3, 0.1L, 1e4000L, -7e-4900L, 0x1p63L, 12345.678L};
    enum { N = sizeof values / sizeof *values };
    for (unsigned i = 0; i < N * N; ++i) {
        volatile long double a = values[i / N], b = values[i % N];
        BINARY(0xd8, 0xc1, b + a, 0);
        BINARY(0xd8, 0xc9, b * a, 0);
        BINARY(0xd8, 0xe1, b - a, 0);
        BINARY(0xd8, 0xe9, a - b, 0);
        BINARY(0xd8, 0xf1, b / a, 0);
        BINARY(0xd8, 0xf9, a / b, 0);
        BINARY(0xdc, 0xe1, b - a, 0);
        BINARY(0xdc, 0xe9, a - b, 0);
        BINARY(0xdc, 0xf1, b / a, 0);
        BINARY(0xdc, 0xf9, a / b, 0);
        BINARY(0xde, 0xe1, b - a, 1);
        BINARY(0xde, 0xe9, a - b, 1);
        BINARY(0xde, 0xf1, b / a, 1);
        BINARY(0xde, 0xf9, a / b, 1);
    }
}

static void memory(void)
{
    fpu_fninit();
    int16_t word = -1234;
    put(&word, 2);
    fpu_begin(0, 4);
    fpu_load(DS, DATA, 2);
    FPU_HOST(0xdf, 0x00);
    assert(same(pop(), -1234));
    int64_t quad = INT64_MIN + 1;
    put(&quad, 8);
    fpu_begin(0, 4);
    fpu_load(DS, DATA, 8);
    FPU_HOST(0xdf, 0x28);
    assert(same(pop(), (long double)quad));

    /* Rounding control: -2.5 to integer. */
    static const struct { uint16_t control; int32_t value; } rounding[] = {
        {0x37f, -2}, {0x77f, -3}, {0xb7f, -2}, {0xf7f, -2},
    };
    for (unsigned i = 0; i < 4; ++i) {
        fpu_fldcw(rounding[i].control);
        push(-2.5L);
        fpu_begin(0, 2);
        FPU_HOST(0xdb, 0x18);
        fpu_store(DS, DATA, 4);
        int32_t got;
        get(&got, 4);
        assert(got == rounding[i].value);
    }
    /* Precision control rounds arithmetic, not loads. */
    fpu_fldcw(0x07f);
    push(1);
    push(3);
    EXEC(0xde, 0xf9);
    volatile float single = 1.0f / 3.0f;
    assert(same(pop(), single));
    fpu_fldcw(0x27f);
    push(1);
    push(3);
    EXEC(0xde, 0xf9);
    volatile double wide = 1.0 / 3.0;
    assert(same(pop(), wide));

    /* Packed BCD, and an operand wrapping at the end of its segment. */
    fpu_fninit();
    push(-123456789012345678.0L);
    fpu_begin(0, 2);
    FPU_HOST(0xdf, 0x30);
    fpu_store(DS, 0xfffc, 10);
    static const uint8_t digits[10] = {0x78, 0x56, 0x34, 0x12, 0x90, 0x78, 0x56, 0x34, 0x12, 0x80};
    for (unsigned i = 0; i < 10; ++i)
        assert(GetMemB(DS, 0xfffc + i) == digits[i]);
    fpu_begin(0, 2);
    fpu_load(DS, 0xfffc, 10);
    FPU_HOST(0xdf, 0x20);
    assert(same(pop(), -123456789012345678.0L));
    assert(fpu_dp == 0x20000 + DATA);
}

static void status(void)
{
    /* Startup probes: FNSTCW, and 387 infinities that compare unequal. */
    mem[0x410] = 0x21;
    fpu_init();
    assert(mem[0x410] == 0x23 && fpu_fnstcw() == 0x37f && !fpu_fnstsw());
    push(INFINITY);
    push(-INFINITY);
    EXEC(0xde, 0xd9);
    assert((fpu_fnstsw() & 0x4500) == 0x100 && !(fpu_fnstsw() & 0x3800));
    push(2);
    push(2);
    EXEC(0xd8, 0xd1);
    assert((fpu_fnstsw() & 0x4500) == 0x4000);
    EXEC(0xd9, 0xe5); /* FXAM: positive normal */
    assert((fpu_fnstsw() & 0x4700) == 0x400);

    /* Masked responses: stack underflow and overflow set IE, SF and C1. */
    fpu_fninit();
    long double empty = pop();
    assert(isnan(empty) && (fpu_fnstsw() & 0x7f) == 0x41 && !(fpu_fnstsw() & 0x200));
    fpu_fninit();
    for (int i = 0; i < 9; ++i)
        EXEC(0xd9, 0xe8);
    assert((fpu_fnstsw() & 0x27f) == 0x241 && isnan(pop()));
    fpu_fnclex();
    assert(!(fpu_fnstsw() & 0x80ff));

    /* An unmasked exception waits for the next waiting instruction, and
       FNCLEX can discard it. The divisor stays on the stack. */
    fpu_fninit();
    fpu_fldcw(0x1332);
    assert(fpu_fnstcw() == 0x1372);
    for (int clear = 0; clear < 2; ++clear) {
        push(1);
        EXEC(0xd9, 0xee);
        EXEC(0xd8, 0xf9);
        assert((fpu_fnstsw() & 0x8084) == 0x8084);
        host_clean();
        if (clear)
            fpu_fnclex();
        if (!setjmp(trapped)) {
            fpu_wait();
            assert(clear);
            assert(same(pop(), 0) && same(pop(), 1));
        } else {
            assert(!clear && strstr(trap_reason, "division by zero"));
            fpu_fninit();
            fpu_fldcw(0x1332);
        }
    }
    /* A suppressed store leaves memory and the stack alone. */
    push(1e300L);
    memset(mem + 0x20000 + DATA, 0x55, 4);
    fpu_begin(0, 2);
    FPU_HOST(0xd9, 0x18);
    fpu_store(DS, DATA, 4);
    assert(mem[0x20000 + DATA] == 0x55 && top() == 7);
    fpu_fnclex();
    assert(same(pop(), 1e300L));
}

static void environment(void)
{
    fpu_fninit();
    push(1);
    push(2);
    push(3);
    sregs[CS] = 0xabcd;
    ip = 0x1236;
    fpu_begin(0x1c1, 2);
    FPU_HOST(0xd8, 0xc1); /* 5 */
    fpu_dp = 0xfedcb;
    fpu_fnstenv(DS, 0x200);
    static const uint16_t env[7] = {0x37f, 0x2800, 0x03ff, 0xcf04, 0xa1c1, 0xedcb, 0xf000};
    for (unsigned i = 0; i < 7; ++i)
        assert(GetMemW(DS, 0x200 + 2 * i) == env[i]);

    fpu_fnsave(DS, 0x300);
    assert(fpu_fnstcw() == 0x37f && !fpu_fnstsw() && (uint16_t)fpu.tag == 0xffff);
    long double v = 0;
    memcpy(&v, mem + 0x20000 + 0x30e, 10);
    assert(same(v, 5));
    fpu_frstor(DS, 0x300);
    assert(fpu_ip == 0xacf04 && fpu_dp == 0xfedcb && fpu_opcode == 0x1c1);
    assert(same(pop(), 5) && same(pop(), 2) && same(pop(), 1) && !fpu_fnstsw());

    /* FLDENV moves the top but not the physical registers. */
    fpu_fninit();
    push(1);
    push(2);
    fpu_fnstenv(DS, 0x200);
    SetMemW(DS, 0x202, 7 << 11);
    fpu_fldenv(DS, 0x200);
    assert(same(pop(), 1));
}

static long double call(uint8_t function, long double x)
{
    fpu_fninit();
    push(42);
    push(x);
    fpu_shortcut(function);
    long double y = pop();
    assert(same(pop(), 42) && !(fpu_fnstsw() & 0x3841));
    host_clean();
    return y;
}

static void shortcuts(void)
{
    static long double (*const reference[])(long double) = {
        sinl, cosl, tanl, atanl, logl, log2l, log10l, expl, exp2l, NULL,
    };
    static const long double values[] = {
        0.001L, 0.3L, 0.5L, 0.78L, 1, 1.00001L, 1.6L, 2.4L, 3, 3.9L, 4.7L, 5.5L, 6.2L, 20,
    };
    for (unsigned f = 0; f < 10; ++f)
        for (unsigned i = 0; i < 2 * sizeof values / sizeof *values; ++i) {
            long double x = values[i / 2];
            if (i & 1) {
                if (f >= 4 && f <= 6)
                    continue;
                x = -x;
            }
            long double y = call(0xec + 2 * f, x);
            long double e = reference[f] ? reference[f](x) : powl(10, x);
            assert(fabsl(y - e) <= 1e-17L * fmaxl(fabsl(e), 1));
        }
    assert(same(call(0xee, 0), 1) && same(call(0xfa, 0), 1));
    assert(same(call(0xfa, INFINITY), INFINITY) && same(call(0xfa, -INFINITY), 0));
    assert(same(call(0xf2, 0), 0) && same(call(0xf4, 1), 0));
}

int main(void)
{
    sregs[DS] = 0x2000;
    arithmetic();
    memory();
    status();
    environment();
    shortcuts();
    host_clean();
    puts("x87 arithmetic, memory, status, environment and INT 3Eh tests passed.");
}
