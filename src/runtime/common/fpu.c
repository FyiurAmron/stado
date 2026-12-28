#include "fpu.h"

#include <string.h>

struct fpu_state fpu;
uint16_t fpu_operand[5], fpu_host_control, fpu_opcode;
uint32_t fpu_ip, fpu_dp;

/* Called on entry to an image that uses x87. BIOS leaves a present
   coprocessor initialized and reports it in the equipment word. */
void fpu_init(void)
{
    memset(&fpu, 0, sizeof fpu);
    fpu_fninit();
    SetMemAbsW(0x410, GetMemAbsW(0x410) | 2);
}

/* A PC reports this through IRQ 13 and INT 2. Handlers can resume the waiting
   instruction, which is no block entry here. Stop with a diagnostic instead. */
_Noreturn void fpu_exception(void)
{
    static const char *const names[] = {
        "invalid operation", "denormal operand", "division by zero",
        "overflow", "underflow", "inexact result",
    };
    static char reason[64] = "unmasked x87 exception: ";
    unsigned pending = fpu.status & ~fpu.control & 0x3f;
    strcat(reason, pending & 1 && fpu.status & 0x40 ? "stack fault"
                   : pending ? names[__builtin_ctz(pending)] : "unknown");
    tpc_trap(reason, (sregs[CS] - TPC_LOAD) * 16u + ip);
}

/* Let the host derive the summary bits and tags after a control change. */
static void normalize(void)
{
    FPU_HOST(0x90);
}

void fpu_fninit(void)
{
    fpu.control = 0x37f;
    fpu.status = 0;
    fpu.tag = 0xffff;
    fpu_ip = fpu_dp = fpu_opcode = 0;
}

void fpu_fnclex(void)
{
    fpu.status &= 0x7f00;
}

void fpu_fldcw(uint16_t control)
{
    fpu.control = control;
    normalize();
}

/* 16-bit real-mode layout: 20-bit pointers with the opcode in the middle. */
void fpu_fnstenv(unsigned seg, uint16_t off)
{
    const uint16_t env[7] = {
        fpu.control, fpu.status, fpu.tag,
        fpu_ip, (fpu_ip >> 16 << 12) | fpu_opcode,
        fpu_dp, fpu_dp >> 16 << 12,
    };
    for (unsigned i = 0; i < 7; ++i)
        SetMemW(seg, off + 2 * i, env[i]);
    fpu.control |= 0x3f;
    fpu.status &= 0x7f7f;
}

static void load_environment(unsigned seg, uint16_t off)
{
    fpu.control = GetMemW(seg, off);
    fpu.status = GetMemW(seg, off + 2);
    fpu.tag = GetMemW(seg, off + 4);
    uint16_t high = GetMemW(seg, off + 8);
    fpu_ip = GetMemW(seg, off + 6) | (uint32_t)(high >> 12) << 16;
    fpu_opcode = high & 0x7ff;
    fpu_dp = GetMemW(seg, off + 10) | (uint32_t)(GetMemW(seg, off + 12) >> 12) << 16;
}

void fpu_fldenv(unsigned seg, uint16_t off)
{
    /* Registers are saved relative to the top of stack, tags are not. Keep
       the physical registers in place when the new status moves the top. */
    unsigned shift = fpu.status >> 11;
    uint8_t old[8][10];
    memcpy(old, fpu.st, sizeof old);
    load_environment(seg, off);
    shift = (fpu.status >> 11) - shift;
    for (unsigned i = 0; i < 8; ++i)
        memcpy(fpu.st[i], old[(i + shift) & 7], sizeof old[i]);
    normalize();
}

void fpu_fnsave(unsigned seg, uint16_t off)
{
    fpu_fnstenv(seg, off);
    for (unsigned i = 0; i < sizeof fpu.st; ++i)
        SetMemB(seg, off + 14 + i, fpu.st[i / 10][i % 10]);
    fpu_fninit();
}

void fpu_frstor(unsigned seg, uint16_t off)
{
    load_environment(seg, off);
    for (unsigned i = 0; i < sizeof fpu.st; ++i)
        fpu.st[i / 10][i % 10] = GetMemB(seg, off + 14 + i);
    normalize();
}

/* Borland's INT 3Eh functions. This follows the handler that its runtime
   installs when a coprocessor is present, instruction by instruction: the
   order of operations determines the last bit of the result, and the handling
   of special operands is observable. Tests compare it with that handler. */
#define OP(esc, modrm) do {                                                  \
    fpu_wait();                                                              \
    FPU_HOST(esc, modrm);                                                    \
} while (0)

enum { C0 = 0x100, C1 = 0x200, C2 = 0x400, C3 = 0x4000 };

static const uint16_t pi_4[5] = {0xc235, 0x2168, 0xdaa2, 0xc90f, 0x3ffe};
static const uint16_t pi_2[5] = {0xc235, 0x2168, 0xdaa2, 0xc90f, 0x3fff};
static const uint16_t sqrt_2[5] = {0x6485, 0xf9de, 0xf333, 0xb504, 0x3fff};
static const uint32_t trig_nan = 0xffc04200, log_nan = 0xffc04800;
static const uint32_t half = 0x3f000000, infinity = 0x7f800000;

static void load80(const uint16_t *value)
{
    memcpy(fpu_operand, value, 10);
    OP(0xdb, 0x28);
}

static void load32(uint32_t value)
{
    memcpy(fpu_operand, &value, sizeof value);
    OP(0xd9, 0x00);
}

static uint16_t examine(void)
{
    OP(0xd9, 0xe5); /* FXAM */
    fpu_wait();
    return fpu.status;
}

static void trig(uint8_t function)
{
    uint16_t sw = examine();
    if (!(sw & C0) && sw & C3) { /* zero or denormal */
        if (function == 0xee) {
            OP(0xdd, 0xd8); /* FSTP ST(0) */
            OP(0xd9, 0xe8); /* FLD1 */
        }
        return;
    }
    if (sw & C0) {
        if (!(sw & C3) && sw & C2) { /* infinity */
            OP(0xdd, 0xd8);
            load32(trig_nan);
            OP(0xd9, 0xe4); /* FTST */
        }
        return;
    }
    OP(0xd9, 0xe1); /* FABS */
    load80(pi_4);
    OP(0xd9, 0xc9); /* FXCH */
    OP(0xd9, 0xf8); /* FPREM */
    int negate = (sw & C1) != 0;
    sw = fpu.status;
    if (sw & C2) { /* incomplete reduction */
        OP(0xde, 0xd9); /* FCOMPP */
        load32(trig_nan);
        OP(0xd9, 0xe4);
        return;
    }
    unsigned octant = (sw & C0 ? 4 : 0) | (sw & C3 ? 2 : 0) | (sw & C1 ? 1 : 0);
    if (function == 0xee) {
        octant = (octant + 2) & 7;
        negate = 0;
    }
    if (octant & 1)
        OP(0xde, 0xe9); /* FSUBP: pi/4 - x */
    else
        OP(0xdd, 0xd9); /* FSTP ST(1) */
    OP(0xd9, 0xf2); /* FPTAN */
    int exchange = (octant & 3) == 1 || (octant & 3) == 2;
    if (function == 0xf0) {
        if ((octant >> 1 & 1) ^ negate)
            OP(0xd9, 0xe0); /* FCHS */
        if (exchange) {
            OP(0xd9, 0xc9);
            OP(0xd9, 0xe4);
            fpu_wait();
            if (fpu.status & C3) {
                OP(0xde, 0xd9);
                load32(infinity);
                return;
            }
        }
        OP(0xde, 0xf9); /* FDIVP */
        return;
    }
    if (exchange)
        OP(0xd9, 0xc9);
    OP(0xd9, 0xc1); /* FLD ST(1) */
    OP(0xd8, 0xc8); /* FMUL ST(0) */
    OP(0xd9, 0xc9);
    OP(0xd8, 0xc8);
    OP(0xde, 0xc1); /* FADDP */
    OP(0xd9, 0xfa); /* FSQRT */
    if ((octant >> 2) ^ negate)
        OP(0xd9, 0xe0);
    OP(0xde, 0xf9);
}

static void arctangent(void)
{
    uint16_t sw = examine();
    int negate = (sw & C1) != 0;
    if (sw & C0) {
        if (sw & C3 || !(sw & C2)) /* empty or NaN */
            return;
        OP(0xdd, 0xd8);
        load80(pi_2);
    } else if (sw & C3) {
        return;
    } else {
        OP(0xd9, 0xe1);
        OP(0xd9, 0xe8);
        OP(0xd8, 0xd1); /* FCOM ST(1) */
        fpu_wait();
        sw = fpu.status;
        if (sw & C3) {
            OP(0xde, 0xd9);
            load80(pi_4);
        } else {
            if (sw & C0)
                OP(0xd9, 0xc9);
            OP(0xd9, 0xf3); /* FPATAN */
            if (sw & C0) {
                load80(pi_2);
                OP(0xde, 0xe9);
                negate = !negate;
            }
        }
    }
    if (negate)
        OP(0xd9, 0xe0);
}

static void logarithm(uint8_t function)
{
    if (function == 0xf4)
        OP(0xd9, 0xed); /* FLDLN2 */
    else if (function == 0xf6)
        OP(0xd9, 0xe8); /* FLD1 */
    else
        OP(0xd9, 0xec); /* FLDLG2 */
    OP(0xd9, 0xc9);
    uint16_t sw = examine();
    int invalid = 0;
    if (sw & C0) {
        if (!(sw & C3)) {
            OP(0xdd, 0xd9);
            if (sw & C2) {
                /* The original also drops the caller's next register when the
                   operand is infinite. */
                OP(0xdd, 0xd9);
                if (!(sw & C1))
                    return;
                invalid = 1;
            }
        }
    } else if (sw & (C1 | C3)) { /* zero, denormal or negative */
        OP(0xdd, 0xd8);
        invalid = 1;
    } else {
        OP(0xd9, 0xc0);
        OP(0xdb, 0x38); /* FSTP m80 */
        fpu_wait();
        if (fpu_operand[4] == 0x3fff && fpu_operand[3] == 0x8000) {
            OP(0xd9, 0xe8);
            OP(0xde, 0xe9);
            OP(0xd9, 0xf9); /* FYL2XP1 */
        } else {
            OP(0xd9, 0xf1); /* FYL2X */
        }
        return;
    }
    if (invalid) {
        OP(0xdd, 0xd8);
        load32(log_nan);
    }
    OP(0xd9, 0xe4);
}

static void exponential(uint8_t function)
{
    int scaled = function != 0xfc;
    if (scaled) {
        if (function == 0xfa)
            OP(0xd9, 0xea); /* FLDL2E */
        else
            OP(0xd9, 0xe9); /* FLDL2T */
        OP(0xd9, 0xc9);
    }
    uint16_t sw = examine();
    if (scaled)
        OP(0xd9, 0xc9);
    if (!(sw & C0) && sw & C3) { /* zero or denormal */
        OP(0xdd, 0xd8);
        if (scaled)
            OP(0xdd, 0xd8);
        OP(0xd9, 0xe8);
        return;
    }
    if (sw & C0) {
        if (scaled)
            OP(0xdd, 0xd8);
        if (sw & C3 || !(sw & C2)) { /* empty or NaN */
            OP(0xd9, 0xe4);
            return;
        }
        OP(0xdd, 0xd8);
        load32(infinity);
    } else {
        if (scaled)
            OP(0xde, 0xc9); /* FMULP */
        OP(0xd9, 0xe1);
        memcpy(fpu_operand, &half, sizeof half);
        OP(0xd8, 0x10); /* FCOM m32 */
        fpu_wait();
        if (fpu.status & (C0 | C3)) {
            OP(0xd9, 0xf0); /* F2XM1 */
            OP(0xd9, 0xe8);
            OP(0xde, 0xc1);
        } else {
            /* Split off n/2, where n = trunc(2x). The original leaves full
               precision and rounding to nearest in the control word. */
            OP(0xd9, 0xe8);
            OP(0xd9, 0xc1);
            fpu_wait();
            uint16_t control = fpu.control | 0xf00;
            OP(0xd9, 0xfd); /* FSCALE */
            fpu_wait();
            fpu_fldcw(control);
            OP(0xd9, 0xfc); /* FRNDINT */
            fpu_wait();
            fpu_fldcw(control & 0xf3ff);
            OP(0xdf, 0x10); /* FIST m16 */
            uint16_t count = fpu_operand[0];
            OP(0xd9, 0xc9);
            OP(0xd9, 0xe0);
            OP(0xd9, 0xc9);
            OP(0xd9, 0xfd);
            OP(0xdd, 0xd9);
            OP(0xde, 0xe9);
            OP(0xd9, 0xf0);
            OP(0xd9, 0xe8);
            OP(0xde, 0xc1);
            if (count & 1) {
                load80(sqrt_2);
                OP(0xde, 0xc9);
            }
            fpu_operand[0] = count >> 1;
            OP(0xdf, 0x00); /* FILD m16 */
            OP(0xd9, 0xc9);
            OP(0xd9, 0xfd);
            OP(0xdd, 0xd9);
        }
    }
    if (sw & C1) {
        OP(0xd9, 0xe8);
        OP(0xde, 0xf1); /* FDIVRP: 1/x */
    }
}

void fpu_shortcut(uint8_t function)
{
    fpu_wait();
    if (function <= 0xf0)
        trig(function);
    else if (function == 0xf2)
        arctangent();
    else if (function <= 0xf8)
        logarithm(function);
    else
        exponential(function);
}
