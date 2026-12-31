#!/usr/bin/env bash
# Linux x86-64. Set SANITIZE=1 for AddressSanitizer and UBSan.
set -euo pipefail
cd "$(dirname "$0")/../.."
mkdir -p build/tmp
tmp=$(mktemp -d build/tmp/static-runtime.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
export TMPDIR="$PWD/$tmp"
flags=(-std=gnu11 -O2 -Wall -Wextra -Werror -mno-red-zone)
if [[ ${SANITIZE:-0} == 1 ]]; then
    flags+=(-g -fsanitize=address,undefined -fno-sanitize-recover=all -fno-omit-frame-pointer)
fi
"${CC:-cc}" "${flags[@]}" -iquote src/runtime -iquote src/runtime/platform/linux tests/runtime/runtime.c \
    src/runtime/platform/linux/keyboard.c src/runtime/backend/console/linux.c \
    src/runtime/common/{system,dos,scancodes,interrupts,video,vga,vesa,font,devices,uart,mouse,ems,speaker,voice}.c -Wl,--wrap=clock_gettime,--wrap=port_in,--wrap=backend_speaker -lm -o "$tmp/test"
TZ=UTC0 "$tmp/test"
"${CC:-cc}" "${flags[@]}" -iquote src/runtime tests/runtime/fpu.c src/runtime/common/fpu.c -lm -o "$tmp/fpu"
"$tmp/fpu"
"${CC:-cc}" "${flags[@]}" -DSTADO_RASTER_CLOCK -iquote src/runtime -iquote src/runtime/platform/linux tests/runtime/vga.c \
    src/runtime/platform/linux/keyboard.c src/runtime/backend/console/linux.c \
    src/runtime/common/*.c -Wl,--wrap=backend_frame,--wrap=backend_mouse -o "$tmp/vga"
(cd "$tmp" && ./vga)
