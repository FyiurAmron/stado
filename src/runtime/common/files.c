/* INT 21h file services for one compiler process. */
#define _POSIX_C_SOURCE 200809L
#include "cpu.h"
#ifdef STADO_LE
#include "le.h"
#endif
#include "backend.h"
#include "devices.h"
#include "vga.h"

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdbool.h>
#include <sys/stat.h>
#include "host.h"
#include <string.h>
#include <strings.h>
#include <time.h>
#include <unistd.h>

enum { HANDLE_COUNT = 256 };

/* Keep host descriptors private. In particular, closing a DOS standard
   handle must not close the runner's diagnostic stream. */
struct handle {
    int fd;
    uint16_t info;
    bool owned;
    enum { PLAIN, CONSOLE, VOICE } kind; /* VOICE reads voice_file */
};

static unsigned voice_position;

static struct handle handles[HANDLE_COUNT] = {
    {STDIN_FILENO,  0x80c0, false, CONSOLE},
    {STDOUT_FILENO, 0x80c0, false, CONSOLE},
    {STDERR_FILENO, 0x80c0, false, CONSOLE},
    {STDERR_FILENO, 0, false, PLAIN}, /* AUX */
    {STDERR_FILENO, 0, false, PLAIN}, /* PRN */
    [5 ... HANDLE_COUNT - 1] = {.fd = -1},
};

static int free_handle(void)
{
    for (int i = 0; i < HANDLE_COUNT; ++i)
        if (handles[i].fd < 0)
            return i;
    return -1;
}

static int host_error(void)
{
    switch (errno) {
    case ENOENT: return 2;
    case ENOTDIR: case ENAMETOOLONG: return 3;
    case ENFILE: case EMFILE: return 4;
    case ENOMEM: return 8;
    case EROFS: return 19;
    case ESPIPE: return 25;
    case EEXIST: return 80;
#ifdef EDQUOT
    case EDQUOT:
#endif
    case ENOSPC: case EFBIG: return 112;
    default: return 5; /* Includes wrong access mode on a valid handle. */
    }
}

static int open_file(uint8_t ah)
{
    static const int modes[] = {O_RDONLY, O_WRONLY, O_RDWR};
    bool create = ah != 0x3d;
    unsigned mode = create ? 2 : wregs[AX] & 7;
    if (mode > 2)
        return 12;
    int slot = free_handle();
    if (slot < 0)
        return 4;

    char name[128], path[PATH_MAX];
    size_t i;
    for (i = 0; i < sizeof name; ++i) {
#ifdef STADO_LE
        if (i > UINT32_MAX - reg32(DX))
            return 3;
        name[i] = pm_read(DS, reg32(DX) + i, 1);
#else
        name[i] = GetMemB(DS, wregs[DX] + i);
#endif
        if (!name[i])
            break;
    }
    if (i == sizeof name)
        return 3;
    if (!strcmp(name, EMS_DEVICE)) {
        int fd = open(HOST_NULL_DEVICE, O_RDWR);
        if (fd < 0)
            return host_error();
        handles[slot] = (struct handle){fd, 0x80c0, true, PLAIN};
        wregs[AX] = slot;
        return 0;
    }
    const char *base = name + strlen(name);
    while (base > name && !strchr("\\/:", base[-1]))
        --base;
    /* The guest cannot run the code of a real driver. */
    if (!mode && !strcasecmp(base, VOICE_DRIVER)) {
        int fd = backend_audio() & AUDIO_PCM ? open(HOST_NULL_DEVICE, O_RDONLY) : -1;
        if (fd < 0)
            return 2;
        handles[slot] = (struct handle){fd, 2, true, VOICE};
        voice_position = 0;
        wregs[AX] = slot;
        return 0;
    }
    /* Request write authorization even for a non-creating open. The
       compiler library drive is read-only. Only O_CREAT creates a file. */
    int error = dos_path(path, sizeof path, name, mode != 0);
    if (error)
        return error;

    int flags = modes[mode] | HOST_OPEN_FLAGS;
    if (create)
        flags |= O_CREAT | (ah == 0x5b ? O_EXCL : O_TRUNC);
    int fd = open(path, flags, create && (wregs[CX] & 1) ? 0444 : 0666);
    if (fd < 0)
        return host_error();
    struct stat st;
    if (fstat(fd, &st) < 0 || !S_ISREG(st.st_mode)) {
        close(fd);
        return 5;
    }
    /* dos_path resolves C: relative to cwd and D: under absolute TPC_DIR. */
    unsigned drive = path[0] == '.' ? 2 : 3;
    handles[slot] = (struct handle){fd, drive, true, PLAIN};
    wregs[AX] = slot;
    return 0;
}

static int close_file(struct handle *h)
{
    int rc = h->owned ? close(h->fd) : 0;
    h->fd = -1;
    return rc < 0 ? host_error() : 0;
}

static int duplicate(struct handle *source, bool force)
{
    int target = force ? wregs[CX] : free_handle();
    if (target < 0)
        return 4;
    if (target >= HANDLE_COUNT)
        return 6;
    struct handle *dest = &handles[target];
    if (source != dest) {
        int fd = dup(source->fd);
        if (fd < 0)
            return host_error();
        if (dest->fd >= 0)
            close_file(dest);
        *dest = (struct handle){fd, source->info, true, source->kind};
    }
    if (!force)
        wregs[AX] = target;
    return 0;
}

static int transfer(struct handle *h, bool writing)
{
#ifdef STADO_LE
    size_t count = reg32(CX);
#else
    size_t count = wregs[CX];
#endif
    if (!count) {
        /* DOS write(0) sets the size at the current position. */
        if (writing && h->info && !(h->info & 0x80)) {
            off_t pos = lseek(h->fd, 0, SEEK_CUR);
            if (pos < 0 || ftruncate(h->fd, pos) < 0)
                return host_error();
        }
#ifdef STADO_LE
        set32(AX, 0);
#else
        wregs[AX] = 0;
#endif
        return 0;
    }

#ifdef STADO_LE
    if (h->kind == VOICE)
        return 5;
    uint32_t start = reg32(DX);
    uint8_t *buffer = pm_pointer(DS, start, count, !writing);
    if (h->kind == CONSOLE) {
        if (!writing && dos_line(h->fd, count < 65536 ? count : 65535)) {
            set32(AX, wregs[AX]);
            return 0;
        }
        if (writing && video_console(h->fd)) {
            for (size_t i = 0; i < count; ++i)
                video_teletype(buffer[i], 1);
            set32(AX, count);
            return 0;
        }
    }
    int video = vga_hook && start < 0xb0000 && start + count > 0xa0000;
    if (writing && video)
        vga_fetch(start, count);
    int n;
    do {
        n = host_transfer(h->fd, writing, buffer, count, NULL, 0);
    } while (n < 0 && errno == EINTR);
    if (n < 0)
        return host_error();
    if (!writing && video)
        vga_store(start, n);
    set32(AX, n);
#else
    if (h->kind == VOICE) {
        if (writing)
            return 5;
        size_t left = VOICE_SIZE - voice_position;
        if (count > left)
            count = left;
        for (size_t i = 0; i < count; ++i)
            SetMemB(DS, wregs[DX] + i, voice_file[voice_position++]);
        wregs[AX] = count;
        return 0;
    }

    if (h->kind == CONSOLE) {
        if (!writing && dos_line(h->fd, count))
            return 0;
        if (writing && video_console(h->fd)) {
            for (size_t i = 0; i < count; ++i)
                video_teletype(GetMemB(DS, wregs[DX] + i), 1);
            wregs[AX] = count;
            return 0;
        }
    }

    /* A single transfer can span the wrap at physical address 100000h. */
    size_t start = (16u * sregs[DS] + wregs[DX]) & 0xfffff;
    size_t first = sizeof mem - start;
    if (first > count)
        first = count;
    ssize_t n;
    if (writing && vga_hook)
        vga_fetch(start, count);
    do {
        n = host_transfer(h->fd, writing, mem + start, first, mem, count - first);
    } while (n < 0 && errno == EINTR);
    if (n < 0)
        return host_error();
    if (!writing && vga_hook)
        vga_store(start, n);
#ifdef STADO_FLAT_DRIVERS
    if (!writing && n) {
        extern void driver_read(int, unsigned, unsigned);
        if ((size_t)n <= first)
            driver_read(h->fd, start, n);
        else {
            driver_read(-1, start, first);
            driver_read(-1, 0, n - first);
        }
    }
#endif
    wregs[AX] = n;
#endif
    return 0;
}

static int seek_file(struct handle *h, uint8_t origin)
{
    static const int whence[] = {SEEK_SET, SEEK_CUR, SEEK_END};
    if (origin > 2)
        return 1;
    int32_t offset = ((uint32_t)wregs[CX] << 16) | wregs[DX];
    off_t pos;
    if (h->kind == VOICE) {
        pos = offset + (int[]){0, voice_position, VOICE_SIZE}[origin];
        if (pos < 0)
            return 25;
        voice_position = pos > VOICE_SIZE ? VOICE_SIZE : pos;
    } else {
        pos = lseek(h->fd, offset, whence[origin]);
    }
    if (pos < 0)
        return errno == EINVAL ? 25 : host_error();
    wregs[AX] = pos;
    wregs[DX] = pos >> 16;
    return 0;
}

static int file_time(int fd, uint8_t action)
{
    if (action == 0) {
        struct stat st;
        struct tm t;
        if (fstat(fd, &st) < 0 || !host_local(st.st_mtime, &t))
            return host_error();
        /* Match the find-first DTA for dates outside DOS's range. */
        if (t.tm_year < 80 || t.tm_year > 207) {
            wregs[DX] = 0x21;
            wregs[CX] = 0;
            return 0;
        }
        wregs[DX] = ((t.tm_year - 80) << 9) | ((t.tm_mon + 1) << 5) | t.tm_mday;
        wregs[CX] = (t.tm_hour << 11) | (t.tm_min << 5) | (t.tm_sec / 2);
        return 0;
    }
    if (action != 1)
        return 1;
    unsigned date = wregs[DX], clock = wregs[CX];
    struct tm t = {
        .tm_year = (date >> 9) + 80,
        .tm_mon = (int)((date >> 5) & 15) - 1,
        .tm_mday = date & 31,
        .tm_hour = clock >> 11,
        .tm_min = (clock >> 5) & 63,
        .tm_sec = (clock & 31) * 2,
        .tm_isdst = -1,
    };
    struct tm original = t;
    time_t stamp = mktime(&t);
    if (stamp == -1 || t.tm_mon != original.tm_mon ||
        t.tm_mday != original.tm_mday || t.tm_hour != original.tm_hour ||
        t.tm_min != original.tm_min || t.tm_sec != original.tm_sec)
        return 13;
    return host_set_time(fd, stamp) < 0 ? host_error() : 0;
}

/* Device control. Report local, fixed drives and ready handles. */
static int ioctl_service(struct handle *h, uint8_t function)
{
    bool device = !h->info || (h->info & 0x80);
    switch (function) {
    case 0x00:
        wregs[AX] = wregs[DX] = h->info;
        return 0;
    case 0x01: /* only the raw bit of a device is writable */
        if (!device || wregs[DX] >> 8)
            return 1;
        h->info = (h->info & ~0x20) | (wregs[DX] & 0x20);
        return 0;
    case 0x06: {
        int ready = 0xff;
        if (!device) {
            struct stat st;
            off_t pos = lseek(h->fd, 0, SEEK_CUR);
            if (pos < 0 || fstat(h->fd, &st) < 0)
                return host_error();
            ready = pos < st.st_size ? 0xff : 0;
        } else if (h->fd == STDIN_FILENO) {
            ready = dos_key_ready() ? 0xff : 0;
        }
        SetModRMRegB(0, ready);
        return 0;
    }
    case 0x07:
        SetModRMRegB(0, 0xff);
        return 0;
    case 0x0a:
        wregs[DX] = 0;
        return 0;
    default:
        return 1;
    }
}

static int drive_service(uint8_t function)
{
    uint8_t drive = wregs[BX];
    if (drive && drive != 3 && drive != 4) /* C: and D: exist */
        return 15;
    switch (function) {
    case 0x08: wregs[AX] = 1; return 0; /* fixed */
    case 0x09: wregs[DX] = 0; return 0; /* local */
    default: SetModRMRegB(0, 0); return 0; /* one logical drive */
    }
}

static int file_service(uint8_t ah)
{
    if (ah == 0x3c || ah == 0x3d || ah == 0x5b)
        return open_file(ah);
    uint8_t al = wregs[AX];
    if (ah == 0x44 && (al == 0x08 || al == 0x09 || al == 0x0e))
        return drive_service(al);
    unsigned slot = wregs[BX];
    if (slot >= HANDLE_COUNT || handles[slot].fd < 0)
        return 6;
    struct handle *h = &handles[slot];
    switch (ah) {
    case 0x3e: return close_file(h);
    case 0x3f: case 0x40: return transfer(h, ah == 0x40);
    case 0x42: return seek_file(h, wregs[AX]);
    case 0x44: return ioctl_service(h, al);
    case 0x45: case 0x46: return duplicate(h, ah == 0x46);
    case 0x57:
        if (!h->info || (h->info & 0x80))
            return 6;
        return file_time(h->fd, wregs[AX]);
    case 0x68: return host_sync(h->fd) < 0 ? host_error() : 0;
    default: return 1;
    }
}

int dos_files(uint8_t ah)
{
    switch (ah) {
    case 0x67: /* The process handle table is already fully allocated. */
        CF = wregs[BX] > HANDLE_COUNT;
        if (CF)
            wregs[AX] = 8;
        return 1;
    case 0x44:
        switch ((uint8_t)wregs[AX]) {
        case 0x00: case 0x01: case 0x06: case 0x07:
        case 0x08: case 0x09: case 0x0a: case 0x0e:
            break;
        default:
            return 0;
        }
        break;
    case 0x3c: case 0x3d: case 0x3e: case 0x3f: case 0x40: case 0x42:
    case 0x45: case 0x46: case 0x57: case 0x5b: case 0x68:
        break;
    default:
        return 0;
    }
    int error = file_service(ah);
    CF = error != 0;
    if (error)
        wregs[AX] = error;
    return 1;
}
