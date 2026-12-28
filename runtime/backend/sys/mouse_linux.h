/* SGR terminal mouse reports arrive on the keyboard stream. While enabled,
   this reader replaces the per-key terminal mode switch: a report received
   in cooked mode would be echoed and held until Enter. */
#include <poll.h>
#include <signal.h>
#include <termios.h>
#include "../mouse_queue.h"

#define MOUSE_ON "\033[?1002h\033[?1003h\033[?1006h"
#define MOUSE_OFF "\033[?1006l\033[?1003l\033[?1002l"

static struct termios cooked;
static unsigned char input[1024];
static unsigned input_size;
static bool escape_key, input_closed;

/* Async-signal-safe. */
static void mouse_restore(void)
{
    ssize_t unused = write(STDOUT_FILENO, MOUSE_OFF, sizeof MOUSE_OFF - 1);
    (void)unused;
    tcsetattr(STDIN_FILENO, TCSANOW, &cooked);
}

static void mouse_exit(void)
{
    fflush(stdout);
    mouse_restore();
    tcflush(STDIN_FILENO, TCIFLUSH); /* reports still in flight */
}

static void mouse_signal(int number)
{
    mouse_restore();
    raise(number); /* SA_RESETHAND: the default action follows */
}

static void mouse_enable(void)
{
    static const int fatal[] = {SIGHUP, SIGINT, SIGQUIT, SIGILL, SIGABRT, SIGBUS,
                                SIGFPE, SIGSEGV, SIGPIPE, SIGTERM};
    if (tcgetattr(STDIN_FILENO, &cooked))
        return;
    atexit(mouse_exit);
    for (unsigned i = 0; i < sizeof fatal / sizeof *fatal; ++i) {
        struct sigaction old, action = {.sa_handler = mouse_signal, .sa_flags = SA_RESETHAND};
        if (!sigaction(fatal[i], NULL, &old) && old.sa_handler == SIG_DFL)
            sigaction(fatal[i], &action, NULL);
    }
    struct termios raw = cooked;
    raw.c_lflag &= ~(ICANON | ECHO);
    raw.c_iflag &= ~(ICRNL | IXON);
    raw.c_cc[VMIN] = 1;
    raw.c_cc[VTIME] = 0;
    raw.c_cc[VSUSP] = _POSIX_VDISABLE; /* a stopped runner cannot restore */
    tcsetattr(STDIN_FILENO, TCSANOW, &raw);
    fputs(MOUSE_ON, stdout);
    fflush(stdout);
    mouse.on = true;
}

/* ESC [ < button ; column ; row M|m. Returns the length, zero for other
   input, or -1 for a proper prefix. */
static int mouse_report(const unsigned char *s, unsigned size, unsigned field[3])
{
    static const char start[] = "\033[<";
    unsigned i = 0, n = 0, digits = 0;
    for (; i < 3; ++i) {
        if (i == size)
            return -1;
        if (s[i] != start[i])
            return 0;
    }
    field[0] = 0;
    for (; i < size; ++i) {
        if (s[i] >= '0' && s[i] <= '9' && digits < 5) {
            field[n] = field[n] * 10 + s[i] - '0';
            ++digits;
        } else if (s[i] == ';' && digits && n < 2) {
            field[++n] = 0;
            digits = 0;
        } else {
            return (s[i] == 'M' || s[i] == 'm') && digits && n == 2 ? (int)i + 1 : 0;
        }
    }
    return -1;
}

static void mouse_decode(const unsigned field[3], bool press)
{
    static const uint8_t bit[] = {1, 4, 2, 0};
    uint8_t buttons = mouse_last().buttons, changed = bit[field[0] & 3];
    if (field[0] & ~63u) /* wheel and extra buttons */
        return;
    if (field[0] & 32)
        buttons = changed ? buttons : 0; /* a release may have been lost */
    else
        buttons = press ? buttons | changed : buttons & ~changed;
    int column = field[1] - 1, row = field[2] - 1;
    mouse_move((2 * column + 1) * 32768 / COLS, (2 * row + 1) * 32768 / ROWS, buttons);
}

/* Wait up to timeout ms, read, then remove every complete report. Keys
   stay in order. Returns whether any byte arrived. */
static bool mouse_pump(int timeout)
{
    struct pollfd fd = {.fd = STDIN_FILENO, .events = POLLIN};
    bool any = false;
    while (!input_closed && poll(&fd, 1, any ? 0 : timeout) > 0) {
        ssize_t count = read(STDIN_FILENO, input + input_size, sizeof input - input_size);
        if (count < 0 && errno == EINTR)
            continue;
        if (count <= 0) {
            input_closed = true;
            break;
        }
        any = true;
        input_size += count;
        unsigned out = 0;
        for (unsigned i = 0; i < input_size;) {
            unsigned field[3];
            int length = mouse_report(input + i, input_size - i, field);
            if (length > 0) {
                mouse_decode(field, input[i + length - 1] == 'M');
                i += length;
            } else if (length < 0) {
                while (i < input_size)
                    input[out++] = input[i++];
            } else {
                input[out++] = input[i++];
            }
        }
        /* Like the BIOS buffer, drop keys that nobody reads. */
        input_size = out < sizeof input / 2 ? out : sizeof input / 2;
    }
    return any;
}

/* As host_bios_key: a peek consumes the key too, and dos.c keeps it. */
static int mouse_key(int peek)
{
    for (;;) {
        mouse_pump(0);
        unsigned field[3];
        if (input_size && !escape_key && mouse_report(input, input_size, field) < 0) {
            if (mouse_pump(30))
                continue;
            escape_key = true; /* the Escape key itself, not a split report */
        }
        if (input_size) {
            int key = input[0];
            memmove(input, input + 1, --input_size);
            escape_key = false;
            return key;
        }
        if (peek || input_closed)
            return EOF;
        mouse_pump(-1);
    }
}

int backend_mouse(struct backend_mouse *state)
{
    static int available = -1;
    if (available < 0) {
        const char *term = getenv("TERM"); /* the Linux console has no reports */
        available = isatty(STDIN_FILENO) && isatty(STDOUT_FILENO) && term && *term &&
                    strcmp(term, "dumb") && strcmp(term, "linux");
    }
    if (!available || !state)
        return available;
    if (!mouse.on)
        mouse_enable();
    if (!mouse.on)
        return available = 0;
    mouse_pump(0);
    mouse_next(state);
    return 1;
}
