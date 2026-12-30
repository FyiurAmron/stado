/* Included only by the dispatcher of a single-window Microsoft LINK image.
   The generated table contains pre-relocated bytes and compiler block bases. */
#include <string.h>

/* Each nested call consumes a four-byte far return on the 16-bit stack. */
static struct {
    uint16_t cs, ip;
    uint8_t caller;
} link_returns[65536 / 4];
static unsigned link_depth;
static uint8_t link_active, link_loaded;

static void link_select(uint8_t number)
{
    link_active = number;
    /* A return to resident code leaves the most recent module cached. */
    if (number && number != link_loaded) {
        memcpy(mem + link_cs * 16u, link_modules[number].bytes, link_modules[number].size);
        link_loaded = number;
    }
}

void tpc_link_call(uint8_t number, uint16_t offset)
{
    if (link_depth == sizeof link_returns / sizeof link_returns[0])
        tpc_trap("LINK overlay stack overflow", number);
    link_returns[link_depth].cs = sregs[CS];
    link_returns[link_depth].ip = ip;
    link_returns[link_depth++].caller = link_active;
    link_select(number);
    /* LINK passes a far return stub, not the interrupted caller's address.
       Reserve a synthetic CS:IP outside the program for this stub. RETF n
       still removes the correct number of guest argument bytes. */
    PushWord(0xffff);
    PushWord(0xffff);
    sregs[CS] = link_cs;
    ip = offset;
}

static unsigned link_destination(void)
{
    if (sregs[CS] == 0xffff && ip == 0xffff && link_depth) {
        --link_depth;
        link_select(link_returns[link_depth].caller);
        sregs[CS] = link_returns[link_depth].cs;
        ip = link_returns[link_depth].ip;
    }
    unsigned at = (sregs[CS] - TPC_LOAD) * 16u + ip;
    unsigned offset = at - (link_cs - TPC_LOAD) * 16u;
    if (offset < link_window) {
        if (sregs[CS] != link_cs || !link_active || offset >= link_modules[link_active].size)
            tpc_trap("inactive LINK overlay destination", at);
        return link_modules[link_active].base + offset;
    }
    /* Outside the window, no guest address can name a compiler-only ID. */
    if (at < link_resident)
        return at;
#ifdef DRIVER_COUNT
    return driver_destination(sregs[CS] * 16u + ip);
#else
    return UINT32_MAX;
#endif
}
