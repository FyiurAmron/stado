#!/usr/bin/env bash
# Translate a DOS image on Linux and build an x86-64 runner.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

target=linux
backend=raw
companion=
usage() {
    echo "usage: $0 [--target linux|windows] [--backend raw|sdl3] [--companion OTHER.EXE] {PROGRAM.EXE OUTPUT | --capabilities}" >&2
    exit 2
}
while [[ ${1:-} == --* ]]; do
    if [[ $1 == --capabilities && $# == 1 ]]; then
        # Report compiled features; device availability is host-dependent.
        case "$target:$backend" in
            linux:raw) video=ansi; sound=console-or-bell ;;
            windows:raw) video=win32-console; sound=bell ;;
            linux:sdl3|windows:sdl3) video=window; sound=square-wave ;;
            *) usage ;;
        esac
        graphics=false
        if [[ $backend == sdl3 ]]; then graphics=true; fi
        printf '{"target":"%s","backend":"%s","text":"80x25","video":"%s","speaker":"%s","graphics":%s}\n' \
            "$target" "$backend" "$video" "$sound" "$graphics"
        exit 0
    fi
    [[ $# -ge 2 ]] || usage
    case $1 in
        --target) target=$2 ;;
        --backend) backend=$2 ;;
        --companion) companion=$(realpath -- "$2") ;;
        *) usage ;;
    esac
    shift 2
done
[[ $# == 2 && -n $2 ]] || usage
source "$here/runtime/toolchain.sh"
if [[ ! -f $1 || ! -r $1 ]]; then
    echo "Missing DOS executable: $1" >&2
    exit 1
fi

exe="$(realpath -- "$1")"
out="$(realpath -m -- "$2")"
if [[ -n $companion ]]; then
    primary=${exe##*/}
    secondary=${companion##*/}
    for name in "$primary" "$secondary"; do
        [[ ${name^^} =~ ^[A-Z0-9_]{1,8}\.EXE$ ]] || usage
    done
    [[ ${primary^^} != "${secondary^^}" && -f $companion && ! $out -ef $companion &&
       $companion != "$out.gen/"* ]] || usage
    flags+=("-DSTADO_PRIMARY=\"${primary^^}\"" "-DSTADO_COMPANION=\"${secondary^^}\"")
fi
if [[ -d $out || $out -ef $exe || -L $2 || -L $out.gen || $exe == "$out.gen/"* ]]; then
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

cargo run --offline --locked --manifest-path "$here/Cargo.toml" \
    --bin stado -- "$exe" "$work/gen"
if [[ -n $companion ]]; then
    cargo run --offline --locked --manifest-path "$here/Cargo.toml" \
        --bin stado -- "$companion" "$work/gen/companion"
fi

# Each generated chunk gets its own compiler process. Keep only one active
# and avoid whole-program optimization across thousands of block functions.
(
    cd "$work"
    limit="$(ulimit -Sv)"
    if [[ $limit == unlimited || $limit -gt 1048576 ]]; then
        ulimit -Sv 1048576
    fi
    build_runtime
    extra=()
    if [[ -n $companion ]]; then
        # Give the second image its own block symbols and dispatch table.
        mkdir secondary
        (
            cd secondary
            awk '/^extern void b_/ {sub(/\(.*/, "", $3); print "#define", $3, "other_" $3}' \
                ../gen/companion/blocks_dispatch.c > symbols.h
            for sym in run dispatch dir image image_size cs ip ss sp; do
                echo "#define tpc_$sym other_$sym" >> symbols.h
            done
            "$cc" "${flags[@]}" -include symbols.h -c ../gen/companion/*.c
        )
        extra=(secondary/*.o)
    fi
    "$cc" "${flags[@]}" -c gen/*.c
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
