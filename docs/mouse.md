# Mouse

`sys` and `sdl3` provide INT 33h on Linux and Windows. `mini` has no mouse:
vector 33h points at an IRET and reset returns AX=0. The other backends do
the same when stdin or stdout is redirected (`sys`) or there is no window
(`sdl3`, see `STADO_SDL_WINDOW`).

## Driver

`src/runtime/common/mouse.c` implements functions 00h-0Bh, 0Fh, 10h, 13h,
15h-17h, 1Ah, 1Bh, 1Dh-21h and 24h. Other functions trap.

- Position follows the host pointer: display area to virtual screen (640x200
  in text, CGA and 13h; 640x350 and 640x480 in the EGA and VGA modes), then
  clamped to the 07h/08h ranges. 04h holds until the host pointer moves.
  Ratio, speed and threshold are stored without effect.
- 0Bh reports equal physical steps on both axes. In graphics modes, one
  mickey is the height of a displayed pixel on a 4:3 screen (8:5 with 200 or
  400 lines, which programs take as square pixels). The first motion after a reset leads from the screen
  center to the host pointer, so programs that only integrate mickeys stay
  aligned with it at 1:1 speed.
- Each call consumes at most one button change, so slow polls miss no click.
- The text cursor is drawn over the page; guest memory keeps the plain cell.
  Graphics cursors are not composed: the host pointer is shown instead, and
  09h is ignored.
- Event handlers (0Ch, 14h, 18h) trap unless the mask is zero. Handler
  addresses are not discovered statically.

Video code calls `mouse_display(width, height)` when the displayed size
differs from what the BIOS mode implies, and `mouse_display(0, 0)` to return.

## Backends

`backend_mouse` in `src/runtime/backend.h` is the whole interface.
`src/runtime/backend/mouse_queue.h` holds the shared event queue.

- `sdl3`: letterbox aware. The host pointer is hidden over the window while
  the guest uses the mouse. `STADO_MOUSE_GRAB=1` selects relative mode with
  unbounded motion, for programs that scale mickeys themselves.
- `sys`, Linux: SGR reports (modes 1002, 1003, 1006), one text cell of
  resolution. The first guest call enables them and holds the terminal raw;
  exit and fatal signals restore it, except SIGKILL. `TERM` unset, `dumb` or
  `linux` means no mouse. DOS handle reads (3Fh) from the terminal bypass the
  report filter.
- `sys`, Windows: console mouse records, with quick edit off until exit.
