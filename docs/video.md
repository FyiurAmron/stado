# Video

Graphics need `--backend sdl3`. Console backends exit with a diagnostic at
the first frame. Every resolution fills a 4:3 area with nearest scaling.
[Settings](config.md) cover fullscreen, window size, aspect and the xBR filter.

The `sdl3` window opens when a program first does more than print and read
keys. From then on, text printed through DOS appears there and DOS prompts take
their keys from there, unless they are redirected.

When a program ends in text mode, `sdl3` prints its last screen to the terminal.
On Windows, a console opened only for the runner closes once the window is in
use, or waits for a key if the program ends before that. With `console = keep`,
it always stays and waits. A shell's console is never closed.

| Interface | Modes |
| --- | --- |
| INT 10h | `03h`, `0Dh`, `0Eh`, `10h`, `12h`, `13h` |
| VGA registers | unchained 256-color, e.g. 320x240, 320x400, 360x480 |
| VBE 1.2 | `100h`, `101h`, `103h`, `105h` (8-bit, 64 KiB window at `A000h`) |

`common/vga.c` derives the frame size from CRTC, sequencer and graphics
controller state. It covers write modes 0-3, read modes 0-1, latches, page
flips, split screen and horizontal panning. Status port `3DAh` follows the
programmed timing on the host clock. A retrace missed between two polls is
reported once. For programs that poll VGA status with interrupts masked,
the PIT and VGA use a shared clock during calibration, starting at the first
channel 0 latch or VGA status read. It advances by 50 ns
per translated instruction and 500 ns per port transfer. Enabling interrupts
resumes host timing.

Mode 13h is plain guest RAM. An image that loads sequencer or graphics
controller ports, or a VBE mode set, as constants is translated with
`STADO_VGA`: accesses to `A000h` then check for planar or banked storage,
and block boundaries poll for frames. Other images keep direct memory
access and stop with a diagnostic if they reach such a mode.

Text mode shows characters in the backend's font. `sdl3` draws frames
instead once a program loads its own 16-line font with INT 10h AH=11h, with up
to 512 characters. Console backends keep showing characters.

The `sdl3` font has ASCII, the Polish letters of CP852, and the blocks and lines
of CP437. Codes `BDh` and `BEh` are letters unless a line leads to them.

BIOS font pointers return original 5x7 ASCII glyphs, block elements and lines.
Other characters are blank. Text mode fonts of other heights, CGA modes, text output in graphics modes, vertical fine scrolling,
VBE 2.0 and SVGA chipset registers are not supported.
