/* INT 33h semantics against a scripted host, on every backend. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

static int present, polls;
static struct backend_mouse host = {.x = 0x8000, .y = 0x8000};
static uint16_t shown[ROWS * COLS];
static unsigned cursor;

int __wrap_backend_mouse(struct backend_mouse *state)
{
    if (!present || !state)
        return present;
    ++polls;
    host.pointer = state->pointer;
    *state = host;
    host.dx = host.dy = 0;
    return 1;
}
void __wrap_backend_cell(unsigned cell, uint16_t value) { shown[cell] = value; }
void __wrap_backend_cursor(unsigned cell) { cursor = cell; }

static void call(unsigned function, unsigned bx, unsigned cx, unsigned dx)
{
    uint16_t sp = wregs[SP];
    wregs[AX] = function;
    wregs[BX] = bx;
    wregs[CX] = cx;
    wregs[DX] = dx;
    dos_interrupt(0x33);
    assert(wregs[SP] == sp);
}

/* Pixel centers on a display of the given size. */
static void move(int x, int y, int width, int height)
{
    int nx = (2 * x + 1) * 32768 / width, ny = (2 * y + 1) * 32768 / height;
    host.dx += nx - host.x;
    host.dy += ny - host.y;
    host.x = nx;
    host.y = ny;
}

static void expect(unsigned bx, unsigned cx, unsigned dx)
{
    if (wregs[BX] != bx || wregs[CX] != cx || wregs[DX] != dx)
        fprintf(stderr, "BX=%x CX=%u DX=%u, expected %x %u %u\n",
                wregs[BX], wregs[CX], wregs[DX], bx, cx, dx);
    assert(wregs[BX] == bx && wregs[CX] == cx && wregs[DX] == dx);
}

static void set_mode(unsigned mode)
{
    wregs[AX] = mode;
    dos_interrupt(0x10);
    assert(mem[0x449] == mode);
}

static void absent(void)
{
    /* The usual presence test: a null vector or one that points at IRET. */
    uint32_t handler = cpu_address(GetMemAbsW(0xce), GetMemAbsW(0xcc));
    assert(handler && mem[handler] == 0xcf);
    call(0, 1, 2, 3);
    assert(!wregs[AX]);
    expect(1, 2, 3);
    call(0x21, 1, 2, 3);
    assert(!wregs[AX]);
    call(3, 1, 2, 3);
    assert(wregs[AX] == 3);
    expect(1, 2, 3);
    assert(!mouse_active() && !polls);
}

static void text(void)
{
    call(0, 0, 0, 0);
    assert(wregs[AX] == 0xffff && wregs[BX] == 3 && mouse_active());
    call(3, 9, 9, 9);
    expect(0, 320, 96);
    move(79, 24, 80, 25);
    call(3, 0, 0, 0);
    expect(0, 632, 192);
    call(4, 0, 100, 57); /* stays until the host moves */
    call(3, 0, 0, 0);
    expect(0, 96, 56);
    call(7, 0, 400, 80); /* reversed limits */
    call(8, 0, 16, 100);
    move(0, 0, 80, 25);
    call(3, 0, 0, 0);
    expect(0, 80, 16);
    move(79, 24, 80, 25);
    call(3, 0, 0, 0);
    expect(0, 400, 96);

    /* The cursor is an overlay on cell (50, 12). */
    unsigned cell = 12 * COLS + 50;
    SetMemAbsW(PAGE + 2 * cell, 0x1741);
    SetMemAbsW(0x450, 0x0203);
    call(2, 0, 0, 0);
    call(1, 0, 0, 0);
    assert(shown[cell] != 0x6041);
    call(1, 0, 0, 0);
    assert(shown[cell] == 0x6041 && GetMemAbsW(PAGE + 2 * cell) == 0x1741);
    assert(cursor == 2 * COLS + 3);
    SetMemAbsW(PAGE + 2 * cell, 0x1742);
    call(3, 0, 0, 0);
    assert(shown[cell] == 0x6042);
    move(20, 5, 80, 25);
    call(3, 0, 0, 0);
    assert(shown[cell] == 0x1742 && shown[5 * COLS + 20] == (0x720 ^ 0x7700));
    wregs[SI] = 200;
    wregs[DI] = 60;
    call(0x10, 0, 100, 30);
    assert(shown[5 * COLS + 20] == 0x720);
    call(1, 0, 0, 0);
    assert(shown[5 * COLS + 20] == (0x720 ^ 0x7700));
    call(0x0a, 0, 0xff00, 0x2a);
    assert(shown[5 * COLS + 20] == 0x72a);
    call(2, 0, 0, 0);
    assert(shown[5 * COLS + 20] == 0x720);
}

static void buttons(void)
{
    call(0, 0, 0, 0);
    move(10, 10, 80, 25);
    host.buttons = 1;
    call(3, 0, 0, 0);
    expect(1, 80, 80);
    host.buttons = 0;
    move(11, 10, 80, 25);
    call(3, 0, 0, 0);
    host.buttons = 1;
    move(12, 10, 80, 25);
    call(5, 0, 0, 0);
    assert(wregs[AX] == 1);
    expect(2, 96, 80);
    call(5, 0, 0, 0);
    expect(0, 96, 80);
    call(6, 0, 0, 0);
    expect(1, 88, 80);
    host.buttons = 6;
    call(6, 2, 0, 0);
    assert(wregs[AX] == 6);
    expect(0, 0, 0);
    call(5, 7, 1, 1);
    expect(0, 0, 0);
    host.buttons = 0;
}

static void graphics(void)
{
    set_mode(0x13);
    call(0, 0, 0, 0);
    call(3, 0, 0, 0);
    call(0x0b, 0, 0, 0);
    /* Any polling rate adds up to the distance in pixel heights. */
    int x = 0, y = 0;
    move(0, 0, 320, 200);
    call(0x0b, 0, 0, 0);
    for (int i = 1; i < 320; ++i) {
        move(i, i * 5 / 8, 320, 200);
        call(0x0b, 0, 0, 0);
        x += (int16_t)wregs[CX];
        y += (int16_t)wregs[DX];
    }
    assert(x == 319 && y == 199);
    call(3, 0, 0, 0);
    expect(0, 638, 199);
    /* A tweaked mode that BIOS still calls 13h. */
    mouse_display(360, 480);
    move(0, 0, 360, 480);
    call(0x0b, 0, 0, 0);
    move(359, 479, 360, 480);
    call(0x0b, 0, 0, 0);
    assert(wregs[CX] == 639 && wregs[DX] == 479); /* 640 across */
    mouse_display(0, 0);
    /* After a reset, motion leads from the center to the pointer. */
    move(10, 20, 320, 200);
    call(3, 0, 0, 0);
    call(0, 0, 0, 0);
    call(0x0b, 0, 0, 0);
    assert((int16_t)wregs[CX] == 10 - 160 && (int16_t)wregs[DX] == 20 - 100);
    call(0x0b, 0, 0, 0);
    expect(0, 0, 0);
    /* A range beyond the screen stays reachable. */
    call(7, 0, 0, 1279);
    move(319, 0, 320, 200);
    call(3, 0, 0, 0);
    assert(wregs[CX] > 1270);
    assert(!host.pointer);
    call(1, 0, 0, 0);
    call(3, 0, 0, 0);
    assert(host.pointer);
    call(2, 0, 0, 0);
    call(3, 0, 0, 0);
    assert(!host.pointer);
}

static void state(void)
{
    call(0, 0, 0, 0);
    call(0x1a, 10, 20, 30);
    call(0x1d, 2, 0, 0);
    call(4, 0, 40, 50);
    call(0x15, 0, 0, 0);
    unsigned size = wregs[BX];
    sregs[ES] = 0x7000;
    mem[0x70100 + size] = 0xa5;
    call(0x16, 0, 0, 0x100);
    assert(mem[0x70100 + size] == 0xa5);
    call(0, 0, 0, 0);
    call(4, 0, 100, 100);
    call(0x17, 0, 0, 0x100);
    call(0x1b, 0, 0, 0);
    expect(10, 20, 30);
    call(0x1e, 0, 0, 0);
    assert(wregs[BX] == 2);
    call(3, 0, 0, 0);
    expect(0, 40, 50);
    call(0x24, 0, 0, 0);
    assert(wregs[BX] == 0x0626 && wregs[CX] >> 8 == 2);
    call(0x1f, 0, 0, 0);
    assert(wregs[AX] == 0x1f && mem[cpu_address(sregs[ES], wregs[BX])] == 0xcf);
    call(0x20, 0, 0, 0);
    assert(wregs[AX] == 0xffff);
    call(0x0c, 0, 0, 0); /* removing a handler */
    call(0x14, 0, 0, 0);
    assert(!wregs[CX] && !wregs[DX] && !sregs[ES]);
    /* Installing one has no proven target. */
    wregs[AX] = 0x0c;
    wregs[CX] = 1;
    assert(!mouse_service());
    wregs[AX] = 0x55;
    assert(!mouse_service());
}

static void callbacks(void)
{
    static const struct mouse_handler handlers[] = {{TPC_LOAD, 0x80}, {0, 0}};
    move(40, 50, 320, 200);
    call(3, 0, 0, 0);
    mouse_handlers = handlers;
    call(0, 0, 0, 0);
    /* A CS alias of a known root is not the installed far address. */
    sregs[ES] = TPC_LOAD + 1;
    wregs[AX] = 0x0c;
    wregs[CX] = 0x60;
    wregs[DX] = 0x70;
    assert(!mouse_service());
    sregs[ES] = TPC_LOAD;
    move(10, 20, 320, 200); /* input already queued during installation */
    call(0x0c, 0, 0x60, 0x80); /* middle button down and up only */
    call(3, 0, 0, 0);
    expect(0, 320, 100); /* no IRQ since reset */
    call(0x0b, 0, 0, 0);
    assert(!mouse_irq(1000000)); /* movement alone */
    host.buttons = 4;
    uint16_t sp = wregs[SP], ds = sregs[DS];
    ip = 0x42;
    high_words[AX] = 0x1234;
    flags_high = 0x7000;
    CF = DF = 1;
    assert(mouse_irq(2000000) && !IF && !DF);
    assert(sregs[CS] == TPC_LOAD && ip == 0x80 && wregs[AX] == 0x20);
    expect(4, 20, 20);
    uint16_t dx = wregs[SI], dy = wregs[DI];
    assert((int16_t)dx == -30 && (int16_t)dy == -30);
    host.buttons = 0;
    assert(!mouse_irq(3000000)); /* no nested callbacks */
    sregs[DS] = high_words[AX] = flags_high = CF = 0;
    ip = PopWord();
    sregs[CS] = PopWord();
    assert(dos_vector() && sregs[CS] == TPC_LOAD && ip == 0x42);
    assert(wregs[SP] == sp && sregs[DS] == ds && high_words[AX] == 0x1234 && IF && CF && DF);
    assert(flags_high == 0x7000);
    flags_high = 0;
    DF = 0;
    call(0x0b, 0, 0, 0); /* callback did not consume the motion */
    expect(0, dx, dy);
    sregs[ES] = 0x7000;
    call(0x16, 0, 0, 0x100);
    call(0x21, 0, 0, 0);
    assert(!mouse_irq(4000000));
    call(0x17, 0, 0, 0x100);
    call(0x14, 0, 0, 0);
    assert(wregs[CX] == 0x60 && wregs[DX] == 0x80 && sregs[ES] == TPC_LOAD);
    assert(!mouse_irq(5000000));
    mouse_handlers = NULL;
    sregs[ES] = 0x7000;
    wregs[AX] = 0x17;
    wregs[DX] = 0x100;
    assert(!mouse_service()); /* state from another translation */
}

void tpc_run(void)
{
    absent();
    SetMemAbsW(0xcc, 0x33);
    SetMemAbsW(0xce, 0);
    present = 1;
    mouse_init();
    assert(!polls && GetMemAbsW(0xcc) == 0x33);
    text();
    buttons();
    graphics();
    state();
    callbacks();
    puts("INT 33h passed");
    exit(0);
}
