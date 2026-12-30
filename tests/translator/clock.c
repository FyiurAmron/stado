/* Deterministic host clock for the DOS driver timing probe in overlays.py. */
#include <stdlib.h>
#include <time.h>

int clock_gettime(clockid_t id, struct timespec *now)
{
    (void)id;
    static long ns, step;
    if (!step)
        step = getenv("COARSE_CLOCK") ? 1000000 : 1000;
    ns += step;
    now->tv_sec = 1700000000 + ns / 1000000000;
    now->tv_nsec = ns % 1000000000;
    return 0;
}
