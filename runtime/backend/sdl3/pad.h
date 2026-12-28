/* Included by sdl3.c. A gamepad drives the DOS joystick port. Controls mapped
   to keys leave the port and enter the event queue as key events instead. */
enum { PAD_RAW = 0xffff }; /* key.raw of those events: no text event follows */

static SDL_Gamepad *pad;
static SDL_Joystick *stick; /* a device without a gamepad layout */
static bool pad_changed;
static uint8_t pad_held[PAD_CONTROLS]; /* bit 0 button, bit 1 axis */
static struct {
    SDL_Scancode key;
    Uint64 at;
} pad_typematic;

static bool pad_mapped(void)
{
    for (unsigned i = 0; i < PAD_CONTROLS; ++i)
        if (config.pad[i])
            return true;
    return false;
}

static SDL_Keymod pad_mod(void)
{
    SDL_Keymod mod = 0;
    for (unsigned i = 0; i < PAD_CONTROLS; ++i) {
        if (!pad_held[i])
            continue;
        switch (config.pad[i]) {
        case SDL_SCANCODE_LSHIFT: mod |= SDL_KMOD_LSHIFT; break;
        case SDL_SCANCODE_RSHIFT: mod |= SDL_KMOD_RSHIFT; break;
        case SDL_SCANCODE_LCTRL: mod |= SDL_KMOD_LCTRL; break;
        case SDL_SCANCODE_RCTRL: mod |= SDL_KMOD_RCTRL; break;
        case SDL_SCANCODE_LALT: mod |= SDL_KMOD_LALT; break;
        case SDL_SCANCODE_RALT: mod |= SDL_KMOD_RALT; break;
        }
    }
    return mod;
}

static SDL_Event pad_key(SDL_Scancode s, bool down, bool repeat)
{
    SDL_Event event = {.key = {.type = down ? SDL_EVENT_KEY_DOWN : SDL_EVENT_KEY_UP}};
    event.key.timestamp = SDL_GetTicksNS();
    event.key.windowID = SDL_GetWindowID(window);
    event.key.scancode = s;
    event.key.key = SDL_GetKeyFromScancode(s, SDL_KMOD_NONE, false);
    event.key.mod = SDL_GetModState() | pad_mod();
    event.key.raw = PAD_RAW;
    event.key.down = down;
    event.key.repeat = repeat;
    return event;
}

static void pad_set(unsigned control, unsigned source, bool on)
{
    bool was = pad_held[control];
    pad_held[control] = on ? pad_held[control] | source : pad_held[control] & ~source;
    SDL_Scancode s = config.pad[control];
    if (was == !!pad_held[control] || !s)
        return;
    for (unsigned i = 0; i < PAD_CONTROLS; ++i)
        if (i != control && pad_held[i] && config.pad[i] == (int)s)
            return; /* another control still holds the key */
    if (!was) {
        pad_typematic.key = s;
        pad_typematic.at = SDL_GetTicks() + 250;
    } else if (pad_typematic.key == s) {
        pad_typematic.key = 0;
    }
    SDL_Event event = pad_key(s, !was, false);
    /* Adding directly skips the event filter, which calls this. */
    SDL_PeepEvents(&event, 1, SDL_ADDEVENT, 0, 0);
}

static void pad_axis(unsigned control, int value)
{
    pad_set(control, 2, value > (pad_held[control] & 2 ? 12288 : 16384));
}

/* Called from the event filter. Return false for events to drop. */
static bool pad_filter(const SDL_Event *event)
{
    static const uint8_t controls[SDL_GAMEPAD_BUTTON_COUNT] = {
        /* One more than the control. */
        [SDL_GAMEPAD_BUTTON_SOUTH] = PAD_SOUTH + 1, [SDL_GAMEPAD_BUTTON_EAST] = PAD_EAST + 1,
        [SDL_GAMEPAD_BUTTON_WEST] = PAD_WEST + 1, [SDL_GAMEPAD_BUTTON_NORTH] = PAD_NORTH + 1,
        [SDL_GAMEPAD_BUTTON_DPAD_UP] = PAD_UP + 1, [SDL_GAMEPAD_BUTTON_DPAD_DOWN] = PAD_DOWN + 1,
        [SDL_GAMEPAD_BUTTON_DPAD_LEFT] = PAD_LEFT + 1,
        [SDL_GAMEPAD_BUTTON_DPAD_RIGHT] = PAD_RIGHT + 1,
        [SDL_GAMEPAD_BUTTON_LEFT_SHOULDER] = PAD_L1 + 1,
        [SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER] = PAD_R1 + 1,
        [SDL_GAMEPAD_BUTTON_BACK] = PAD_SELECT + 1, [SDL_GAMEPAD_BUTTON_START] = PAD_START + 1,
        [SDL_GAMEPAD_BUTTON_LEFT_STICK] = PAD_L3 + 1,
        [SDL_GAMEPAD_BUTTON_RIGHT_STICK] = PAD_R3 + 1,
    };
    switch (event->type) {
    case SDL_EVENT_GAMEPAD_ADDED:
        pad_changed = true;
        return true; /* wakes a blocking read */
    case SDL_EVENT_GAMEPAD_REMOVED:
        pad_changed = true;
        if (pad && event->gdevice.which == SDL_GetGamepadID(pad))
            for (unsigned i = 0; i < PAD_CONTROLS; ++i)
                pad_set(i, 3, false);
        return true;
    case SDL_EVENT_GAMEPAD_BUTTON_DOWN: case SDL_EVENT_GAMEPAD_BUTTON_UP:
        if (event->gbutton.button < SDL_arraysize(controls) && controls[event->gbutton.button])
            pad_set(controls[event->gbutton.button] - 1, 1, event->gbutton.down);
        return false;
    case SDL_EVENT_GAMEPAD_AXIS_MOTION:
        switch (event->gaxis.axis) {
        case SDL_GAMEPAD_AXIS_LEFTX:
            pad_axis(PAD_LEFT, -event->gaxis.value);
            pad_axis(PAD_RIGHT, event->gaxis.value);
            break;
        case SDL_GAMEPAD_AXIS_LEFTY:
            pad_axis(PAD_UP, -event->gaxis.value);
            pad_axis(PAD_DOWN, event->gaxis.value);
            break;
        case SDL_GAMEPAD_AXIS_LEFT_TRIGGER:
            pad_axis(PAD_L2, event->gaxis.value);
            break;
        case SDL_GAMEPAD_AXIS_RIGHT_TRIGGER:
            pad_axis(PAD_R2, event->gaxis.value);
            break;
        }
        return false;
    }
    /* SDL derives gamepad events from joystick events after this filter. */
    return true;
}

/* BIOS reads see a held key repeat, as from a real keyboard. */
static bool pad_repeat(SDL_Event *event)
{
    Uint64 now = SDL_GetTicks();
    if (!pad_typematic.key || now < pad_typematic.at)
        return false;
    pad_typematic.at = now + 33;
    *event = pad_key(pad_typematic.key, true, true);
    return true;
}

/* Milliseconds until the next repeat, or -1. */
static int pad_wait(void)
{
    Uint64 now = SDL_GetTicks();
    return !pad_typematic.key ? -1 : pad_typematic.at > now ? (int)(pad_typematic.at - now) : 0;
}

/* Prefer the first gamepad, else the first joystick with two axes. */
static bool pad_open(void)
{
    if (!SDL_WasInit(SDL_INIT_GAMEPAD) && !SDL_InitSubSystem(SDL_INIT_GAMEPAD))
        return false;
    if (pad && !SDL_GamepadConnected(pad)) {
        SDL_CloseGamepad(pad);
        pad = NULL;
    }
    if (stick && !SDL_JoystickConnected(stick)) {
        SDL_CloseJoystick(stick);
        stick = NULL;
    }
    int count = 0;
    if (!pad && (!stick || pad_changed)) {
        SDL_JoystickID *ids = SDL_GetGamepads(&count);
        for (int i = 0; i < count && !pad; ++i)
            pad = SDL_OpenGamepad(ids[i]);
        SDL_free(ids);
    }
    pad_changed = false;
    if (!pad && !stick) {
        SDL_JoystickID *ids = SDL_GetJoysticks(&count);
        for (int i = 0; i < count && !stick; ++i) {
            stick = SDL_OpenJoystick(ids[i]);
            if (stick && SDL_GetNumJoystickAxes(stick) < 2) {
                SDL_CloseJoystick(stick);
                stick = NULL;
            }
        }
        SDL_free(ids);
    }
    return pad || stick;
}

int backend_joystick(int16_t axes[2], uint8_t *buttons)
{
    if (!interactive)
        return 0;
    open_window();
    if (!pad_open())
        return 0;
    SDL_UpdateGamepads();
    *buttons = 0;
    if (pad) {
        axes[0] = SDL_GetGamepadAxis(pad, SDL_GAMEPAD_AXIS_LEFTX);
        axes[1] = SDL_GetGamepadAxis(pad, SDL_GAMEPAD_AXIS_LEFTY);
        for (unsigned i = PAD_UP; i <= PAD_RIGHT; ++i) {
            int16_t *axis = &axes[i <= PAD_DOWN];
            bool positive = i == PAD_DOWN || i == PAD_RIGHT;
            if (config.pad[i]) {
                if (positive ? *axis > 0 : *axis < 0)
                    *axis = 0;
            } else if (SDL_GetGamepadButton(pad, SDL_GAMEPAD_BUTTON_DPAD_UP + i - PAD_UP)) {
                *axis = positive ? INT16_MAX : INT16_MIN;
            }
        }
        for (unsigned i = PAD_SOUTH; i <= PAD_NORTH; ++i)
            if (!config.pad[i] && SDL_GetGamepadButton(pad, SDL_GAMEPAD_BUTTON_SOUTH + i))
                *buttons |= 1 << i;
        return 1;
    }
    axes[0] = SDL_GetJoystickAxis(stick, 0);
    axes[1] = SDL_GetJoystickAxis(stick, 1);
    if (SDL_GetNumJoystickHats(stick)) {
        Uint8 hat = SDL_GetJoystickHat(stick, 0);
        if (hat & SDL_HAT_LEFT) axes[0] = INT16_MIN;
        if (hat & SDL_HAT_RIGHT) axes[0] = INT16_MAX;
        if (hat & SDL_HAT_UP) axes[1] = INT16_MIN;
        if (hat & SDL_HAT_DOWN) axes[1] = INT16_MAX;
    }
    int count = SDL_GetNumJoystickButtons(stick);
    for (int i = 0; i < 4 && i < count; ++i)
        if (SDL_GetJoystickButton(stick, i))
            *buttons |= 1 << i;
    return 1;
}
