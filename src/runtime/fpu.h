#ifndef STADO_FPU_H
#define STADO_FPU_H

/* x87 support. Generated code includes this only for images that compute
   with x87. Each guest instruction runs on the host x87 with its original
   opcode and the complete guest state, so results, tags, condition codes and
   exception flags need no model of their own. */
#include "cpu.h"

/* The 32-bit protected-mode FNSAVE layout, as used in long mode. Its last
   instruction and operand pointers belong to the host; guest pointers are
   kept separately. */
struct fpu_state {
    uint32_t control, status, tag, host_pointers[4];
    uint8_t st[8][10];
};
_Static_assert(sizeof(struct fpu_state) == 108, "FNSAVE layout");

extern struct fpu_state fpu;
extern uint16_t fpu_operand[5];   /* the memory operand, up to 80 bits */
extern uint16_t fpu_host_control;
extern uint16_t fpu_opcode;
extern uint32_t fpu_ip, fpu_dp;   /* 20-bit guest addresses */

void fpu_init(void);
_Noreturn void fpu_exception(void);
void fpu_fninit(void);
void fpu_fnclex(void);
void fpu_fldcw(uint16_t control);
void fpu_fnstenv(unsigned seg, uint16_t off);
void fpu_fldenv(unsigned seg, uint16_t off);
void fpu_fnsave(unsigned seg, uint16_t off);
void fpu_frstor(unsigned seg, uint16_t off);
void fpu_shortcut(uint8_t function);

/* Execute one instruction given as comma-separated bytes. A memory operand is
   [RAX], ModR/M 00 reg 000. FNSAVE never raises a pending exception and leaves
   the host stack empty; only the control word needs restoring. */
#define FPU_HOST_BYTES(...) #__VA_ARGS__
#define FPU_HOST(...)                                                        \
    __asm__ volatile("fnstcw %1\n\tfrstor %0\n\t"                            \
        ".byte " FPU_HOST_BYTES(__VA_ARGS__) "\n\tfnsave %0\n\tfldcw %1"     \
        : "+m"(fpu), "+m"(fpu_host_control) : "a"(fpu_operand)               \
        : "memory", "st", "st(1)", "st(2)", "st(3)", "st(4)", "st(5)",       \
          "st(6)", "st(7)")

static inline uint16_t fpu_fnstcw(void) { return fpu.control; }
static inline uint16_t fpu_fnstsw(void) { return fpu.status; }

/* Waiting instructions report an unmasked exception left by an earlier one. */
static inline void fpu_wait(void)
{
    if (fpu.status & 0x80)
        fpu_exception();
}

/* IP is already past the instruction, whose x87 encoding has LEN bytes. */
static inline void fpu_begin(uint16_t fop, unsigned len)
{
    fpu_wait();
    fpu_opcode = fop;
    fpu_ip = cpu_address(sregs[CS], ip - len);
}

/* Go through the word accessors: the image may need their video hooks. */
static inline void fpu_load(unsigned seg, uint16_t off, unsigned size)
{
    fpu_dp = cpu_address(sregs[seg], off);
    for (unsigned i = 0; i < size / 2; ++i)
        fpu_operand[i] = GetMemW(seg, off + 2 * i);
}

static inline void fpu_store(unsigned seg, uint16_t off, unsigned size)
{
    fpu_dp = cpu_address(sregs[seg], off);
    /* An unmasked exception other than precision suppresses the store. */
    if (fpu.status & ~fpu.control & 0x1f)
        return;
    for (unsigned i = 0; i < size / 2; ++i)
        SetMemW(seg, off + 2 * i, fpu_operand[i]);
}

#endif
