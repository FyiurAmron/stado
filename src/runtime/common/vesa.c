/* VBE 1.2 for the banked 8-bit modes, INT 10h AH=4Fh. */
#include "cpu.h"
#include "devices.h"
#include "vga.h"
#include <string.h>

static const struct {
    uint16_t number, width, height;
} modes[] = {{0x100, 640, 400}, {0x101, 640, 480}, {0x103, 800, 600}, {0x105, 1024, 768}};
enum { MODES = sizeof modes / sizeof *modes };

/* Offsets in the video BIOS segment. The bytes at its start stay zero, as
   chipset signatures live there. */
enum { WINDOW = 0x0f00, MODE_LIST = 0x0f10, OEM = 0x0f20 };

_Static_assert(sizeof vga <= 1024, "VBE state buffer");

static void far_pointer(uint32_t at, uint16_t offset)
{
    SetMemAbsW(at, offset);
    SetMemAbsW(at + 2, VIDEO_BIOS);
}

static int find(unsigned number)
{
    for (int i = 0; i < MODES; ++i)
        if (modes[i].number == number)
            return i;
    return -1;
}

static int controller_info(uint32_t at)
{
    static const char oem[] = "stado";
    for (unsigned i = 0; i < 256; ++i)
        SetMemAbsB(at + i, i < 4 ? "VESA"[i] : 0);
    for (unsigned i = 0; i < sizeof oem; ++i)
        SetMemAbsB(VIDEO_BIOS * 16 + OEM + i, oem[i]);
    for (unsigned i = 0; i <= MODES; ++i)
        SetMemAbsW(VIDEO_BIOS * 16 + MODE_LIST + 2 * i, i < MODES ? modes[i].number : 0xffff);
    SetMemAbsW(at + 4, 0x102);
    far_pointer(at + 6, OEM);
    far_pointer(at + 14, MODE_LIST);
    SetMemAbsW(at + 18, SVGA_SIZE / 65536);
    return 1;
}

static int mode_info(uint32_t at, unsigned number)
{
    int i = find(number);
    if (i < 0)
        return 0;
    unsigned w = modes[i].width, h = modes[i].height;
    for (unsigned n = 0; n < 256; ++n)
        SetMemAbsB(at + n, 0);
    SetMemAbsW(at, 0x1b);    /* supported, optional fields, color, graphics */
    SetMemAbsB(at + 2, 7);   /* window A: relocatable, readable, writable */
    SetMemAbsW(at + 4, 64);  /* granularity, KiB */
    SetMemAbsW(at + 6, 64);  /* size, KiB */
    SetMemAbsW(at + 8, 0xa000);
    far_pointer(at + 12, WINDOW);
    SetMemAbsW(at + 16, w);  /* bytes per line */
    SetMemAbsW(at + 18, w);
    SetMemAbsW(at + 20, h);
    SetMemAbsB(at + 22, 8);  /* character cell */
    SetMemAbsB(at + 23, 16);
    SetMemAbsB(at + 24, 1);  /* planes */
    SetMemAbsB(at + 25, 8);  /* bits per pixel */
    SetMemAbsB(at + 26, 1);  /* banks */
    SetMemAbsB(at + 27, 4);  /* packed pixels */
    SetMemAbsB(at + 29, SVGA_SIZE / (w * h) - 1);
    SetMemAbsB(at + 30, 1);
    return 1;
}

static int set_mode(uint16_t request)
{
    unsigned number = request & 0x7fff;
    int i = find(number);
    if (i < 0) {
        if (number > 0x7f)
            return 0;
        wregs[AX] = number | (request >> 8 & 0x80);
        return video_service(0);
    }
    /* Mode 13h registers with 60 Hz timing keep status polling and saved
       register images sensible. Scanout uses the VBE geometry. */
    vga_mode(0x12);
    vga.seq[4] = 0x0e;
    vga.gc[5] = 0x40;
    vga.attr[0x10] = 0x41;
    vga_default_dac(0x13);
    vga.vesa_mode = number;
    vga.width = vga.pitch = modes[i].width;
    vga.height = modes[i].height;
    vga.start = 0;
    vga_update();
    if (!(request & 0x8000))
        vga_clear();
    SetMemAbsB(0x449, 0x60 | (number & 15)); /* outside the standard range */
    SetMemAbsW(0x44a, vga.width / 8);
    SetMemAbsW(0x450, 0);
    SetMemAbsB(0x484, vga.height / 16 - 1);
    SetMemAbsW(0x485, 16);
    vga_font_vectors(16);
    mouse_display(vga.width, vga.height); /* a driver reset may precede any frame */
    return 1;
}

static int state(void)
{
    uint32_t at = cpu_address(sregs[ES], wregs[BX]);
    struct vga_state copy;
    switch (wregs[DX] & 255) {
    case 0:
        wregs[BX] = (sizeof vga + 63) / 64;
        return 1;
    case 1:
        for (unsigned i = 0; i < sizeof vga; ++i)
            SetMemAbsB(at + i, ((uint8_t *)&vga)[i]);
        return 1;
    case 2:
        for (unsigned i = 0; i < sizeof vga; ++i)
            ((uint8_t *)&copy)[i] = GetMemAbsB(at + i);
        /* Indexes and geometry come back from guest memory. */
        if (copy.seq_index > 7 || copy.dac_part > 2 || copy.width > 1024 || copy.height > 768 ||
            (copy.vesa_mode && (find(copy.vesa_mode) < 0 || copy.pitch < copy.width || !copy.width)))
            return 0;
        vga = copy;
        vga_update();
        return 1;
    }
    return 0;
}

static int window(void)
{
    if (!vga.vesa_mode || (uint8_t)wregs[BX])
        return 0; /* only window A */
    if (wregs[BX] >> 8 == 1) {
        wregs[DX] = vga.bank;
        return 1;
    }
    if (wregs[BX] >> 8 || wregs[DX] >= SVGA_SIZE / 65536)
        return 0;
    vga.bank = wregs[DX];
    return 1;
}

static int line_length(void)
{
    uint8_t bl = wregs[BX];
    if (!vga.vesa_mode || bl > 1)
        return 0;
    if (!bl) {
        unsigned pitch = (wregs[CX] + 7u) & ~7u;
        if (pitch < vga.width || pitch * vga.height > SVGA_SIZE)
            return 0;
        vga.pitch = pitch;
        vga.start = 0;
    }
    wregs[BX] = wregs[CX] = vga.pitch;
    wregs[DX] = SVGA_SIZE / vga.pitch;
    return 1;
}

static int display_start(void)
{
    uint8_t bl = wregs[BX];
    if (!vga.vesa_mode)
        return 0;
    if (bl == 1) {
        SetModRMRegB(56, 0);
        wregs[CX] = vga.start % vga.pitch;
        wregs[DX] = vga.start / vga.pitch;
        return 1;
    }
    uint32_t start = (uint32_t)wregs[DX] * vga.pitch + wregs[CX];
    if ((bl & 0x7f) || start >= SVGA_SIZE)
        return 0;
    vga.start = start;
    return 1;
}

int vesa_service(uint8_t al)
{
    uint32_t buffer = cpu_address(sregs[ES], wregs[DI]);
    int ok = 0;
    switch (al) {
    case 0: ok = controller_info(buffer); break;
    case 1: ok = mode_info(buffer, wregs[CX]); break;
    case 2: ok = set_mode(wregs[BX]); break;
    case 3:
        wregs[BX] = vga.vesa_mode ? vga.vesa_mode : GetMemAbsB(0x449);
        ok = 1;
        break;
    case 4: ok = state(); break;
    case 5: ok = window(); break;
    case 6: ok = line_length(); break;
    case 7: ok = display_start(); break;
    }
    /* AL is 4Fh even on failure: the interface exists. */
    wregs[AX] = ok ? 0x004f : 0x014f;
    return 1;
}

/* A guest calls the window function directly, with BX and DX as for
   AX=4F05h. Its FAR CALL lands in a segment with no translated code. */
int vesa_call(void)
{
    if (sregs[CS] != VIDEO_BIOS || ip != WINDOW)
        return 0;
    window();
    ip = PopWord();
    sregs[CS] = PopWord();
    return 1;
}
