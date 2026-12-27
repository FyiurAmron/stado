#!/usr/bin/env bash
# Link fixtures in place of generated code. No DOS images required.
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"
usage() { echo "usage: $0 [linux|windows] [raw|sdl3]" >&2; exit 2; }
[[ $# -le 2 ]] || usage
target=${1:-linux}
backend=${2:-raw}
source runtime/toolchain.sh
mkdir -p build/tmp
work=$(mktemp -d "$here/build/tmp/platform.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
export TMPDIR="$work"
runtime/build.sh "$target" "$backend" "$work"
fixtures=(files)
launcher=(timeout 10)
if [[ $target == windows ]]; then
    export WINEPREFIX="$here/build/tmp/wine-platform" WINEDEBUG=-all
    launcher=(timeout 60 wine)
fi
if [[ $backend == sdl3 ]]; then
    fixtures+=(sdl3)
    export STADO_SDL_WINDOW=1 SDL_VIDEO_DRIVER=dummy SDL_AUDIO_DRIVER=dummy
    if [[ $target == windows ]]; then
        cp "$("$cc" -print-file-name=SDL3.dll)" "$work/"
    fi
fi
cd "$work"
# Both libraries implement exactly the backend.h entry points.
nm -A -g --defined-only "libstado-$backend.a" | awk '/:backend.o:/ && $2 == "T" {print $3}' | LC_ALL=C sort > exports
diff -u - exports <<'EOF'
backend_audio
backend_cell
backend_cursor
backend_frame
backend_init
backend_joystick
backend_key
backend_opl
backend_pcm
backend_pcm_control
backend_pcm_done
backend_scan
backend_tone
EOF
echo original > ORIGINAL
ln ORIGINAL LINK.BIN
mkdir lower
echo old > lower/case.txt
for fixture in "${fixtures[@]}"; do
    wrap=()
    if [[ $fixture == files && $target == windows ]]; then
        wrap=(-Wl,--wrap=__imp_GetFileAttributesA)
    elif [[ $fixture == sdl3 ]]; then
        wrap=(-Wl,--wrap=OPL3_GenerateResampled)
    fi
    "$cc" "${flags[@]}" "${backend_flags[@]}" "$here/tests/$fixture.c" \
        "${wrap[@]}" libstado-common.a "libstado-$backend.a" "${libs[@]}" -o "$runner"
    "${launcher[@]}" "./$runner"
    [[ $(<ORIGINAL) == original ]]
done

# Override only the archive members that use the experimental image registry.
"$cc" "${flags[@]}" -DSTADO_JOIN \
    "$here/tests/join.c" "$runtime/common/loader.c" "$runtime/common/paths.c" \
    libstado-common.a "libstado-$backend.a" "${libs[@]}" -o "$runner"
echo shadowed > J2.EXE
"${launcher[@]}" "./$runner"
[[ $(<J2.EXE) == shadowed ]]
