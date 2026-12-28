#ifndef STADO_LINUX_HOST_H
#define STADO_LINUX_HOST_H

#include <stdbool.h>
#include <errno.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>

#define HOST_NULL_DEVICE "/dev/null"
#define HOST_OPEN_FLAGS (O_NOFOLLOW | O_NONBLOCK)
static inline void host_init(void) {}
static inline int host_clock(struct timespec *now)
{
    return clock_gettime(CLOCK_REALTIME, now);
}
static inline bool host_local(time_t stamp, struct tm *tm)
{
    return localtime_r(&stamp, tm) != NULL;
}
static inline int host_transfer(int fd, bool writing, void *p, size_t size,
                                void *wrap, size_t rest)
{
    struct iovec vec[] = {{p, size}, {wrap, rest}};
    return writing ? writev(fd, vec, 2) : readv(fd, vec, 2);
}
static inline int host_sync(int fd) { return fsync(fd); }
static inline int host_set_time(int fd, time_t value)
{
    int flags = fcntl(fd, F_GETFL);
    if (flags < 0 || (flags & O_ACCMODE) == O_RDONLY) {
        errno = EACCES;
        return -1;
    }
    struct timespec times[] = {{0, UTIME_OMIT}, {value, 0}};
    return futimens(fd, times);
}
int host_input_ready(void);
int host_wait(void); /* see backend_wait */
int host_bios_key(int peek);
#endif
