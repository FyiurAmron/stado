#ifndef STADO_VGA_H
#define STADO_VGA_H

#include <stdint.h>

/* Everything a guest can program, except video memory. VBE saves and
   restores this structure as one opaque block. */
struct vga_state {
    uint8_t misc, feature;
    uint8_t seq_index, seq[8];
    uint8_t gc_index, gc[9];
    uint8_t crtc_index, crtc[25];
    uint8_t attr_index, attr_data, attr[21];
    uint8_t dac[768], dac_mask, dac_index, dac_part, dac_reading, dac_latch[3];
    uint8_t latch[4];
    uint16_t vesa_mode; /* zero outside the VBE modes below */
    uint8_t bank;
    uint16_t width, height, pitch;
    uint32_t start;
};
extern struct vga_state vga;

enum { VIDEO_BIOS = 0xc000, SVGA_SIZE = 1 << 20 };
extern uint8_t svga_memory[SVGA_SIZE];

/* A000 storage: conventional RAM (text and plain chain-4 mode 13h), or
   vga_read and vga_write. Images that never leave the first kind omit
   the hook and access RAM directly. */
extern int vga_hook, vga_hooked_image;
uint8_t vga_read(uint16_t offset);
void vga_write(uint16_t offset, uint8_t value);
void vga_fetch(uint32_t start, unsigned count);
void vga_store(uint32_t start, unsigned count);

int vga_port(uint16_t port);
uint8_t vga_in(uint16_t port);
void vga_out(uint16_t port, uint8_t value);
int vga_mode(uint8_t mode);
void vga_clear(void);
void vga_update(void);
void vga_set_dac(unsigned index, uint8_t r, uint8_t g, uint8_t b);
void vga_default_dac(uint8_t mode);
void vga_font_vectors(unsigned height);
void vga_font(unsigned selector);
uint32_t vga_rom_font(void); /* 256 glyphs of 16 rows */
/* Nonzero once the guest has loaded glyphs for text mode. */
extern int vga_text_font;
int vga_load_font(uint8_t function);
uint8_t *vga_compose(unsigned *width, unsigned *height, const uint32_t **palette);

int vesa_service(uint8_t al);
int vesa_call(void); /* far call to the window function, for tpc_dispatch */

/* video.c */
int video_graphics(void);
void video_present(void);
void video_refresh(void);
void video_cursor(unsigned cell);
int video_console(int fd); /* a window shows the console text written to it */
void video_teletype(uint8_t c, int tabs);
extern int video_terminal;

/* interrupts.c */
uint64_t clock_ns(void);

#endif
