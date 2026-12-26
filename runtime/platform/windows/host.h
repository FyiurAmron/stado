#ifndef STADO_WINDOWS_HOST_H
#define STADO_WINDOWS_HOST_H

#include <dirent.h>
#include <fcntl.h>
#include <stdbool.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define HOST_OPEN_FLAGS O_BINARY

void host_init(void);
int host_clock(struct timespec *now);
int host_set_time(int fd, time_t value);
bool dos_entry(DIR *dir, char name[13]); /* paths.c */
int host_resolve(char *out, size_t cap, const char *base, const char *path, bool create);
int host_stat(const char *path, struct stat *st);
int host_child_stat(DIR *dir, const char *parent, const char *name, struct stat *st);
int host_mkdir(const char *path);
int host_rename(const char *src, const char *dst);
const char *host_library(void);
int host_input_ready(void);
int host_bios_key(int peek);
static inline bool host_local(time_t stamp, struct tm *tm)
{
    return localtime_s(tm, &stamp) == 0;
}
static inline int host_sync(int fd) { return _commit(fd); }
static inline int host_transfer(int fd, bool writing, void *p, size_t size,
                                void *wrap, size_t rest)
{
    int n = writing ? write(fd, p, size) : read(fd, p, size);
    if (!rest || n != (int)size)
        return n;
    int tail = writing ? write(fd, wrap, rest) : read(fd, wrap, rest);
    return tail < 0 ? n : n + tail;
}
#endif
