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

int host_bios_key(int peek)
{
    struct termios saved;
    int tty = tcgetattr(STDIN_FILENO, &saved) == 0;
    if (tty) {
        struct termios mode = saved;
        mode.c_lflag &= ~(ICANON | ECHO | ISIG);
        mode.c_iflag &= ~(ICRNL | IXON);
        mode.c_cc[VMIN] = 1;
        mode.c_cc[VTIME] = 0;
        if (tcsetattr(STDIN_FILENO, TCSANOW, &mode))
            return EOF;
    }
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
