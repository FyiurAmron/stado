/* INT 33h driver. The host position is authoritative: it maps onto the
   mode's virtual screen, then clamps to the guest ranges. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include "host.h"
#include <stdio.h>
#include <string.h>

enum { BUTTONS = 3, ALL = 0xffff };

/* Everything functions 16h/17h save and restore. */
static struct {
    int16_t x, y, left, right, top, bottom;
    int16_t hidden; /* zero shows the cursor */
    uint16_t hardware, and, xor;
    uint16_t area[4], excluded;
    uint16_t ratio[2], speed[2], threshold, page;
    struct { uint16_t count, x, y; } edge[2][BUTTONS];
#ifdef STADO_MOUSE_CALLBACKS
    uint16_t mask;
    struct mouse_handler handler;
#endif
} driver;

static struct backend_mouse host;
static uint16_t seen_x, seen_y;
/* Host motion in 1/65536 of the display, and its value at the last 0Bh. */
static int64_t travel[2], reported[2];
static unsigned frame_width, frame_height;
static int active, disabled, mode, drawn;
static uint16_t drawn_value;

int mouse_active(void) { return active; }

static int text_mode(void) { return mode <= 3 || mode == 7; }

int mouse_overlay(uint16_t *value)
{
    *value = drawn_value;
    return driver.hardware || !text_mode() ? -1 : drawn;
}

void mouse_display(unsigned width, unsigned height)
{
    frame_width = width;
    frame_height = height;
}

/* Drivers address 40-column and 320-pixel modes in steps of two pixels. */
static void screen(unsigned *width, unsigned *height)
{
    *width = 640;
    *height = 200;
    if (text_mode())
        *height = (mem[0x484] + 1) * 8;
    else if (mode == 0x0f || mode == 0x10)
        *height = 350;
    else if (mode == 0x11 || mode == 0x12)
        *height = 480;
    else if (mode > 0x13 && frame_width) {
        *width = frame_width;
        *height = frame_height;
    }
}

static int clamp(int v, int low, int high)
{
    return v < low ? low : v > high ? high : v;
}

static void place(int x, int y)
{
    driver.x = clamp(x, driver.left, driver.right);
    driver.y = clamp(y, driver.top, driver.bottom);
}

static unsigned guest_x(void)
{
    if (text_mode())
        return driver.x & (mode < 2 ? ~15 : ~7);
    return driver.x & (mode == 4 || mode == 5 || mode == 0x0d || mode == 0x13 ? ~1 : ~0);
}

static unsigned guest_y(void) { return driver.y & (text_mode() ? ~7 : ~0); }

static void full_range(void)
{
    unsigned width, height;
    screen(&width, &height);
    driver.left = driver.top = 0;
    driver.right = width - 1;
    driver.bottom = height - 1;
}

static int visible(void)
{
    unsigned x = guest_x(), y = guest_y();
    return active && !disabled && !driver.hidden &&
           !(driver.excluded && x >= driver.area[0] && x <= driver.area[2] &&
             y >= driver.area[1] && y <= driver.area[3]);
}

/* The text cursor is an overlay: guest memory keeps the plain cell, so a
   program that writes or reads under the cursor never sees the masks. */
static void draw(void)
{
    int cell = -1;
    uint16_t value = 0;
    if (visible() && text_mode() && GetMemAbsW(0x44a) == COLS) {
        unsigned column = guest_x() / 8, row = guest_y() / 8;
        if (column < COLS && row < ROWS)
            cell = row * COLS + column;
    }
    if (driver.hardware) {
        if (cell >= 0 && cell != drawn)
            backend_cursor(cell);
        drawn = cell;
        return;
    }
    if (cell >= 0)
        value = (GetMemAbsW(PAGE + 2 * cell) & driver.and) ^ driver.xor;
    if (cell == drawn && value == drawn_value)
        return;
    if (drawn >= 0 && drawn != cell && text_mode())
        backend_cell(drawn, GetMemAbsW(PAGE + 2 * drawn));
    if (cell >= 0)
        backend_cell(cell, value);
    drawn = cell;
    drawn_value = value;
    if (text_mode())
        backend_cursor(mem[0x451] * COLS + mem[0x450]);
}

static unsigned poll_host(void)
{
    if (mode != mem[0x449]) { /* a mode set erases the cursor */
        mode = mem[0x449];
        drawn = -1;
        full_range();
        place(driver.x, driver.y);
    }
    /* Graphics cursors are not composed. The host pointer stands in. */
    host.pointer = !text_mode() && visible();
    unsigned before = host.buttons;
    if (!backend_mouse(&host))
        return 0;
    unsigned events = host.dx || host.dy;
    travel[0] += host.dx;
    travel[1] += host.dy;
    if (host.x != seen_x || host.y != seen_y) {
        events |= 1;
        unsigned width, height;
        screen(&width, &height);
        /* Reach all of a range set for a mode the driver does not know. */
        if (driver.right >= (int)width)
            width = driver.right + 1;
        if (driver.bottom >= (int)height)
            height = driver.bottom + 1;
        seen_x = host.x;
        seen_y = host.y;
        place((uint32_t)host.x * width >> 16, (uint32_t)host.y * height >> 16);
    }
    for (unsigned i = 0; i < BUTTONS; ++i) {
        if (!((before ^ host.buttons) >> i & 1))
            continue;
        unsigned release = !(host.buttons >> i & 1);
        events |= 2u << (2 * i + release);
        ++driver.edge[release][i].count;
        driver.edge[release][i].x = guest_x();
        driver.edge[release][i].y = guest_y();
    }
    return events;
}

static void reset(void)
{
    memset(&driver, 0, sizeof driver);
    mode = mem[0x449];
    full_range();
    place((driver.right + 1) / 2, (driver.bottom + 1) / 2);
    driver.hidden = -1;
    driver.and = 0xffff;
    driver.xor = 0x7700;
    driver.ratio[0] = 8;
    driver.ratio[1] = 16;
    driver.speed[0] = driver.speed[1] = driver.threshold = 50;
    /* The guest pointer is centered. Let the first motion after a reset
       lead from there to the host pointer, so that programs which only
       integrate mickeys stay aligned with it. */
    seen_x = seen_y = 0x8000;
#ifdef STADO_MOUSE_CALLBACKS
    /* A callback client can use the reset position to measure the virtual
       screen. An already stationary host pointer is not a movement. */
    if (mouse_handlers) {
        seen_x = host.x;
        seen_y = host.y;
    }
#endif
    travel[0] = host.x;
    travel[1] = host.y;
    reported[0] = reported[1] = 0x8000;
    disabled = 0;
}

/* A mouse moves by the same distance per mickey on both axes, and programs
   correct for the pixel aspect themselves. In graphics modes, one mickey is
   the height of a displayed pixel on a 4:3 screen. By convention, programs
   take 320x200 and 640x400 pixels as square. Differences of rounded positions
   sum exactly, whatever the polling rate. */
static uint16_t mickeys(unsigned axis, int consume)
{
    unsigned width = frame_width, height = frame_height;
    if (!width)
        screen(&width, &height);
    if (!text_mode())
        width = height == 200 || height == 400 ? height * 8 / 5 : height * 4 / 3;
    int size = axis ? height : width;
    int64_t delta = (travel[axis] * size >> 16) - (reported[axis] * size >> 16);
    if (consume)
        reported[axis] = travel[axis];
    return delta;
}

#ifdef STADO_MOUSE_CALLBACKS
const struct mouse_handler *mouse_handlers;

static int known_handler(struct mouse_handler handler)
{
    for (const struct mouse_handler *h = mouse_handlers; h && h->cs; ++h)
        if (h->cs == handler.cs && h->ip == handler.ip)
            return 1;
    return 0;
}

/* The user routine returns with RETF and can destroy registers, including
   DS and BP. Keep the interrupted state separate from the driver state
   that a program can save and restore with 16h/17h. */
enum { MOUSE_RETURN = DUMMY_OFF + 1 };
static struct {
    uint16_t regs[8], high[8], segs[6], ip, flags;
    int busy;
} interrupted;

int mouse_irq(uint64_t ns)
{
    static uint64_t next;
    if (!active || disabled || !driver.mask || interrupted.busy || ns < next)
        return 0;
    next = ns + 1000000;
    unsigned events = poll_host();
    draw();
    if (!(events & driver.mask))
        return 0;

    interrupted.busy = 1;
    memcpy(interrupted.regs, wregs, sizeof wregs);
    memcpy(interrupted.high, high_words, sizeof high_words);
    memcpy(interrupted.segs, sregs, sizeof sregs);
    interrupted.ip = ip;
    interrupted.flags = CompressFlags() | flags_high;
    IF = TF = DF = 0;
    PushWord(DUMMY_SEG);
    PushWord(MOUSE_RETURN);
    wregs[AX] = events;
    wregs[BX] = host.buttons;
    wregs[CX] = guest_x();
    wregs[DX] = guest_y();
    wregs[SI] = mickeys(0, 0);
    wregs[DI] = mickeys(1, 0);
    sregs[CS] = driver.handler.cs;
    ip = driver.handler.ip;
    return 1;
}

int mouse_return(void)
{
    if (!interrupted.busy || sregs[CS] != DUMMY_SEG || ip != MOUSE_RETURN)
        return 0;
    if (sregs[SS] != interrupted.segs[SS] || wregs[SP] != interrupted.regs[SP])
        tpc_trap("unbalanced mouse callback stack", ip);
    memcpy(wregs, interrupted.regs, sizeof wregs);
    memcpy(high_words, interrupted.high, sizeof high_words);
    memcpy(sregs, interrupted.segs, sizeof sregs);
    ip = interrupted.ip;
    ExpandFlags(interrupted.flags);
    flags_high = interrupted.flags & 0x7000;
    interrupted.busy = 0;
    return 1;
}
#endif

/* Without a device, the vector points at the BIOS IRET like a machine
   with no driver loaded. */
void mouse_init(void)
{
#ifdef STADO_MOUSE_CALLBACKS
    mouse_handlers = NULL;
    interrupted.busy = 0;
#endif
    active = 0;
    drawn = -1;
    mode = mem[0x449];
    memset(&host, 0, sizeof host);
    host.x = host.y = 0x8000;
    if (!backend_mouse(NULL)) {
        SetMemAbsW(4 * 0x33, DUMMY_OFF);
        SetMemAbsW(4 * 0x33 + 2, DUMMY_SEG);
    }
}

static void copy_state(int restore)
{
    uint8_t *p = (uint8_t *)&driver;
    for (unsigned i = 0; i < sizeof driver; ++i) {
        if (restore)
            p[i] = GetMemB(ES, wregs[DX] + i);
        else
            SetMemB(ES, wregs[DX] + i, p[i]);
    }
}

static void set_range(int16_t *low, int16_t *high)
{
    int16_t a = wregs[CX], b = wregs[DX];
    *low = a < b ? a : b;
    *high = a < b ? b : a;
    place(driver.x, driver.y);
}

/* AX selects the function. Zero means unsupported: the caller traps. */
int mouse_service(void)
{
    uint16_t function = wregs[AX];
    if (function == 0 || function == 0x21) {
        if (!backend_mouse(NULL)) {
            wregs[AX] = 0;
            return 1;
        }
        if (!active) {
            active = 1;
            backend_mouse(&host); /* enable reporting */
        }
        reset();
        draw();
        wregs[AX] = ALL;
        wregs[BX] = BUTTONS;
        return 1;
    }
    if (!backend_mouse(NULL))
        return 1;
    if (!active) { /* the driver is resident before the first reset */
        active = 1;
        reset();
    }
#ifdef STADO_MOUSE_CALLBACKS
    /* IRQ4 owns the queue from installation onward. A report that arrives
       between reset and installation must reach the new callback. */
    if (!driver.mask && function != 0x0c && function != 0x14)
#endif
        poll_host();
    switch (function) {
    case 0x01:
        driver.excluded = 0;
        if (driver.hidden)
            ++driver.hidden;
        break;
    case 0x02:
        --driver.hidden;
        break;
    case 0x03:
        wregs[BX] = host.buttons;
        wregs[CX] = guest_x();
        wregs[DX] = guest_y();
        break;
    case 0x04:
        place((int16_t)wregs[CX], (int16_t)wregs[DX]);
        break;
    case 0x05: case 0x06: {
        unsigned button = wregs[BX];
        wregs[AX] = host.buttons;
        wregs[BX] = wregs[CX] = wregs[DX] = 0;
        if (button < BUTTONS) {
            wregs[BX] = driver.edge[function - 5][button].count;
            wregs[CX] = driver.edge[function - 5][button].x;
            wregs[DX] = driver.edge[function - 5][button].y;
            driver.edge[function - 5][button].count = 0;
        }
        break;
    }
    case 0x07: set_range(&driver.left, &driver.right); break;
    case 0x08: set_range(&driver.top, &driver.bottom); break;
    case 0x09: break; /* the host pointer has its own shape */
    case 0x0a:
        if (drawn >= 0 && !driver.hardware)
            backend_cell(drawn, GetMemAbsW(PAGE + 2 * drawn));
        drawn = -1;
        driver.hardware = wregs[BX] & 1;
        if (!driver.hardware) {
            driver.and = wregs[CX];
            driver.xor = wregs[DX];
        }
        break;
    case 0x0b:
        wregs[CX] = mickeys(0, 1);
        wregs[DX] = mickeys(1, 1);
        break;
#ifndef STADO_MOUSE_CALLBACKS
    case 0x0c:
#endif
    case 0x18: /* alternate handlers: removal only */
        if (wregs[CX] & 0xff)
            return 0;
        break;
#ifdef STADO_MOUSE_CALLBACKS
    case 0x0c: case 0x14: {
        uint16_t mask = wregs[CX] & 0xff;
        struct mouse_handler handler = {sregs[ES], wregs[DX]};
        if (mask && !known_handler(handler))
            return 0;
        if (function == 0x14) {
            wregs[CX] = driver.mask;
            wregs[DX] = driver.handler.ip;
            sregs[ES] = driver.handler.cs;
        }
        driver.mask = mask;
        driver.handler = mask ? handler : (struct mouse_handler){0};
        break;
    }
#else
    case 0x14:
        if (wregs[CX] & 0xff)
            return 0;
        wregs[CX] = wregs[DX] = sregs[ES] = 0;
        break;
#endif
    case 0x0f:
        if (wregs[CX])
            driver.ratio[0] = wregs[CX];
        if (wregs[DX])
            driver.ratio[1] = wregs[DX];
        break;
    case 0x10:
        driver.area[0] = wregs[CX];
        driver.area[1] = wregs[DX];
        driver.area[2] = wregs[SI];
        driver.area[3] = wregs[DI];
        driver.excluded = 1;
        break;
    case 0x13: driver.threshold = wregs[DX] ? wregs[DX] : 64; break;
    case 0x15: wregs[BX] = sizeof driver; break;
    case 0x16: copy_state(0); break;
    case 0x17:
        copy_state(1);
#ifdef STADO_MOUSE_CALLBACKS
        if (driver.mask && !known_handler(driver.handler)) {
            driver.mask = 0;
            return 0;
        }
#endif
        place(driver.x, driver.y);
        break;
    case 0x1a:
        driver.speed[0] = wregs[BX];
        driver.speed[1] = wregs[CX];
        driver.threshold = wregs[DX];
        break;
    case 0x1b:
        wregs[BX] = driver.speed[0];
        wregs[CX] = driver.speed[1];
        wregs[DX] = driver.threshold;
        break;
    case 0x1d: driver.page = wregs[BX]; break;
    case 0x1e: wregs[BX] = driver.page; break;
    case 0x1f:
        disabled = 1;
        sregs[ES] = DUMMY_SEG;
        wregs[BX] = DUMMY_OFF;
        break;
    case 0x20:
        disabled = 0;
        wregs[AX] = ALL;
        break;
    case 0x24:
        /* Version 6.26, serial. Programs may refuse to hook IRQ1 next to
           a PS/2 mouse, because both share the keyboard controller. */
        wregs[BX] = 0x0626;
        wregs[CX] = 0x0204;
        break;
    default:
        return 0;
    }
    draw();
    return 1;
}
