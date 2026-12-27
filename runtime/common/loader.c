/* DOS process startup for the statically translated compiler. */
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "cpu.h"

uint8_t mem[1 << 20];
uint16_t wregs[8], sregs[4], ip;
uint16_t high_words[4];
int CF, PF, AF, ZF, SF, TF, IF, DF, OF;

_Noreturn void tpc_trap(const char *reason, uint32_t site)
{
    fprintf(stderr, "stado: %s at %04x:%04x (site 0x%x)\n"
            "AX=%04x BX=%04x CX=%04x DX=%04x SI=%04x DI=%04x BP=%04x "
            "SP=%04x DS=%04x ES=%04x SS=%04x FLAGS=%04x\n",
            reason, sregs[CS], ip, site, wregs[AX], wregs[BX], wregs[CX],
            wregs[DX], wregs[SI], wregs[DI], wregs[BP], wregs[SP],
            sregs[DS], sregs[ES], sregs[SS], CompressFlags());
    exit(125);
}

enum {
    DOS_TOP = 0xa000,
    ENV_SEG = TPC_PSP - 6,
    PSP_BASE = TPC_PSP * 16,
    IMAGE_BASE = TPC_LOAD * 16
};

_Static_assert(IMAGE_BASE == PSP_BASE + 256, "MZ image must follow the PSP");

/* The preceding paragraph holds the memory control block for each allocation. */
static void allocation(uint16_t seg, uint16_t end)
{
    unsigned addr = (seg - 1u) * 16;
    mem[addr] = end == DOS_TOP ? 'Z' : 'M';
    SetMemAbsW(addr + 1, TPC_PSP);
    SetMemAbsW(addr + 3, end - seg);
}

/* DOS supplies two space-padded 8.3 file control blocks as well as the
   original command tail. A slash separates compiler switches. */
static const char *default_fcb(uint8_t *fcb, const char *arg)
{
    const char *separators = " \t,;=/";
    arg += strspn(arg, separators);
    memset(fcb + 1, ' ', 11);
    if (*arg && arg[1] == ':') {
        unsigned drive = (unsigned char)*arg | 32u;
        if (drive >= 'a' && drive <= 'z')
            fcb[0] = drive - 'a' + 1;
        arg += 2;
    }
    unsigned pos = 1, end = 9;
    while (*arg && !strchr(separators, *arg)) {
        unsigned char c = *arg++;
        if (c == '.') {
            pos = 9;
            end = 12;
        } else if (c == '*') {
            while (pos < end)
                fcb[pos++] = '?';
        } else if (pos < end) {
            fcb[pos++] = c >= 'a' && c <= 'z' ? c - 32 : c;
        }
    }
    return arg;
}

static void init_psp(int argc, char **argv)
{
    /* Double NUL, number of extra strings (word), then the executable path.
       The compiler finds its own library on D: while sources live on C:. */
    static const char env[] = "PATH=C:\\\0\0\1\0D:\\TPC.EXE";
    _Static_assert(sizeof env <= (TPC_PSP - 1 - ENV_SEG) * 16, "environment size");
    allocation(ENV_SEG, TPC_PSP - 1);
    memcpy(mem + ENV_SEG * 16, env, sizeof env);
    allocation(TPC_PSP, DOS_TOP);
    uint8_t *psp = mem + PSP_BASE;
    SetMemAbsW(PSP_BASE, 0x20cd); /* INT 20h */
    SetMemAbsW(PSP_BASE + 2, DOS_TOP);
    /* CALL 5: f01d:fef0 wraps to physical 000c0. */
    SetMemAbsW(0xc0, 0x21cd);
    psp[5] = 0x9a;
    SetMemAbsW(PSP_BASE + 6, 0xfef0);
    SetMemAbsW(PSP_BASE + 8, 0xf01d);
    memcpy(psp + 0x0a, mem + 4 * 0x22, 12);
    SetMemAbsW(PSP_BASE + 0x16, 0xfffe); /* no parent */
    SetMemAbsW(PSP_BASE + 0x2c, ENV_SEG);
    SetMemAbsW(PSP_BASE + 0x50, 0x21cd);
    psp[0x52] = 0xcb; /* RETF */

    char *tail = (char *)psp + 0x81;
    size_t len = 0;
    for (int i = 1; i < argc; ++i) {
        size_t n = strlen(argv[i]);
        if (n + (i > 1) > 126 - len)
            tpc_trap("DOS command tail exceeds 126 bytes", 0);
        if (i > 1)
            tail[len++] = ' ';
        memcpy(tail + len, argv[i], n);
        len += n;
    }
    /* The zero-filled PSP terminates the tail until we install the DOS CR. */
    const char *second = default_fcb(psp + 0x5c, tail);
    default_fcb(psp + 0x6c, second);
    psp[0x80] = len;
    tail[len] = '\r';
}

#ifdef STADO_COMPANION
#include <setjmp.h>
#include <strings.h>
extern const uint8_t other_image[];
extern const size_t other_image_size;
extern const uint16_t other_cs, other_ip, other_ss, other_sp;
extern void other_run(void);
static jmp_buf restart;
static char tail[127];
static int secondary;
#endif

/* The Borland exec loader receives two far pointers, to the filename and
   the length-prefixed command tail. Only statically linked images can run. */
void dos_overlay(void)
{
#ifdef STADO_COMPANION
    unsigned sp = wregs[SP];
    unsigned name = cpu_address(GetMemW(SS, sp + 2), GetMemW(SS, sp));
    unsigned args = cpu_address(GetMemW(SS, sp + 6), GetMemW(SS, sp + 4));
    char file[128];
    char *base = file;
    for (unsigned i = 0; i < sizeof file; ++i) {
        file[i] = GetMemAbsB(name+i);
        if (file[i] == ':' || file[i] == '\\' || file[i] == '/')
            base = file+i+1;
        if (file[i])
            continue;
        if (strcasecmp(base, STADO_PRIMARY) && strcasecmp(base, STADO_COMPANION))
            break;
        unsigned len = GetMemAbsB(args);
        if (len >= sizeof tail)
            break;
        for (unsigned j = 0; j < len; ++j)
            tail[j] = GetMemAbsB(args+j+1);
        tail[len] = 0;
        secondary = !strcasecmp(base, STADO_COMPANION);
        longjmp(restart, 1);
    }
#else
    fputs("stado: DOS program replacement requires --companion\n", stderr);
#endif
    wregs[AX] = 0xffff;
}

static void load(int argc, char **argv, const uint8_t *image, size_t size,
                 uint16_t cs, uint16_t ss, uint16_t start, uint16_t sp)
{
    /* The generator already applied MZ fixups, including CS and SS. */
    sregs[CS] = cs;
    sregs[SS] = ss;
    sregs[DS] = sregs[ES] = TPC_PSP;
    ip = wregs[SI] = start;
    wregs[SP] = wregs[DI] = sp;
    wregs[DX] = TPC_PSP;
    wregs[CX] = 0x7309;
    wregs[BP] = 0x091c;
    IF = 1;

    unsigned entry = 16u * cs + start;
    unsigned stack = 16u * ss + (uint16_t)(sp - 2);
    if (size > DOS_TOP * 16u - IMAGE_BASE ||
        entry - IMAGE_BASE >= size ||
        stack < IMAGE_BASE || stack + 2 > DOS_TOP * 16u)
        tpc_trap("invalid MZ image, entry point or stack", 0);
    memcpy(mem + IMAGE_BASE, image, size);

    /* Default interrupt vectors are distinct 0000:00nn service addresses. */
    for (unsigned n = 0; n < 256; ++n) {
        SetMemAbsW(4 * n, n);
        SetMemAbsW(4 * n + 2, 0);
    }
    /* INT 1 to 4 only return. As on a PC, they have a segment: Borland's
       fclose(NULL) sees from that of INT 4 that address 0 holds no file. */
    mem[DUMMY_SEG * 16 + DUMMY_OFF] = 0xcf;
    for (unsigned n = 1; n <= 4; ++n) {
        SetMemAbsW(4 * n, DUMMY_OFF);
        SetMemAbsW(4 * n + 2, DUMMY_SEG);
    }
    SetMemAbsW(0x413, DOS_TOP / 64); /* conventional KiB */
    init_psp(argc, argv);
}

int main(int argc, char **argv)
{
    load(argc, argv, tpc_image, tpc_image_size, tpc_cs, tpc_ss, tpc_ip, tpc_sp);
    dos_init(argc, argv);
#ifdef STADO_COMPANION
    if (setjmp(restart)) {
        /* Preserve the BIOS data area, video RAM, palette and open handles. */
        memset(mem + ENV_SEG * 16, 0, (DOS_TOP - ENV_SEG) * 16);
        memset(wregs, 0, sizeof wregs);
        memset(high_words, 0, sizeof high_words);
        CF = PF = AF = ZF = SF = TF = DF = OF = 0;
        dta_seg = TPC_PSP;
        dta_off = 0x80;
        char *args[] = {NULL, tail, NULL};
        if (secondary) {
            load(2, args, other_image, other_image_size, other_cs, other_ss, other_ip, other_sp);
            other_run();
            tpc_trap("companion returned without DOS termination", 0);
        }
        load(2, args, tpc_image, tpc_image_size, tpc_cs, tpc_ss, tpc_ip, tpc_sp);
    }
#endif
    tpc_run();
    tpc_trap("compiler returned without DOS termination", 0);
}
