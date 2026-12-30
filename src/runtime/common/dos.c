#include "cpu.h"
#ifdef STADO_LE
#include "le.h"
#endif

#include <errno.h>
#include "host.h"
#include "backend.h"
#include "devices.h"
#include "vga.h"
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>

/* INT enters with IP already pointing past the instruction. */
static _Noreturn void interrupt_error(uint8_t n, const char *why)
{
    char reason[128];
    snprintf(reason, sizeof reason, "%s (INT %02Xh, AX=%04Xh, return site)",
             why, n, wregs[AX]);
    tpc_trap(reason, (sregs[CS] - TPC_LOAD) * 16u + ip);
}

static void put_byte(uint8_t n, uint8_t c)
{
    if (video_console(STDOUT_FILENO)) {
        video_teletype(c, n == 0x21);
        return;
    }
    ssize_t count;
    do {
        count = write(STDOUT_FILENO, &c, 1);
    } while (count < 0 && errno == EINTR);
    if (count != 1)
        interrupt_error(n, "console output failed");
}

static void put_text(const char *text)
{
    while (*text)
        put_byte(0x21, *text++);
}

static int pending = EOF;

static int bios_key(int peek);

/* The backend has the keys once there is a window or a guest INT 9 handler
   takes scan codes. While the mouse is in use, it separates them from its
   reports. */
static int backend_keys(void)
{
#ifdef STADO_SDL3
    /* SDL can supply scan codes even when stdin is redirected. */
    if (keyboard_hooked())
        return 1;
#endif
    return mouse_active() || (backend_window() && isatty(STDIN_FILENO));
}

/* DOS status on redirected stdin is always idle. */
int dos_key_ready(void)
{
    if (backend_keys())
        return bios_key(1) != EOF;
    return pending != EOF || host_input_ready();
}

/* DOS returns an extended key as two bytes, zero and the scan code. */
static int dos_key(void)
{
    int key = bios_key(0);
    if (key > 255 && !(key & 255)) {
        pending = key >> 8;
        key = 0;
    }
    return key;
}

static int read_key(void)
{
    if (pending != EOF || backend_keys())
        return dos_key();
    uint8_t c;
    ssize_t count;
    do {
        count = read(STDIN_FILENO, &c, 1);
    } while (count < 0 && errno == EINTR);
    if (!count)
        errno = 0;
    return count == 1 ? c : EOF;
}

/* Crt uses BIOS reads for both ReadKey and its own line editor. Keep
   DOS console and redirected-file calls independent of terminal mode. */
static int bios_key(int peek)
{
    static int after_cr;
    int key = pending;
    if (key != EOF) {
        if (!peek)
            pending = EOF;
        return key;
    }
    key = bios_buffer(peek);
    if (key != EOF)
        return key;
    if (peek)
        video_refresh();
    else
        video_present(); /* the read may block */
    if (keyboard_hooked())
        return EOF;
    key = backend_key(peek);
    bios_shift();
    if (key == EOF)
        return EOF;
    if (after_cr && key == '\n')
        key = backend_key(peek);
    after_cr = key == '\r';
    if (key == '\n')
        key = '\r';
    if (key == 127)
        key = 8;
    if (peek)
        pending = key;
    return key;
}

/* DOS and the BIOS wait for a key with interrupts enabled. Native code cannot
   call a guest handler, so return zero if one has to run first. It returns to
   0000:01nn, where dos_vector starts service nn again. */
enum { AGAIN = 0x100 };
static int interrupted;

static int key_wait(uint8_t n)
{
    while (irq_image && bios_key(1) == EOF) {
#ifdef STADO_LE
        (void)n;
        pm_idle();
#else
        sregs[CS] = 0;
        ip = AGAIN + n;
        set_if(1);
        interrupted = service_irq();
        if (interrupted)
            return 0;
#endif
        if (!wait_irq())
            break;
    }
    return 1;
}

/* DOS lets the user edit a line from CON, then hands it out in parts. Return
   zero if FD does not read from a window. */
int dos_line(int fd, uint16_t count)
{
    enum { LIMIT = 127 };
    static uint8_t line[LIMIT + 2];
    static unsigned size, taken;
    if (!backend_window() || !isatty(fd))
        return 0;
    while (!size || line[size - 1] != '\n') {
        if (!key_wait(0x21))
            return 1;
        uint8_t c = bios_key(0);
        if (c == '\r') {
            line[size++] = '\r';
            line[size++] = '\n';
            put_text("\r\n");
        } else if (c == 8 && size) {
            --size;
            put_text("\b \b");
        } else if (c >= ' ' && size < LIMIT) {
            line[size++] = c;
            put_byte(0x21, c);
        }
    }
    unsigned n = 0;
    while (n < count && taken < size)
#ifdef STADO_LE
        pm_write(DS, reg32(DX) + n++, 1, line[taken++]);
#else
        SetMemB(DS, wregs[DX] + n++, line[taken++]);
#endif
    if (taken == size)
        size = taken = 0;
    wregs[AX] = n;
    return 1;
}

static void dos_service(void)
{
    uint8_t ah = wregs[AX] >> 8;
    uint8_t dl = wregs[DX];

#ifndef STADO_LE
    /* DOS saves the caller's interrupt stack in the PSP. */
    if (ah < 0x6c && ah != 0x50 && ah != 0x51 && ah != 0x62 && ah != 0x64) {
        SetMemAbsW(TPC_PSP * 16u + 0x2e, wregs[SP]);
        SetMemAbsW(TPC_PSP * 16u + 0x30, sregs[SS]);
    }
#endif

    switch (ah) {
    case 0x00:
        exit(0);
    case 0x4c:
        exit(wregs[AX] & 0xff);
    case 0x07:
        if (key_wait(0x21))
            SetModRMRegB(0, dos_key());
        return;
    case 0x01:
    case 0x08:
        if (backend_keys() && !key_wait(0x21))
            return;
        SetModRMRegB(0, read_key());
        if (ah == 1)
            put_byte(0x21, wregs[AX]);
        return;
    case 0x02:
    case 0x06:
        if (ah == 6 && dl == 0xff) {
            int key = dos_key_ready() ? read_key() : EOF;
            ZF = key == EOF;
            SetModRMRegB(0, ZF ? 0 : key);
        } else {
            put_byte(0x21, dl);
            SetModRMRegB(0, dl);
        }
        return;
    case 0x09:
        for (unsigned i = 0; i < 65536; ++i) {
            uint8_t c = GetMemB(DS, wregs[DX] + i);
            if (c == '$') {
                SetModRMRegB(0, c);
                return;
            }
            put_byte(0x21, c);
        }
        interrupt_error(0x21, "unterminated DOS string");
    case 0x0c:
        if (sregs[CS] || ip < AGAIN) { /* not again */
            pending = EOF;
            while (bios_buffer(0) != EOF)
                ;
        }
        ah = wregs[AX];
        if (ah == 1 || (ah >= 6 && ah <= 8)) {
            SetModRMRegB(32, ah);
            dos_service();
            SetModRMRegB(32, 0x0c);
        }
        return;
    case 0x0b:
        SetModRMRegB(0, (video_graphics() ? bios_key(1) != EOF :
                         bios_buffer(1) != EOF || dos_key_ready()) ? 0xff : 0);
        return;
    default:
        if (!dos_files(ah) && !dos_paths(ah) && !dos_system(ah))
            interrupt_error(0x21, "unsupported DOS service");
    }
}

#ifdef STADO_LE
/* The extender invokes DOS without pushing a real-mode interrupt frame
   on the protected stack. Only forward services with a known pointer ABI. */
void pm_dos(void)
{
    switch (wregs[AX] >> 8) {
    case 0x25: case 0x35:
        pm_vector(wregs[AX] >> 8);
        return;
    case 0xff: /* unsupported extender query: DOS invalid function */
        wregs[AX] = 1;
        CF = 1;
        return;
    case 0x09:
        for (uint32_t at = reg32(DX);; ++at) {
            uint8_t c = pm_read(DS, at, 1);
            if (c == '$') {
                SetModRMRegB(0, c);
                return;
            }
            put_byte(0x21, c);
            if (at == UINT32_MAX)
                tpc_trap("unterminated LE DOS string", at);
        }
    case 0x00: case 0x01: case 0x02: case 0x06: case 0x07: case 0x08:
    case 0x0b: case 0x2a: case 0x2c: case 0x30: case 0x39: case 0x3c: case 0x3d:
    case 0x3e: case 0x3f: case 0x40: case 0x41: case 0x42: case 0x43: case 0x44:
    case 0x45: case 0x46: case 0x4c: case 0x57: case 0x5b: case 0x67: case 0x68:
        dos_service();
        return;
    default:
        tpc_trap("unsupported protected-mode DOS function", wregs[AX]);
    }
}
#endif

static uint16_t bcd(unsigned value)
{
    return (value / 10) * 16 + value % 10;
}

static void bios_clock(uint8_t ah)
{
    if (ah == 0) {
        bios_refresh_ticks();
        wregs[CX] = GetMemAbsW(0x46e);
        wregs[DX] = GetMemAbsW(0x46c);
        SetModRMRegB(0, GetMemAbsB(0x470));
        SetMemAbsB(0x470, 0);
        return;
    }

    struct timespec now;
    struct tm local;
    if (host_clock(&now) || !host_local(now.tv_sec, &local))
        interrupt_error(0x1a, "BIOS clock unavailable");

    switch (ah) {
    case 2:
        wregs[CX] = bcd(local.tm_hour) << 8 | bcd(local.tm_min);
        wregs[DX] = bcd(local.tm_sec) << 8;
        CF = 0;
        return;
    case 4: {
        unsigned year = local.tm_year + 1900;
        wregs[CX] = bcd(year / 100) << 8 | bcd(year % 100);
        wregs[DX] = bcd(local.tm_mon + 1) << 8 | bcd(local.tm_mday);
        CF = 0;
        return;
    }
    default:
        interrupt_error(0x1a, "unsupported BIOS clock service");
    }
}

/* Handlers installed by the guest can chain to these default services. */
static void native_service(uint8_t n)
{
    uint8_t ah = wregs[AX] >> 8;
    switch (n) {
    case 0x05: /* print screen */
    case 0x1b: /* Ctrl-Break */
    case 0x1c: /* user timer tick */
        return;
    case 0x08:
        bios_refresh_ticks();
        port_out(0x20, 0x20);
        return;
    case 0x09:
        bios_keyboard();
        port_out(0x20, 0x20);
        return;
    case 0x15:
        if (ah == 0x86) /* wait */
            break;
        /* No extended memory, PS/2 or APM services. */
        CF = 1;
        if (ah == 0x88) {
            CF = 0;
            wregs[AX] = 0;
        } else {
            SetModRMRegB(32, 0x86);
        }
        return;
    case 0x10:
        if (ah == 0x0e) {
            put_byte(n, wregs[AX]);
            return;
        }
        if (video_service(ah))
            return;
        break;
    case 0x11:
        wregs[AX] = GetMemAbsW(0x410);
        return;
    case 0x12:
        wregs[AX] = GetMemAbsW(0x413);
        return;
    case 0x16:
        if (ah == 0 || ah == 0x10) {
            if (!key_wait(n))
                return;
            int key = bios_key(0);
            if (key == EOF)
                interrupt_error(n, "BIOS keyboard input unavailable");
            wregs[AX] = key;
            return;
        }
        if (ah == 1 || ah == 0x11) {
            int key = bios_key(1);
            ZF = key == EOF;
            wregs[AX] = ZF ? 0 : key;
            return;
        }
        if (ah == 2 || ah == 0x12) {
            bios_shift();
            SetModRMRegB(0, GetMemAbsB(0x417));
            if (ah == 0x12)
                SetModRMRegB(32, GetMemAbsB(0x418));
            return;
        }
        if (ah == 3) /* typematic rate */
            return;
        break;
    case 0x1a:
        bios_clock(ah);
        return;
    case 0x19:
    case 0x20:
    case 0x22:
    case 0x23: /* default Ctrl-C action */
        exit(0);
    case 0x21:
        dos_service();
        return;
    case 0x28: /* DOS idle */
        return;
    case 0x29:
        put_byte(n, wregs[AX]);
        return;
    case 0x2f:
        /* Unclaimed installation checks return with AX unchanged. For
           AL=0 (including XMS, 4300h) that means "not installed". */
        if (!(wregs[AX] & 255) || wregs[AX] == 0x1680 || wregs[AX] == 0x1687)
            return;
        break;
    case 0x33:
        if (mouse_service())
            return;
        break;
    case 0x67:
        ems_service();
        return;
    }
    interrupt_error(n, "unsupported interrupt or function");
}

#ifdef STADO_LE
void pm_bios(uint8_t n)
{
    /* These services use registers only. Services taking real-mode buffers
       need separate marshaling before they can be used by a flat caller. */
    if (n == 0x33 && wregs[AX] == 0x53c1)
        return; /* No Logitech SWIFT extension: leave the inquiry unclaimed. */
    uint8_t ah = wregs[AX] >> 8;
    if (n == 8 || n == 9 || n == 0x1c ||
        (n == 0x10 && (ah <= 0x0f || ah == 0x1a)) || n == 0x1a ||
        (n == 0x33 && (wregs[AX] <= 0x08 || wregs[AX] == 0x0b ||
                       wregs[AX] == 0x21 || wregs[AX] == 0x24)))
        native_service(n);
    else
        tpc_trap("unsupported LE BIOS function", wregs[AX]);
}
#endif

void dos_init(int argc, char **argv)
{
    (void)argc;
    (void)argv;
    host_init();
    /* loader.c initialized the IVT and conventional memory size before
       copying the default termination vectors into the PSP. */
    pending = EOF;
    SetMemAbsW(0x410, 0x1021); /* diskette, 80-column color, game port */
    SetMemAbsW(0x41a, 0x1e); /* empty keyboard buffer */
    SetMemAbsW(0x41c, 0x1e);
    SetMemAbsW(0x480, 0x1e);
    SetMemAbsW(0x482, 0x3e);
    video_init();
    mouse_init();
    ems_init();
    bios_refresh_ticks();
}

/* The stack holds an interrupt frame. Run a default service and return
   to the interrupted code. */
static inline void service_return(uint8_t n)
{
    native_service(n);
    if (interrupted) { /* the frame stays for the next try */
        interrupted = 0;
        return;
    }
    /* Only carry and zero are service results. Restore the other flags
       from the caller's saved word, including IF, TF and direction. */
    uint16_t saved = GetMemW(SS, wregs[SP] + 4);
    SetMemW(SS, wregs[SP] + 4, (saved & ~0x41u) | (CompressFlags() & 0x41u));
    ip = PopWord();
    sregs[CS] = PopWord();
    do_popf();
    /* The timer service ends by calling the user tick handler. */
    if (n == 8 && GetMemAbsW(4 * 0x1c + 2))
        dos_interrupt(0x1c);
}

/* Guest code can chain to a default vector by far call, jump or return.
   Return zero if CS:IP is neither an address set by the loader, key_wait or
   the mouse driver nor the built-in voice driver. */
int dos_vector(void)
{
#ifdef STADO_MOUSE_CALLBACKS
    if (mouse_return())
        return 1;
#endif
    int service = !sregs[CS] && ip < 2 * AGAIN ? ip % AGAIN :
                  sregs[CS] == EMS_SEG && ip == EMS_OFF ? 0x67 :
                  sregs[CS] == DUMMY_SEG && ip == DUMMY_OFF ? 0x28 : -1;
    if (service < 0)
        return voice_call();
    IF = TF = 0;
    service_return(service);
    return 1;
}

void dos_interrupt(uint8_t n)
{
    uint16_t offset = GetMemAbsW(n * 4u);
    uint16_t segment = GetMemAbsW(n * 4u + 2);
    PushWord(CompressFlags() | flags_high);
    PushWord(sregs[CS]);
    PushWord(ip);
    IF = TF = 0;
    if (segment || offset >= 256) {
        int ems = segment == EMS_SEG && offset == EMS_OFF;
        if (!ems && (segment != DUMMY_SEG || offset != DUMMY_OFF)) {
            /* Translated guest handler owns this frame, including its IRET. */
            sregs[CS] = segment;
            ip = offset;
            return;
        }
        /* plain IRET; the mouse reports absence */
        offset = ems ? 0x67 : n == 0x33 ? n : 0x28;
    }

    service_return(offset);
}
