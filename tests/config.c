/* Parse .stado-config directly, and compare the template with the defaults. */
#include <SDL3/SDL.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "backend/sdl3/config.h"
#include "cpu.h"

const char tpc_dir[] = ".";
const uint8_t tpc_image[] = {0};
const size_t tpc_image_size = sizeof tpc_image;
const uint16_t tpc_cs = TPC_LOAD, tpc_ss = TPC_LOAD, tpc_ip = 0, tpc_sp = 1024;

static void load(const char *text)
{
    FILE *file = fopen(".stado-config", "wb");
    assert(file && fputs(text, file) >= 0 && !fclose(file));
    config_load();
}

int main(void)
{
    const typeof(config) defaults = config;
    /* Uncomment every setting of the template: nothing may change. */
    char line[256], text[4096] = "";
    unsigned found = 0;
    FILE *file = fopen("template", "r");
    assert(file);
    while (fgets(line, sizeof line, file)) {
        if (line[0] == '#' && line[1] != ' ' && strchr(line, '=')) {
            strcat(text, line + 1);
            for (unsigned i = 0; i < SDL_arraysize(settings); ++i)
                found += !strncmp(line + 1, settings[i].name, strlen(settings[i].name)) &&
                         line[1 + strlen(settings[i].name)] == ' ';
        }
    }
    fclose(file);
    assert(found == SDL_arraysize(settings));
    memset(&config, 0x55, sizeof config);
    load(text);
    assert(!memcmp(&config, &defaults, sizeof config) && !getenv("STADO_MIDI"));

    load("\xef\xbb\xbf" "Fullscreen = ON  # comment\r\n\r\nscale=3\r\naspect = Square\nconsole = keep\n"
         "fullscreen.key = alt+enter F11\nvolume.fm = 0\nmouse.grab = 1\nmidi = 128:0");
    assert(config.fullscreen == 1 && config.scale == 3 && config.square == 1 && config.console);
    assert(config.keys == (KEY_ALT_ENTER | KEY_F11) && !config.fm && config.grab == 1);
    assert(!strcmp(getenv("STADO_MIDI"), "128:0"));
    config_env("STADO_MIDI", NULL);
    assert(!getenv("STADO_MIDI"));

    /* Bad entries change nothing. */
    const typeof(config) before = config;
    memset(line, 'x', sizeof line - 1);
    line[sizeof line - 1] = 0;
    snprintf(text, sizeof text, "scale = 17\nscale = 2x\nvolume.fm = 101\nvolume.fm =\n"
             "fullscreen.key = f12\nfullscreen.key =\nmidi =\nnonsense\nnope = 1\n%s%s = 1\n",
             line, line);
    fputs("Expected warnings:\n", stderr);
    load(text);
    assert(!memcmp(&config, &before, sizeof config) && !getenv("STADO_MIDI"));

    config_env("STADO_SCALE", "5");
    load("scale = 2\nfullscreen.key = none\n");
    assert(config.scale == 5 && !config.keys);
    remove(".stado-config");
    puts("Settings file, environment precedence and template passed");
    return 0;
}

void tpc_run(void) {}
