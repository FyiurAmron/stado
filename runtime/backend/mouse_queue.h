/* Host events in arrival order. Motion merges into its neighbor, but every
   button change keeps its own entry and position. */
#include "backend.h"

struct mouse_entry {
    int32_t mx, my; /* unclamped motion integral */
    uint16_t x, y;
    uint8_t buttons;
};

static struct {
    struct mouse_entry queue[64], now;
    unsigned head, count;
    int32_t mx, my; /* motion already returned */
    bool on;
} mouse = {.now = {0x8000, 0x8000, 0x8000, 0x8000, 0}, .mx = 0x8000, .my = 0x8000};

static struct mouse_entry *mouse_entry(unsigned index)
{
    return &mouse.queue[(mouse.head + index) % 64];
}

static struct mouse_entry mouse_last(void)
{
    return mouse.count ? *mouse_entry(mouse.count - 1) : mouse.now;
}

static uint16_t mouse_clamp(int32_t v)
{
    return v < 0 ? 0 : v > 65535 ? 65535 : v;
}

static void mouse_push(struct mouse_entry entry)
{
    if (mouse.count) {
        uint8_t last = mouse_entry(mouse.count - 1)->buttons;
        uint8_t before = mouse.count > 1 ? mouse_entry(mouse.count - 2)->buttons
                                         : mouse.now.buttons;
        if ((last == entry.buttons && before == last) || mouse.count == 64)
            --mouse.count;
    }
    *mouse_entry(mouse.count++) = entry;
}

/* Absolute devices: motion is the difference of positions, which also
   covers the pointer leaving and entering elsewhere. */
static inline void mouse_move(int32_t x, int32_t y, uint8_t buttons)
{
    mouse_push((struct mouse_entry){x, y, mouse_clamp(x), mouse_clamp(y), buttons});
}

static void mouse_next(struct backend_mouse *state)
{
    while (mouse.count) {
        uint8_t before = mouse.now.buttons;
        mouse.now = *mouse_entry(0);
        mouse.head = (mouse.head + 1) % 64;
        --mouse.count;
        if (mouse.now.buttons != before)
            break;
    }
    state->x = mouse.now.x;
    state->y = mouse.now.y;
    state->buttons = mouse.now.buttons;
    state->dx = mouse.now.mx - mouse.mx;
    state->dy = mouse.now.my - mouse.my;
    mouse.mx = mouse.now.mx;
    mouse.my = mouse.now.my;
}
