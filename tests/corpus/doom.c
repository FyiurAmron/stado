/* Linux SDL3 fixture for doom.py. Observe the runner's texture uploads
   and send keyboard and mouse events once the opening view is on screen. */
#define _GNU_SOURCE
#include <SDL3/SDL.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>

static SDL_Texture *screen;
static const Uint8 *pixels;
static int stride;

bool SDL_LockTexture(SDL_Texture *texture, const SDL_Rect *rect, void **base, int *pitch)
{
    typeof(&SDL_LockTexture) lock = dlsym(RTLD_NEXT, "SDL_LockTexture");
    if (!lock(texture, rect, base, pitch))
        return false;
    if (!rect && texture->w == 320 && texture->h == 200 &&
        texture->format == SDL_PIXELFORMAT_XRGB8888) {
        screen = texture;
        pixels = *base;
        stride = *pitch;
    }
    return true;
}

/* The weapon, animated floor and status bar vary with the game clock.
   Compare the top 80 rows against DOSBox-X at six bits per channel. */
static Uint32 viewport(void)
{
    Uint32 hash = 2166136261u;
    for (int y = 0; y < 80; ++y) {
        const Uint32 *row = (const Uint32 *)(pixels + y * stride);
        for (int x = 0; x < 320; ++x)
            for (int shift = 18; shift >= 2; shift -= 8)
                hash = (hash ^ ((row[x] >> shift) & 63)) * 16777619u;
    }
    return hash;
}

static void play(void)
{
    static const struct action {
        unsigned delay;
        SDL_Scancode key;
        Uint8 button;
        bool down;
        int dx, dy;
    } input[] = {
        {650, .key = SDL_SCANCODE_UP, .down = true}, {400, .key = SDL_SCANCODE_UP},
        {330, .key = SDL_SCANCODE_RIGHT, .down = true}, {350, .key = SDL_SCANCODE_RIGHT},
        {310, .key = SDL_SCANCODE_LCTRL, .down = true}, {420, .key = SDL_SCANCODE_LCTRL},
        /* Opposite directions distinguish mouse input in the saved demo.
           A turn must be large enough to survive its eight-bit encoding. */
        {350, .dy = 60}, {350, .dx = -144},
        {310, .button = SDL_BUTTON_LEFT, .down = true}, {420, .button = SDL_BUTTON_LEFT},
        {0, .key = SDL_SCANCODE_Q, .down = true}
    };
    static unsigned step;
    static Uint64 next;
    static Uint32 previous;
    Uint64 now = SDL_GetTicks();
    if (step == SDL_arraysize(input) || now < next)
        return;
    if (!next) {
        previous = viewport();
        if (previous == 0x556d07ba) {
            puts("SDL3: E1M1 opening view matched");
            next = now + 800;
        }
        return;
    }
    const struct action *a = &input[step];
    if (a->down && (a->key == SDL_SCANCODE_RIGHT || a->key == SDL_SCANCODE_LCTRL)) {
        Uint32 view = viewport();
        if (view == previous)
            return;
        previous = view;
    }
    SDL_Event event;
    SDL_zero(event);
    SDL_Window *window = SDL_GetRenderWindow(SDL_GetRendererFromTexture(screen));
    if (a->key) {
        event.type = a->down ? SDL_EVENT_KEY_DOWN : SDL_EVENT_KEY_UP;
        event.key.windowID = SDL_GetWindowID(window);
        event.key.down = a->down;
        event.key.scancode = a->key;
    } else if (a->button) {
        event.type = a->down ? SDL_EVENT_MOUSE_BUTTON_DOWN : SDL_EVENT_MOUSE_BUTTON_UP;
        event.button.windowID = SDL_GetWindowID(window);
        event.button.down = a->down;
        event.button.button = a->button;
    } else {
        event.type = SDL_EVENT_MOUSE_MOTION;
        event.motion.windowID = SDL_GetWindowID(window);
        event.motion.xrel = a->dx;
        event.motion.yrel = a->dy;
    }
    if (!SDL_PushEvent(&event))
        abort();
    next = now + a->delay;
    ++step;
}

void SDL_UnlockTexture(SDL_Texture *texture)
{
    typeof(&SDL_UnlockTexture) unlock = dlsym(RTLD_NEXT, "SDL_UnlockTexture");
    if (texture == screen) {
        play();
        screen = NULL;
    }
    unlock(texture);
}
