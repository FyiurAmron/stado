/* VGA registers, planes and scanout geometry. */
#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include "vga.h"
#include <string.h>

struct vga_state vga = {.dac_mask = 0xff};
uint8_t svga_memory[SVGA_SIZE];
int vga_hook, vga_hooked_image, vga_text_font;

static uint8_t planes[4][65536];
/* LINEAR: chain-4 with every write path neutral. Guest offset N is the
   byte at mem[A0000 + N], so unhooked images can store there directly. */
static enum { UNMAPPED, LINEAR, PLANAR, BANKED } storage;
static uint32_t colors[256];
static uint8_t frame[1024 * 1024];

static _Noreturn void vga_error(const char *what)
{
    tpc_trap(what, (sregs[CS] - TPC_LOAD) * 16u + ip);
}

static int graphics_enabled(void)
{
    return vga.vesa_mode || (vga.gc[6] & 1);
}

int video_graphics(void) { return graphics_enabled(); }

/* Chain-4 selects the plane with the low two address bits and leaves them
   clear in the plane address. */
static void split(void)
{
    for (unsigned i = 0; i < 65536; ++i)
        planes[i & 3][i & 0xfffc] = mem[0xa0000 + i];
}

static void join(void)
{
    for (unsigned i = 0; i < 65536; ++i)
        mem[0xa0000 + i] = planes[i & 3][i & 0xfffc];
}

/* Select the storage after a register change. */
void vga_update(void)
{
    int next = PLANAR;
    if (vga.vesa_mode)
        next = BANKED;
    else if ((vga.gc[6] >> 2 & 3) > 1)
        next = UNMAPPED;
    else if ((vga.seq[4] & 8) && (vga.seq[2] & 15) == 15 && !(vga.gc[5] & 11) &&
             !(vga.gc[1] & 15) && !(vga.gc[3] & 31) && vga.gc[8] == 0xff)
        next = LINEAR;
    if (next == (int)storage)
        return;
    if (next >= PLANAR && !vga_hooked_image)
        vga_error("planar or banked video memory in an image translated without STADO_VGA");
    if (storage == LINEAR)
        split();
    if (next == LINEAR)
        join();
    storage = next;
    vga_hook = next >= PLANAR;
}

void vga_clear(void)
{
    if (vga.vesa_mode)
        memset(svga_memory, 0, sizeof svga_memory);
    else
        memset(planes, 0, sizeof planes);
    if (storage == LINEAR)
        memset(mem + 0xa0000, 0, 65536);
}

uint8_t vga_read(uint16_t offset)
{
    if (storage == BANKED)
        return svga_memory[(vga.bank * 65536u + offset) % SVGA_SIZE];
    unsigned plane = vga.gc[4] & 3;
    if (vga.seq[4] & 8) {
        plane = offset & 3;
        offset &= 0xfffc;
    } else if (vga.gc[5] & 16) { /* odd/even */
        plane = (plane & 2) | (offset & 1);
        offset &= 0xfffe;
    }
    for (unsigned p = 0; p < 4; ++p)
        vga.latch[p] = planes[p][offset];
    if (!(vga.gc[5] & 8))
        return vga.latch[plane];
    uint8_t match = 0xff;
    for (unsigned p = 0; p < 4; ++p)
        if (vga.gc[7] >> p & 1)
            match &= vga.latch[p] ^ (vga.gc[2] >> p & 1 ? 0 : 0xff);
    return match;
}

void vga_write(uint16_t offset, uint8_t value)
{
    if (storage == BANKED) {
        svga_memory[(vga.bank * 65536u + offset) % SVGA_SIZE] = value;
        return;
    }
    unsigned map = vga.seq[2] & 15;
    if (vga.seq[4] & 8) {
        map &= 1u << (offset & 3);
        offset &= 0xfffc;
    } else if (!(vga.seq[4] & 4)) { /* odd/even */
        map &= offset & 1 ? 10 : 5;
        offset &= 0xfffe;
    }
    unsigned mode = vga.gc[5] & 3, rotate = vga.gc[3] & 7;
    uint8_t bits = vga.gc[8], set = vga.gc[0], enable = vga.gc[1];
    if (mode == 0 || mode == 3)
        value = value >> rotate | value << (8 - rotate);
    if (mode == 2) {
        set = value;
        enable = 15;
    } else if (mode == 3) {
        bits &= value;
        enable = 15;
    }
    for (unsigned p = 0; p < 4; ++p) {
        if (!(map >> p & 1))
            continue;
        uint8_t old = vga.latch[p];
        if (mode == 1) {
            planes[p][offset] = old;
            continue;
        }
        uint8_t data = !(enable >> p & 1) ? value : set >> p & 1 ? 0xff : 0;
        switch (vga.gc[3] >> 3 & 3) {
        case 1: data &= old; break;
        case 2: data |= old; break;
        case 3: data ^= old; break;
        }
        planes[p][offset] = (data & bits) | (old & ~bits);
    }
}

/* DOS file I/O uses the RAM behind A000 as a bounce buffer. */
void vga_fetch(uint32_t start, unsigned count)
{
    for (unsigned i = 0; vga_hook && i < count; ++i) {
        uint32_t addr = (start + i) & 0xfffff;
        if (addr >> 16 == 0xa)
            mem[addr] = vga_read(addr);
    }
}

void vga_store(uint32_t start, unsigned count)
{
    for (unsigned i = 0; vga_hook && i < count; ++i) {
        uint32_t addr = (start + i) & 0xfffff;
        if (addr >> 16 == 0xa)
            vga_write(addr, mem[addr]);
    }
}

void vga_set_dac(unsigned index, uint8_t r, uint8_t g, uint8_t b)
{
    uint8_t *c = vga.dac + 3 * (index & 255);
    c[0] = r & 63;
    c[1] = g & 63;
    c[2] = b & 63;
}

static void ega_color(unsigned i, unsigned rgb)
{
    /* rgbRGB: the high bits add one third of the intensity. */
    vga_set_dac(i, (rgb >> 2 & 1) * 42 + (rgb >> 5 & 1) * 21,
                (rgb >> 1 & 1) * 42 + (rgb >> 4 & 1) * 21,
                (rgb & 1) * 42 + (rgb >> 3 & 1) * 21);
}

static unsigned cga_color(unsigned i)
{
    return i == 6 ? 20 : (i & 7) | (i & 8 ? 0x38 : 0);
}

/* BIOS defaults: 16 CGA colors, 16 grays and nine 24-step hue circles. */
static void colors_256(void)
{
    static const uint8_t gray[] = {0, 5, 8, 11, 14, 17, 20, 24, 28, 32, 36, 40, 45, 50, 56, 63};
    static const uint8_t level[9][5] = {
        {0, 16, 31, 47, 63}, {31, 39, 47, 55, 63}, {45, 49, 54, 58, 63},
        {0, 7, 14, 21, 28}, {14, 17, 21, 24, 28}, {20, 22, 24, 26, 28},
        {0, 4, 8, 12, 16}, {8, 10, 12, 14, 16}, {11, 12, 13, 15, 16},
    };
    for (unsigned i = 0; i < 16; ++i) {
        ega_color(i, cga_color(i));
        vga_set_dac(16 + i, gray[i], gray[i], gray[i]);
    }
    for (unsigned i = 0; i < 216; ++i) {
        /* One channel moves at a time between blue, magenta, red, yellow,
           green and cyan. */
        const uint8_t *v = level[i / 24];
        unsigned sector = i % 24 / 4, up = i % 4, down = 4 - up;
        const uint8_t step[6][3] = {
            {up, 0, 4}, {4, 0, down}, {4, up, 0}, {down, 4, 0}, {0, 4, up}, {0, down, 4},
        };
        const uint8_t *s = step[sector];
        vga_set_dac(32 + i, v[s[0]], v[s[1]], v[s[2]]);
    }
    for (unsigned i = 248; i < 256; ++i)
        vga_set_dac(i, 0, 0, 0);
}

void vga_default_dac(uint8_t mode)
{
    if (mode == 0x13) {
        colors_256();
        return;
    }
    for (unsigned i = 0; i < 64; ++i)
        ega_color(i, mode == 0x0d || mode == 0x0e ? cga_color((i & 7) | (i & 16) >> 1) : i);
}

/* Standard BIOS register sets, with the regular parts factored out. */
static const struct {
    uint8_t mode, misc, seq1, seq4, crtc[25];
} modes[] = {
    {0x03, 0x67, 0x00, 0x02,
     {0x5f, 0x4f, 0x50, 0x82, 0x55, 0x81, 0xbf, 0x1f, 0, 0x4f, 0x0d, 0x0e, 0, 0, 0, 0,
      0x9c, 0x8e, 0x8f, 0x28, 0x1f, 0x96, 0xb9, 0xa3, 0xff}},
    {0x0d, 0x63, 0x09, 0x06,
     {0x2d, 0x27, 0x28, 0x90, 0x2b, 0x80, 0xbf, 0x1f, 0, 0xc0, 0, 0, 0, 0, 0, 0,
      0x9c, 0x8e, 0x8f, 0x14, 0x00, 0x96, 0xb9, 0xe3, 0xff}},
    {0x0e, 0x63, 0x01, 0x06,
     {0x5f, 0x4f, 0x50, 0x82, 0x54, 0x80, 0xbf, 0x1f, 0, 0xc0, 0, 0, 0, 0, 0, 0,
      0x9c, 0x8e, 0x8f, 0x28, 0x00, 0x96, 0xb9, 0xe3, 0xff}},
    {0x10, 0xa3, 0x01, 0x06,
     {0x5f, 0x4f, 0x50, 0x82, 0x54, 0x80, 0xbf, 0x1f, 0, 0x40, 0, 0, 0, 0, 0, 0,
      0x83, 0x85, 0x5d, 0x28, 0x0f, 0x63, 0xba, 0xe3, 0xff}},
    {0x12, 0xe3, 0x01, 0x06,
     {0x5f, 0x4f, 0x50, 0x82, 0x54, 0x80, 0x0b, 0x3e, 0, 0x40, 0, 0, 0, 0, 0, 0,
      0xea, 0x8c, 0xdf, 0x28, 0x00, 0xe7, 0x04, 0xe3, 0xff}},
    {0x13, 0x63, 0x01, 0x0e,
     {0x5f, 0x4f, 0x50, 0x82, 0x54, 0x80, 0xbf, 0x1f, 0, 0x41, 0, 0, 0, 0, 0, 0,
      0x9c, 0x8e, 0x8f, 0x28, 0x40, 0x96, 0xb9, 0xa3, 0xff}},
};

/* Load registers and the default palette. Memory is left to the caller. */
int vga_mode(uint8_t mode)
{
    unsigned n = 0;
    while (modes[n].mode != mode)
        if (++n == sizeof modes / sizeof *modes)
            return 0;
    int text = mode == 3, packed = mode == 0x13;
    vga.misc = modes[n].misc;
    memcpy(vga.seq, (uint8_t[8]){3, modes[n].seq1, text ? 3 : 15, 0, modes[n].seq4}, 8);
    memcpy(vga.crtc, modes[n].crtc, sizeof vga.crtc);
    memcpy(vga.gc, (uint8_t[9]){0, 0, 0, 0, 0, text ? 0x10 : packed ? 0x40 : 0,
                                text ? 14 : 5, text ? 0 : 15, 0xff}, 9);
    for (unsigned i = 0; i < 16; ++i) {
        if (packed)
            vga.attr[i] = i;
        else if (mode < 0x0f && !text)
            vga.attr[i] = (i & 7) | (i & 8) << 1;
        else
            vga.attr[i] = cga_color(i);
    }
    memcpy(vga.attr + 16, (uint8_t[5]){text ? 12 : packed ? 0x41 : 1, 0, 15, text ? 8 : 0, 0}, 5);
    vga.attr_index = 0x20;
    vga.attr_data = 0;
    vga.dac_mask = 0xff;
    vga.vesa_mode = 0;
    vga.bank = 0;
    vga_default_dac(mode);
    vga_update();
    return 1;
}

/* Raster timing derived from the CRTC and the dot clock, in nanoseconds. */
static uint64_t line_time(void)
{
    unsigned dots = (vga.crtc[0] + 5) * (vga.seq[1] & 1 ? 8 : 9) << (vga.seq[1] >> 3 & 1);
    return dots * 1000000ULL / ((vga.misc >> 2 & 3) == 1 ? 28322 : 25175);
}

static unsigned vertical(unsigned reg, unsigned bit8, unsigned bit9)
{
    return vga.crtc[reg] | (vga.crtc[7] >> bit8 & 1) << 8 | (vga.crtc[7] >> bit9 & 1) << 9;
}

/* Report a retrace that fell between two polls once. A host pause then
   cannot make a wait loop skip whole frames. */
static uint8_t input_status(void)
{
    static uint64_t reported;
    static uint16_t last_shape;
    uint64_t line = line_time(), now = clock_ns();
#ifdef STADO_RASTER_CLOCK
    /* With IRQs masked the driver measures work between retraces. Start
       at the first poll, then count bus cycles and guest instructions.
       Pace against the host, but keep clock granularity and SDL pauses
       out of the measurement. Don't wait through a large clock rollback. */
    if (!IF) {
        if (!raster_ns)
            raster_ns = now;
        while (now < raster_ns && raster_ns - now < 1000000000)
            now = clock_ns();
        now = raster_ns;
    }
#endif
    unsigned total = vertical(6, 0, 5) + 2, start = vertical(0x10, 2, 7);
    unsigned shown = vertical(0x12, 1, 6) + 1;
    unsigned length = (vga.crtc[0x11] - start) & 15;
    if (total < 100)
        total = 449;
    uint64_t scan = now / line, count = (scan + total - start % total) / total;
    unsigned y = scan % total;
    uint8_t value = 0;
    if (y >= shown || (now % line) * (vga.crtc[0] + 5) >= line * (vga.crtc[1] + 1u))
        value = 1;
    if (last_shape != total) { /* counts are per geometry */
        last_shape = total;
        reported = count;
    }
    if ((scan + total - start % total) % total < (length ? length : 16) || count != reported)
        value |= 9;
    reported = count;
    return value;
}

/* Undecoded VGA addresses float high. SVGA chipset probes then find no
   writable extension register. */
int vga_port(uint16_t port)
{
    return port >= 0x3b0 && port <= 0x3df;
}

uint8_t vga_in(uint16_t port)
{
    switch (port) {
    case 0x3c0: return vga.attr_index;
    case 0x3c1: {
        unsigned i = vga.attr_index & 31;
        return i < sizeof vga.attr ? vga.attr[i] : 0;
    }
    case 0x3c2: return 0x10; /* color monitor sense */
    case 0x3c3: return 1;
    case 0x3c4: return vga.seq_index;
    case 0x3c5: return vga.seq_index < 5 ? vga.seq[vga.seq_index] : 0xff;
    case 0x3c6: return vga.dac_mask;
    case 0x3c7: return vga.dac_reading ? 3 : 0;
    case 0x3c8: return vga.dac_index;
    case 0x3c9: {
        uint8_t value = vga.dac[3 * vga.dac_index + vga.dac_part];
        if (++vga.dac_part == 3) {
            vga.dac_part = 0;
            ++vga.dac_index;
        }
        return value;
    }
    case 0x3ca: return vga.feature;
    case 0x3cc: return vga.misc;
    case 0x3ce: return vga.gc_index;
    case 0x3cf: return vga.gc_index < 9 ? vga.gc[vga.gc_index] : 0xff;
    case 0x3d4: return vga.crtc_index;
    case 0x3d5: return vga.crtc_index < 25 ? vga.crtc[vga.crtc_index] : 0xff;
    case 0x3da: {
        vga.attr_data = 0;
        uint8_t status = input_status();
        if (status & 8)
            video_refresh();
        return status;
    }
    }
    return 0xff;
}

void vga_out(uint16_t port, uint8_t value)
{
    static const uint8_t seq_bits[] = {3, 0x3d, 15, 0x3f, 14};
    static const uint8_t gc_bits[] = {15, 15, 15, 31, 3, 0x7b, 15, 15, 0xff};
    switch (port) {
    case 0x3c0:
        if (!vga.attr_data)
            vga.attr_index = value & 0x3f;
        else if ((vga.attr_index & 31) < sizeof vga.attr)
            vga.attr[vga.attr_index & 31] = value;
        vga.attr_data ^= 1;
        break;
    case 0x3c2: vga.misc = value; break;
    /* The original part decodes three index bits. Higher ones alias. */
    case 0x3c4: vga.seq_index = value & 7; break;
    case 0x3c5:
        if (vga.seq_index < 5) {
            vga.seq[vga.seq_index] = value & seq_bits[vga.seq_index];
            vga_update();
        }
        break;
    case 0x3c6: vga.dac_mask = value; break;
    case 0x3c7: case 0x3c8:
        vga.dac_index = value;
        vga.dac_part = 0;
        vga.dac_reading = port == 0x3c7;
        break;
    case 0x3c9:
        vga.dac_latch[vga.dac_part] = value;
        if (++vga.dac_part == 3) {
            vga.dac_part = 0;
            vga_set_dac(vga.dac_index++, vga.dac_latch[0], vga.dac_latch[1], vga.dac_latch[2]);
        }
        break;
    case 0x3ce: vga.gc_index = value; break;
    case 0x3cf:
        if (vga.gc_index < 9) {
            vga.gc[vga.gc_index] = value & gc_bits[vga.gc_index];
            /* Bit mask and map selects change per pixel in planar code. */
            if (storage != PLANAR || vga.gc_index == 5 || vga.gc_index == 6)
                vga_update();
        }
        break;
    case 0x3d4: vga.crtc_index = value; break;
    case 0x3d5: {
        unsigned i = vga.crtc_index;
        if (i >= sizeof vga.crtc)
            break;
        if (i < 8 && (vga.crtc[0x11] & 0x80)) {
            if (i == 7) /* only line compare bit 8 stays writable */
                vga.crtc[7] = (vga.crtc[7] & 0xef) | (value & 0x10);
            break;
        }
        vga.crtc[i] = value;
        if (i == 15 && !graphics_enabled())
            video_cursor(vga.crtc[14] << 8 | value);
        break;
    }
    case 0x3da: vga.feature = value; break;
    }
}

/* Character clock to plane address, as wired by the CRTC mode control. */
static uint16_t scan_address(unsigned counter)
{
    counter &= 0xffff;
    if (vga.crtc[0x14] & 0x40)
        return counter << 2 | counter >> 14;
    if (!(vga.crtc[0x17] & 0x40))
        return counter << 1 | (counter >> (vga.crtc[0x17] & 0x20 ? 15 : 13) & 1);
    return counter;
}

static void palette_16(uint8_t map[16])
{
    for (unsigned i = 0; i < 16; ++i) {
        uint8_t c = vga.attr[i & vga.attr[0x12]];
        map[i] = vga.attr[0x10] & 0x80 ? (c & 15) | (vga.attr[0x14] & 15) << 4
                                       : (c & 63) | (vga.attr[0x14] & 12) << 4;
    }
}

/* Plane 2 holds eight tables of 256 glyphs, 32 bytes apart. */
static uint8_t *glyphs(unsigned block)
{
    return planes[2] + (block & 3) * 16384 + (block >> 2 & 1) * 8192;
}

/* INT 10h AH=11h, AL below 20h. Other heights than 16 would change the
   number of rows. Return zero if unsupported. */
int vga_load_font(uint8_t function)
{
    unsigned height = wregs[BX] >> 8, block = wregs[BX] & 7;
    unsigned first = wregs[DX], count = wregs[CX];
    uint32_t source = cpu_address(sregs[ES], wregs[BP]);
    if (function == 3) {
        vga.seq[3] = wregs[BX];
        return 1;
    }
    if (function & 15) {
        if ((function & 15) != 4)
            return 0;
        if (!vga_text_font || (!block && !vga.seq[3])) {
            vga_text_font = 0; /* the backend has a better default font */
            return 1;
        }
        height = 16;
        first = 0;
        count = 256;
        source = vga_rom_font();
    } else if (!height || height > 32 || (function && height != 16)) {
        return 0;
    }
    if (!vga_text_font) {
        uint32_t rom = vga_rom_font();
        for (unsigned i = 0; i < 256 * 16; ++i)
            glyphs(0)[i / 16 * 32 + i % 16] = GetMemAbsB(rom + i);
        vga_text_font = 1;
    }
    for (unsigned i = 0; i < count; ++i) {
        size_t at = glyphs(block) - planes[2] + (size_t)(first + i) * 32;
        for (unsigned y = 0; y < height; ++y)
            planes[2][(at + y) & 0xffff] = GetMemAbsB(source + i * height + y);
    }
    return 1;
}

static uint8_t *compose_text(unsigned *width, unsigned *height)
{
    unsigned columns = vga.crtc[1] + 1, rows = (vga.crtc[9] & 31) + 1;
    unsigned dots = vga.seq[1] & 1 ? 8 : 9, lines = vertical(0x12, 1, 6) + 1;
    *width = columns * dots;
    *height = lines;
    if (!lines || *width * lines > sizeof frame)
        return NULL;
    uint8_t map[16], select = vga.seq[3];
    palette_16(map);
    /* Attribute bit 3 selects between two of the tables. */
    const uint8_t *tables[] = {glyphs((select & 3) | (select >> 2 & 4)),
                               glyphs((select >> 2 & 3) | (select >> 3 & 4))};
    int slow = clock_ns() / 266666667 & 1, fast = clock_ns() / 133333333 & 1;
    int blink = vga.attr[0x10] & 8, extend = dots == 9 && (vga.attr[0x10] & 4);
    unsigned base = vga.crtc[12] << 8 | vga.crtc[13], pitch = vga.crtc[0x13] * 2;
    /* The BIOS takes cursor lines for an 8-line cell. */
    unsigned top = mem[0x461] & 31, bottom = mem[0x460] & 31;
    unsigned cursor = mem[0x451] * COLS + mem[0x450];
    if (mem[0x461] & 0x20 || top > bottom || fast)
        cursor = ~0u;
    if (bottom < 8 && rows > 8) {
        top = (top + 1) * rows / 8 - 1;
        bottom = (bottom + 1) * rows / 8 - 2;
    }
    uint16_t overlay;
    int pointer = mouse_overlay(&overlay);
    for (unsigned y = 0; y < lines; ++y) {
        unsigned row = y / rows, line = y % rows;
        for (unsigned x = 0; x < columns; ++x) {
            unsigned cell = base + row * pitch + x;
            uint16_t value = (int)cell == pointer ? overlay
                                                  : GetMemAbsW(PAGE + (cell * 2 & 0x7fff));
            uint8_t c = value, attribute = value >> 8;
            unsigned bits = tables[attribute >> 3 & 1][c * 32 + line] << 1;
            if (extend && c >= 0xc0 && c < 0xe0)
                bits |= bits >> 1 & 1;
            uint8_t fore = map[attribute & 15], back = map[attribute >> 4 & (blink ? 7 : 15)];
            if (blink && (attribute & 0x80) && slow)
                bits = 0;
            if (cell == cursor && line >= top && line <= bottom)
                bits = 0x1ff;
            uint8_t *out = frame + y * *width + x * dots;
            for (unsigned i = 0; i < dots; ++i)
                out[i] = bits >> (8 - i) & 1 ? fore : back;
        }
    }
    return frame;
}

/* Build the visible frame from register state. The caller may draw on it. */
uint8_t *vga_compose(unsigned *width, unsigned *height, const uint32_t **palette)
{
    if (!graphics_enabled() && !vga_text_font)
        return NULL;
    for (unsigned i = 0; i < 256; ++i) {
        const uint8_t *c = vga.dac + 3 * (i & vga.dac_mask);
        colors[i] = (c[0] * 255u / 63) << 16 | (c[1] * 255u / 63) << 8 | c[2] * 255u / 63;
    }
    *palette = colors;
    if (!graphics_enabled())
        return compose_text(width, height);
    if (vga.vesa_mode) {
        *width = vga.width;
        *height = vga.height;
        for (unsigned y = 0; y < vga.height; ++y)
            for (unsigned x = 0; x < vga.width; ++x)
                frame[y * vga.width + x] =
                    svga_memory[(vga.start + y * vga.pitch + x) % SVGA_SIZE];
        return frame;
    }

    int packed = vga.gc[5] & 0x40;
    unsigned chars = vga.crtc[1] + 1, unit = packed ? 4 : 8, w = chars * unit;
    unsigned lines = vertical(0x12, 1, 6) + 1;
    unsigned repeat = ((vga.crtc[9] & 31) + 1) << (vga.crtc[9] >> 7);
    unsigned h = lines / repeat;
    if (!h || w * h > sizeof frame)
        return NULL; /* halfway through a mode change */
    *width = w;
    *height = h;
    if ((vga.seq[1] & 0x20) || !(vga.attr_index & 0x20)) { /* screen off */
        static const uint32_t black[256];
        *palette = black;
        return frame;
    }

    uint8_t map[16];
    palette_16(map);
    unsigned split_line = vga.crtc[0x18] | (vga.crtc[7] & 0x10) << 4 | (vga.crtc[9] & 0x40) << 3;
    unsigned row = vga.crtc[12] << 8 | vga.crtc[13];
    unsigned pan = packed ? (vga.attr[0x13] & 7) / 2 : vga.attr[0x13] & 7;
    for (unsigned y = 0; y < h; ++y, row += vga.crtc[0x13] * 2) {
        if (y && y * repeat > split_line && (y - 1) * repeat <= split_line) {
            row = 0;
            if (vga.attr[0x10] & 0x20)
                pan = 0;
        }
        uint8_t line[2056];
        for (unsigned c = 0; c < chars + !!pan; ++c) {
            uint16_t at = scan_address(row + c);
            uint8_t p[4], *out = line + c * unit;
            if (storage == LINEAR)
                memcpy(p, mem + 0xa0000 + (at & 0xfffc), 4);
            else
                for (unsigned i = 0; i < 4; ++i)
                    p[i] = planes[i][at];
            if (packed) {
                memcpy(out, p, 4);
                continue;
            }
            for (unsigned i = 0; i < 8; ++i) {
                unsigned bit = 7 - i;
                out[i] = map[(p[0] >> bit & 1) | (p[1] >> bit & 1) << 1 |
                             (p[2] >> bit & 1) << 2 | (p[3] >> bit & 1) << 3];
            }
        }
        memcpy(frame + y * w, line + pan, w);
    }
    return frame;
}
