/* Included only by an RTLink image. The translated manager reopens the
   executable on D: to read overlays. Check the entire file before startup
   so that staging a different release cannot silently change the code. */
#include "environment.h"
#include "host.h"
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <sys/stat.h>
#include <unistd.h>

static void dos_executable(const char *name, size_t size, uint64_t checksum)
{
    char path[PATH_MAX];
    struct stat st;
    int fd;
    if (dos_path(path, sizeof path, name, 0) ||
        (fd = open(path, O_RDONLY | HOST_OPEN_FLAGS)) < 0 ||
        fstat(fd, &st) || !S_ISREG(st.st_mode))
        tpc_trap("overlay executable unavailable on D:", 0);

    uint64_t hash = UINT64_C(0xcbf29ce484222325);
    uint8_t bytes[8192];
    ssize_t n;
    for (;;) {
        n = read(fd, bytes, sizeof bytes);
        if (n < 0 && errno == EINTR)
            continue;
        if (n <= 0 || (size_t)n > size)
            break;
        size -= n;
        for (ssize_t i = 0; i < n; ++i)
            hash = (hash ^ bytes[i]) * UINT64_C(0x100000001b3);
    }
    close(fd);
    if (n || size || hash != checksum)
        tpc_trap("overlay executable on D: differs from translated input", 0);
    dos_set_program_name(name);
}
