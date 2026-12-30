#ifndef STADO_ENVIRONMENT_H
#define STADO_ENVIRONMENT_H

#include "cpu.h"
#include <string.h>

/* The loader initializes this block before any translated image runs.
   Both joined programs and single-file overlay managers need their DOS name. */
enum { ENV_SEG = TPC_PSP - 6 };
#define ENV_PREFIX "PATH=C:\\\0\0\1\0"

static inline void dos_set_program_name(const char *name)
{
    _Static_assert(sizeof ENV_PREFIX + 15 <= (TPC_PSP - 1 - ENV_SEG) * 16, "DOS image path");
    if (strlen(name) > 15)
        tpc_trap("invalid DOS image path", 0);
    strcpy((char *)mem + ENV_SEG * 16 + sizeof ENV_PREFIX - 1, name);
}

#endif
