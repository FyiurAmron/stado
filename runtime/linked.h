#ifndef STADO_LINKED_H
#define STADO_LINKED_H

#include <stddef.h>
#include <stdint.h>

/* Experimental --join registry. File length is the DOS directory size;
   load size excludes the MZ header and any trailing data. */
struct dos_image {
    const char *path;
    size_t file_size;
    const uint8_t *bytes;
    size_t size;
    uint16_t cs, ip, ss, sp;
    void (*run)(void);
};

extern const struct dos_image dos_images[];
extern const size_t dos_image_count;
const struct dos_image *dos_find_image(const char *guest);

#endif
