/* Included by sdl3.c. The window takes its text along when the program ends.
   Leave it to the terminal, or to the console that Windows opened. */
#ifdef _WIN32
#include <conio.h>
#include <windows.h>
#endif

static bool closed; /* by the user */

/* Columns up to the last visible character. */
static int text_width(int row)
{
    int n = COLS;
    for (; n; --n) {
        uint8_t c = cells[row * COLS + n - 1];
        if (c > 32 && c != 127 && c != 255)
            break;
    }
    return n;
}

static int text_height(void)
{
    int n = ROWS;
    while (n && !text_width(n - 1))
        --n;
    return n;
}

/* DOS shows the last text screen above its prompt. */
static void leave_text(void)
{
    if (graphics || closed || !isatty(1))
        return;
    int height = text_height(), y = 0;
    while (y < height && !text_width(y))
        ++y;
    for (; y < height; ++y) {
        char line[COLS + 1] = "";
        int width = text_width(y);
        for (int x = 0; x < width; ++x) {
            uint8_t c = cells[y * COLS + x];
            line[x] = c < 32 || c == 127 ? ' ' : c;
        }
#ifdef _WIN32
        WCHAR wide[COLS + 2];
        DWORD count;
        width = MultiByteToWideChar(852, 0, line, width, wide, COLS);
        wide[width++] = '\r';
        wide[width++] = '\n';
        WriteConsoleW(GetStdHandle(STD_OUTPUT_HANDLE), wide, width, &count, NULL);
#else
        char *text = SDL_iconv_string("UTF-8", "CP852", line, width);
        puts(text ? text : line);
        SDL_free(text);
#endif
    }
}

#ifdef _WIN32
/* Explorer opens a console window just for the runner and says to show it. A
   WSL shell also gives the runner its own console, but shows the text itself. */
static bool own_console(void)
{
    DWORD processes[2];
    STARTUPINFOW start;
    GetStartupInfoW(&start);
    return start.dwFlags & STARTF_USESHOWWINDOW && start.wShowWindow != SW_HIDE &&
           GetConsoleProcessList(processes, 2) == 1;
}

/* Called at exit. The messages would go with the console. */
static void hold_console(void)
{
    if (!own_console())
        return;
    _cputs("\r\nPress any key to close this window.");
    _getch();
}
#endif

/* Close the runner's own console once the window is in use: the program waits
   for a key there, or is still up after a second. If it ends sooner, the
   console may be all that tells why. Later writes go to NUL. */
static void close_console(bool waiting)
{
#ifdef _WIN32
    static bool done;
    if (done || (!waiting && SDL_GetTicks() < 1000) || (!graphics && !text_height()))
        return;
    done = true;
    if (config.console || !own_console())
        return;
    FILE *streams[] = {stdin, stdout, stderr};
    for (int i = 0; i < 3; ++i)
        if (_isatty(_fileno(streams[i])))
            (void)!freopen("NUL", i ? "w" : "r", streams[i]);
    FreeConsole();
#else
    (void)waiting;
#endif
}
