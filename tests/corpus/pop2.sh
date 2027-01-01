#!/usr/bin/env bash
# Link a fresh verified translation in the probe's temporary directory.
set -euo pipefail
here=$(cd "$(dirname "$0")/../.." && pwd)
target=linux
backend=sdl3
STADO_OPT=${STADO_OPT:--O0}
source "$here/tools/toolchain.sh"
work=$PWD
setup_compiler
if [[ -f gen/raster_clock.h ]]; then flags+=(-DSTADO_RASTER_CLOCK); fi
if [[ -f gen/mouse_handlers.h ]]; then flags+=(-DSTADO_MOUSE_CALLBACKS); fi
if [[ -f gen/flat_drivers.h ]]; then flags+=(-DSTADO_DRIVERS -DSTADO_FLAT_DRIVERS); fi
build_runtime
jobs=${STADO_JOBS:-4}
compile_sources gen/*.c
"$cc" "${flags[@]}" "${backend_flags[@]}" -DSLOT_SIZE="$1" -DTRACE_CAPACITY="$2" \
    "$here/tests/corpus/pop2.c" blocks*.o image.o -o probe \
    -Wl,--wrap=backend_scan,--wrap=backend_frame,--wrap=dos_interrupt,--wrap=port_out \
    -Wl,--wrap=backend_pcm,--wrap=backend_opl \
    -Wl,--wrap=backend_midi_open,--wrap=backend_midi_send,--wrap=backend_midi_sysex,--wrap=backend_tone \
    -Wl,--whole-archive libstado-common.a libstado-sdl3.a -Wl,--no-whole-archive "${libs[@]}"
