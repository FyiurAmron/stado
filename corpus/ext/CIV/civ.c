/* Linux-only test fixture for civ.py. Deliver SDL events to the
   ordinary runner, using the same wall clock as the DOSBox-X fixture. */
#define _GNU_SOURCE
#include <SDL3/SDL.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

static int (*gettime)(clockid_t, struct timespec *);
static struct timespec start;
static int reload, mouse;
static SDL_WindowID window_id;
static SDL_AtomicInt audible;

bool SDL_PutAudioStreamData(SDL_AudioStream *stream, const void *data, int len)
{
    typeof(&SDL_PutAudioStreamData) put = dlsym(RTLD_NEXT, "SDL_PutAudioStreamData");
    if (!SDL_GetAtomicInt(&audible)) {
        const Uint8 *samples = data;
        for (int i = 0; i < len; ++i)
            if (samples[i]) {
                if (!SDL_SetAtomicInt(&audible, 1))
                    puts("SDL3: nonzero samples");
                break;
            }
    }
    return put(stream, data, len);
}

__attribute__((constructor)) static void init_clock(void)
{
    gettime = dlsym(RTLD_NEXT, "clock_gettime");
    reload = getenv("CIV_RELOAD") != NULL;
    mouse = getenv("CIV_MOUSE") != NULL;
    if (!gettime || gettime(CLOCK_MONOTONIC, &start))
        abort();
}

int clock_gettime(clockid_t id, struct timespec *now)
{
    if (!gettime)
        init_clock();
    if (id != CLOCK_REALTIME)
        return gettime(id, now);
    if (gettime(CLOCK_MONOTONIC, now))
        return -1;
    now->tv_sec += 1798632000 - start.tv_sec; /* 2026-12-30 12:00:00 UTC */
    now->tv_nsec -= start.tv_nsec;
    if (now->tv_nsec < 0) {
        --now->tv_sec;
        now->tv_nsec += 1000000000;
    }
    /* A millisecond host tick used to break the fade after the title menu. */
    if (!reload)
        now->tv_nsec -= now->tv_nsec % 1000000;
    return 0;
}

/* Synchronize input with the display. The opening animation and
   world generation can take very different times on a busy machine. */
enum { START, STARS, TITLE, EARTH_POINTER, INTRO, DIFFICULTY, WARLORD_POINTER,
       COMPETITION, TRIBE, NAME, WELCOME, MAP };
static SDL_AtomicInt stage;
static SDL_Texture *screen;
static const Uint8 *pixels;
static int stride;

static Uint32 color(int x, int y)
{
    return ((const Uint32 *)(pixels + y * stride))[x] & 0xffffff;
}

/* The guest draws the red and yellow arrow in its own framebuffer. */
static bool pointer_at(int x, int y)
{
    const Uint32 *row = (const Uint32 *)(pixels + (y + 3) * stride);
    return (row[x + 2] & 0xffffff) == 0xaa0000 && (row[x + 3] & 0xffffff) == 0xff5555 &&
           (row[x + 4] & 0xffffff) == 0xffff55;
}

bool SDL_LockTexture(SDL_Texture *texture, const SDL_Rect *rect, void **base, int *pitch)
{
    typeof(&SDL_LockTexture) lock = dlsym(RTLD_NEXT, "SDL_LockTexture");
    if (!lock(texture, rect, base, pitch))
        return false;
    if (SDL_GetAtomicInt(&stage) != MAP && !rect && texture->w == 320 && texture->h == 200 &&
        texture->format == SDL_PIXELFORMAT_XRGB8888) {
        screen = texture;
        pixels = *base;
        stride = *pitch;
    }
    return true;
}

void SDL_UnlockTexture(SDL_Texture *texture)
{
    typeof(&SDL_UnlockTexture) unlock = dlsym(RTLD_NEXT, "SDL_UnlockTexture");
    if (texture == screen) {
        int black = 0, white = 0, cyan = 0;
        for (int y = 0; y < 200; ++y) {
            const Uint32 *row = (const Uint32 *)(pixels + y * stride);
            for (int x = 0; x < 320; ++x) {
                Uint32 rgb = row[x] & 0xffffff;
                black += rgb == 0;
                white += rgb == 0xffffff;
                cyan += rgb == 0x55ffff;
            }
        }
        int current = SDL_GetAtomicInt(&stage);
        /* The first map has a cyan status bar and mostly unexplored land. */
        Uint32 bar = color(4, 65);
        Uint32 menu = color(102, 150);
        bool ega = *getenv("CIV_GRAPHICS") == '3';
        if ((reload || current == WELCOME) && black > 40000 && bar == (ega ? 0x55ffff : 0x0ce2ea)) {
            puts("SDL3: 320x200 map");
            SDL_SetAtomicInt(&stage, MAP);
        } else if (current == START && black && black < 64000)
            SDL_SetAtomicInt(&stage, STARS);
        else if (current == STARS && black > 50000 && menu == (ega ? 0xaaaaaa : 0xa17d61))
            SDL_SetAtomicInt(&stage, TITLE); /* brown menu below the logo */
        else if (current == TITLE && mouse && pointer_at(139, 164))
            SDL_SetAtomicInt(&stage, EARTH_POINTER);
        else if (current == (mouse ? EARTH_POINTER : TITLE) &&
                 (ega ? black > 55000 : black < 1000) && cyan > 100)
            SDL_SetAtomicInt(&stage, INTRO); /* caption over the galaxy */
        else if (current == INTRO && white > 10000 && black > 30000)
            SDL_SetAtomicInt(&stage, DIFFICULTY);
        else if (current == DIFFICULTY && mouse && pointer_at(195, 59))
            SDL_SetAtomicInt(&stage, WARLORD_POINTER);
        /* The first two menus share a cyan selection bar. Only the list
           of tribes has lettering below the fifth row. */
        else if (current == (mouse ? WARLORD_POINTER : DIFFICULTY) &&
                 color(245, 48) == 0x55ffff && !color(237, 67) && !color(234, 78))
            SDL_SetAtomicInt(&stage, COMPETITION);
        else if (current == COMPETITION && color(245, 48) == 0x55ffff &&
                 !color(182, 98) && !color(177, 108))
            SDL_SetAtomicInt(&stage, TRIBE);
        else if (current == TRIBE && !color(245, 48) && color(245, 101) == 0xffffff &&
                 color(245, 117) == 0xffffff)
            SDL_SetAtomicInt(&stage, NAME);
        else if (current == NAME && white > 50000)
            SDL_SetAtomicInt(&stage, WELCOME);
        screen = NULL;
    }
    unlock(texture);
}

static void await_screen(int expected, const char *name)
{
    Uint64 deadline = SDL_GetTicks() + 30000;
    while (SDL_GetAtomicInt(&stage) < expected) {
        if (SDL_GetTicks() >= deadline) {
            fprintf(stderr, "Timed out waiting for %s\n", name);
            exit(1);
        }
        SDL_Delay(10);
    }
}

static void key(unsigned ticks, const char *text)
{
    SDL_Delay((ticks * 54925 + 500) / 1000);
    SDL_Event event;
    SDL_zero(event);
    event.type = SDL_EVENT_KEY_DOWN;
    event.key.down = true;
    switch (*text) {
    case '\r':
        event.key.key = SDLK_RETURN;
        event.key.scancode = SDL_SCANCODE_RETURN;
        break;
    case 'D':
        event.key.key = SDLK_DOWN;
        event.key.scancode = SDL_SCANCODE_DOWN;
        break;
    case 'Q':
        event.key.key = SDLK_Q;
        event.key.scancode = SDL_SCANCODE_Q;
        event.key.mod = SDL_KMOD_LALT;
        break;
    default:
        event.type = SDL_EVENT_TEXT_INPUT;
        event.text.text = text;
    }
    if (!SDL_PushEvent(&event))
        abort();
}

static void click(int x, int y, int expected, const char *name)
{
    /* A 640x480 window with square pixels has 40-pixel bars. */
    SDL_Delay(550);
    float wx = 2 * x + 1, wy = 40 + 2 * y + 1;
    SDL_Event event = {.motion = {.type = SDL_EVENT_MOUSE_MOTION, .windowID = window_id,
                                  .x = wx, .y = wy}};
    if (!SDL_PushEvent(&event))
        abort();
    await_screen(expected, name);
    event = (SDL_Event){.button = {.type = SDL_EVENT_MOUSE_BUTTON_DOWN, .windowID = window_id,
                                   .button = SDL_BUTTON_LEFT, .down = true, .x = wx, .y = wy}};
    if (!SDL_PushEvent(&event))
        abort();
    SDL_Delay(120);
    event.button.type = SDL_EVENT_MOUSE_BUTTON_UP;
    event.button.down = false;
    if (!SDL_PushEvent(&event))
        abort();
}

static int SDLCALL play(void *unused)
{
    (void)unused;
    key(36, getenv("CIV_GRAPHICS"));
    key(10, getenv("CIV_SOUND"));
    key(10, mouse ? "1" : "2");
    await_screen(STARS, "the opening animation");
    if (reload) {
        key(5, "l");
        key(28, "\r"); /* drive C */
        key(10, "\r"); /* slot 0 */
        await_screen(MAP, "the reloaded map");
        key(16, "\r");
        key(28, "S");
        key(10, "\r");
        key(10, "D"); /* slot 1 */
    } else {
        key(5, mouse ? "\r" : " "); /* skip credits and wait for the actual menu */
        await_screen(TITLE, "the title menu");
        if (mouse)
            click(139, 164, EARTH_POINTER, "the pointer over Earth");
        else {
            key(5, "e");
            key(10, "\r"); /* Earth */
        }
        await_screen(INTRO, "the introduction");
        key(5, " "); /* skip introduction */
        await_screen(DIFFICULTY, "the difficulty menu");
        if (mouse)
            click(195, 59, WARLORD_POINTER, "the pointer over Warlord");
        else {
            key(10, "D");
            key(13, "\r"); /* Warlord */
        }
        await_screen(COMPETITION, "the competition menu");
        key(13, "\r"); /* seven */
        await_screen(TRIBE, "the tribe menu");
        key(13, "\r"); /* Romans */
        await_screen(NAME, "the name prompt");
        key(13, "\r"); /* Caesar */
        await_screen(WELCOME, "the welcome message");
        key(12, "\r");
        await_screen(MAP, "the new map");
        key(16, " ");
        key(28, " ");
        key(46, "S");
        key(12, "\r");
    }
    key(12, "\r");
    key(46, "\r");
    key(28, "Q");
    key(10, "D");
    key(12, "\r");
    return 0;
}

bool SDL_StartTextInput(SDL_Window *window)
{
    typeof(&SDL_StartTextInput) begin = dlsym(RTLD_NEXT, "SDL_StartTextInput");
    if (!begin(window))
        return false;
    window_id = SDL_GetWindowID(window);
    SDL_Thread *thread = SDL_CreateThread(play, "test input", NULL);
    if (!thread)
        abort();
    SDL_DetachThread(thread);
    return true;
}
