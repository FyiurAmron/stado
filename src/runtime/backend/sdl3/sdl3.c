/* SDL owns presentation, input and audio. Guest ports live in common. */
#include "backend.h"
#include "host.h"
#include <SDL3/SDL.h>
#if SDL_MAJOR_VERSION != 3 || !SDL_VERSION_ATLEAST(3, 2, 0)
#error "stado requires SDL >= 3.2 and < 4"
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "nuked/opl3.h"
#include "config.h"
#include "xbr.h"

enum { MIX_RATE = SPEAKER_RATE };

static SDL_Window *window;
static SDL_Renderer *renderer;
static SDL_Texture *screen;
static SDL_AudioStream *audio;
static SDL_AudioStream *cone; /* queue of speaker samples */
static SDL_AtomicInt frequency;
static opl3_chip fm;
static bool fm_active;
static struct {
    uint8_t samples[65536];
    unsigned size, index, fraction, rate;
    bool paused, muted;
    SDL_AtomicInt done;
} pcm;
static uint16_t cells[ROWS * COLS];
static uint8_t shapes[0x30][12]; /* CP437 blocks and lines from B0h */
static unsigned cursor;
static bool interactive, dirty, graphics, toggle;
static Uint64 last_frame;

static void open_window(void);
static Uint32 unicode(unsigned cell);
#include "pad.h"
#include "terminal.h"

static _Noreturn void fail(const char *what)
{
    fprintf(stderr, "stado: SDL %s: %s\n", what, SDL_GetError());
    exit(125);
}

static void shutdown_sdl(void)
{
    leave_text();
    if (screen)
        SDL_DestroyTexture(screen);
    if (audio)
        SDL_DestroyAudioStream(audio);
    if (cone)
        SDL_DestroyAudioStream(cone);
    if (stick)
        SDL_CloseJoystick(stick);
    if (pad)
        SDL_CloseGamepad(pad);
    if (renderer)
        SDL_DestroyRenderer(renderer);
    if (window)
        SDL_DestroyWindow(window);
    SDL_Quit();
}

int backend_init(void)
{
    config_load();
    /* Keep pipes usable for batch runs. Create no window for a compiler
       which only uses DOS file handles, even at an interactive prompt. */
    const char *force = getenv("STADO_SDL_WINDOW");
    interactive = force ? atoi(force) != 0 : isatty(1);
    for (unsigned i = 0; i < ROWS * COLS; ++i)
        cells[i] = 0x720;
    dirty = true;
#ifdef _WIN32
    if (interactive)
        atexit(hold_console);
#endif
    return interactive ? 2 : 0;
}

/* Take the fullscreen key before it is queued: the keyboard, BIOS and mouse
   paths each read only some events. SDL cannot change the window here, so
   leave a user event that wakes a blocking read. */
static bool SDLCALL filter_event(void *data, SDL_Event *event)
{
    (void)data;
    static SDL_Scancode held;
    if (event->type != SDL_EVENT_KEY_DOWN && event->type != SDL_EVENT_KEY_UP)
        return pad_filter(event);
    SDL_Scancode s = event->key.scancode;
    if (held && s == held) {
        if (event->type == SDL_EVENT_KEY_UP)
            held = 0;
        return false;
    }
    if (event->type == SDL_EVENT_KEY_UP || event->key.repeat)
        return true;
    int key = 0;
    if (s == SDL_SCANCODE_F11)
        key = KEY_F11;
    else if (s == SDL_SCANCODE_RETURN || s == SDL_SCANCODE_KP_ENTER)
        key = (event->key.mod & SDL_KMOD_ALT ? KEY_ALT_ENTER : 0) |
              (event->key.mod & SDL_KMOD_GUI ? KEY_WIN_ENTER : 0);
    if (!(key & config.keys))
        return true;
    held = s;
    toggle = true;
    *event = (SDL_Event){.type = SDL_EVENT_USER};
    return true;
}

static void open_window(void)
{
    if (window)
        return;
    if (!SDL_Init(SDL_INIT_VIDEO))
        fail("video initialization");
    atexit(shutdown_sdl);
    SDL_SetEventFilter(filter_event, NULL);
    int width = config.scale ? config.scale * 320 : COLS * 16;
    int height = config.scale ? config.scale * 240 : ROWS * 24;
    SDL_WindowFlags flags = SDL_WINDOW_RESIZABLE | (config.fullscreen ? SDL_WINDOW_FULLSCREEN : 0);
    bool opened = false;
    if (config.filter) {
        SDL_SetHint(SDL_HINT_RENDER_DRIVER, "opengl");
        opened = SDL_CreateWindowAndRenderer("stado", width, height, flags, &window, &renderer);
        SDL_ResetHint(SDL_HINT_RENDER_DRIVER);
        if (!opened || !xbr_init(renderer)) {
            fprintf(stderr, "stado: no xbr filter: %s\n", SDL_GetError());
            config.filter = 0;
        }
    }
    if ((!opened &&
         !SDL_CreateWindowAndRenderer("stado", width, height, flags, &window, &renderer)) ||
        !SDL_SetRenderLogicalPresentation(renderer, COLS * 8, ROWS * 12,
                                          SDL_LOGICAL_PRESENTATION_LETTERBOX) ||
        !SDL_StartTextInput(window))
        fail("text window");
    pad_changed = true; /* open the pad if it drives keys */
    for (unsigned i = 0; i < SDL_arraysize(shapes); ++i)
        for (int y = 0; y < 12; ++y)
            shapes[i][y] = line_pixels(0xb0 + i, y, 12);
}

static void present_graphics(void)
{
    /* Every VGA geometry fills the same 4:3 tube, unless the pixels of
       320x200 and 640x400 should be square. */
    bool square = config.square && (screen->h == 200 || screen->h == 400);
    SDL_SetRenderLogicalPresentation(renderer, 640, square ? 400 : 480,
                                     SDL_LOGICAL_PRESENTATION_LETTERBOX);
    SDL_SetRenderDrawColor(renderer, 0, 0, 0, 255);
    SDL_RenderClear(renderer);
    SDL_FRect view;
    if (!config.filter || !SDL_GetRenderLogicalPresentationRect(renderer, &view) ||
        !xbr_draw(renderer, screen, &view))
        SDL_RenderTexture(renderer, screen, NULL, NULL);
    SDL_RenderPresent(renderer);
    dirty = false;
}

void backend_frame(const uint8_t *pixels, unsigned width, unsigned height,
                   const uint32_t *palette)
{
    if (!interactive)
        return;
    open_window();
    graphics = pixels != NULL;
    close_console(false);
    if (!pixels) {
        SDL_SetRenderLogicalPresentation(renderer, COLS * 8, ROWS * 12,
                                         SDL_LOGICAL_PRESENTATION_LETTERBOX);
        dirty = true;
        return;
    }
    if (screen && ((unsigned)screen->w != width || (unsigned)screen->h != height)) {
        SDL_DestroyTexture(screen);
        screen = NULL;
    }
    if (!screen) {
        screen = SDL_CreateTexture(renderer, SDL_PIXELFORMAT_XRGB8888,
                                   SDL_TEXTUREACCESS_STREAMING, width, height);
        if (!screen)
            fail("VGA texture");
        SDL_SetTextureScaleMode(screen, SDL_SCALEMODE_NEAREST);
    }
    void *base;
    int pitch;
    if (!SDL_LockTexture(screen, NULL, &base, &pitch))
        fail("VGA upload");
    for (unsigned y = 0; y < height; y++) {
        uint32_t *row = (uint32_t *)((uint8_t *)base + pitch * y);
        for (unsigned x = 0; x < width; x++)
            row[x] = palette[*pixels++];
    }
    SDL_UnlockTexture(screen);
    present_graphics();
}

static void color(unsigned index)
{
    static const Uint32 palette[] = {
        0x000000, 0x0000aa, 0x00aa00, 0x00aaaa, 0xaa0000, 0xaa00aa, 0xaa5500, 0xaaaaaa,
        0x555555, 0x5555ff, 0x55ff55, 0x55ffff, 0xff5555, 0xff55ff, 0xffff55, 0xffffff,
    };
    Uint32 rgb = palette[index];
    SDL_SetRenderDrawColor(renderer, rgb >> 16, rgb >> 8, rgb, 255);
}

static void rect(int x, int y, int w, int h)
{
    SDL_FRect r = {x, y, w, h};
    SDL_RenderFillRect(renderer, &r);
}

/* CP852 characters from 80h */
static const uint16_t high[] = {
    0x00c7, 0x00fc, 0x00e9, 0x00e2, 0x00e4, 0x016f, 0x0107, 0x00e7,
    0x0142, 0x00eb, 0x0150, 0x0151, 0x00ee, 0x0179, 0x00c4, 0x0106,
    0x00c9, 0x0139, 0x013a, 0x00f4, 0x00f6, 0x013d, 0x013e, 0x015a,
    0x015b, 0x00d6, 0x00dc, 0x0164, 0x0165, 0x0141, 0x00d7, 0x010d,
    0x00e1, 0x00ed, 0x00f3, 0x00fa, 0x0104, 0x0105, 0x017d, 0x017e,
    0x0118, 0x0119, 0x00ac, 0x017a, 0x010c, 0x015f, 0x00ab, 0x00bb,
    0x2591, 0x2592, 0x2593, 0x2502, 0x2524, 0x00c1, 0x00c2, 0x011a,
    0x015e, 0x2563, 0x2551, 0x2557, 0x255d, 0x017b, 0x017c, 0x2510,
    0x2514, 0x2534, 0x252c, 0x251c, 0x2500, 0x253c, 0x0102, 0x0103,
    0x255a, 0x2554, 0x2569, 0x2566, 0x2560, 0x2550, 0x256c, 0x00a4,
    0x0111, 0x0110, 0x010e, 0x00cb, 0x010f, 0x0147, 0x00cd, 0x00ce,
    0x011b, 0x2518, 0x250c, 0x2588, 0x2584, 0x0162, 0x016e, 0x2580,
    0x00d3, 0x00df, 0x00d4, 0x0143, 0x0144, 0x0148, 0x0160, 0x0161,
    0x0154, 0x00da, 0x0155, 0x0170, 0x00fd, 0x00dd, 0x0163, 0x00b4,
    0x00ad, 0x02dd, 0x02db, 0x02c7, 0x02d8, 0x00a7, 0x00f7, 0x00b8,
    0x00b0, 0x00a8, 0x02d9, 0x0171, 0x0158, 0x0159, 0x25a0, 0x00a0,
};

/* The CP437 blocks and lines */
static const uint16_t lines[SDL_arraysize(shapes)] = {
    0x2591, 0x2592, 0x2593, 0x2502, 0x2524, 0x2561, 0x2562, 0x2556,
    0x2555, 0x2563, 0x2551, 0x2557, 0x255d, 0x255c, 0x255b, 0x2510,
    0x2514, 0x2534, 0x252c, 0x251c, 0x2500, 0x253c, 0x255e, 0x255f,
    0x255a, 0x2554, 0x2569, 0x2566, 0x2560, 0x2550, 0x256c, 0x2567,
    0x2568, 0x2564, 0x2565, 0x2559, 0x2558, 0x2552, 0x2553, 0x256b,
    0x256a, 0x2518, 0x250c, 0x2588, 0x2584, 0x258c, 0x2590, 0x2580,
};

/* CP852 has letters in place of some lines. Only the Polish ones have glyphs
   here, at BDh and BEh. Those are lines too if another one leads to them. */
static bool is_line(unsigned cell)
{
    uint8_t c = cells[cell];
    if (c < 0xb0 || c > 0xdf)
        return false;
    return (c != 0xbd && c != 0xbe) || (cell % COLS && line_joins((uint8_t)cells[cell - 1]));
}

static Uint32 unicode(unsigned cell)
{
    uint8_t c = cells[cell];
    if (is_line(cell))
        return lines[c - 0xb0];
    return c < 32 || c == 127 ? ' ' : c < 128 ? c : high[c - 128];
}

static uint8_t cp852(Uint32 ch)
{
    if (ch < 128)
        return ch;
    for (unsigned i = 0; i < SDL_arraysize(high); ++i)
        if (high[i] == ch)
            return 128 + i;
    return '?';
}

/* Fill runs of pixels, over as many equal rows as there are. */
static void draw(int x, int y, const uint8_t rows[12])
{
    SDL_FRect runs[12 * 4];
    int count = 0;
    for (int top = 0, bottom; top < 12; top = bottom) {
        for (bottom = top + 1; bottom < 12 && rows[bottom] == rows[top]; ++bottom)
            ;
        for (int left = 0, right; left < 8; left = right + 1) {
            for (right = left; right < 8 && rows[top] << right & 0x80; ++right)
                ;
            if (right > left)
                runs[count++] = (SDL_FRect){x + left, y + top, right - left, bottom - top};
        }
    }
    SDL_RenderFillRects(renderer, runs, count);
}

/* SDL's built-in font is ASCII. Compose the Polish CP852 letters used
   by BOMBKI and draw blocks and lines on the full cell grid. */
static void glyph(int x, int y, unsigned cell)
{
    static const struct { uint8_t code; char base, accent; } letters[] = {
        {0xa4,'A',','}, {0xa5,'a',','}, {0xa8,'E',','}, {0xa9,'e',','},
        {0x8f,'C','\''}, {0x86,'c','\''}, {0xe3,'N','\''}, {0xe4,'n','\''},
        {0xe0,'O','\''}, {0xa2,'o','\''}, {0x97,'S','\''}, {0x98,'s','\''},
        {0x8d,'Z','\''}, {0xab,'z','\''}, {0xbd,'Z','.'}, {0xbe,'z','.'},
        {0x9d,'L','/'}, {0x88,'l','/'},
    };
    uint8_t c = cells[cell];
    if (c <= 32 || c == 255)
        return;
    if (is_line(cell)) {
        draw(x, y, shapes[c - 0xb0]);
        return;
    }
    char text[2] = {c < 127 ? c : '?', 0};
    if (c >= 128) {
        for (unsigned i = 0; i < SDL_arraysize(letters); ++i) {
            if (letters[i].code != c)
                continue;
            text[0] = letters[i].base;
            switch (letters[i].accent) {
            case ',': SDL_RenderLine(renderer, x + 5, y + 9, x + 4, y + 11); break;
            case '/': SDL_RenderLine(renderer, x, y + 7, x + 6, y + 4); break;
            case '.': rect(x + 3, y, 2, 1); break;
            default: SDL_RenderLine(renderer, x + 5, y, x + 3, y + 1); break;
            }
            break;
        }
    }
    SDL_RenderDebugText(renderer, x, y + 2, text);
}

static void present(bool force)
{
    if (!dirty || (!force && SDL_GetTicks() - last_frame < 16))
        return;
    if (graphics) {
        present_graphics();
        return;
    }
    color(0);
    SDL_RenderClear(renderer);
    for (unsigned i = 0; i < ROWS * COLS; ++i) {
        int x = i % COLS * 8, y = i / COLS * 12;
        if (cells[i] & 0x7000) {
            color((cells[i] >> 12) & 7);
            rect(x, y, 8, 12);
        }
        color((cells[i] >> 8) & 15);
        glyph(x, y, i);
        if (i == cursor)
            rect(x, y + 10, 8, 2);
    }
    SDL_RenderPresent(renderer);
    last_frame = SDL_GetTicks();
    dirty = false;
}

void backend_cursor(unsigned cell)
{
    open_window();
    cursor = cell;
    dirty = true;
    present(false);
}

void backend_cell(unsigned cell, uint16_t value)
{
    open_window();
    if (cell < SDL_arraysize(cells)) {
        cells[cell] = value;
        dirty = true;
    }
    present(false);
}

int backend_window(void) { return window != NULL; }

void backend_update(void)
{
    if (window)
        present(false);
}

static _Noreturn void quit(void)
{
    closed = true;
    exit(0);
}

/* Do what the event filter could not. */
static void apply_events(void)
{
    SDL_FlushEvents(SDL_EVENT_JOYSTICK_AXIS_MOTION, SDL_EVENT_JOYSTICK_UPDATE_COMPLETE);
    if (pad_changed && pad_mapped())
        pad_open();
    if (!toggle)
        return;
    toggle = false;
    SDL_SetWindowFullscreen(window, !(SDL_GetWindowFlags(window) & SDL_WINDOW_FULLSCREEN));
    dirty = true;
    present(true);
}

#include "mouse.h"

/* Set 1 code without the E0 prefix, or zero. */
static int scan_code(unsigned s)
{
    static const uint8_t set1[SDL_SCANCODE_COUNT] = {
        [SDL_SCANCODE_ESCAPE]=1, [SDL_SCANCODE_MINUS]=12, [SDL_SCANCODE_EQUALS]=13,
        [SDL_SCANCODE_BACKSPACE]=14, [SDL_SCANCODE_TAB]=15, [SDL_SCANCODE_LEFTBRACKET]=26,
        [SDL_SCANCODE_RIGHTBRACKET]=27, [SDL_SCANCODE_RETURN]=28, [SDL_SCANCODE_KP_ENTER]=28,
        [SDL_SCANCODE_LCTRL]=29, [SDL_SCANCODE_RCTRL]=29, [SDL_SCANCODE_SEMICOLON]=39,
        [SDL_SCANCODE_APOSTROPHE]=40, [SDL_SCANCODE_GRAVE]=41, [SDL_SCANCODE_LSHIFT]=42,
        [SDL_SCANCODE_BACKSLASH]=43, [SDL_SCANCODE_COMMA]=51, [SDL_SCANCODE_PERIOD]=52,
        [SDL_SCANCODE_SLASH]=53, [SDL_SCANCODE_KP_DIVIDE]=53, [SDL_SCANCODE_RSHIFT]=54,
        [SDL_SCANCODE_KP_MULTIPLY]=55, [SDL_SCANCODE_LALT]=56, [SDL_SCANCODE_RALT]=56,
        [SDL_SCANCODE_SPACE]=57, [SDL_SCANCODE_CAPSLOCK]=58, [SDL_SCANCODE_NUMLOCKCLEAR]=69,
        [SDL_SCANCODE_SCROLLLOCK]=70, [SDL_SCANCODE_HOME]=71, [SDL_SCANCODE_KP_7]=71,
        [SDL_SCANCODE_UP]=72, [SDL_SCANCODE_KP_8]=72, [SDL_SCANCODE_PAGEUP]=73,
        [SDL_SCANCODE_KP_9]=73, [SDL_SCANCODE_KP_MINUS]=74, [SDL_SCANCODE_LEFT]=75,
        [SDL_SCANCODE_KP_4]=75, [SDL_SCANCODE_KP_5]=76, [SDL_SCANCODE_RIGHT]=77,
        [SDL_SCANCODE_KP_6]=77, [SDL_SCANCODE_KP_PLUS]=78, [SDL_SCANCODE_END]=79,
        [SDL_SCANCODE_KP_1]=79, [SDL_SCANCODE_DOWN]=80, [SDL_SCANCODE_KP_2]=80,
        [SDL_SCANCODE_PAGEDOWN]=81, [SDL_SCANCODE_KP_3]=81, [SDL_SCANCODE_INSERT]=82,
        [SDL_SCANCODE_KP_0]=82, [SDL_SCANCODE_DELETE]=83, [SDL_SCANCODE_KP_PERIOD]=83,
    };
    static const uint8_t letters[] = {30,48,46,32,18,33,34,35,23,36,37,38,50,
                                      49,24,25,16,19,31,20,22,47,17,45,21,44};
    if (s >= SDL_SCANCODE_A && s <= SDL_SCANCODE_Z)
        return letters[s-SDL_SCANCODE_A];
    if (s >= SDL_SCANCODE_1 && s <= SDL_SCANCODE_0)
        return 2+s-SDL_SCANCODE_1;
    if (s >= SDL_SCANCODE_F1 && s <= SDL_SCANCODE_F10)
        return 59+s-SDL_SCANCODE_F1;
    return s < SDL_arraysize(set1) ? set1[s] : 0;
}

/* BIOS key for a press that gives no text event, or zero. */
static int command_key(const SDL_KeyboardEvent *key)
{
    SDL_Scancode s = key->scancode;
    unsigned flags = 0;
    if (key->raw == PAD_RAW) {
        flags = (key->mod & SDL_KMOD_CTRL ? BIOS_CTRL : 0) |
                (key->mod & SDL_KMOD_ALT ? BIOS_ALT : 0) |
                (key->mod & SDL_KMOD_SHIFT ? BIOS_SHIFT : 0);
        return bios_translate(scan_code(s), flags);
    }
    if (key->mod & SDL_KMOD_RALT) /* AltGr selects text */
        return 0;
    if (key->mod & SDL_KMOD_CTRL)
        flags |= BIOS_CTRL;
    if (key->mod & SDL_KMOD_LALT)
        flags |= BIOS_ALT;
    if (s >= SDL_SCANCODE_F1 && s <= SDL_SCANCODE_F10) {
        if (key->mod & SDL_KMOD_SHIFT)
            flags |= BIOS_SHIFT;
    } else if (!flags && (s < SDL_SCANCODE_INSERT || s > SDL_SCANCODE_UP)) {
        return 0;
    }
    int code = bios_translate(scan_code(s), flags);
    return (code & 255) == ' ' ? 0 : code;
}

int backend_scan(void)
{
    if (!interactive)
        return -1;
    open_window();
    close_console(false);
    SDL_Event event;
    SDL_PumpEvents();
    apply_events();
    while (SDL_PeepEvents(&event, 1, SDL_GETEVENT, SDL_EVENT_FIRST, SDL_EVENT_LAST) > 0) {
        if (event.type == SDL_EVENT_QUIT || event.type == SDL_EVENT_WINDOW_CLOSE_REQUESTED)
            quit();
        if (event.type == SDL_EVENT_WINDOW_EXPOSED) {
            dirty = true;
            present(true);
        }
        pointer_event(&event);
        if ((event.type != SDL_EVENT_KEY_DOWN && event.type != SDL_EVENT_KEY_UP) || event.key.repeat)
            continue;
        int code = scan_code(event.key.scancode);
        if (code)
            return code | (event.type == SDL_EVENT_KEY_UP ? 128 : 0);
    }
    return 0;
}

/* A program that has only used the terminal so far also reads its keys there. */
static bool terminal_keys(void)
{
    return !interactive || (!window && isatty(0) && isatty(1));
}

int backend_wait(void)
{
    if (terminal_keys())
        return host_wait();
    SDL_WaitEventTimeout(NULL, 1);
    return 1;
}

int backend_shift(void)
{
    static const struct { SDL_Keymod mod; int flag; } bits[] = {
        {SDL_KMOD_RSHIFT, BIOS_RSHIFT}, {SDL_KMOD_LSHIFT, BIOS_SHIFT},
        {SDL_KMOD_CTRL, BIOS_CTRL}, {SDL_KMOD_ALT, BIOS_ALT},
        {SDL_KMOD_SCROLL, BIOS_SCROLL}, {SDL_KMOD_NUM, BIOS_NUM},
        {SDL_KMOD_CAPS, BIOS_CAPS},
    };
    if (!interactive)
        return -1;
    SDL_Keymod mod = SDL_GetModState() | pad_mod();
    int flags = 0;
    for (unsigned i = 0; i < SDL_arraysize(bits); ++i)
        if (mod & bits[i].mod)
            flags |= bits[i].flag;
    return flags;
}

int backend_key(int peek)
{
    if (terminal_keys())
        return host_bios_key(peek);
    open_window();
    close_console(!peek);
    present(true);
    static char *text;
    static const char *next;
    for (;;) {
        if (next && *next) {
            uint8_t key = cp852(SDL_StepUTF8(&next, NULL));
            if (!*next) {
                SDL_free(text);
                next = NULL;
            }
            return key;
        }
        SDL_Event event;
        /* Real events first: one can end the repeat. */
        if (!(peek ? SDL_PollEvent(&event) : SDL_WaitEventTimeout(&event, pad_wait())) &&
            !pad_repeat(&event)) {
            if (peek)
                return EOF;
            if (pad_wait() < 0)
                fail("keyboard");
            continue;
        }
        apply_events();
        pointer_event(&event);
        switch (event.type) {
        case SDL_EVENT_QUIT: case SDL_EVENT_WINDOW_CLOSE_REQUESTED:
            quit();
        case SDL_EVENT_WINDOW_EXPOSED:
            dirty = true;
            present(true);
            break;
        case SDL_EVENT_TEXT_INPUT:
            if (*event.text.text) {
                next = text = SDL_strdup(event.text.text);
                if (!next)
                    fail("text input");
            }
            break;
        case SDL_EVENT_KEY_DOWN:
            if ((event.key.mod & SDL_KMOD_CTRL) && event.key.key == SDLK_C)
                exit(130);
            switch (event.key.key) {
            case SDLK_RETURN: case SDLK_KP_ENTER: return '\r';
            case SDLK_TAB: return '\t';
            case SDLK_ESCAPE: return 27;
            case SDLK_BACKSPACE: return 8;
            case SDLK_UP: return 0x4800;
            case SDLK_DOWN: return 0x5000;
            case SDLK_LEFT: return 0x4b00;
            case SDLK_RIGHT: return 0x4d00;
            }
            int key = command_key(&event.key);
            if (key)
                return key;
        }
    }
}

static void SDLCALL mix_audio(void *data, SDL_AudioStream *stream, int bytes, int total)
{
    (void)data;
    (void)total;
    static unsigned phase;
    int hz = SDL_GetAtomicInt(&frequency);
    while (bytes > 0) {
        int16_t samples[512], moves[512];
        int count = SDL_min(bytes / 2, 512);
        if (!count)
            break;
        int moved = cone ? SDL_GetAudioStreamData(cone, moves, count * 2) / 2 : 0;
        for (int i = 0; i < count; ++i) {
            phase = (phase + hz) % MIX_RATE;
            int sample = !hz ? 0 : (phase < MIX_RATE / 2 ? 24 : -24) * config.speaker;
            if (i < moved)
                sample += moves[i] * 48 * config.speaker / 16384;
            if (fm_active) {
                int16_t pair[2];
                OPL3_GenerateResampled(&fm, pair);
                sample += (pair[0] + pair[1]) / 2 * config.fm / 100;
            }
            if (!pcm.paused && pcm.index < pcm.size) {
                if (!pcm.muted)
                    sample += (pcm.samples[pcm.index] - 128) * 112 * config.digital / 100;
                pcm.fraction += pcm.rate;
                pcm.index += pcm.fraction / MIX_RATE;
                pcm.fraction %= MIX_RATE;
                if (pcm.index >= pcm.size)
                    SDL_SetAtomicInt(&pcm.done, 1);
            }
            samples[i] = SDL_clamp(sample, INT16_MIN, INT16_MAX);
        }
        SDL_PutAudioStreamData(stream, samples, count * 2);
        bytes -= count * 2;
    }
}

int backend_audio(void)
{
    static bool tried;
    if (tried || !interactive)
        return audio ? AUDIO_PCM | AUDIO_OPL : 0;
    tried = true;
    open_window();
    SDL_AudioSpec spec = { .format = SDL_AUDIO_S16, .channels = 1, .freq = MIX_RATE };
    if (SDL_InitSubSystem(SDL_INIT_AUDIO)) {
        audio = SDL_OpenAudioDeviceStream(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, &spec,
                                           mix_audio, NULL);
        if (audio && SDL_ResumeAudioStreamDevice(audio))
            return AUDIO_PCM | AUDIO_OPL;
        if (audio)
            SDL_DestroyAudioStream(audio);
        audio = NULL;
    }
    fprintf(stderr, "stado: SDL audio unavailable: %s\n", SDL_GetError());
    return 0;
}

void backend_tone(uint16_t divisor)
{
    if (!divisor || backend_audio())
        SDL_SetAtomicInt(&frequency, divisor ? 1193182 / divisor : 0);
}

void backend_speaker(const int16_t *samples, unsigned count)
{
    if (!count || !backend_audio())
        return;
    if (!cone) {
        SDL_AudioSpec spec = {.format = SDL_AUDIO_S16, .channels = 1, .freq = MIX_RATE};
        SDL_AudioStream *queue = SDL_CreateAudioStream(&spec, &spec);
        SDL_LockAudioStream(audio);
        cone = queue;
        SDL_UnlockAudioStream(audio);
    }
    if (cone && SDL_GetAudioStreamQueued(cone) < MIX_RATE)
        SDL_PutAudioStreamData(cone, samples, count * 2);
}

void backend_opl(uint8_t reg, uint8_t value)
{
    if (audio && SDL_LockAudioStream(audio)) {
        /* Reset selects OPL2 compatibility mode. Only bank zero is wired.
           The YM3812 gates waveform writes on register 1 bit 5, unlike
           the YMF262 in compatibility mode. */
        static bool waveforms;
        if (!fm_active) {
            OPL3_Reset(&fm, MIX_RATE);
            fm_active = true;
        }
        if (reg == 1)
            waveforms = (value & 0x20) != 0;
        else if (reg < 0xe0 || waveforms)
            OPL3_WriteRegBuffered(&fm, reg, value);
        SDL_UnlockAudioStream(audio);
    }
}

void backend_pcm(const uint8_t *data, unsigned length, unsigned rate)
{
    if (length > sizeof pcm.samples || !audio || !SDL_LockAudioStream(audio))
        return;
    if (length)
        SDL_memcpy(pcm.samples, data, length);
    pcm.size = length;
    pcm.index = pcm.fraction = 0;
    pcm.rate = rate;
    SDL_SetAtomicInt(&pcm.done, !length);
    SDL_UnlockAudioStream(audio);
}

int backend_pcm_done(void)
{
    return SDL_GetAtomicInt(&pcm.done);
}

void backend_pcm_control(int paused, int muted)
{
    if (audio && SDL_LockAudioStream(audio)) {
        pcm.paused = paused;
        pcm.muted = muted;
        SDL_UnlockAudioStream(audio);
    }
}
