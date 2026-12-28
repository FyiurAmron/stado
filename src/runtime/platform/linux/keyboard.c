#include "host.h"
#include <errno.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <termios.h>

int host_input_ready(void)
{
    struct pollfd input = { .fd = STDIN_FILENO, .events = POLLIN };
    return isatty(input.fd) && poll(&input, 1, 0) > 0 && (input.revents & POLLIN);
}

/* Have a terminal pass on each key at once and without echo. Return zero if
   there is none, or -1 on failure. */
static int raw_mode(struct termios *saved)
{
    if (tcgetattr(STDIN_FILENO, saved))
        return 0;
    struct termios mode = *saved;
    mode.c_lflag &= ~(ICANON | ECHO | ISIG);
    mode.c_iflag &= ~(ICRNL | IXON);
    mode.c_cc[VMIN] = 1;
    mode.c_cc[VTIME] = 0;
    return tcsetattr(STDIN_FILENO, TCSANOW, &mode) ? -1 : 1;
}

int host_wait(void)
{
    struct termios saved;
    int tty = raw_mode(&saved);
    struct pollfd input = { .fd = STDIN_FILENO, .events = POLLIN };
    poll(&input, 1, 1);
    if (tty > 0)
        tcsetattr(STDIN_FILENO, TCSANOW, &saved);
    return !(input.revents & (POLLHUP | POLLERR | POLLNVAL));
}

int host_bios_key(int peek)
{
    struct termios saved;
    int tty = raw_mode(&saved);
    if (tty < 0)
        return EOF;
    struct pollfd input = { .fd = STDIN_FILENO, .events = POLLIN };
    int key = EOF;
    if (!peek || (poll(&input, 1, 0) > 0 && (input.revents & (POLLIN | POLLHUP)))) {
        unsigned char c;
        ssize_t count;
        do {
            count = read(input.fd, &c, 1);
        } while (count < 0 && errno == EINTR);
        if (!tty && !count)
            exit(0);
        if (count == 1)
            key = c;
    }
    if (tty)
        tcsetattr(STDIN_FILENO, TCSANOW, &saved);
    if (tty && key == 3)
        exit(130);
    return key;
}
