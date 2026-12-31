/* VGA planes, write modes, geometry and VBE, through hooked accessors. */
#define STADO_VGA 1
#include "cpu.h"
#include "backend.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

/* No host mouse is needed to observe the driver's coordinate range. */
int __wrap_backend_mouse(struct backend_mouse *state)
{
    (void)state;
    return 1;
}

/* Capture frames in place of the backend. */
static uint8_t shown[1024 * 768];
static uint32_t colors[256];
static unsigned width, height;
void __wrap_backend_frame(const uint8_t *pixels, unsigned w, unsigned h,
                          const uint32_t *palette)
{
    width = pixels ? w : 0;
    height = pixels ? h : 0;
    if (pixels) {
        assert(w * h <= sizeof shown);
        memcpy(shown, pixels, w * h);
        memcpy(colors, palette, sizeof colors);
    }
}

static uint16_t mouse(uint16_t function, unsigned result)
{
    wregs[CX] = wregs[DX] = 32767;
    wregs[AX] = function;
    dos_interrupt(0x33);
    return wregs[result];
}

static void word(uint16_t port, uint8_t index, uint8_t value)
{
    port_out(port, index);
    port_out(port + 1, value);
}
static void seq(uint8_t i, uint8_t v) { word(0x3c4, i, v); }
static void gc(uint8_t i, uint8_t v) { word(0x3ce, i, v); }
static void crtc(uint8_t i, uint8_t v) { word(0x3d4, i, v); }

static void bios(uint16_t ax)
{
    wregs[AX] = ax;
    dos_interrupt(0x10);
}

static uint8_t plane(unsigned p, uint16_t at)
{
    gc(5, 0x40);
    gc(4, p);
    return GetMemB(ES, at);
}

static void frame(unsigned w, unsigned h)
{
    video_present();
    assert(width == w && height == h);
}

/* Unchained 256-color modes, set the way games do. */
static void unchain(int wide, int tall, int single)
{
    bios(0x13);
    seq(4, 6);
    seq(0, 1);
    port_out(0x3c2, 0x63 | (wide ? 4 : 0) | (tall ? 0x80 : 0));
    seq(0, 3);
    port_out(0x3d4, 0x11);
    port_out(0x3d5, port_in(0x3d5) & 0x7f);
    if (wide) {
        static const uint8_t horizontal[] = {0x6b, 0x59, 0x5a, 0x8e, 0x5e, 0x8a};
        for (unsigned i = 0; i < sizeof horizontal; ++i)
            crtc(i, horizontal[i]);
        crtc(0x13, 45);
    }
    if (tall) {
        static const uint8_t vertical[][2] = {
            {6, 0x0d}, {7, 0x3e}, {0x10, 0xea}, {0x11, 0xac},
            {0x12, 0xdf}, {0x15, 0xe7}, {0x16, 6},
        };
        for (unsigned i = 0; i < sizeof vertical / sizeof *vertical; ++i)
            crtc(vertical[i][0], vertical[i][1]);
    }
    crtc(9, single ? 0x40 : 0x41);
    crtc(0x14, 0);
    crtc(0x17, 0xe3);
}

static void stack_words(void)
{
    uint16_t ss = sregs[SS], sp = wregs[SP];
    unchain(0, 0, 0);
    seq(2, 15);
    gc(4, 0);
    for (unsigned addr = 0x9fffe; addr <= 0xa0000; ++addr) {
        sregs[SS] = 0x9fff;
        wregs[SP] = addr - 0x9fff0 + 2;
        PushWord(0x1234);
        assert(GetMemAbsW(addr) == 0x1234);
        SetMemAbsW(addr, 0xabcd);
        assert(PopWord() == 0xabcd && wregs[SP] == addr - 0x9fff0 + 2);
    }
    sregs[SS] = 0xffff;
    wregs[SP] = 17;
    uint8_t saved = mem[0];
    PushWord(0x5678);
    assert(mem[0xfffff] == 0x78 && mem[0] == 0x56 && PopWord() == 0x5678);
    mem[0] = saved;
    sregs[SS] = ss;
    wregs[SP] = sp;
}

static void unchained(void)
{
    static const struct { int wide, tall, single, w, h; } modes[] = {
        {0, 0, 0, 320, 200}, {0, 1, 0, 320, 240}, {0, 0, 1, 320, 400},
        {0, 1, 1, 320, 480}, {1, 1, 1, 360, 480},
    };
    for (unsigned m = 0; m < sizeof modes / sizeof *modes; ++m) {
        unsigned w = modes[m].w, h = modes[m].h;
        unchain(modes[m].wide, modes[m].tall, modes[m].single);
        assert(vga_hook);
        /* REP STOSW through all planes clears four pixels per byte. */
        seq(2, 15);
        wregs[AX] = 0x1111;
        wregs[DI] = 0;
        wregs[CX] = 0x8000;
        string_stos(DS, 1, 2);
        /* Then one pixel at a time. */
        for (unsigned y = 0; y < h; y += 7)
            for (unsigned x = 0; x < w; x += 3) {
                seq(2, 1 << (x & 3));
                SetMemB(ES, y * (w / 4) + x / 4, x ^ y);
            }
        frame(w, h);
        for (unsigned y = 0; y < h; ++y)
            for (unsigned x = 0; x < w; ++x)
                assert(shown[y * w + x] == (y % 7 || x % 3 ? 0x11 : (uint8_t)(x ^ y)));
        assert(plane(3, (w / 4) * 7) == (uint8_t)(3 ^ 7));
    }
    /* Page flip, pixel panning and a split screen on the last geometry. */
    seq(2, 15);
    SetMemB(ES, 90 * 480 + 1, 0x77);
    SetMemB(ES, 5, 0x55);
    crtc(12, (90 * 480) >> 8);
    crtc(13, (uint8_t)(90 * 480));
    frame(360, 480);
    assert(shown[3] != 0x77 && shown[4] == 0x77 && shown[7] == 0x77);
    port_in(0x3da);
    port_out(0x3c0, 0x33);
    port_out(0x3c0, 4); /* two pixels */
    frame(360, 480);
    assert(shown[2] == 0x77 && shown[5] == 0x77 && shown[6] != 0x77);
    port_out(0x3c0, 0x33);
    port_out(0x3c0, 0);
    crtc(0x18, 99);
    crtc(7, 0x2e);
    crtc(9, 0);
    frame(360, 480);
    assert(shown[99 * 360 + 20] != 0x55 && shown[100 * 360 + 20] == 0x55);
}

static void write_modes(void)
{
    unchain(0, 0, 0);
    seq(2, 15);
    gc(8, 0xff);
    SetMemB(ES, 0, 0x0f);
    /* Read and write one plane each. */
    for (unsigned p = 0; p < 4; ++p) {
        seq(2, 1 << p);
        SetMemB(ES, 1, 0xa0 + p);
    }
    for (unsigned p = 0; p < 4; ++p)
        assert(plane(p, 1) == 0xa0 + p);
    /* Write mode 1 copies the latches, here with REP MOVSB. */
    gc(5, 0x41);
    seq(2, 15);
    sregs[DS] = 0xa000;
    wregs[SI] = 0;
    wregs[DI] = 100;
    wregs[CX] = 2;
    string_movs(DS, 1, 1);
    for (unsigned p = 0; p < 4; ++p)
        assert(plane(p, 100) == 0x0f && plane(p, 101) == 0xa0 + p);
    /* Mode 0: set/reset on two planes, rotated data, XOR and bit mask. */
    gc(0, 1);
    gc(1, 3);
    gc(3, 0x18 | 4);
    gc(8, 0xf0);
    GetMemB(ES, 0);
    SetMemB(ES, 0, 0x03);
    assert(plane(0, 0) == 0xff && plane(1, 0) == 0x0f);
    assert(plane(2, 0) == 0x3f && plane(3, 0) == 0x3f);
    gc(1, 0);
    /* AND and OR with the latch. */
    gc(8, 0xff);
    gc(3, 8);
    GetMemB(ES, 0);
    SetMemB(ES, 2, 0x3c);
    assert(plane(0, 2) == 0x3c && plane(1, 2) == 0x0c);
    gc(3, 0x10);
    GetMemB(ES, 0);
    SetMemB(ES, 2, 0x40);
    assert(plane(1, 2) == 0x4f && plane(2, 2) == 0x7f);
    gc(3, 0);
    /* Mode 2 expands a color, mode 3 masks set/reset with the data. */
    gc(8, 0x81);
    GetMemB(ES, 0);
    gc(5, 0x42);
    SetMemB(ES, 3, 5);
    assert(plane(0, 3) == 0xff && plane(1, 3) == 0x0e);
    assert(plane(2, 3) == 0xbf && plane(3, 3) == 0x3e);
    gc(8, 0xff);
    gc(0, 2);
    GetMemB(ES, 1);
    gc(5, 0x43);
    SetMemB(ES, 4, 0x0f);
    assert(plane(0, 4) == 0xa0 && plane(1, 4) == 0xaf && plane(2, 4) == 0xa0);
    /* Read mode 1 compares colors, ignoring planes cleared in register 7. */
    gc(5, 0);
    for (unsigned p = 0; p < 4; ++p) {
        seq(2, 1 << p);
        SetMemB(ES, 5, (uint8_t[]){0xcc, 0xaa, 0xf0, 0xff}[p]);
    }
    gc(5, 8);
    gc(2, 5);
    gc(7, 7);
    assert(GetMemB(ES, 5) == (0xcc & 0x55 & 0xf0));
    gc(7, 0);
    assert(GetMemB(ES, 5) == 0xff);
    gc(5, 0);
    /* A word write is two byte cycles, also across planes. */
    seq(2, 4);
    SetMemW(ES, 8, 0x1234);
    assert(plane(2, 8) == 0x34 && plane(2, 9) == 0x12);
}

static void chain4(void)
{
    bios(0x13);
    assert(!vga_hook);
    for (unsigned i = 0; i < 64000; ++i)
        SetMemB(ES, i, i * 7);
    frame(320, 200);
    for (unsigned i = 0; i < 64000; ++i)
        assert(shown[i] == (uint8_t)(i * 7));
    /* One counter step moves four pixels in doubleword mode. */
    crtc(13, 80);
    frame(320, 200);
    assert(shown[0] == (uint8_t)(320 * 7));
    crtc(13, 0);
    /* Chained bytes live at every fourth plane address, both ways. */
    seq(4, 6);
    assert(plane(2, 8) == (uint8_t)(10 * 7) && !plane(2, 9));
    seq(2, 1);
    SetMemB(ES, 8, 0xee);
    seq(2, 15);
    seq(4, 14);
    assert(!vga_hook && GetMemB(ES, 8) == 0xee && GetMemB(ES, 9) == 63);
    /* The map mask also applies with chain-4 on. */
    seq(2, 2);
    SetMemW(ES, 8, 0x4455);
    seq(2, 15);
    assert(GetMemW(ES, 8) == 0x44ee);
    /* A mode set with bit 7 keeps memory, a plain one clears it. */
    bios(0x93);
    assert(GetMemW(ES, 8) == 0x44ee);
    bios(0x13);
    assert(!GetMemW(ES, 8));
}

static void planar_16(void)
{
    static const struct { uint8_t mode; unsigned w, h; } modes[] = {
        {0x0d, 320, 200}, {0x0e, 640, 200}, {0x10, 640, 350}, {0x12, 640, 480},
    };
    for (unsigned m = 0; m < 4; ++m) {
        unsigned w = modes[m].w, h = modes[m].h;
        bios(modes[m].mode);
        wregs[CX] = w - 1;
        wregs[DX] = h - 1;
        wregs[BX] = 0;
        bios(0x0c0e);
        bios(0x0d00);
        assert((uint8_t)wregs[AX] == 14);
        gc(8, 0x40);
        gc(5, 2);
        GetMemB(ES, 0);
        SetMemB(ES, 0, 6);
        frame(w, h);
        assert(colors[shown[0]] == 0 && colors[shown[1]] == 0xaa5500);
        assert(colors[shown[w * h - 1]] == 0xffff55);
        bios(0x0c80 | 14);
        bios(0x0d00);
        assert(!(uint8_t)wregs[AX]);
    }
}

static void registers(void)
{
    bios(0x13);
    /* Write protection covers CRTC 0-7, except line compare bit 8. */
    crtc(0, 1);
    port_out(0x3d4, 0);
    assert(port_in(0x3d5) == 0x5f);
    crtc(7, 0);
    assert(port_in(0x3d5) == 0x0f);
    crtc(7, 0xff);
    assert(port_in(0x3d5) == 0x1f);
    /* The attribute flip-flop alternates index and data until 3DA. */
    port_in(0x3da);
    port_out(0x3c0, 0x31);
    port_out(0x3c0, 9);
    port_out(0x3c0, 0x31);
    assert(port_in(0x3c0) == 0x31 && port_in(0x3c1) == 9);
    port_in(0x3da);
    port_out(0x3c0, 0x20);
    assert(port_in(0x3c0) == 0x20);
    port_out(0x3c2, 0xe7);
    assert(port_in(0x3cc) == 0xe7);
    /* A DAC entry changes on its third byte. Reads auto-increment too. */
    port_out(0x3c8, 7);
    port_out(0x3c9, 63);
    port_out(0x3c9, 0);
    frame(320, 200);
    assert(colors[7] == 0xaaaaaa);
    port_out(0x3c9, 0xff);
    assert(port_in(0x3c8) == 8);
    frame(320, 200);
    assert(colors[7] == 0xff00ff);
    port_out(0x3c7, 7);
    assert(port_in(0x3c9) == 63 && !port_in(0x3c9) && port_in(0x3c9) == 63);
    assert(port_in(0x3c9) == 21); /* dark gray follows */
    /* Chipset probes find no writable extension. */
    static const uint16_t absent[][2] = {{0x3ce, 0x0f}, {0x3d4, 0x38}, {0x3de, 0x0d}};
    for (unsigned i = 0; i < 3; ++i) {
        word(absent[i][0], absent[i][1], 0x55);
        assert(port_in(absent[i][0] + 1) == 0xff);
    }
    port_out(0x3cd, 0x55);
    assert(port_in(0x3cd) != 0x55);
    seq(8, 0xff);
    assert(port_in(0x3c5) == 3); /* aliases the reset register */
    /* Wait for the end of retrace, then its start, as games do. */
    uint64_t begin = clock_ns();
    for (int i = 0; i < 6; ++i) {
        while (port_in(0x3da) & 8) {}
        while (!(port_in(0x3da) & 8)) {}
    }
    uint64_t elapsed = clock_ns() - begin;
    assert(elapsed > 60000000 && elapsed < 3000000000);
}

static void bios_services(void)
{
    bios(0x13);
    sregs[ES] = 0x4000;
    wregs[DX] = 0;
    memcpy(mem + 0x40000, (uint8_t[]){1, 2, 3, 4, 5, 6}, 6);
    wregs[BX] = 255;
    wregs[CX] = 1;
    bios(0x1012);
    wregs[BX] = 255;
    bios(0x1015);
    assert(wregs[DX] >> 8 == 1 && wregs[CX] == 0x203);
    wregs[BX] = 0x0300;
    bios(0x1130);
    assert(sregs[ES] == VIDEO_BIOS && GetMemB(ES, wregs[BP] + 8 * 'A' + 3) == 0x7c);
    wregs[BX] = 0x10;
    bios(0x1200);
    assert(wregs[BX] == 3);
    wregs[BX] = 0;
    bios(0x6f00); /* vendor probe leaves everything alone */
    assert(wregs[AX] == 0x6f00 && !wregs[BX]);
    bios(0x0f00);
    assert(wregs[AX] == 0x2813);
    sregs[ES] = 0xa000;
}

static void vesa(void)
{
    static const struct { uint16_t mode, w, h; } modes[] = {
        {0x100, 640, 400}, {0x101, 640, 480}, {0x103, 800, 600}, {0x105, 1024, 768},
    };
    sregs[ES] = 0x4000;
    wregs[DI] = 0;
    bios(0x4f00);
    assert(wregs[AX] == 0x4f && !memcmp(mem + 0x40000, "VESA\2\1", 6));
    uint32_t list = GetMemW(ES, 16) * 16u + GetMemW(ES, 14);
    for (unsigned m = 0; m < 4; ++m) {
        unsigned w = modes[m].w, h = modes[m].h;
        assert(GetMemAbsW(list + 2 * m) == modes[m].mode);
        sregs[ES] = 0x4000;
        wregs[CX] = modes[m].mode;
        bios(0x4f01);
        assert(wregs[AX] == 0x4f && GetMemW(ES, 16) == w && GetMemW(ES, 20) == h);
        wregs[BX] = modes[m].mode;
        bios(0x4f02);
        assert(wregs[AX] == 0x4f);
        bios(0x4f03);
        assert(wregs[BX] == modes[m].mode);
        mouse(0, AX);
        mouse(4, AX); /* clamps to the last pixel */
        assert(mouse(3, CX) == w - 1 && mouse(3, DX) == h - 1);
        /* Switch banks through the far pointer from the mode block. */
        uint16_t segment = GetMemW(ES, 14), offset = GetMemW(ES, 12);
        sregs[ES] = 0xa000;
        for (unsigned y = 0; y < h; y += 3) {
            uint32_t at = y * w + y % w;
            wregs[BX] = 0;
            wregs[DX] = at >> 16;
            sregs[CS] = 0x2000;
            ip = 0x77;
            PushWord(sregs[CS]);
            PushWord(ip);
            sregs[CS] = segment;
            ip = offset;
            assert(vesa_call() && sregs[CS] == 0x2000 && ip == 0x77);
            SetMemB(ES, at, 1 + y % 255);
        }
        frame(w, h);
        for (unsigned y = 0; y < h; ++y)
            assert(shown[y * w + y % w] == (y % 3 ? 0 : 1 + y % 255));
        /* Window B and banks past the end do not exist. */
        wregs[BX] = 1;
        bios(0x4f05);
        assert(wregs[AX] == 0x14f);
        wregs[BX] = 0;
        wregs[DX] = 16;
        bios(0x4f05);
        assert(wregs[AX] == 0x14f);
        wregs[BX] = 0;
        wregs[CX] = 3;
        wregs[DX] = 3;
        bios(0x4f07);
        frame(w, h);
        assert(shown[0] == 4);
    }
    assert(!vesa_call());
    wregs[BX] = 0x111; /* 16 bits per pixel */
    bios(0x4f02);
    assert(wregs[AX] == 0x14f);
    bios(3);
    assert(!width && !vga_hook);
    mouse(0, AX);
    mouse(4, AX);
    assert(mouse(3, CX) == 632 && mouse(3, DX) == 192);
}

static unsigned dos(uint16_t ax, uint16_t cx, uint16_t dx)
{
    wregs[AX] = ax;
    wregs[CX] = cx;
    wregs[DX] = dx;
    dos_interrupt(0x21);
    assert(!CF);
    return wregs[AX];
}

/* DOS transfers honor the map mask and the read plane. */
static void files(void)
{
    unchain(0, 0, 0);
    seq(2, 4);
    for (unsigned i = 0; i < 300; ++i)
        SetMemB(ES, i, i ^ 0x5a);
    gc(4, 2);
    sregs[DS] = 0x4000;
    strcpy((char *)mem + 0x40000, "PLANE.BIN");
    wregs[BX] = dos(0x3c00, 0, 0);
    sregs[DS] = 0xa000;
    assert(dos(0x4000, 300, 0) == 300);
    dos(0x4200, 0, 0);
    seq(2, 8);
    assert(dos(0x3f00, 300, 1000) == 300);
    for (unsigned i = 0; i < 300; ++i)
        assert(plane(3, 1000 + i) == (uint8_t)(i ^ 0x5a) && !plane(2, 1000 + i));
    dos(0x3e00, 0, 0);
    sregs[DS] = 0x4000;
    dos(0x4100, 0, 0);
}

/* Text rows built from glyphs that the guest loads, as in EGA/VGA games. */
static void text_fonts(void)
{
    bios(3);
    width = height = 0;
    video_present();
    assert(!width); /* the backend draws text with the default font */
    video_terminal = 2;
    for (unsigned i = 0; i < 16; ++i) {
        SetMemAbsB(0x30000 + i, 0x80 | i);
        SetMemAbsB(0x30010 + i, 0x55);
    }
    sregs[ES] = 0x3000;
    wregs[BP] = 0;
    wregs[BX] = 0x1000;
    wregs[CX] = 1;
    wregs[DX] = 'A';
    bios(0x1100);
    wregs[BP] = 16;
    wregs[BX] = 0x1001;
    bios(0x1100);
    wregs[CX] = 0x2000; /* hide the text cursor */
    bios(0x0100);
    SetMemAbsW(0xb8000, 0x1741);
    SetMemAbsW(0xb8002, 0x1f41);
    SetMemAbsW(0xb8004, 0x17db);
    frame(720, 400);
    for (unsigned y = 0; y < 16; ++y)
        for (unsigned x = 0; x < 8; ++x) {
            assert(shown[y * 720 + x] == ((0x80 | y) >> (7 - x) & 1 ? 7 : 1));
            assert(shown[y * 720 + 9 + x] == ((0x80 | y) >> (7 - x) & 1 ? 63 : 1));
        }
    assert(shown[8] == 1 && shown[18 + 8] == 7); /* line graphics extend */
    wregs[BX] = 4; /* attribute bit 3 selects table 1 */
    bios(0x1103);
    video_present();
    assert(shown[0] == 7 && shown[9] == 1 && shown[10] == 63 && shown[11] == 1);
    video_terminal = 0;
    bios(3);
    assert(!vga_text_font);
    sregs[ES] = 0xa000;
}

/* A double line ends on the single one it meets, or turns into a double one. */
static void corners(void)
{
    static const struct { uint8_t c, rows[16]; } shapes[] = {
        {0xd4, {16, 16, 16, 16, 16, 16, 31, 16, 31}},
        {0xd3, {36, 36, 36, 36, 36, 36, 36, 63}},
        {0xc8, {36, 36, 36, 36, 36, 36, 39, 32, 63}},
    };
    for (unsigned i = 0; i < sizeof shapes / sizeof *shapes; ++i)
        for (unsigned y = 0; y < 16; ++y)
            assert(line_pixels(shapes[i].c, y, 16) == shapes[i].rows[y]);
}

void tpc_run(void)
{
#ifdef STADO_RASTER_CLOCK
    irq_budget = 2;
    assert(IF && !timed_block(3) && irq_budget == 1);
    set_if(0);
    assert(!timed_block(3) && !raster_ns && irq_budget == 1);
    raster_ns = 100;
    assert(!timed_block(3) && raster_ns == 250 && irq_budget == 1);
    set_if(1);
    assert(!raster_ns && !timed_block(3) && irq_budget == 256);
#endif
    vga_hooked_image = 1;
    sregs[SS] = 0x5000;
    wregs[SP] = 0x1000;
    sregs[ES] = 0xa000;
    chain4();
    stack_words();
    unchained();
    write_modes();
    planar_16();
    registers();
    bios_services();
    vesa();
    text_fonts();
    corners();
    sregs[ES] = 0xa000;
    files();
    puts("VGA planes, write modes, geometry, BIOS, VBE and DOS transfers passed");
    exit(0);
}
