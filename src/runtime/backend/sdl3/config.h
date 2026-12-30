/* Included by sdl3.c. Each setting comes from its environment variable, else
   from .stado-config in the startup directory. DOS programs cannot see the
   file: its name is not 8.3. Keep default.config in step with this table. */
#include <errno.h>

enum { KEY_F11 = 1, KEY_ALT_ENTER = 2, KEY_WIN_ENTER = 4 };
/* The first eight are in SDL button and D-pad order. */
enum { PAD_SOUTH, PAD_EAST, PAD_WEST, PAD_NORTH, PAD_UP, PAD_DOWN, PAD_LEFT, PAD_RIGHT,
       PAD_L1, PAD_R1, PAD_L2, PAD_R2, PAD_SELECT, PAD_START, PAD_L3, PAD_R3, PAD_CONTROLS };

static int scan_code(unsigned s);

static struct {
    int fullscreen, keys, scale, square, filter, fm, digital, speaker, mouse, grab, console;
    int pad[PAD_CONTROLS]; /* SDL scancodes, or zero */
} config = {.keys = KEY_F11 | KEY_WIN_ENTER, .fm = 100, .digital = 100, .speaker = 100, .mouse = 1};

static const struct {
    const char *name, *env;
    int *field;                   /* null: the platform reads env itself */
    const char *words[3];         /* the index is the value */
    int low, high;                /* accepted numbers */
} settings[] = {
    {"fullscreen", "STADO_FULLSCREEN", &config.fullscreen, {"off", "on"}, 0, 1},
    {"fullscreen.key", "STADO_FULLSCREEN_KEY", &config.keys, {0}, 0, -1},
    {"scale", "STADO_SCALE", &config.scale, {"auto"}, 1, 16},
    {"aspect", "STADO_ASPECT", &config.square, {"4:3", "square"}, 0, -1},
    {"filter", "STADO_FILTER", &config.filter, {"nearest", "xbr"}, 0, -1},
    {"volume.fm", "STADO_VOLUME_FM", &config.fm, {0}, 0, 100},
    {"volume.digital", "STADO_VOLUME_DIGITAL", &config.digital, {0}, 0, 100},
    {"volume.speaker", "STADO_VOLUME_SPEAKER", &config.speaker, {0}, 0, 100},
    {"mouse.enabled", "STADO_MOUSE_ENABLED", &config.mouse, {"off", "on"}, 0, 1},
    {"mouse.grab", "STADO_MOUSE_GRAB", &config.grab, {"off", "on"}, 0, 1},
    {"console", "STADO_CONSOLE", &config.console, {"auto", "keep"}, 0, -1},
    {"midi", "STADO_MIDI", NULL, {0}, 0, -1},
    {"pad.south", "STADO_PAD_SOUTH", &config.pad[PAD_SOUTH], {"none"}, 0, -1},
    {"pad.east", "STADO_PAD_EAST", &config.pad[PAD_EAST], {"none"}, 0, -1},
    {"pad.west", "STADO_PAD_WEST", &config.pad[PAD_WEST], {"none"}, 0, -1},
    {"pad.north", "STADO_PAD_NORTH", &config.pad[PAD_NORTH], {"none"}, 0, -1},
    {"pad.up", "STADO_PAD_UP", &config.pad[PAD_UP], {"none"}, 0, -1},
    {"pad.down", "STADO_PAD_DOWN", &config.pad[PAD_DOWN], {"none"}, 0, -1},
    {"pad.left", "STADO_PAD_LEFT", &config.pad[PAD_LEFT], {"none"}, 0, -1},
    {"pad.right", "STADO_PAD_RIGHT", &config.pad[PAD_RIGHT], {"none"}, 0, -1},
    {"pad.l1", "STADO_PAD_L1", &config.pad[PAD_L1], {"none"}, 0, -1},
    {"pad.r1", "STADO_PAD_R1", &config.pad[PAD_R1], {"none"}, 0, -1},
    {"pad.l2", "STADO_PAD_L2", &config.pad[PAD_L2], {"none"}, 0, -1},
    {"pad.r2", "STADO_PAD_R2", &config.pad[PAD_R2], {"none"}, 0, -1},
    {"pad.select", "STADO_PAD_SELECT", &config.pad[PAD_SELECT], {"none"}, 0, -1},
    {"pad.start", "STADO_PAD_START", &config.pad[PAD_START], {"none"}, 0, -1},
    {"pad.l3", "STADO_PAD_L3", &config.pad[PAD_L3], {"none"}, 0, -1},
    {"pad.r3", "STADO_PAD_R3", &config.pad[PAD_R3], {"none"}, 0, -1},
};

static bool config_keys(const char *value)
{
    static const char *const names[] = {"f11", "alt+enter", "win+enter"};
    int keys = 0;
    if (SDL_strcasecmp(value, "none")) {
        while (*value) {
            size_t length = strcspn(value, " \t");
            unsigned i = 0;
            while (i < SDL_arraysize(names) && (strlen(names[i]) != length ||
                                                SDL_strncasecmp(names[i], value, length)))
                ++i;
            if (i == SDL_arraysize(names))
                return false;
            keys |= 1 << i;
            value += length;
            value += strspn(value, " \t");
        }
        if (!keys)
            return false;
    }
    config.keys = keys;
    return true;
}

/* SDL key names such as Space, Left Ctrl or Keypad 5, and short forms. */
static bool config_pad(int *field, const char *value)
{
    static const struct { const char *name; SDL_Scancode scan; } brief[] = {
        {"enter", SDL_SCANCODE_RETURN}, {"esc", SDL_SCANCODE_ESCAPE},
        {"ctrl", SDL_SCANCODE_LCTRL}, {"alt", SDL_SCANCODE_LALT},
        {"shift", SDL_SCANCODE_LSHIFT},
    };
    SDL_Scancode s = SDL_SCANCODE_UNKNOWN;
    for (unsigned i = 0; i < SDL_arraysize(brief); ++i)
        if (!SDL_strcasecmp(value, brief[i].name))
            s = brief[i].scan;
    if (!s)
        s = SDL_GetScancodeFromName(value);
    if (!s || !scan_code(s))
        return false;
    *field = s;
    return true;
}

/* SDL can use another C library, whose environment getenv does not see. */
static bool config_env(const char *name, const char *value)
{
#ifdef _WIN32
    return !_putenv_s(name, value ? value : "");
#else
    return !(value ? setenv(name, value, 1) : unsetenv(name));
#endif
}

static bool config_set(unsigned n, const char *value)
{
    int *field = settings[n].field;
    if (!field)
        return *value && config_env(settings[n].env, SDL_strcasecmp(value, "off") ? value : NULL);
    if (field == &config.keys)
        return config_keys(value);
    for (unsigned i = 0; i < SDL_arraysize(settings[n].words) && settings[n].words[i]; ++i) {
        if (!SDL_strcasecmp(value, settings[n].words[i])) {
            *field = i;
            return true;
        }
    }
    if (field >= config.pad && field < config.pad + PAD_CONTROLS)
        return config_pad(field, value);
    char *end;
    long number = strtol(value, &end, 10);
    if (end == value || *end || number < settings[n].low || number > settings[n].high)
        return false;
    *field = number;
    return true;
}

static char *config_trim(char *s)
{
    s += strspn(s, " \t\r\n");
    size_t length = strlen(s);
    while (length && strchr(" \t\r\n", s[length - 1]))
        s[--length] = 0;
    return s;
}

static void config_load(void)
{
    static const char path[] = ".stado-config";
    bool set[SDL_arraysize(settings)] = {0};
    for (unsigned i = 0; i < SDL_arraysize(settings); ++i) {
        const char *value = getenv(settings[i].env);
        if (!value)
            continue;
        set[i] = true;
        if (settings[i].field && !config_set(i, value))
            fprintf(stderr, "stado: ignored %s=%s\n", settings[i].env, value);
    }
    FILE *file = fopen(path, "r");
    if (!file) {
        if (errno != ENOENT)
            fprintf(stderr, "stado: cannot read %s: %s\n", path, strerror(errno));
        return;
    }
    char line[256];
    for (unsigned number = 1; fgets(line, sizeof line, file); ++number) {
        bool whole = strchr(line, '\n') || feof(file);
        for (int c = 0; !whole && c != '\n' && c != EOF;)
            c = fgetc(file);
        char *name = line;
        if (number == 1 && !strncmp(name, "\xef\xbb\xbf", 3)) /* Notepad */
            name += 3;
        name[strcspn(name, "#")] = 0;
        name = config_trim(name);
        if (!*name && whole)
            continue;
        char *value = strchr(name, '=');
        unsigned i = SDL_arraysize(settings);
        if (value && whole) {
            *value++ = 0;
            name = config_trim(name);
            value = config_trim(value);
            for (i = 0; i < SDL_arraysize(settings); ++i)
                if (!SDL_strcasecmp(name, settings[i].name))
                    break;
        }
        if (i == SDL_arraysize(settings) || (!set[i] && !config_set(i, value)))
            fprintf(stderr, "stado: %s:%u: ignored %s\n", path, number, name);
    }
    fclose(file);
}
