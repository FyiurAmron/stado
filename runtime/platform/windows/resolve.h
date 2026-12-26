#include <dirent.h>
#include <stdbool.h>
#include <sys/stat.h>

bool dos_entry(DIR *dir, char name[13]); /* paths.c */
int host_resolve(char *out, size_t cap, const char *base, const char *path, bool create);
int host_stat(const char *path, struct stat *st);
int host_child_stat(DIR *dir, const char *parent, const char *name, struct stat *st);
int host_mkdir(const char *path);
int host_rename(const char *src, const char *dst);
const char *host_library(void);
