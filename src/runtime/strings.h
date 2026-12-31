#ifndef STADO_STRINGS_H
#define STADO_STRINGS_H

#include <stdint.h>
#include <string.h>

static inline void i_xlat(void)
{
    uint16_t offset = (uint16_t)(wregs[BX] + (uint8_t)wregs[AX]);
    SetModRMRegB(0, GetMemB(DS, offset));
}

/* Width and prefix are constants at each translated call site. SI and DI
   wrap independently of the physical address of each element. */
static inline uint16_t string_read(int seg, uint16_t off, unsigned width)
{
    return width == 1 ? GetMemB(seg, off) : GetMemW(seg, off);
}

/* Return the low end of a contiguous range in conventional RAM. Reject
   offset wrap, bus wrap and device memory, even for the last word. */
static inline uint8_t *string_span(int seg, unsigned offset, unsigned size, unsigned width)
{
    unsigned low = DF ? offset - (size - width) : offset;
    if (low >= 65536 || low + size > 65536)
        return NULL;
    unsigned addr = cpu_address(sregs[seg], low);
    return addr + size <= 0xa0000 ? mem + addr : NULL;
}

/* Complete each read before writing the element. Aliased segments can
   propagate data through subsequent iterations, even at odd word offsets. */
static inline void string_movs(int seg, int rep, unsigned width)
{
    uint16_t si = wregs[SI], di = wregs[DI];
    unsigned step = DF ? -width : width;
    unsigned count = rep ? wregs[CX] : 1;
    unsigned size = count * width;
    if (size >= 16) {
        uint8_t *dst = string_span(ES, di, size, width);
        uint8_t *src = string_span(seg, si, size, width);
        /* memmove is correct only when no write feeds a later read. */
        if (src && dst && (DF ? dst >= src || dst + size <= src
                              : src >= dst || src + size <= dst)) {
            memmove(dst, src, size);
            wregs[SI] += step * count;
            wregs[DI] += step * count;
            wregs[CX] = 0;
            return;
        }
    }
    for (; count; --count) {
        uint16_t value = string_read(seg, si, width);
        if (width == 1)
            SetMemB(ES, di, (uint8_t)value);
        else
            SetMemW(ES, di, value);
        si += step;
        di += step;
    }
    wregs[SI] = si;
    wregs[DI] = di;
    if (rep)
        wregs[CX] = 0;
}

static inline void string_stos(int seg, int rep, unsigned width)
{
    (void)seg;
    uint16_t di = wregs[DI];
    unsigned step = DF ? -width : width;
    unsigned count = rep ? wregs[CX] : 1;
    unsigned size = count * width;
    uint8_t *dst = size >= 16 ? string_span(ES, di, size, width) : NULL;
    if (dst) {
        uint16_t ax = wregs[AX];
        if (width == 1)
            memset(dst, (uint8_t)ax, size);
        else
            for (unsigned i = 0; i < size; i += 2) {
                dst[i] = ax;
                dst[i + 1] = ax >> 8;
            }
        wregs[DI] += step * count;
        wregs[CX] = 0;
        return;
    }
    for (; count; --count) {
        if (width == 1)
            SetMemB(ES, di, (uint8_t)wregs[AX]);
        else
            SetMemW(ES, di, wregs[AX]);
        di += step;
    }
    wregs[DI] = di;
    if (rep)
        wregs[CX] = 0;
}

static inline void string_lods(int seg, int rep, unsigned width)
{
    unsigned count = rep ? wregs[CX] : 1;
    if (!count)
        return;
    /* Memory is plain RAM. Only the last load survives a repeat. */
    unsigned step = DF ? -width : width;
    uint16_t last = (uint16_t)(wregs[SI] + (count - 1) * step);
    if (width == 1)
        SetModRMRegB(0, GetMemB(seg, last));
    else
        wregs[AX] = GetMemW(seg, last);
    wregs[SI] = (uint16_t)(last + step);
    if (rep)
        wregs[CX] = 0;
}

static inline void string_compare(int seg, int rep, unsigned width, int scan)
{
    unsigned count = rep ? wregs[CX] : 1;
    if (!count)
        return;
    uint16_t si = wregs[SI], di = wregs[DI];
    unsigned step = DF ? -width : width;
    uint16_t left = width == 1 ? (uint8_t)wregs[AX] : wregs[AX];
    uint16_t right;
    /* Leave the last comparison to the normal loop for FLAGS and CX. */
    if (!DF && width == 1 && count >= 16) {
        const uint8_t *dst = string_span(ES, di, count, 1);
        unsigned skip = 0;
        if (dst && scan && rep == 2) {
            const uint8_t *hit = memchr(dst, left, count);
            skip = hit ? (unsigned)(hit - dst) : count - 1;
        } else if (dst && !scan && rep == 1) {
            const uint8_t *src = string_span(seg, si, count, 1);
            if (src && !memcmp(src, dst, count))
                skip = count - 1;
            si += skip;
        }
        di += skip;
        count -= skip;
    }
    do {
        if (!scan) {
            left = string_read(seg, si, width);
            si += step;
        }
        right = string_read(ES, di, width);
        di += step;
        --count;
    } while (count && ((left == right) == (rep == 1)));

    /* The prefix tests equality after each comparison. Only the last
       subtraction needs to produce the full set of arithmetic flags. */
    arith_sub(left, right, 0, width == 1 ? 0x80 : 0x8000);
    if (!scan)
        wregs[SI] = si;
    wregs[DI] = di;
    if (rep)
        wregs[CX] = (uint16_t)count;
}

static inline void string_cmps(int seg, int rep, unsigned width)
{
    string_compare(seg, rep, width, 0);
}

static inline void str_outsb(int seg, int rep)
{
    if (rep && !wregs[CX])
        return;
    do {
        port_out(wregs[DX], GetMemB(seg, wregs[SI]));
        wregs[SI] += DF ? -1 : 1;
    } while (rep && --wregs[CX]);
}

static inline void string_scas(int seg, int rep, unsigned width)
{
    string_compare(seg, rep, width, 1);
}

#define TPC_STRING(name, suffix, width)                                     \
    static inline void str_##name##suffix(int seg, int rep)                 \
    { string_##name(seg, rep, width); }                                     \
    static inline void i_##name##suffix(void)                               \
    { str_##name##suffix(DS, 0); }

TPC_STRING(movs, b, 1)
TPC_STRING(movs, w, 2)
TPC_STRING(stos, b, 1)
TPC_STRING(stos, w, 2)
TPC_STRING(lods, b, 1)
TPC_STRING(lods, w, 2)
TPC_STRING(cmps, b, 1)
TPC_STRING(cmps, w, 2)
TPC_STRING(scas, b, 1)
TPC_STRING(scas, w, 2)

#undef TPC_STRING
#endif
