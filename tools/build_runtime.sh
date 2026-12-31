#!/usr/bin/env bash
# Build the reusable static libraries separately from any DOS image.
set -euo pipefail
usage() {
    echo "usage: $0 linux|windows mini|sys|sdl3 OUTPUT_DIR" >&2
    exit 2
}
[[ $# == 3 && -n $3 ]] || usage
here=$(cd "$(dirname "$0")/.." && pwd)
target=$1
backend=$2
source "$here/tools/toolchain.sh"
mkdir -p "$here/build/tmp" "$3"
work=$(mktemp -d "$here/build/tmp/runtime.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
export TMPDIR="$work"
(
    cd "$work"
    setup_compiler
    # A reusable library can be linked with images that install mouse handlers.
    flags+=(-DSTADO_MOUSE_CALLBACKS -DSTADO_RASTER_CLOCK)
    build_runtime
)
mv "$work"/libstado-*.a "$3/"
