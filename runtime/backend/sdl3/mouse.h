/* Included by sdl3.c. Every event loop passes its events to pointer_event,
   so clicks survive a guest that also polls the keyboard. */
#include "../mouse_queue.h"

static bool mouse_grab;

static void pointer_event(SDL_Event *event)
{
    if (!mouse.on || event->type < SDL_EVENT_MOUSE_MOTION ||
        event->type > SDL_EVENT_MOUSE_BUTTON_UP)
        return;
    /* Logical coordinates exclude the letterbox; outside it they pass the
       logical size or go negative. */
    int width, height;
    SDL_RendererLogicalPresentation mode;
    if (!SDL_ConvertEventToRenderCoordinates(renderer, event) ||
        !SDL_GetRenderLogicalPresentation(renderer, &width, &height, &mode) ||
        width <= 0 || height <= 0)
        return;
    struct mouse_entry entry = mouse_last();
    float x = event->button.x, y = event->button.y;
    if (event->type == SDL_EVENT_MOUSE_MOTION) {
        x = event->motion.x;
        y = event->motion.y;
    } else {
        static const uint8_t bit[] = {
            [SDL_BUTTON_LEFT] = 1, [SDL_BUTTON_RIGHT] = 2, [SDL_BUTTON_MIDDLE] = 4,
        };
        uint8_t changed = event->button.button < SDL_arraysize(bit) ? bit[event->button.button] : 0;
        if (event->button.down)
            entry.buttons |= changed;
        else
            entry.buttons &= ~changed;
    }
    if (!mouse_grab) {
        mouse_move(SDL_floorf(x * 65536 / width), SDL_floorf(y * 65536 / height), entry.buttons);
        return;
    }
    if (event->type == SDL_EVENT_MOUSE_MOTION) {
        /* Carry the fraction: slow motion is less than one unit. */
        static float rest[2];
        rest[0] += event->motion.xrel * 65536 / width;
        rest[1] += event->motion.yrel * 65536 / height;
        int32_t dx = rest[0], dy = rest[1];
        rest[0] -= dx;
        rest[1] -= dy;
        entry.mx += dx;
        entry.my += dy;
        entry.x = mouse_clamp(entry.x + dx);
        entry.y = mouse_clamp(entry.y + dy);
    }
    mouse_push(entry);
}

static void mouse_enable(void)
{
    const char *grab = getenv("STADO_MOUSE_GRAB");
    mouse.on = true;
    mouse_grab = grab && atoi(grab) && SDL_SetWindowRelativeMouseMode(window, true);
    /* Without a grab, start from a pointer already over the window. */
    if (!mouse_grab && SDL_GetMouseFocus() == window) {
        SDL_Event event = {.type = SDL_EVENT_MOUSE_MOTION};
        event.motion.windowID = SDL_GetWindowID(window);
        SDL_GetMouseState(&event.motion.x, &event.motion.y);
        pointer_event(&event);
    }
}

int backend_mouse(struct backend_mouse *state)
{
    if (!interactive || !state)
        return interactive;
    open_window();
    if (!mouse.on)
        mouse_enable();
    if (SDL_CursorVisible() != !!state->pointer)
        state->pointer ? SDL_ShowCursor() : SDL_HideCursor();
    present(false);
    SDL_PumpEvents();
    /* Leave keys queued, but let a guest that waits for a click quit. */
    if (SDL_HasEvent(SDL_EVENT_QUIT) || SDL_HasEvent(SDL_EVENT_WINDOW_CLOSE_REQUESTED))
        exit(0);
    SDL_Event event;
    while (SDL_PeepEvents(&event, 1, SDL_GETEVENT, SDL_EVENT_MOUSE_MOTION,
                          SDL_EVENT_MOUSE_BUTTON_UP) > 0)
        pointer_event(&event);
    mouse_next(state);
    return 1;
}
