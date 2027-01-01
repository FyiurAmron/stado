/* The loader reads a 196-byte descriptor and seeks to the payload at
   offset 0100h. Only that payload occupies the executable allocation. */
static unsigned payload(const struct dos_driver *d)
{
    return d->file[154] | d->file[155] << 8;
}

void driver_release(unsigned start, unsigned end)
{
    for (unsigned j = 0; j < DRIVER_COUNT; ++j) {
        struct dos_driver *d = drivers + j;
        if (d->address + 256 < end && d->address + 256 + payload(d) > start)
            d->address = 0;
    }
}

#include <unistd.h>
#include <errno.h>

static int same_file(int fd, const struct dos_driver *d)
{
    off_t pos = lseek(fd, 0, SEEK_CUR);
    if (pos != 256 + payload(d) || lseek(fd, 0, SEEK_SET) != 0)
        return 0;
    unsigned matched = 0;
    uint8_t bytes[4096];
    for (;;) {
        ssize_t n = read(fd, bytes, sizeof bytes);
        if (n < 0 && errno == EINTR)
            continue;
        if (n <= 0 || (unsigned)n > d->size - matched ||
            memcmp(bytes, d->file + matched, n)) {
            if (lseek(fd, pos, SEEK_SET) != pos)
                tpc_trap("cannot restore driver file position", 0);
            return !n && matched == d->size;
        }
        matched += n;
    }
}

void driver_read(int fd, unsigned start, unsigned size)
{
    if (!size)
        return;
    driver_release(start, start + size);
    if (fd < 0 || start <= 256 || start % 16)
        return;
    for (unsigned j = 0; j < DRIVER_COUNT; ++j) {
        struct dos_driver *d = drivers + j;
        if (size == payload(d) && driver_allocated(start, size) &&
            !memcmp(mem + start, d->file + 256, size) && same_file(fd, d))
            d->address = start - 256;
    }
}

int driver_load(void) { return 11; }

static unsigned driver_destination(unsigned address)
{
    unsigned base = address - ip;
    for (unsigned j = 0; j < DRIVER_COUNT; ++j) {
        struct dos_driver *d = drivers + j;
        unsigned size = payload(d);
        if (ip < 256 || ip - 256u >= size)
            continue;
        if (d->address && d->address == base)
            return d->base + ip;
    }
    return UINT32_MAX;
}
