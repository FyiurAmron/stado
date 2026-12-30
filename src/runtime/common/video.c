#include "cpu.h"
#include "backend.h"
#include "devices.h"
#include "vga.h"
#include <stdio.h>
#include <unistd.h>

int video_terminal;
static int next_cell = -1;

/* Text needs frames if the guest loads its own font. Backends that only
   have characters keep showing them. */
static int text_frames(void)
{
    return vga_text_font && video_terminal > 1 && !video_graphics();
}

/* The frame is complete here and still indexed. Draw overlays, such as a
   software mouse cursor, on pixels before handing it to the backend. */
void video_present(void)
{
    unsigned width, height;
    const uint32_t *palette;
    int text = !video_graphics();
    if (text && !text_frames())
        return;
    uint8_t *pixels = vga_compose(&width, &height, &palette);
    if (!pixels)
        return;
    /* Unchained modes still report 13h. Tell the mouse what is shown. */
    int standard = text || (!vga.vesa_mode && width == GetMemAbsW(0x44a) * 8u &&
                   height == (GetMemAbsB(0x484) + 1u) * GetMemAbsW(0x485));
    mouse_display(standard ? 0 : width, standard ? 0 : height);
    backend_frame(pixels, width, height, palette);
}

/* Present at most 70 times a second, from whichever poll comes first. */
void video_refresh(void)
{
    static uint64_t next;
    if (!video_graphics() && !text_frames()) {
        backend_update();
        return;
    }
    uint64_t ns = clock_ns();
    if (ns < next)
        return;
    next = ns + 14285714;
    video_present();
}

void video_init(void)
{
    video_terminal = backend_init();
    vga_mode(3);
    SetMemAbsB(0x449, 3);
    SetMemAbsW(0x44a, COLS);
    SetMemAbsW(0x450, 0);
    SetMemAbsW(0x460, 0x607);
    SetMemAbsW(0x463, 0x3d4);
    SetMemAbsB(0x484, ROWS - 1);
    for (unsigned i = 0; i < ROWS * COLS; ++i)
        SetMemAbsW(PAGE + i * 2, 0x720);
}

void video_cursor(unsigned cell)
{
    if (text_frames()) {
        video_refresh();
        return;
    }
    if (video_terminal)
        backend_cursor(cell);
    fflush(stdout);
}

/* Direct Crt STOSW and BIOS writes share the same color text page.
   Redirected output is a transcript of writes, without video_terminal escapes. */
void video_write(unsigned cell, uint16_t value)
{
    if (video_terminal) {
        if (text_frames())
            video_refresh();
        else
            backend_cell(cell, value);
        return;
    }
    if (next_cell >= 0 && ((int)cell != next_cell || cell % COLS == 0))
        putchar('\n');
    uint8_t ch = value;
    putchar(ch < 32 || ch == 127 ? ' ' : ch);
    next_cell = cell + 1;
}

void video_byte(unsigned offset)
{
    if (video_terminal || !(offset & 1))
        video_write(offset / 2, GetMemAbsW(PAGE + (offset & ~1u)));
}

static void scroll(int down, int count, uint16_t from, uint16_t to, uint8_t attribute)
{
    int left = from & 255, top = from >> 8;
    int right = to & 255, bottom = to >> 8;
    if (right >= COLS || bottom >= ROWS || left > right || top > bottom)
        return;
    int height = bottom - top + 1;
    if (!count || count > height)
        count = height;
    for (int n = 0; n < height; ++n) {
        int y = down ? bottom - n : top + n;
        int src = down ? y - count : y + count;
        for (int x = left; x <= right; ++x) {
            uint16_t v = attribute << 8 | ' ';
            if (src >= top && src <= bottom)
                v = GetMemAbsW(PAGE + 2 * (src * COLS + x));
            int cell = y * COLS + x;
            SetMemAbsW(PAGE + 2 * cell, v);
            if (video_terminal)
                video_write(cell, v);
        }
    }
    if (video_terminal)
        video_cursor(mem[0x451] * COLS + mem[0x450]);
    next_cell = -1;
    if (!video_terminal)
        putchar('\n');
}

/* Text output in graphics modes is not supported. It stays in the terminal. */
int video_console(int fd)
{
    return backend_window() && !video_graphics() && isatty(fd);
}

/* INT 10h AH=0Eh. Characters keep the attribute of their cell, and a new line
   at the bottom takes the one at the new cursor. DOS also expands tabs. */
void video_teletype(uint8_t c, int tabs)
{
    if (c == '\t' && tabs) {
        do
            video_teletype(' ', 0);
        while (mem[0x450] & 7);
        return;
    }
    unsigned column = mem[0x450], row = mem[0x451];
    if (row >= ROWS) /* programs hide the cursor there */
        row = ROWS - 1;
    unsigned cell = row * COLS + column;
    uint16_t v = (GetMemAbsW(PAGE + 2 * cell) & 0xff00) | c;
    switch (c) {
    case 7:
        speaker_beep();
        return;
    case 8:
        column -= column > 0;
        break;
    case '\n':
        ++row;
        break;
    case '\r':
        column = 0;
        break;
    default:
        SetMemAbsW(PAGE + 2 * cell, v);
        video_write(cell, v);
        if (++column >= COLS) {
            column = 0;
            ++row;
        }
    }
    int full = row == ROWS;
    row -= full;
    cell = row * COLS + column;
    SetMemAbsW(0x450, row << 8 | column);
    if (full)
        scroll(0, 1, 0, (ROWS - 1) << 8 | (COLS - 1), GetMemAbsB(PAGE + 2 * cell + 1));
    video_cursor(cell);
}

static int set_mode(uint8_t al)
{
    static const struct { uint8_t mode, columns, rows, height; } modes[] = {
        {0x0d, 40, 25, 8}, {0x0e, 80, 25, 8}, {0x10, 80, 25, 14}, {0x12, 80, 30, 16},
        {0x13, 40, 25, 8},
    };
    uint8_t mode = al & 0x7f;
    if (mode == 3) {
        if (video_graphics() || text_frames())
            backend_frame(NULL, 0, 0, NULL);
        mouse_display(0, 0);
        vga_text_font = 0;
        vga_mode(3);
        SetMemAbsB(0x449, 3);
        SetMemAbsW(0x44a, COLS);
        SetMemAbsW(0x450, 0);
        SetMemAbsB(0x484, ROWS - 1);
        SetMemAbsW(0x485, 16);
        if (!(al & 0x80)) {
            for (unsigned i = 0; i < ROWS * COLS; ++i) {
                SetMemAbsW(PAGE + i * 2, 0x720);
                if (video_terminal)
                    backend_cell(i, 0x720);
            }
        }
        video_cursor(0);
        return 1;
    }
    for (unsigned i = 0; i < sizeof modes / sizeof *modes; ++i) {
        if (modes[i].mode != mode)
            continue;
        mouse_display(0, 0);
        vga_text_font = 0;
        vga_mode(mode);
        if (!(al & 0x80))
            vga_clear();
        SetMemAbsB(0x449, mode);
        SetMemAbsW(0x44a, modes[i].columns);
        SetMemAbsW(0x450, 0);
        SetMemAbsB(0x484, modes[i].rows - 1);
        SetMemAbsW(0x485, modes[i].height);
        vga_font_vectors(modes[i].height);
        return 1;
    }
    return 0;
}

/* INT 10h AH=0Ch and 0Dh. Go through the bus like the BIOS does, then
   restore the registers a guest may have programmed. */
static int pixel(int write)
{
    unsigned x = wregs[CX], y = wregs[DX];
    uint8_t color = wregs[AX];
    if (vga.vesa_mode) {
        uint32_t at = (vga.start + y * vga.pitch + x) % SVGA_SIZE;
        if (write)
            svga_memory[at] = color;
        else
            SetModRMRegB(0, svga_memory[at]);
        return 1;
    }
    if (!video_graphics())
        return 0;
    if (!vga_hook) { /* plain mode 13h */
        uint32_t at = 0xa0000 + (uint16_t)(y * 320 + x);
        if (write)
            SetMemAbsB(at, color);
        else
            SetModRMRegB(0, GetMemAbsB(at));
        return 1;
    }
    struct vga_state saved = vga;
    int packed = vga.gc[5] & 0x40, chain = vga.seq[4] & 8;
    uint16_t at = y * vga.crtc[0x13] * 2 * (chain ? 4 : 1) + x / (chain ? 1 : packed ? 4 : 8);
    uint8_t result = 0;
    vga.gc[3] = write && !packed && (color & 0x80) ? 0x18 : 0;
    vga.gc[7] = 15;
    if (packed) {
        vga.seq[2] = chain ? 15 : 1 << (x & 3);
        vga.gc[4] = x & 3;
        vga.gc[8] = 0xff;
        vga.gc[5] = 0x40;
        vga.gc[1] = 0;
        if (write)
            vga_write(at, color);
        else
            result = vga_read(at);
    } else {
        uint8_t bit = 0x80 >> (x & 7);
        vga.seq[2] = 15;
        vga.gc[8] = bit;
        vga.gc[5] = 2;
        for (unsigned p = 0; p < 4; ++p) {
            vga.gc[4] = p;
            result |= !!(vga_read(at) & bit) << p;
        }
        if (write)
            vga_write(at, color & 15);
    }
    vga = saved;
    if (!write)
        SetModRMRegB(0, result);
    return 1;
}

/* INT 10h AH=10h */
static int palette_service(uint8_t al)
{
    uint8_t bl = wregs[BX], bh = wregs[BX] >> 8;
    uint32_t at = cpu_address(sregs[ES], wregs[DX]);
    unsigned first = wregs[BX], count = wregs[CX];
    switch (al) {
    case 0:
        if (bl < sizeof vga.attr)
            vga.attr[bl] = bh;
        break;
    case 1: vga.attr[0x11] = bh; break;
    case 2:
        for (unsigned i = 0; i < 16; ++i)
            vga.attr[i] = GetMemAbsB(at + i);
        vga.attr[0x11] = GetMemAbsB(at + 16);
        break;
    case 3: vga.attr[0x10] = (vga.attr[0x10] & ~8) | (bl & 1) << 3; break;
    case 7: SetModRMRegB(56, bl < sizeof vga.attr ? vga.attr[bl] : 0); break;
    case 8: SetModRMRegB(56, vga.attr[0x11]); break;
    case 9:
        for (unsigned i = 0; i < 16; ++i)
            SetMemAbsB(at + i, vga.attr[i]);
        SetMemAbsB(at + 16, vga.attr[0x11]);
        break;
    case 0x10: vga_set_dac(bl, wregs[DX] >> 8, wregs[CX] >> 8, wregs[CX]); break;
    case 0x12:
        for (unsigned i = 0; i < count && i < 256; ++i, at += 3)
            vga_set_dac(first + i, GetMemAbsB(at), GetMemAbsB(at + 1), GetMemAbsB(at + 2));
        break;
    case 0x13:
        if (!bl)
            vga.attr[0x10] = (vga.attr[0x10] & 0x7f) | bh << 7;
        else
            vga.attr[0x14] = vga.attr[0x10] & 0x80 ? bh & 15 : (bh & 3) << 2;
        break;
    case 0x15: {
        const uint8_t *c = vga.dac + 3 * bl;
        SetModRMRegB(48, c[0]);
        wregs[CX] = c[1] << 8 | c[2];
        break;
    }
    case 0x17:
        for (unsigned i = 0; i < 3 * count && i < 768; ++i)
            SetMemAbsB(at + i, vga.dac[(3 * first + i) % 768]);
        break;
    case 0x18: vga.dac_mask = bl; break;
    case 0x19: SetModRMRegB(24, vga.dac_mask); break;
    case 0x1a:
        wregs[BX] = vga.attr[0x10] & 0x80 ? vga.attr[0x14] << 8 | 1 : (vga.attr[0x14] >> 2) << 8;
        break;
    case 0x1b:
        for (unsigned i = 0; i < count && i < 256; ++i) {
            const uint8_t *c = vga.dac + 3 * ((first + i) & 255);
            uint8_t gray = (c[0] * 77 + c[1] * 151 + c[2] * 28 + 128) >> 8;
            vga_set_dac(first + i, gray, gray, gray);
        }
        break;
    default: return 0;
    }
    return 1;
}

int video_service(uint8_t ah)
{
    unsigned cell = mem[0x451] * COLS + mem[0x450];
    uint8_t al = wregs[AX];
    switch (ah) {
    case 0:
        return set_mode(al);
    case 0x12:
        switch ((uint8_t)wregs[BX]) {
        case 0x36:
            vga.seq[1] = (vga.seq[1] & ~0x20) | (al & 1) << 5;
            /* fall through */
        case 0x30: case 0x31: case 0x32: case 0x33: case 0x34:
            /* scan lines, default palette, addressing, gray, cursor */
            SetModRMRegB(0, 0x12);
            return 1;
        case 0x10: break;
        default: return 0;
        }
        wregs[BX] = 3; /* color, 256 KiB */
        wregs[CX] = 9;
        break;
    case 0x1a:
        if (al > 1)
            return 0;
        if (!al)
            wregs[BX] = 8; /* VGA color */
        SetModRMRegB(0, 0x1a);
        break;
    case 1:
        SetMemAbsW(0x460, wregs[CX]);
        break;
    case 2:
        SetMemAbsW(0x450, wregs[DX]);
        video_cursor(mem[0x451] * COLS + mem[0x450]);
        break;
    case 3:
        wregs[DX] = GetMemAbsW(0x450);
        wregs[CX] = GetMemAbsW(0x460);
        break;
    case 6: case 7:
        scroll(ah == 7, al, wregs[CX], wregs[DX], wregs[BX] >> 8);
        break;
    case 8:
        wregs[AX] = GetMemAbsW(PAGE + 2 * cell);
        break;
    case 9:
        for (unsigned i = 0; i < wregs[CX] && cell + i < ROWS * COLS; ++i) {
            uint16_t v = (wregs[BX] << 8) | al;
            SetMemAbsW(PAGE + 2 * (cell + i), v);
            video_write(cell + i, v);
        }
        break;
    case 0x0f:
        wregs[AX] = mem[0x44a] << 8 | mem[0x449];
        SetModRMRegB(56, mem[0x462]);
        break;
    case 0x11:
        if (al < 0x20 && !video_graphics()) {
            int frames = text_frames();
            if (!vga_load_font(al))
                return 0;
            if (frames && !text_frames()) {
                backend_frame(NULL, 0, 0, NULL);
                for (unsigned i = 0; i < ROWS * COLS; ++i)
                    backend_cell(i, GetMemAbsW(PAGE + 2 * i));
                video_cursor(cell);
            }
            break;
        }
        if (al != 0x30)
            return 0;
        wregs[CX] = video_graphics() ? GetMemAbsW(0x485) : 16;
        SetModRMRegB(16, video_graphics() ? GetMemAbsB(0x484) : ROWS - 1);
        vga_font(wregs[BX] >> 8);
        break;
    case 0x0b:
        if (!(wregs[BX] >> 8))
            vga.attr[0x11] = wregs[BX];
        break;
    case 0x0c: case 0x0d:
        return pixel(ah == 0x0c);
    case 0x10:
        return palette_service(al);
    case 0x4f:
        return vesa_service(al);
    case 0x5f: case 0x6f: /* vendor BIOS probes: registers stay unchanged */
        break;
    default:
        return 0;
    }
    return 1;
}
