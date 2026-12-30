/* Use the public seam and SDL event queue, including the BIOS peek path. */
#include "cpu.h"
#include "backend.h"
#include "vga.h"
#include <SDL3/SDL.h>
#include "backend/sdl3/nuked/opl3.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifndef _WIN32
#include <pty.h>
#include <sys/wait.h>
#include <unistd.h>
#endif

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

static void opl(uint8_t reg, uint8_t value)
{
    port_out(0x388, reg);
    port_out(0x389, value);
}

/* Observe the actual audio callback, including port routing and resampling. */
static SDL_AtomicInt loud, quiet;
void __real_OPL3_GenerateResampled(opl3_chip *, int16_t *);
void __wrap_OPL3_GenerateResampled(opl3_chip *chip, int16_t *pair)
{
    __real_OPL3_GenerateResampled(chip, pair);
    int sample = (pair[0] + pair[1]) / 2;
    if (abs(sample) > 500)
        SDL_AddAtomicInt(&loud, 1);
    if (abs(sample) < 8)
        SDL_AddAtomicInt(&quiet, 1);
    else
        SDL_SetAtomicInt(&quiet, 0);
}

static void adlib(void)
{
    opl(4, 0x60);
    opl(4, 0x80);
    assert(!(port_in(0x388) & 0xe0));
    opl(2, 255);
    opl(4, 0x21);
    for (int i = 0; i < 100; ++i)
        port_in(0x388);
    assert((port_in(0x388) & 0xe0) == 0xc0);
    opl(4, 0x60);
    opl(4, 0x80);
    assert(!port_in(0x388));

    /* A synthetic key-on/key-off must give a nonconstant signal then decay. */
    const uint8_t writes[][2] = {
        {0x20, 0x21}, {0x23, 0x21}, {0x60, 0xf0}, {0x63, 0xf0},
        {0x80, 15}, {0x83, 15}, {0xa0, 0x44}, {0xb0, 0x32},
    };
    for (unsigned i = 0; i < SDL_arraysize(writes); ++i)
        opl(writes[i][0], writes[i][1]);
    Uint64 deadline = SDL_GetTicks() + 2000;
    while (SDL_GetAtomicInt(&loud) < 256 && SDL_GetTicks() < deadline)
        SDL_Delay(1);
    assert(SDL_GetAtomicInt(&loud) >= 256);
    opl(0xb0, 0);
    deadline = SDL_GetTicks() + 2000;
    while (SDL_GetAtomicInt(&quiet) < 1024 && SDL_GetTicks() < deadline)
        SDL_Delay(1);
    assert(SDL_GetAtomicInt(&quiet) >= 1024);
}

static void sound_blaster(void)
{
    port_out(0x226, 1);
    port_out(0x226, 0);
    assert(port_in(0x22e) == 0x80 && port_in(0x22a) == 0xaa);
    assert(!port_in(0x22e) && !port_in(0x22c));
    port_out(0x22c, 0xe1);
    assert(port_in(0x22a) == 2 && port_in(0x22a) == 1);
    /* Single-cycle playback straddles the DMA page boundary. */
    for (unsigned i = 0; i < 256; ++i)
        mem[0x30000 + ((i + 0xff80) & 0xffff)] = i;
    port_out(0x0a, 5);
    port_out(0x0c, 0);
    port_out(0x0b, 0x49);
    port_out(2, 0x80);
    port_out(2, 0xff);
    port_out(0x83, 3);
    port_out(3, 255);
    port_out(3, 0);
    port_out(0x0a, 1);
    port_out(0x22c, 0xd1);
    port_out(0x22c, 0x40);
    port_out(0x22c, 131); /* 8000 Hz */
    port_out(0x22c, 0x14);
    port_out(0x22c, 255);
    port_out(0x22c, 0);
    Uint64 deadline = SDL_GetTicks() + 2000;
    while (!backend_pcm_done() && SDL_GetTicks() < deadline)
        SDL_Delay(1);
    assert(backend_pcm_done());
    SetMemAbsW(60, 123);
    SetMemAbsW(62, TPC_LOAD);
    port_out(0x21, 0x80);
    assert(!service_irq());
    port_out(0x21, 0);
    assert(service_irq() && ip == 123 && sregs[CS] == TPC_LOAD);
    assert(!service_irq());
    port_in(0x22e);
    ip = PopWord();
    sregs[CS] = PopWord();
    do_popf();
    SetMemAbsW(60, 15);
    SetMemAbsW(62, 0);
}

static void joystick(void)
{
    assert(SDL_InitSubSystem(SDL_INIT_JOYSTICK));
    SDL_VirtualJoystickDesc desc;
    SDL_INIT_INTERFACE(&desc);
    desc.naxes = 2;
    desc.nbuttons = 4;
    SDL_JoystickID id = SDL_AttachVirtualJoystick(&desc);
    assert(id);
    SDL_Joystick *js = SDL_OpenJoystick(id);
    assert(js && SDL_SetJoystickVirtualAxis(js, 0, INT16_MIN));
    assert(SDL_SetJoystickVirtualAxis(js, 1, INT16_MAX));
    assert(SDL_SetJoystickVirtualButton(js, 0, true));
    port_out(0x201, 0);
    assert((port_in(0x201) & 0x33) == 0x23);
    for (int i = 0; i < 64; ++i)
        port_in(0x201);
    assert((port_in(0x201) & 3) == 2);
    for (int i = 0; i < 512; ++i)
        port_in(0x201);
    assert(!(port_in(0x201) & 3));
    SDL_CloseJoystick(js);
    assert(SDL_DetachVirtualJoystick(id));
    port_out(0x201, 0);
    assert(port_in(0x201) == 0xff);
}

static SDL_Joystick *virtual_pad(SDL_JoystickID *id)
{
    assert(SDL_InitSubSystem(SDL_INIT_GAMEPAD));
    SDL_VirtualJoystickDesc desc;
    SDL_INIT_INTERFACE(&desc);
    desc.type = SDL_JOYSTICK_TYPE_GAMEPAD;
    desc.naxes = SDL_GAMEPAD_AXIS_COUNT;
    desc.nbuttons = SDL_GAMEPAD_BUTTON_DPAD_RIGHT + 1;
    *id = SDL_AttachVirtualJoystick(&desc);
    assert(*id && SDL_IsGamepad(*id));
    SDL_Joystick *js = SDL_OpenJoystick(*id);
    assert(js);
    /* Triggers rest at the low end. */
    SDL_SetJoystickVirtualAxis(js, SDL_GAMEPAD_AXIS_LEFT_TRIGGER, INT16_MIN);
    SDL_SetJoystickVirtualAxis(js, SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, INT16_MIN);
    return js;
}

/* An unmapped gamepad is the DOS joystick. */
static void gamepad(void)
{
    SDL_JoystickID id;
    SDL_Joystick *js = virtual_pad(&id);
    int16_t axes[2];
    uint8_t buttons;
    SDL_SetJoystickVirtualAxis(js, SDL_GAMEPAD_AXIS_LEFTX, 20000);
    SDL_SetJoystickVirtualButton(js, SDL_GAMEPAD_BUTTON_DPAD_UP, true);
    SDL_SetJoystickVirtualButton(js, SDL_GAMEPAD_BUTTON_EAST, true);
    assert(backend_joystick(axes, &buttons)); /* opens it */
    assert(backend_joystick(axes, &buttons));
    assert(abs(axes[0] - 20000) < 300 && axes[1] == INT16_MIN && buttons == 2);
    assert(!backend_scan());
    SDL_CloseJoystick(js);
    assert(SDL_DetachVirtualJoystick(id));
    assert(!backend_joystick(axes, &buttons));
}

/* Read a presented frame back. X and Y are eighths of the picture. */
static Uint32 shown(int x, int y)
{
    int count;
    SDL_Window **windows = SDL_GetWindows(&count);
    SDL_Renderer *renderer = SDL_GetRenderer(windows[0]);
    SDL_free(windows);
    SDL_FRect view;
    int w, h;
    SDL_RendererLogicalPresentation mode;
    assert(SDL_GetRenderLogicalPresentationRect(renderer, &view));
    assert(SDL_GetRenderLogicalPresentation(renderer, &w, &h, &mode));
    assert(h == 300 || SDL_fabsf(view.w * 3 - view.h * 4) < 4);
    SDL_Rect at = {view.x + view.w * x / 8, view.y + view.h * y / 8, 1, 1};
    SDL_SetRenderLogicalPresentation(renderer, 0, 0, SDL_LOGICAL_PRESENTATION_DISABLED);
    SDL_Surface *copy = SDL_RenderReadPixels(renderer, &at);
    SDL_SetRenderLogicalPresentation(renderer, w, h, mode);
    Uint8 r, g, b;
    assert(copy && SDL_ReadSurfacePixel(copy, 0, 0, &r, &g, &b, NULL));
    SDL_DestroySurface(copy);
    return r << 16 | g << 8 | b;
}

/* The texture follows size changes, and each size fills the same area. */
static void frames(void)
{
    static uint8_t pixels[1024 * 768];
    static const uint32_t colors[256] = {0xff0000, 0x00ff00, 0x0000ff, 0xffffff};
    static const int sizes[][2] = {{320, 200}, {360, 480}, {1024, 768}, {320, 400}, {320, 200}};
    for (unsigned i = 0; i < SDL_arraysize(sizes); ++i) {
        int w = sizes[i][0], h = sizes[i][1];
        for (int y = 0; y < h; ++y)
            for (int x = 0; x < w; ++x)
                pixels[y * w + x] = (y >= h / 2) * 2 + (x >= w / 2);
        backend_frame(pixels, w, h, colors);
        assert(shown(1, 1) == 0xff0000 && shown(7, 1) == 0x00ff00);
        assert(shown(1, 7) == 0x0000ff && shown(7, 7) == 0xffffff);
    }
}

/* Same picture through the shader, or through the fallback without OpenGL. */
static void filtered(void)
{
    frames();
    int count;
    SDL_Window **windows = SDL_GetWindows(&count);
    bool gl = !strcmp(SDL_GetRendererName(SDL_GetRenderer(windows[0])), "opengl");
    SDL_free(windows);
    assert(gl || !getenv("STADO_TEST_GL"));
    /* A diagonal edge: an even step through the middle becomes a blend. */
    static uint8_t pixels[16 * 12];
    static const uint32_t colors[256] = {0x000000, 0xffffff};
    for (int y = 0; y < 12; ++y)
        for (int x = 0; x < 16; ++x)
            pixels[y * 16 + x] = x > y;
    backend_frame(pixels, 16, 12, colors);
    int blends = 0;
    for (int i = 1; i < 8; ++i) {
        for (int j = 1; j < 8; ++j) {
            Uint32 c = shown(i, j);
            blends += c && c != 0xffffff;
        }
    }
    assert(gl ? blends > 0 : !blends);
    /* Text after graphics: the shader must leave SDL's state usable. */
    backend_frame(NULL, 0, 0, NULL);
    for (int i = 0; i < 2000; ++i)
        backend_cell(i, 0x2020);
    backend_key(1);
    printf("Filter passed (%s)\n", gl ? "OpenGL" : "fallback");
    exit(0);
}

static void mouse_call(unsigned function)
{
    wregs[AX] = function;
    dos_interrupt(0x33);
}

static void mouse_at(SDL_Window *window, float x, float y)
{
    SDL_Event event = {.motion = {.type = SDL_EVENT_MOUSE_MOTION}};
    event.motion.windowID = SDL_GetWindowID(window);
    event.motion.x = x;
    event.motion.y = y;
    assert(SDL_PushEvent(&event));
}

static void mouse_button(SDL_Window *window, float x, float y, int button, bool down)
{
    SDL_Event event = {.button = {.type = down ? SDL_EVENT_MOUSE_BUTTON_DOWN
                                              : SDL_EVENT_MOUSE_BUTTON_UP}};
    event.button.windowID = SDL_GetWindowID(window);
    event.button.x = x;
    event.button.y = y;
    event.button.button = button;
    event.button.down = down;
    assert(SDL_PushEvent(&event));
}

/* Mode 13h fills a 4:3 area. Widen the window to add side bars. */
static void pointer(void)
{
    int count;
    SDL_Window **windows = SDL_GetWindows(&count);
    SDL_Window *window = windows[0];
    SDL_free(windows);
    assert(SDL_SetWindowSize(window, 1000, 600) && SDL_SyncWindow(window));
    backend_frame(mem + 0xa0000, 320, 200, (const uint32_t[256]){0});
    assert(SDL_CursorVisible());
    mouse_call(0);
    assert(wregs[AX] == 0xffff && wregs[BX] == 3 && !SDL_CursorVisible());
    mouse_at(window, 500, 300);
    mouse_call(0x0b);
    mouse_at(window, 100, 0); /* left edge of the picture */
    mouse_call(3);
    assert(!wregs[CX] && !wregs[DX] && !wregs[BX]);
    mouse_call(0x0b);
    assert((int16_t)wregs[CX] == -160 && (int16_t)wregs[DX] == -100);
    mouse_at(window, 500, 300);
    mouse_call(3);
    assert(wregs[CX] == 320 && wregs[DX] == 100);
    mouse_at(window, 990, 599); /* in the right bar */
    mouse_call(3);
    assert(wregs[CX] == 638 && wregs[DX] == 199);
    /* A keyboard poll must not swallow a click, nor the mouse a key. */
    mouse_button(window, 500, 300, SDL_BUTTON_RIGHT, true);
    mouse_button(window, 500, 300, SDL_BUTTON_RIGHT, false);
    SDL_Event arrow = {.key = {.type = SDL_EVENT_KEY_DOWN, .scancode = SDL_SCANCODE_UP}};
    assert(SDL_PushEvent(&arrow));
    mouse_button(window, 500, 300, SDL_BUTTON_LEFT, true);
    mouse_call(3);
    assert(wregs[BX] == 2 && wregs[CX] == 320);
    assert(backend_scan() == 0x48 && !backend_scan());
    mouse_call(3);
    assert(!wregs[BX]);
    mouse_call(3);
    assert(wregs[BX] == 1);
    mouse_call(1); /* no graphics cursor: the host pointer stands in */
    mouse_call(3);
    assert(SDL_CursorVisible());
    mouse_call(2);
    mouse_call(3);
    assert(!SDL_CursorVisible());
}

/* Relative mode passes motion on after the position reaches an edge. */
static void grabbed(void)
{
    int count, total = 0;
    SDL_Window **windows = SDL_GetWindows(&count);
    SDL_Event event = {.motion = {.type = SDL_EVENT_MOUSE_MOTION}};
    event.motion.windowID = SDL_GetWindowID(windows[0]);
    SDL_free(windows);
    wregs[AX] = 0x13;
    dos_interrupt(0x10);
    backend_frame(mem + 0xa0000, 320, 200, (const uint32_t[256]){0});
    mouse_call(0);
    mouse_call(0x0b);
    assert(!wregs[CX] && !wregs[DX]);
    for (int i = 0; i < 1000; ++i) {
        event.motion.xrel = 1;
        assert(SDL_PushEvent(&event));
        mouse_call(0x0b);
        total += (int16_t)wregs[CX];
    }
    /* The window is 1280x600 around a 320x240 picture. */
    assert(total >= 398 && total <= 400);
    mouse_call(3);
    assert(wregs[CX] == 638 && wregs[DX] == 100);
    /* DOS reads an extended key in two calls, after a status check too. */
    for (int function = 6; function <= 8; ++function) {
        event = (SDL_Event){.key = {.type = SDL_EVENT_KEY_DOWN, .key = SDLK_UP}};
        assert(SDL_PushEvent(&event));
        wregs[AX] = 0x0b00;
        dos_interrupt(0x21);
        assert((wregs[AX] & 255) == 0xff);
        for (int part = 0; part < 2; ++part) {
            wregs[AX] = function << 8 | 0x55;
            wregs[DX] = 0xff;
            dos_interrupt(0x21);
            assert((wregs[AX] & 255) == (part ? 0x48 : 0));
            assert(function != 6 || !ZF);
        }
        wregs[AX] = 0x0b00;
        dos_interrupt(0x21);
        assert(!(wregs[AX] & 255));
    }
    puts("Grabbed mouse passed");
    exit(0);
}

static void press(SDL_Scancode scan, SDL_Keymod mod, bool down)
{
    SDL_Event event = {.key = {.type = down ? SDL_EVENT_KEY_DOWN : SDL_EVENT_KEY_UP}};
    event.key.scancode = scan;
    event.key.mod = mod;
    event.key.down = down;
    assert(SDL_PushEvent(&event) == (down || (scan != SDL_SCANCODE_F11 && !(mod & SDL_KMOD_GUI))));
}

/* Each poll path toggles; the guest sees neither press nor release. */
static void fullscreen(void)
{
    int count;
    SDL_Window **windows = SDL_GetWindows(&count);
    SDL_Window *window = windows[0];
    SDL_free(windows);
    assert(!(SDL_GetWindowFlags(window) & SDL_WINDOW_FULLSCREEN));
    press(SDL_SCANCODE_F11, 0, true);
    press(SDL_SCANCODE_F11, 0, false);
    assert(!backend_scan());
    SDL_SyncWindow(window);
    assert(SDL_GetWindowFlags(window) & SDL_WINDOW_FULLSCREEN);
    press(SDL_SCANCODE_RETURN, SDL_KMOD_LGUI, true);
    press(SDL_SCANCODE_RETURN, SDL_KMOD_LGUI, false);
    assert(backend_key(1) == EOF);
    SDL_SyncWindow(window);
    assert(!(SDL_GetWindowFlags(window) & SDL_WINDOW_FULLSCREEN));
    /* Alt+Enter belongs to the guest by default. */
    press(SDL_SCANCODE_RETURN, SDL_KMOD_LALT, true);
    press(SDL_SCANCODE_RETURN, SDL_KMOD_LALT, false);
    assert(backend_scan() == 0x1c && backend_scan() == 0x9c);
}

static int key(int peek)
{
    wregs[AX] = peek << 8;
    dos_interrupt(0x16);
    return peek && ZF ? -1 : wregs[AX];
}

/* South and L1 are Space, L2 is Left Alt, the directions are arrows. */
static void pad_keys(void)
{
    SDL_JoystickID id;
    SDL_Joystick *js = virtual_pad(&id);
    int16_t axes[2];
    uint8_t buttons;
    for (int i = 0; i < 4; ++i)
        assert(!backend_scan()); /* opens the pad */
    SDL_SetJoystickVirtualButton(js, SDL_GAMEPAD_BUTTON_SOUTH, true);
    assert(backend_scan() == 0x39 && !backend_scan());
    SDL_SetJoystickVirtualButton(js, SDL_GAMEPAD_BUTTON_LEFT_SHOULDER, true);
    assert(!backend_scan());
    SDL_SetJoystickVirtualButton(js, SDL_GAMEPAD_BUTTON_SOUTH, false);
    assert(!backend_scan());
    SDL_SetJoystickVirtualButton(js, SDL_GAMEPAD_BUTTON_LEFT_SHOULDER, false);
    assert(backend_scan() == 0xb9 && !backend_scan());

    /* One axis event can release a key and press another. */
    SDL_SetJoystickVirtualAxis(js, SDL_GAMEPAD_AXIS_LEFTX, INT16_MIN);
    assert(backend_scan() == 0x4b && !backend_scan());
    SDL_SetJoystickVirtualAxis(js, SDL_GAMEPAD_AXIS_LEFTX, INT16_MAX);
    assert(backend_scan() == 0xcb && backend_scan() == 0x4d && !backend_scan());
    SDL_SetJoystickVirtualAxis(js, SDL_GAMEPAD_AXIS_LEFTX, 14000); /* still held */
    assert(!backend_scan());

    /* Mapped controls leave the port, the others stay. */
    SDL_SetJoystickVirtualButton(js, SDL_GAMEPAD_BUTTON_EAST, true);
    assert(backend_joystick(axes, &buttons));
    assert(!axes[0] && !axes[1] && buttons == 2);

    /* BIOS reads: a held key repeats, also while blocking. */
    for (int i = 0; i < 3; ++i)
        assert(key(0) == 0x4d00);
    SDL_SetJoystickVirtualAxis(js, SDL_GAMEPAD_AXIS_LEFTX, 0);
    SDL_Delay(300);
    assert(key(1) == -1);
    SDL_SetJoystickVirtualAxis(js, SDL_GAMEPAD_AXIS_LEFT_TRIGGER, INT16_MAX);
    assert(key(1) == -1 && (backend_shift() & BIOS_ALT));
    SDL_SetJoystickVirtualAxis(js, SDL_GAMEPAD_AXIS_LEFT_TRIGGER, INT16_MIN);
    assert(key(1) == -1 && !(backend_shift() & BIOS_ALT));
    SDL_SetJoystickVirtualButton(js, SDL_GAMEPAD_BUTTON_SOUTH, true);
    assert(key(0) == 0x3920);

    /* Unplugging releases what was held. */
    SDL_CloseJoystick(js);
    assert(SDL_DetachVirtualJoystick(id));
    assert(backend_scan() == 0xb9 && !backend_scan());
    puts("Gamepad keys passed");
    exit(0);
}

/* Look at the first column of a character in the middle of the window. Double
   lines pass there. BEh is a letter unless a line leads to it. */
static void lines(void)
{
    static const struct { uint8_t left, c; bool set; } cases[] = {
        {' ', 0xcd, true}, {' ', 0xc4, false}, {0xcd, 0xbe, true}, {0xb9, 0xbe, false},
        {' ', 0xb5, true}, {' ', 0xb1, false}, {' ', 0xb2, true}, {' ', 0xdd, true},
        {' ', 0xde, false},
    };
    for (unsigned i = 0; i < SDL_arraysize(cases); ++i) {
        SetMemW(ES, 12 * 160 + 39 * 2, 0x700 | cases[i].left);
        SetMemW(ES, 12 * 160 + 40 * 2, 0x700 | cases[i].c);
        key(1);
        if (!shown(4, 4) == cases[i].set)
            fprintf(stderr, "Unexpected shape: %x\n", cases[i].c);
        assert(shown(4, 4) == (cases[i].set ? 0xaaaaaa : 0));
    }
}

#ifndef _WIN32
/* End a program in one of three ways. Its last text screen is the terminal's
   to keep, unless the user closed the window or it shows graphics. */
enum { DONE, CLOSED, GRAPHICS };
static void ending(int how, const char *expected)
{
    int terminal, status;
    pid_t child = forkpty(&terminal, NULL, NULL, NULL);
    assert(child >= 0);
    if (!child) {
        wregs[AX] = 3;
        dos_interrupt(0x10);
        static const char text[] = "No \x9d\xbe.MOD \xd4\xd1\xbe";
        for (unsigned i = 0; text[i]; ++i)
            SetMemW(ES, 3 * 160 + i * 2, 0x700 | (uint8_t)text[i]);
        SetMemW(ES, 5 * 160 + 4, 0x7df); /* half block */
        if (how == CLOSED) {
            SDL_Event event = {.type = SDL_EVENT_WINDOW_CLOSE_REQUESTED};
            assert(SDL_PushEvent(&event));
            key(0);
        }
        if (how == GRAPHICS) {
            wregs[AX] = 0x93; /* leave the memory alone */
            dos_interrupt(0x10);
            video_present();
        }
        wregs[AX] = 0x4c00;
        dos_interrupt(0x21);
    }
    char out[4096] = "";
    ssize_t size = 0, count;
    while ((count = read(terminal, out + size, sizeof out - 1 - size)) > 0)
        size += count;
    close(terminal);
    assert(waitpid(child, &status, 0) == child && WIFEXITED(status) && !WEXITSTATUS(status));
    if (strcmp(out, expected))
        fprintf(stderr, "Unexpected text after ending %d: %s\n", how, out);
    assert(!strcmp(out, expected));
}
#endif

void tpc_run(void)
{
    /* A console-only compiler must not create an SDL window at startup. */
    assert(!SDL_WasInit(SDL_INIT_VIDEO));
    sregs[ES] = 0xb800;
    SetMemW(ES, 0, 0x1f41);
    int count = 0;
    SDL_Window **windows = SDL_GetWindows(&count);
    assert(windows && count == 1 && SDL_GetRenderer(windows[0]));
    SDL_free(windows);
    assert(key(1) == -1);
    if (getenv("STADO_MOUSE_GRAB"))
        grabbed();
    if (getenv("STADO_FILTER"))
        filtered();
    if (getenv("STADO_PAD_SOUTH"))
        pad_keys();
#ifndef _WIN32
    ending(DONE, "No \u0141\u017c.MOD \u2558\u2564\u255b\r\n\r\n  \u2580\r\n");
    ending(CLOSED, "");
    ending(GRAPHICS, "");
#endif
    lines();
    SDL_Event text = {.type = SDL_EVENT_TEXT_INPUT};
    text.text.text = "X\xc5\x81";
    assert(SDL_PushEvent(&text));
    assert(key(1) == 'X' && key(1) == 'X' && key(0) == 'X');
    assert(key(0) == 0x9d);
    SDL_Event arrow = {.key = {.type = SDL_EVENT_KEY_DOWN}};
    arrow.key.key = SDLK_UP;
    assert(SDL_PushEvent(&arrow));
    assert(key(0) == 0x4800);
    static const struct { SDL_Scancode scan; SDL_Keymod mod; int key; } commands[] = {
        {SDL_SCANCODE_F1, 0, 0x3b00}, {SDL_SCANCODE_F10, SDL_KMOD_LSHIFT, 0x5d00},
        {SDL_SCANCODE_S, SDL_KMOD_LALT, 0x1f00}, {SDL_SCANCODE_PAGEUP, 0, 0x4900},
        {SDL_SCANCODE_DELETE, 0, 0x5300}, {SDL_SCANCODE_A, SDL_KMOD_LCTRL, 0x1e01},
    };
    for (unsigned i = 0; i < SDL_arraysize(commands); ++i) {
        SDL_Event event = {.key = {.type = SDL_EVENT_KEY_DOWN}};
        event.key.scancode = commands[i].scan;
        event.key.mod = commands[i].mod;
        assert(SDL_PushEvent(&event));
        assert(key(0) == commands[i].key);
    }
    SDL_Event altgr = {.key = {.type = SDL_EVENT_KEY_DOWN, .scancode = SDL_SCANCODE_L}};
    altgr.key.mod = SDL_KMOD_RALT;
    SDL_Event alt = {.key = {.type = SDL_EVENT_KEY_DOWN, .scancode = SDL_SCANCODE_LALT}};
    alt.key.mod = SDL_KMOD_LALT;
    assert(SDL_PushEvent(&alt));
    assert(SDL_PushEvent(&altgr));
    assert(key(1) == -1 && key(1) == -1); /* gives text instead */
    SDL_SetModState(SDL_KMOD_LALT | SDL_KMOD_RSHIFT);
    wregs[AX] = 0x200;
    dos_interrupt(0x16);
    assert((wregs[AX] & 255) == 9 && mem[0x417] == 9);
    SDL_SetModState(SDL_KMOD_NONE);
    wregs[AX] = 0x13;
    dos_interrupt(0x10);
    assert(mem[0x449] == 0x13 && GetMemAbsW(0x44a) == 40);
    port_out(0x3c8, 255);
    port_out(0x3c9, 63);
    port_out(0x3c9, 32);
    port_out(0x3c9, 0);
    port_out(0x3c7, 255);
    assert(port_in(0x3c9) == 63 && port_in(0x3c9) == 32 && !port_in(0x3c9));
    assert(!service_irq());
    arrow.key.scancode = SDL_SCANCODE_UP;
    assert(SDL_PushEvent(&arrow));
    arrow.type = SDL_EVENT_KEY_UP;
    assert(SDL_PushEvent(&arrow));
    int down = backend_scan();
    int up = backend_scan();
    if (down != 0x48 || up != 0xc8)
        fprintf(stderr, "Unexpected scan codes: %x %x\n", down, up);
    assert(down == 0x48 && up == 0xc8);
    /* A hooked INT 9 gets keys before the BIOS, including function keys. */
    SetMemAbsW(36, 0x55);
    SetMemAbsW(38, TPC_LOAD);
    SDL_Delay(2);
    assert(!service_irq());
    arrow.type = SDL_EVENT_KEY_DOWN;
    arrow.key.scancode = SDL_SCANCODE_F1;
    assert(SDL_PushEvent(&arrow));
    wregs[AX] = 0x100;
    dos_interrupt(0x16);
    assert(ZF);
    SDL_Delay(2);
    ExpandFlags(0x202);
    assert(service_irq() && ip == 0x55 && port_in(0x60) == 0x3b);
    sregs[CS] = 0;
    ip = 9;
    assert(dos_vector()); /* the handler jumps to the BIOS */
    wregs[AX] = 0x100;
    dos_interrupt(0x16);
    assert(!ZF && wregs[AX] == 0x3b00);
    assert(key(0) == 0x3b00);
    /* It also gets the key that ends a blocking read. */
    arrow.key.scancode = SDL_SCANCODE_F2;
    assert(SDL_PushEvent(&arrow));
    irq_image = 1;
    key(0);
    assert(sregs[CS] == TPC_LOAD && ip == 0x55 && port_in(0x60) == 0x3c);
    sregs[CS] = 0;
    ip = 9;
    assert(dos_vector() && dos_vector() && wregs[AX] == 0x3c00);
    irq_image = 0;
    SetMemAbsW(36, 9);
    SetMemAbsW(38, 0);
    frames();
    fullscreen();
    pointer();
    wregs[AX] = 3;
    dos_interrupt(0x10);
    assert(mem[0x449] == 3);
    port_out(0x61, 3);
    port_out(0x43, 0xb6);
    port_out(0x42, 0x98);
    port_out(0x42, 0x0a);
    assert(SDL_WasInit(SDL_INIT_AUDIO));
    port_out(0x61, 0);
    /* Samples from the speaker cone reach the mixer. */
    port_out(0x61, 0);
    for (int i = 0; i < 200; ++i) {
        port_out(0x61, i & 1 ? 0 : 2);
        SDL_DelayNS(500000);
    }
    adlib();
    sound_blaster();
    joystick();
    gamepad();
    puts("SDL3 display, keyboard, speaker, AdLib, Sound Blaster, joystick, gamepad and mouse passed");
    exit(0);
}
