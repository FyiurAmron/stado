#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <conio.h>
#include <direct.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include "host.h"
#include "resolve.h"

void host_init(void)
{
    for (int fd = 0; fd < 3; ++fd)
        _setmode(fd, _O_BINARY);
    _tzset();
}

int host_clock(struct timespec *now)
{
    FILETIME ft;
#ifdef STADO_RASTER_CLOCK
    /* A system tick can span an entire VGA frame and several IRQ0 periods. */
    GetSystemTimePreciseAsFileTime(&ft);
#else
    GetSystemTimeAsFileTime(&ft);
#endif
    uint64_t ticks = (((uint64_t)ft.dwHighDateTime << 32) | ft.dwLowDateTime)
                     - 116444736000000000ULL;
    now->tv_sec = ticks / 10000000;
    now->tv_nsec = ticks % 10000000 * 100;
    return 0;
}

int host_set_time(int fd, time_t value)
{
    uint64_t ticks = (uint64_t)value * 10000000 + 116444736000000000ULL;
    FILETIME ft = {(DWORD)ticks, (DWORD)(ticks >> 32)};
    if (SetFileTime((HANDLE)_get_osfhandle(fd), NULL, NULL, &ft))
        return 0;
    errno = EACCES;
    return -1;
}

/* Cross-built images carry a Linux path. On Windows default D: to the
   runner directory so the library can travel with the executable. */
const char *host_library(void)
{
    static char dir[MAX_PATH];
    DWORD len = GetModuleFileNameA(NULL, dir, sizeof dir);
    if (!len || len >= sizeof dir)
        return "";
    char *slash = strrchr(dir, '\\');
    if (slash)
        slash[1] = 0;
    return dir;
}

/* The CRT stat link count is always one. Check before O_TRUNC, just
   as the Linux resolver does for files in the staged directory. */
static bool single_link(const char *path)
{
    HANDLE file = CreateFileA(path, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                              NULL, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    if (file == INVALID_HANDLE_VALUE)
        return false;
    BY_HANDLE_FILE_INFORMATION info;
    bool ok = GetFileInformationByHandle(file, &info) && info.nNumberOfLinks == 1;
    CloseHandle(file);
    return ok;
}

int host_stat(const char *path, struct stat *st)
{
    DWORD flags = GetFileAttributesA(path);
    if (flags == INVALID_FILE_ATTRIBUTES || (flags & FILE_ATTRIBUTE_REPARSE_POINT))
        return -1;
    if (!(flags & FILE_ATTRIBUTE_DIRECTORY) && !single_link(path))
        return -1;
    return stat(path, st);
}

int host_child_stat(DIR *dir, const char *parent, const char *name, struct stat *st)
{
    (void)dir;
    char path[MAX_PATH];
    int n = snprintf(path, sizeof path, "%s\\%s", parent, name);
    return n < 0 || (size_t)n >= sizeof path ? -1 : host_stat(path, st);
}

/* Directories can be case-sensitive, as under \\wsl.localhost. Replace the
   DOS name at `name`, the end of the path, by the entry it folds to. */
static bool fold_name(char *path, char *name)
{
    char entry[13];
    strcpy(entry, name);
    *name = 0;
    DIR *dir = opendir(path);
    bool found = dir && dos_entry(dir, entry);
    if (dir)
        closedir(dir);
    strcpy(name, entry);
    return found;
}

/* DOS components have already passed canonicalization. Never follow a
   junction, open a device alias, or create a missing parent directory. */
int host_resolve(char *out, size_t cap, const char *base, const char *path, bool create)
{
    size_t used = strlen(base);
    if (used >= cap || (path[0] == 'D' && (used < 3 || base[1] != ':' ||
        (base[2] != '\\' && base[2] != '/'))))
        return 3;
    strcpy(out, base);
    DWORD attr = GetFileAttributesA(out);
    if (attr == INVALID_FILE_ATTRIBUTES || !(attr & FILE_ATTRIBUTE_DIRECTORY) ||
        (attr & FILE_ATTRIBUTE_REPARSE_POINT))
        return 3;
    for (const char *s = path + 3; *s;) {
        size_t len = strcspn(s, "\\");
        size_t stem = strcspn(s, ".\\");
        if (used + len + 1 >= cap)
            return 3;
        if ((stem == 3 && (!strncmp(s, "CON", 3) || !strncmp(s, "PRN", 3) ||
                          !strncmp(s, "AUX", 3) || !strncmp(s, "NUL", 3))) ||
            (stem == 4 && (!strncmp(s, "COM", 3) || !strncmp(s, "LPT", 3)) &&
             s[3] >= '0' && s[3] <= '9'))
            return 5;
        if (out[used - 1] != '\\' && out[used - 1] != '/')
            out[used++] = '\\';
        memcpy(out + used, s, len);
        used += len;
        out[used] = 0;
        s += len;
        attr = GetFileAttributesA(out);
        if (attr == INVALID_FILE_ATTRIBUTES && GetLastError() == ERROR_FILE_NOT_FOUND) {
            if (!fold_name(out, out + used - len))
                return *s ? 3 : create ? 0 : 2;
            attr = GetFileAttributesA(out);
        }
        if (attr == INVALID_FILE_ATTRIBUTES)
            return GetLastError() == ERROR_PATH_NOT_FOUND ? 3 : 5;
        if ((attr & FILE_ATTRIBUTE_REPARSE_POINT) ||
            (!(attr & FILE_ATTRIBUTE_DIRECTORY) && !single_link(out)))
            return 5;
        if (*s) {
            if (!(attr & FILE_ATTRIBUTE_DIRECTORY))
                return 3;
            ++s;
        }
    }
    return 0;
}

int host_mkdir(const char *path) { return _mkdir(path); }
int host_rename(const char *src, const char *dst) { return !MoveFileA(src, dst); }

int host_input_ready(void) { return _isatty(0) && _kbhit(); }

/* Sleep(1) can take 16 ms, but is all there is before Windows 10. */
int host_wait(void)
{
    static HANDLE timer;
    LARGE_INTEGER due = {.QuadPart = -10000};
    if (!timer)
        timer = CreateWaitableTimerExW(NULL, NULL, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                                       TIMER_ALL_ACCESS);
    if (!timer || !SetWaitableTimer(timer, &due, 0, NULL, NULL, FALSE) ||
        WaitForSingleObject(timer, INFINITE))
        Sleep(1);
    return 1; /* host_bios_key exits at the end */
}

int host_bios_key(int peek)
{
    if (_isatty(0)) {
        if (peek && !_kbhit())
            return EOF;
        int c = _getch();
        if (c == 3)
            exit(130);
        return c == 0 || c == 224 ? _getch() << 8 : c;
    }
    HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
    DWORD available;
    if (peek && GetFileType(input) == FILE_TYPE_PIPE &&
        PeekNamedPipe(input, NULL, 0, NULL, &available, NULL) && !available)
        return EOF;
    unsigned char c;
    if (_read(0, &c, 1) != 1)
        exit(0);
    return c;
}
