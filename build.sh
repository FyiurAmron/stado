#!/usr/bin/env bash
# Translate a DOS image on Linux and build an x86-64 runner.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

target=linux
if [[ ${1:-} == --target && $# -ge 2 ]]; then
    target=$2
    shift 2
fi
if [[ $# != 2 || -z $2 || ! $target =~ ^(linux|windows)$ ]]; then
    echo "usage: $0 [--target linux|windows] PROGRAM.EXE OUTPUT" >&2
    exit 2
fi
if [[ ! -f $1 || ! -r $1 ]]; then
    echo "Missing DOS executable: $1" >&2
    exit 1
fi
opt="${STADO_OPT--O3}"
case "$opt" in
    -O[0123gsz]) ;;
    *) echo "STADO_OPT must be -O0, -O1, -O2, -O3, -Og, -Os or -Oz" >&2; exit 2 ;;
esac

exe="$(realpath -- "$1")"
out="$(realpath -m -- "$2")"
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
runner=runner
if [[ $target == windows ]]; then
    cc=${WINCC:-x86_64-w64-mingw32-gcc}
    runner=runner.exe
else
    cc="${CC:-clang}"
    if [[ -z ${CC:-} ]] && ! command -v clang >/dev/null; then
        cc=gcc
    fi
fi
flags=(-std=gnu11 -Werror=attributes "$opt" -iquote "$here/runtime"
       -iquote "$here/runtime/platform/$target" "-DSTADO_${target^^}")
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

# Each generated chunk gets its own compiler process. Keep only one active
# and avoid whole-program optimization across thousands of block functions.
(
    cd "$work"
    limit="$(ulimit -Sv)"
    if [[ $limit == unlimited || $limit -gt 1048576 ]]; then
        ulimit -Sv 1048576
    fi
    "$cc" "${flags[@]}" -c "$here"/runtime/*.c "$here/runtime/platform/$target/"*.c \
        "$here/runtime/backend/raw/$target.c" gen/*.c
    "$cc" -o "$runner" ./*.o
)
if [[ -e $out.gen ]]; then
    mv -T "$out.gen" "$work/previous"
fi
mv -T "$work/gen" "$out.gen"
mv -T "$work/$runner" "$out"
echo "$out"
