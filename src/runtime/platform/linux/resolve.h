/* Resolve one actual directory entry. */
static int lookup(int fd, char name[13], bool create, bool last)
{
    struct stat st;
    if (fstatat(fd, name, &st, AT_SYMLINK_NOFOLLOW)) {
        if (errno != ENOENT)
            return 5;
        int copy = dup(fd);
        if (copy < 0)
            return 4;
        DIR *dir = fdopendir(copy);
        if (!dir) {
            close(copy);
            return 5;
        }
        errno = 0;
        bool found = dos_entry(dir, name);
        int error = errno;
        closedir(dir);
        if (error)
            return 5;
        if (!found)
            return !last ? 3 : create ? 0 : 2;
        if (fstatat(fd, name, &st, AT_SYMLINK_NOFOLLOW))
            return 5;
    }
    if (!supported(&st))
        return 5;
    return !last && !S_ISDIR(st.st_mode) ? 3 : 0;
}

static int host_resolve(char *out, size_t cap, const char *base, const char *path, bool create)
{
    size_t used = strlen(base);
    if (used >= cap || (path[0] == 'D' && *base != '/'))
        return 3;
    strcpy(out, base);
    int flags = O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC;
    int fd = open(base, flags);
    if (fd < 0)
        return 3;
    int error = 0;
    for (const char *s = path + 3; *s;) {
        size_t len = strcspn(s, "\\");
        char name[13];
        if (used + 1 + len >= cap || len >= sizeof(name)) {
            error = 3;
            break;
        }
        memcpy(name, s, len);
        name[len] = 0;
        s += len;
        error = lookup(fd, name, create, !*s);
        if (error)
            break;
        out[used++] = '/';
        memcpy(out + used, name, len + 1);
        used += len;
        if (!*s)
            break;
        ++s;
        int next = openat(fd, name, flags);
        if (next < 0) {
            error = 3;
            break;
        }
        close(fd);
        fd = next;
    }
    close(fd);
    return error;
}

#define host_library() tpc_dir
#define host_stat lstat
#define host_child_stat(dir, parent, name, st) fstatat(dirfd(dir), name, st, AT_SYMLINK_NOFOLLOW)
#define host_mkdir(path) mkdir(path, 0777)
#define host_rename(src, dst) renameat2(AT_FDCWD, src, AT_FDCWD, dst, RENAME_NOREPLACE)
