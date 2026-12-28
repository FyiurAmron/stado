/* LIM 3.2 expanded memory. The page frame is ordinary guest memory, so that
   mapped pages need no check on access. Mapping copies pages instead. */
#include "cpu.h"
#include "devices.h"
#include <string.h>

/* The most that LIM 3.2 allows: 8 MiB and 255 handles. */
enum { FRAME = 0xe0000, PAGE_SIZE = 16384, WINDOWS = 4, PAGES = 512, HANDLES = 255 };

static uint8_t memory[PAGES][PAGE_SIZE];
static uint8_t owner[PAGES]; /* handle + 1, or zero if free */
static struct {
    uint16_t count;
    uint8_t used, saved;
    int16_t map[WINDOWS];
} handles[HANDLES];
static int16_t map[WINDOWS] = {-1, -1, -1, -1};

static uint8_t *window(unsigned n) { return mem + FRAME + n * PAGE_SIZE; }

/* A page can be visible in two windows. The one that changed is current. */
static void flush(void)
{
    for (unsigned i = 0; i < WINDOWS; ++i) {
        if (map[i] < 0 || !memcmp(memory[map[i]], window(i), PAGE_SIZE))
            continue;
        memcpy(memory[map[i]], window(i), PAGE_SIZE);
        for (unsigned j = 0; j < WINDOWS; ++j)
            if (j != i && map[j] == map[i])
                memcpy(window(j), memory[map[i]], PAGE_SIZE);
    }
}

static void remap(const int16_t next[WINDOWS])
{
    flush();
    for (unsigned i = 0; i < WINDOWS; ++i) {
        if (next[i] == map[i])
            continue;
        map[i] = next[i];
        if (map[i] < 0)
            memset(window(i), 0xff, PAGE_SIZE);
        else
            memcpy(window(i), memory[map[i]], PAGE_SIZE);
    }
}

/* Pages keep their order: the logical number counts the handle's pages. */
static int find(unsigned handle, unsigned logical)
{
    for (int i = 0; i < PAGES; ++i)
        if (owner[i] == handle + 1 && !logical--)
            return i;
    return -1;
}

static unsigned available(void)
{
    unsigned count = 0;
    for (unsigned i = 0; i < PAGES; ++i)
        count += !owner[i];
    return count;
}

static uint8_t allocate(void)
{
    /* Handle 0 belongs to the system. Programs take it for a failure. */
    unsigned count = wregs[BX], handle = 1;
    if (!count)
        return 0x89;
    if (count > PAGES)
        return 0x87;
    if (count > available())
        return 0x88;
    while (handle < HANDLES && handles[handle].used)
        ++handle;
    if (handle == HANDLES)
        return 0x85;
    handles[handle].used = 1;
    handles[handle].count = count;
    for (unsigned i = 0; count; ++i)
        if (!owner[i]) {
            owner[i] = handle + 1;
            --count;
        }
    wregs[DX] = handle;
    return 0;
}

static uint8_t release(unsigned handle)
{
    if (handles[handle].saved)
        return 0x86;
    int16_t next[WINDOWS];
    for (unsigned i = 0; i < WINDOWS; ++i)
        next[i] = map[i] >= 0 && owner[map[i]] == handle + 1 ? -1 : map[i];
    remap(next);
    for (unsigned i = 0; i < PAGES; ++i)
        if (owner[i] == handle + 1)
            owner[i] = 0;
    handles[handle].used = 0;
    return 0;
}

static uint8_t map_page(unsigned handle)
{
    unsigned to = (uint8_t)wregs[AX], logical = wregs[BX];
    if (to >= WINDOWS)
        return 0x8b;
    int page = logical == 0xffff ? -1 : find(handle, logical);
    if (page < 0 && logical != 0xffff)
        return 0x8a;
    int16_t next[WINDOWS];
    memcpy(next, map, sizeof next);
    next[to] = page;
    remap(next);
    return 0;
}

static uint8_t page_map(uint8_t al)
{
    if (al == 3) {
        SetModRMRegB(0, sizeof map);
        return 0;
    }
    if (al > 3)
        return 0x8f;
    int16_t next[WINDOWS];
    for (unsigned i = 0; al && i < WINDOWS; ++i) {
        next[i] = GetMemW(DS, wregs[SI] + 2 * i);
        if (next[i] < -1 || next[i] >= PAGES)
            return 0xa3;
    }
    for (unsigned i = 0; al != 1 && i < WINDOWS; ++i)
        SetMemW(ES, wregs[DI] + 2 * i, map[i]);
    if (al)
        remap(next);
    return 0;
}

static uint8_t service(uint8_t ah)
{
    unsigned handle = wregs[DX], count = 0;
    switch (ah) {
    case 0x40: return 0;
    case 0x41: wregs[BX] = FRAME >> 4; return 0;
    case 0x42:
        wregs[BX] = available();
        wregs[DX] = PAGES;
        return 0;
    case 0x43: return allocate();
    case 0x46: SetModRMRegB(0, 0x32); return 0;
    case 0x4b:
        for (unsigned i = 0; i < HANDLES; ++i)
            count += handles[i].used;
        wregs[BX] = count;
        return 0;
    case 0x4d:
        for (unsigned i = 0; i < HANDLES; ++i) {
            if (!handles[i].used)
                continue;
            SetMemW(ES, wregs[DI] + 4 * count, i);
            SetMemW(ES, wregs[DI] + 4 * count + 2, handles[i].count);
            ++count;
        }
        wregs[BX] = count;
        return 0;
    case 0x4e: return page_map(wregs[AX]);
    case 0x44: case 0x45: case 0x47: case 0x48: case 0x4c: break;
    default: return 0x84;
    }
    if (handle >= HANDLES || !handles[handle].used)
        return 0x83;
    switch (ah) {
    case 0x44: return map_page(handle);
    case 0x45: return release(handle);
    case 0x47:
        if (handles[handle].saved)
            return 0x8d;
        memcpy(handles[handle].map, map, sizeof map);
        handles[handle].saved = 1;
        return 0;
    case 0x48:
        if (!handles[handle].saved)
            return 0x8e;
        remap(handles[handle].map);
        handles[handle].saved = 0;
        return 0;
    default: wregs[BX] = handles[handle].count; return 0;
    }
}

void ems_service(void)
{
    SetModRMRegB(32, service(wregs[AX] >> 8));
}

/* Programs find the device name in the segment of the vector, or open it. */
void ems_init(void)
{
    memcpy(mem + EMS_SEG * 16 + 10, EMS_DEVICE, 8);
    SetMemAbsW(4 * 0x67, EMS_OFF);
    SetMemAbsW(4 * 0x67 + 2, EMS_SEG);
}
