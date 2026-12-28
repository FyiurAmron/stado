/* Included by sdl3.c. Each setting comes from its environment variable, else
   from .stado-config in the startup directory. DOS programs cannot see the
   file: its name is not 8.3. Keep config/default in step with this table. */
#include <errno.h>

enum { KEY_F11 = 1, KEY_ALT_ENTER = 2, KEY_WIN_ENTER = 4 };

static struct {
    int fullscreen, keys, scale, square, fm, digital, speaker, grab, console;
} config = {.keys = KEY_F11 | KEY_WIN_ENTER, .fm = 100, .digital = 100, .speaker = 100};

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
    {"volume.fm", "STADO_VOLUME_FM", &config.fm, {0}, 0, 100},
    {"volume.digital", "STADO_VOLUME_DIGITAL", &config.digital, {0}, 0, 100},
    {"volume.speaker", "STADO_VOLUME_SPEAKER", &config.speaker, {0}, 0, 100},
    {"mouse.grab", "STADO_MOUSE_GRAB", &config.grab, {"off", "on"}, 0, 1},
    {"console", "STADO_CONSOLE", &config.console, {"auto", "keep"}, 0, -1},
    {"midi", "STADO_MIDI", NULL, {0}, 0, -1},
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
