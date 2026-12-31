#!/usr/bin/env bash
# Translate a DOS image on Linux and build an x86-64 runner.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"

target=linux
backend=mini
joined=()
drivers=()
usage() {
    echo "usage: $0 [--target linux|windows] [--backend mini|sys|sdl3] [--join OTHER.EXE | --driver FILE]... {PROGRAM.EXE OUTPUT | --capabilities}" >&2
    echo "  --join is experimental. Repeat to link multiple DOS images. See docs/join.md." >&2
    echo "  --driver supplies a MicroProse EXEC 4B03h module for a LINK overlay program. Repeat for each module." >&2
    echo "  STADO_JOBS sets the number of parallel C compilations (default: available CPUs, up to 8)." >&2
    echo "  STADO_PROFILE selects the translator's Cargo profile (default: release; use dev for debugging)." >&2
    echo "  Generated C uses local ccache when installed. Set CCACHE_DISABLE=1 to bypass it." >&2
    echo "  mini (default): text and file I/O; sys: console with speaker, PCM and MIDI. See docs/audio.md." >&2
    exit 2
}
while [[ ${1:-} == --* ]]; do
    if [[ $1 == --capabilities && $# == 1 && ${#joined[@]} == 0 && ${#drivers[@]} == 0 ]]; then
        # Report compiled features; device availability is host-dependent.
        case "$target:$backend" in
            linux:mini) video=ansi; sound=none ;;
            windows:mini) video=win32-console; sound=none ;;
            linux:sys) video=ansi; sound=console-or-bell ;;
            windows:sys) video=win32-console; sound=bell ;;
            linux:sdl3|windows:sdl3) video=window; sound=square-wave ;;
            *) usage ;;
        esac
        devices=false
        if [[ $backend == sdl3 ]]; then devices=true; fi
        audio=false
        if [[ $backend != mini ]]; then audio=true; fi
        printf '{"target":"%s","backend":"%s","text":"80x25","video":"%s","speaker":"%s","graphics":%s,"sound_blaster":%s,"adlib":%s,"joystick":%s,"midi":%s,"mouse":%s}\n' \
            "$target" "$backend" "$video" "$sound" "$devices" "$audio" "$devices" "$devices" "$audio" "$audio"
        exit 0
    fi
    [[ $# -ge 2 ]] || usage
    case $1 in
        --target) target=$2 ;;
        --backend) backend=$2 ;;
        --join)
            path=$(realpath -- "$2")
            joined+=("$path") ;;
        --driver)
            path=$(realpath -- "$2")
            drivers+=("$path") ;;
        *) usage ;;
    esac
    shift 2
done
[[ $# == 2 && -n $2 ]] || usage
source "$here/tools/toolchain.sh"
jobs=${STADO_JOBS-}
if [[ ! -v STADO_JOBS ]]; then
    jobs=$(nproc)
    if ((jobs > 8)); then jobs=8; fi
elif [[ ! $jobs =~ ^[1-9][0-9]*$ ]]; then
    echo "STADO_JOBS must be a positive integer" >&2
    exit 2
fi
if [[ ! -f $1 || ! -r $1 ]]; then
    echo "Missing DOS executable: $1" >&2
    exit 1
fi

exe="$(realpath -- "$1")"
out="$(realpath -m -- "$2")"
options=()
for path in "${joined[@]}"; do
    if [[ ! -f $path || ! -r $path ]]; then
        echo "Missing joined executable: $path" >&2
        exit 1
    fi
    options+=(--join "$path")
done
for path in "${drivers[@]}"; do
    [[ -f $path && -r $path ]] || { echo "Missing driver: $path" >&2; exit 1; }
    options+=(--driver "$path")
done
for path in "$exe" "${joined[@]}" "${drivers[@]}"; do
    if [[ $out -ef $path || $path == "$out.gen/"* ]]; then
        echo "Output would replace an input: $path" >&2
        exit 2
    fi
done
if [[ -d $out || -L $2 || -L $out.gen ]]; then
    echo "Choose a separate output file" >&2
    exit 2
fi
if [[ ( -e $out || -e $out.gen ) && ! -f $out.gen/manifest.tsv ]]; then
    echo "Refusing to replace unrelated output: $out" >&2
    exit 2
fi
mkdir -p "$(dirname "$out")" "$here/build/tmp"
work="$(mktemp -d "$here/build/tmp/.stado.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
export TMPDIR="$work"
cd "$here"

# A silently ignored musttail would leak host stack frames on guest loops.
"$cc" "${flags[@]}" -x c -c -o /dev/null - <<'C'
#if !defined(__x86_64__) || !__has_attribute(musttail) || \
    (defined(STADO_WINDOWS) && !defined(_WIN64)) || (defined(STADO_LINUX) && !defined(__linux__))
#error "Requires an x86-64 compiler for the selected target with musttail"
#endif
void next(void);
void block(void) { __attribute__((musttail)) return next(); }
C

cargo run --offline --locked --profile "${STADO_PROFILE:-release}" --manifest-path "$here/Cargo.toml" \
    --bin stado -- "${options[@]}" "$exe" "$work/gen"

# Each image has its own object directory. Wait for all chunks before
# expanding the object globs so link order is independent of completion order.
compile_image() {
    local dir=$1
    shift
    local compiler=("$cc")
    if [[ ${CCACHE_DISABLE:-0} != 1 ]] && command -v ccache >/dev/null; then
        # Objects contain guest bytes. Keep them local, and give ccache one
        # translation unit per invocation even for serial builds.
        local -x CCACHE_DIR="$here/build/ccache" CCACHE_TEMPDIR="$work"
        local -x CCACHE_REMOTE_STORAGE="" CCACHE_COMPILERCHECK=content
        compiler=(ccache "$cc")
    elif [[ $jobs == 1 ]]; then
        "$cc" "${flags[@]}" "$@" -c "$dir"/*.c
        return
    fi
    printf '%s\0' "$dir"/*.c | xargs -0 -n 1 -P "$jobs" -- "${compiler[@]}" "${flags[@]}" "$@" -c
}

(
    cd "$work"
    limit="$(ulimit -Sv)"
    if [[ $limit == unlimited || $limit -gt 1048576 ]]; then
        ulimit -Sv 1048576
    fi
    extra=()
    if ((${#drivers[@]})); then
        flags+=(-DSTADO_DRIVERS)
    fi
    if ((${#joined[@]})); then
        flags+=(-DSTADO_JOIN)
        extra=(registry.o)
    fi
    if [[ -f gen/blocks_le.c ]]; then
        flags+=(-DSTADO_LE)
        extra+=(le.o)
    fi
    if [[ -f gen/raster_clock.h ]] || compgen -G 'gen/joined_*/raster_clock.h' >/dev/null; then
        flags+=(-DSTADO_RASTER_CLOCK)
    fi
    # Include callback dispatch if any translated image can install a handler.
    if [[ -f gen/mouse_handlers.h ]] || compgen -G 'gen/joined_*/mouse_handlers.h' >/dev/null; then
        flags+=(-DSTADO_MOUSE_CALLBACKS)
    fi
    build_runtime
    if [[ -f gen/blocks_le.c ]]; then
        "$cc" "${flags[@]}" -c "$runtime/le.c"
    fi
    for ((i=1; i<=${#joined[@]}; ++i)); do
        mkdir "obj_$i"
        (
            cd "obj_$i"
            dir="../gen/joined_$i"
            compile_image "$dir" -include "$dir/symbols.h"
        )
        extra+=("obj_$i"/*.o)
    done
    compile_image gen
    "$cc" -o "$runner" blocks*.o image.o "${extra[@]}" -Wl,--whole-archive \
        libstado-common.a "libstado-$backend.a" -Wl,--no-whole-archive "${libs[@]}"
)
if [[ $target == windows && $backend == sdl3 ]]; then
    dll=$("$cc" -print-file-name=SDL3.dll)
    dest="$(dirname "$out")/SDL3.dll"
    if [[ ! -f $dll || $out == "$dest" || -L $dest ]]; then
        echo "Cannot deploy SDL3.dll next to $out" >&2
        exit 1
    fi
    if [[ -e $dest ]]; then
        cmp "$dll" "$dest" || { echo "Refusing to overwrite $dest" >&2; exit 1; }
    else
        cp --update=none "$dll" "$dest"
    fi
fi
if [[ -e $out.gen ]]; then
    mv -T "$out.gen" "$work/previous"
fi
mv -T "$work/gen" "$out.gen"
mv -T "$work/$runner" "$out"
echo "$out"
