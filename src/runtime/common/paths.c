/* C: is the private staging directory. D: exposes compiler files read-only.
   The host must keep both directory trees stable during a DOS operation:
   dos_path returns a pathname for the file handler to open. */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include "cpu.h"
#ifdef STADO_LE
#include "le.h"
#endif
#include "host.h"
#ifdef STADO_JOIN
#include "linked.h"
#endif

enum { DOS_PATH = 128, DOS_CWD = 64 };
static char cwd[2][DOS_CWD];
static char drive = 'C';

static char upper(char c)
{
    return c >= 'a' && c <= 'z' ? c - 'a' + 'A' : c;
}

static bool separator(char c)
{
    return c == '\\' || c == '/';
}

/* Reject long names instead of silently aliasing two staged files. */
static bool short_name(char out[13], const char *s, size_t len, bool pattern)
{
    if (!len || len > 12 || *s == '.')
        return false;
    size_t limit = 8;
    bool extension = false;
    for (size_t i = 0; i < len; ++i) {
        char c = s[i];
        if (c == '.') {
            if (i > 8 || extension)
                return false;
            extension = true;
            limit = i + 4;
        } else if (i >= limit || (unsigned char)c <= ' ' || c == 127 ||
                   strchr("\"+,/:;<=>[\\]|", c) ||
                   (!pattern && (c == '?' || c == '*'))) {
            return false;
        }
        out[i] = upper(c);
    }
    out[len] = '\0';
    return true;
}

/* DOS compares the base and extension independently. '?' also matches
   padding, so e.g. A???????.PAS includes A.PAS. */
static bool match_field(const char *mask, const char *name)
{
    while (*mask && *mask != '.') {
        if (*mask == '*')
            return true;
        bool padding = !*name || *name == '.';
        if (*mask != '?' && (padding || *mask != *name))
            return false;
        if (!padding)
            ++name;
        ++mask;
    }
    return !*name || *name == '.';
}

static bool matches(const char *mask, const char *name)
{
    const char *ext = strchr(name, '.');
    const char *pattern = strchr(mask, '.');
    return match_field(mask, name) &&
           match_field(pattern ? pattern + 1 : "", ext ? ext + 1 : "");
}

/* Canonicalization also works for files that do not exist yet. Never
   forward a guest separator, drive prefix or parent component to the host. */
static int canonical(char out[DOS_PATH], const char *s, bool pattern)
{
    char disk = drive;
    if (*s && s[1] == ':') {
        disk = upper(*s);
        if (disk != 'C' && disk != 'D')
            return 15;
        s += 2;
    }
    strcpy(out, "C:\\");
    out[0] = disk;
    if (!separator(*s))
        strcpy(out + 3, cwd[disk - 'C']);
    while (*s) {
        if (separator(*s)) {
            ++s;
            continue;
        }
        const char *part = s;
        while (*s && !separator(*s))
            ++s;
        size_t len = s - part;
        if (len == 1 && *part == '.')
            continue;
        if (len == 2 && !memcmp(part, "..", 2)) {
            if (!out[3])
                return 3;
            char *slash = strrchr(out + 3, '\\');
            *(slash ? slash : out + 3) = 0;
            continue;
        }
        char name[13];
        if (!short_name(name, part, len, pattern && !*s))
            return 3;
        if (name[len - 1] == '.')
            name[--len] = 0;
        size_t used = strlen(out);
        if (used + (used > 3) + len >= DOS_PATH)
            return 3;
        if (used > 3)
            out[used++] = '\\';
        memcpy(out + used, name, len + 1);
    }
    return 0;
}

static bool supported(const struct stat *st)
{
    return S_ISDIR(st->st_mode) || (S_ISREG(st->st_mode) && st->st_nlink == 1);
}

/* The resolvers try the upper-case name first. Failing that, replace it by
   the entry that folds to it. Break case collisions deterministically,
   independently of readdir order. */
bool dos_entry(DIR *dir, char name[13])
{
    char best[13] = "";
    for (struct dirent *e; (e = readdir(dir));) {
        char folded[13];
        if (short_name(folded, e->d_name, strlen(e->d_name), false) &&
            !strcmp(name, folded) && (!*best || strcmp(e->d_name, best) < 0))
            strcpy(best, e->d_name);
    }
    if (*best)
        strcpy(name, best);
    return *best;
}

/* The Linux resolver reuses the file check above. */
#include "resolve.h"

static int resolve(char *out, size_t cap, const char *path, bool create)
{
    const char *base = ".";
    if (path[0] == 'D') {
        if (create)
            return 5;
        base = getenv("TPC_DIR");
        if (!base || !*base)
            base = host_library();
    }
    return host_resolve(out, cap, base, path, create);
}

#ifdef STADO_JOIN
/* Linked names live at C:\ and use the same path rules as DOS files. */
static const struct dos_image *linked_image(const char *path)
{
    for (size_t i = 0; i < dos_image_count; ++i)
        if (!strcmp(path, dos_images[i].path))
            return &dos_images[i];
    return NULL;
}

const struct dos_image *dos_find_image(const char *guest)
{
    char path[DOS_PATH];
    if (!*guest || separator(guest[strlen(guest) - 1]) || canonical(path, guest, false))
        return NULL;
    return linked_image(path);
}

static struct stat linked_stat(const struct dos_image *image)
{
    return (struct stat){.st_mode = S_IFREG | 0444, .st_size = image->file_size};
}
#endif

int dos_path(char *out, size_t cap, const char *guest, int create)
{
    char path[DOS_PATH];
    if (!*guest)
        return 2;
    int error = canonical(path, guest, false);
#ifdef STADO_JOIN
    /* A relocated image is not a readable MZ file. Never let a create,
       rename or open reach a host file shadowed by a registry entry. */
    if (!error && linked_image(path))
        return 5;
#endif
    return error ? error : resolve(out, cap, path, create != 0);
}

#ifdef STADO_LE
static int read_path(char out[DOS_PATH], unsigned seg, uint32_t off)
#else
static int read_path(char out[DOS_PATH], unsigned seg, uint16_t off)
#endif
{
    for (unsigned i = 0; i < DOS_PATH; ++i) {
#ifdef STADO_LE
        if (i > UINT32_MAX - off)
            return 3;
        out[i] = pm_read(seg, off + i, 1);
#else
        out[i] = GetMemB(seg, off + i);
#endif
        if (!out[i])
            return 0;
    }
    return 3;
}

static void write_path(unsigned seg, uint16_t off, const char *s)
{
    do {
        SetMemB(seg, off++, *s);
    } while (*s++);
}

static unsigned attributes(const struct stat *st)
{
    return (S_ISDIR(st->st_mode) ? 0x10 : 0x20) | !(st->st_mode & 0222);
}

/* Keep directory searches and FCB parsing compact. Unrolling their short
   field copies costs several KiB in every runner with GCC at -O3. */
#if defined(__GNUC__) && !defined(__clang__) && defined(__OPTIMIZE__)
#pragma GCC push_options
#pragma GCC optimize ("Os")
#endif

static void write_result(uint32_t dta, const char *name, const struct stat *st, unsigned fcb)
{
    struct tm tm;
    unsigned date = 0x21, time = 0;
    if (host_local(st->st_mtime, &tm) && tm.tm_year >= 80 && tm.tm_year <= 207) {
        date = ((tm.tm_year - 80) << 9) | ((tm.tm_mon + 1) << 5) | tm.tm_mday;
        time = (tm.tm_hour << 11) | (tm.tm_min << 5) | (tm.tm_sec / 2);
    }
    uint32_t size = st->st_size > INT32_MAX ? INT32_MAX : st->st_size;
    if (fcb) {
        /* Standard FCB searches return a drive and a 32-byte directory
           entry. The handle-based FindFirst DTA has a different layout. */
        SetMemAbsB(dta, fcb);
        for (unsigned i = 1; i <= 32; ++i)
            SetMemAbsB(dta + i, i <= 11 ? ' ' : 0);
        unsigned pos = 1;
        for (const char *s = name; *s; ++s) {
            if (*s == '.')
                pos = 9;
            else
                SetMemAbsB(dta + pos++, *s);
        }
        SetMemAbsB(dta + 12, attributes(st));
        SetMemAbsW(dta + 23, time);
        SetMemAbsW(dta + 25, date);
        SetMemAbsW(dta + 29, size);
        SetMemAbsW(dta + 31, size >> 16);
        return;
    }
    SetMemAbsB(dta + 21, attributes(st));
    SetMemAbsW(dta + 22, time);
    SetMemAbsW(dta + 24, date);
    SetMemAbsW(dta + 26, size);
    SetMemAbsW(dta + 28, size >> 16);
    size_t len = strlen(name);
    for (unsigned i = 0; i < 13; ++i)
        SetMemAbsB(dta + 30 + i, i < len ? name[i] : 0);
}

/* FindNext is keyed by the physical DTA, so searches at distinct DTAs
   can interleave. Retain DOS names only: a new lookup checks links again
   even after a change of directory or a rename between calls. */
struct search {
    uint32_t dta;
    char directory[DOS_PATH], mask[13], last[13];
    bool directories;
};

static int find_file(const char *pattern, unsigned fcb)
{
    static struct search searches[64];
    uint32_t dta = cpu_address(dta_seg, dta_off);
    struct search *q = NULL;
    for (size_t i = 0; i < sizeof(searches) / sizeof(*searches); ++i) {
        if (*searches[i].mask && searches[i].dta == dta) {
            q = &searches[i];
            break;
        }
        if (!*searches[i].mask && pattern)
            q = &searches[i];
    }
    if (!q)
        return pattern ? 4 : 18;
    if (pattern) {
        memset(q, 0, sizeof(*q));
        q->dta = dta;
        q->directories = !fcb && (wregs[CX] & 16);
        int error = canonical(q->directory, pattern, true);
        if (error)
            return error;
        char *slash = strrchr(q->directory, '\\');
        if (!slash[1] || !*pattern || separator(pattern[strlen(pattern) - 1]))
            return 2;
        if (!strpbrk(slash + 1, "*?")) {
            char file[PATH_MAX];
            struct stat st;
#ifdef STADO_JOIN
            const struct dos_image *image = linked_image(q->directory);
            if (image) {
                st = linked_stat(image);
                write_result(dta, slash + 1, &st, fcb);
                return 0;
            }
#endif
            error = resolve(file, sizeof(file), q->directory, false);
            if (error)
                return error;
            if (host_stat(file, &st) || !supported(&st) ||
                (!q->directories && S_ISDIR(st.st_mode)))
                return 2;
            write_result(dta, slash + 1, &st, fcb);
            return 0;
        }
        strcpy(q->mask, slash + 1);
        if (slash == q->directory + 2)
            ++slash;
        *slash = 0;
    }
    char host[PATH_MAX];
    int error = resolve(host, sizeof(host), q->directory, false);
    DIR *dir = error ? NULL : opendir(host);
    if (!dir) {
        *q->mask = 0;
        return error ? error : 3;
    }
    char best[13] = "";
    struct stat result = {0};
#ifdef STADO_JOIN
    if (!strcmp(q->directory, "C:\\")) {
        for (size_t i = 0; i < dos_image_count; ++i) {
            const char *name = dos_images[i].path + 3;
            if (matches(q->mask, name) && strcmp(name, q->last) > 0 &&
                (!*best || strcmp(name, best) < 0)) {
                strcpy(best, name);
                result = linked_stat(&dos_images[i]);
            }
        }
    }
#endif
    for (struct dirent *e; (e = readdir(dir));) {
        char name[13];
        if (!short_name(name, e->d_name, strlen(e->d_name), false) ||
            !matches(q->mask, name) || strcmp(name, q->last) <= 0 ||
            (*best && strcmp(name, best) >= 0))
            continue;
        struct stat st;
        if (host_child_stat(dir, host, e->d_name, &st) ||
            !supported(&st) || (!q->directories && S_ISDIR(st.st_mode)))
            continue;
        strcpy(best, name);
        result = st;
    }
    closedir(dir);
    if (!*best) {
        *q->mask = 0;
        return pattern ? 2 : 18;
    }
    strcpy(q->last, best);
    write_result(dta, best, &result, fcb);
    return 0;
}

/* AH=29h. Update SI to the first unconsumed character. Flags 1..3
   preserve fields omitted by the caller, including an omitted drive. */
static uint8_t parse_fcb(void)
{
    unsigned flags = wregs[AX] & 15, fcb = wregs[DI], start = wregs[SI], n = 0;
    uint8_t result = 0;
    if (flags & 1) {
        while (n < 65536 && strchr(" \t,;=+", GetMemB(DS, start + n)) && GetMemB(DS, start + n))
            ++n;
    }
    if (n < 65536 && GetMemB(DS, start + n + 1) == ':') {
        char disk = upper(GetMemB(DS, start + n));
        if (disk != 'C' && disk != 'D')
            return 0xff;
        SetMemB(ES, fcb, disk - 'A' + 1);
        n += 2;
    } else if (!(flags & 2)) {
        SetMemB(ES, fcb, 0);
    }
    for (unsigned field = 0; field < 2; ++field) {
        unsigned first = field ? 9 : 1, limit = field ? 12 : 9, pos = first;
        if (!field || GetMemB(DS, start + n) == '.') {
            n += field;
            while (n < 65536) {
                uint8_t c = GetMemB(DS, start + n);
                if (c <= ' ' || strchr("\"+,./:;<=>[\\]|", c))
                    break;
                ++n;
                if (c == '*' || c == '?')
                    result = 1;
                if (c == '*') {
                    while (pos < limit)
                        SetMemB(ES, fcb + pos++, '?');
                } else if (pos < limit)
                    SetMemB(ES, fcb + pos++, upper(c));
            }
        }
        if (pos != first || !(flags & (4u << field)))
            while (pos < limit)
                SetMemB(ES, fcb + pos++, ' ');
    }
    SetMemW(ES, fcb + 12, 0);
    SetMemW(ES, fcb + 14, 0);
    wregs[SI] += n;
    return result;
}

static int search_fcb(int first)
{
    unsigned off = wregs[DX], disk = GetMemB(DS, off);
    if (!disk)
        disk = drive - 'A' + 1;
    if (disk != 3 && disk != 4)
        return 15;
    char name[15] = {'A' + disk - 1, ':'};
    unsigned pos = 2;
    for (unsigned i = 1; i <= 11; ++i) {
        uint8_t c = GetMemB(DS, off + i);
        if (i == 9 && c != ' ')
            name[pos++] = '.';
        if (c != ' ') {
            if (c <= ' ' || strchr(".:/\\", c))
                return 2;
            name[pos++] = c;
        }
    }
    name[pos] = 0;
    return find_file(first ? name : NULL, disk);
}

#if defined(__GNUC__) && !defined(__clang__) && defined(__OPTIMIZE__)
#pragma GCC pop_options
#endif

static int path_operation(uint8_t ah)
{
    char guest[DOS_PATH], path[DOS_PATH], host[PATH_MAX];
#ifdef STADO_LE
    int error = read_path(guest, DS, reg32(ah == 0x60 ? SI : DX));
#else
    int error = read_path(guest, DS, wregs[ah == 0x60 ? SI : DX]);
#endif
    if (error)
        return error;
    if (ah == 0x4e)
        return find_file(guest, 0);
    error = canonical(path, guest, ah == 0x60);
    if (error)
        return error;
    if (ah == 0x60) {
        write_path(ES, wregs[DI], path);
        wregs[AX] = 0x5c;
        return 0;
    }
    uint8_t al = wregs[AX];
    bool mutation = ah != 0x3b && !(ah == 0x43 && al == 0);
    if (mutation && (path[0] == 'D' || !path[3]))
        return 5;
#ifdef STADO_JOIN
    if (linked_image(path)) {
        if (ah != 0x43 || al)
            return 5;
        wregs[CX] = 0x21; /* read-only, archive */
        return 0;
    }
#endif
    error = resolve(host, sizeof(host), path, ah == 0x39);
    if (error)
        return error == 2 && (ah == 0x3a || ah == 0x3b) ? 3 : error;
    struct stat st;
    switch (ah) {
    case 0x39:
        return host_mkdir(host) ? 5 : 0;
    case 0x3a:
        if (!strcmp(cwd[0], path + 3))
            return 16;
        return rmdir(host) ? 5 : 0;
    case 0x3b:
        if (host_stat(host, &st) || !S_ISDIR(st.st_mode) || strlen(path + 3) >= DOS_CWD)
            return 3;
        strcpy(cwd[path[0] - 'C'], path + 3);
        return 0;
    case 0x41:
        return unlink(host) ? 5 : 0;
    case 0x43:
        if (host_stat(host, &st) || !supported(&st))
            return 5;
        if (al == 0) {
            wregs[CX] = attributes(&st);
            return 0;
        }
        if (al != 1)
            return 1;
        return chmod(host, (wregs[CX] & 1) ? st.st_mode & ~0222 : st.st_mode | 0200)
               ? 5 : 0;
    case 0x56: {
        char dest[PATH_MAX];
        error = read_path(guest, ES, wregs[DI]);
        if (!error)
            error = dos_path(dest, sizeof(dest), guest, 1);
        if (error)
            return error;
        return host_rename(host, dest) ? 5 : 0;
    }
    default:
        return 1;
    }
}

int dos_paths(uint8_t ah)
{
    uint8_t dl = wregs[DX];
    int disk = dl ? dl - 3 : drive - 'C';
    int error = 0;
    switch (ah) {
    case 0x11:
    case 0x12:
        SetModRMRegB(0, search_fcb(ah == 0x11) ? 0xff : 0);
        return 1;
    case 0x29:
        SetModRMRegB(0, parse_fcb());
        return 1;
    case 0x0e:
        if (dl == 2 || dl == 3)
            drive = 'A' + dl;
        SetModRMRegB(0, 4);
        break;
    case 0x19:
        SetModRMRegB(0, drive - 'A');
        break;
    case 0x47:
        if (disk < 0 || disk > 1)
            error = 15;
        else {
            write_path(DS, wregs[SI], cwd[disk]);
            wregs[AX] = 0x100;
        }
        break;
    case 0x4f:
        error = find_file(NULL, 0);
        break;
    case 0x39: case 0x3a: case 0x3b: case 0x41: case 0x43:
    case 0x4e: case 0x56: case 0x60:
        error = path_operation(ah);
        break;
    default:
        return 0;
    }
    CF = error != 0;
    if (error || ah == 0x4e || ah == 0x4f)
        wregs[AX] = error;
    return 1;
}
