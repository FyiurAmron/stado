#!/usr/bin/env bash
# Build corpus items by name. Called by build_linux.sh and build_windows.sh.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
target=${1:-}
if [[ ! $target =~ ^(linux|windows)$ ]]; then
    echo "Run $(dirname "$0")/build_linux.sh or $(dirname "$0")/build_windows.sh instead." >&2
    exit 2
fi
shift

usage() {
    cat >&2 <<EOF
usage: $(dirname "$0")/build_$target.sh [--backend mini|sys|sdl3] {NAME... | --all-core | --all-ext | --all}
  NAME is a directory in corpus/core or corpus/ext, e.g. tp70 or SKUNNY.
  Output goes to build/$target/NAME. Data files of ext items are copied there;
  files that already exist are kept.
  POP2_DIR overrides corpus/ext/POP2/bin. Bulk builds skip missing installations.
  The default backend is mini for core items and sdl3 for ext items.
EOF
    exit 2
}

backend=
items=()
skipped=0
POP2_DIR=${POP2_DIR:-"$here/corpus/ext/POP2/bin"}
have_pop2() {
    local file
    for file in PRINCE.EXE {PRINCE,KID,SEQUENCE,NIS,ROOFTOPS,GUARD}.DAT; do
        [[ -f $POP2_DIR/$file && -r $POP2_DIR/$file ]] || return 1
    done
}
all() {
    local dir
    for dir in "$here/corpus/$1"/*/; do
        if [[ $dir == */ext/POP2/ ]] && ! have_pop2; then
            echo "Skipping POP2: incomplete installation in $POP2_DIR" >&2
            skipped=1
            continue
        fi
        items+=("$dir")
    done
}
while (($#)); do
    case "$1" in
        --backend)
            [[ ${2:-} =~ ^(mini|sys|sdl3)$ ]] || usage
            backend=$2
            shift ;;
        --all-core) all core ;;
        --all-ext) all ext ;;
        --all) all core; all ext ;;
        -*) usage ;;
        *)
            found=
            for dir in "$here"/corpus/{core,ext}/*/; do
                name=$(basename "$dir")
                if [[ ${name,,} == "${1,,}" ]]; then found=$dir; fi
            done
            if [[ -z $found ]]; then
                echo "Unknown corpus item: $1" >&2
                exit 2
            fi
            items+=("$found") ;;
    esac
    shift
done
((${#items[@]} || skipped)) || usage

suffix=
if [[ $target == windows ]]; then suffix=.exe; fi
shopt -s nullglob nocaseglob
failed=()
for item in "${items[@]}"; do
    item=${item%/}
    name=$(basename "$item")
    kind=$(basename "$(dirname "$item")")
    dir="$item/bin"
    out="$here/build/$target/$name"
    default=mini
    if [[ $kind == ext ]]; then default=sdl3; fi
    programs=("$dir"/*.exe)
    if [[ $name == CIV ]]; then
        programs=("$dir/CIV.EXE")
        if ! python3 -B "$item/civ.py" --check-files; then
            failed+=("$name")
            continue
        fi
    elif [[ $kind/$name == ext/POP2 ]]; then
        staging=()
        drivers=()
        if [[ -d $POP2_DIR/SNDDRVRS ]]; then
            staging=(--full)
            for driver in "$POP2_DIR"/SNDDRVRS/{DSB_PRO,MSB_PRO,MMPU401}.DRV; do
                if [[ -f $driver ]]; then drivers+=("$driver"); fi
            done
        fi
        if ! python3 -B "$item/stage.py" "${staging[@]}" "$POP2_DIR" "$out"; then
            failed+=("$name")
            continue
        fi
        programs=("$out/PRINCE.EXE")
        if [[ -n ${staging[*]} && -f $out/SETUP.EXE && -f $out/SETUP.CFG ]]; then
            programs+=("$out/SETUP.EXE")
        fi
    fi
    if ((!${#programs[@]})); then
        echo "No DOS executable in $dir" >&2
        failed+=("$name")
        continue
    fi
    mkdir -p "$out"
    if [[ $name == CIV ]]; then
        drivers=("$dir"/{MISC.EXE,MGRAPHIC.EXE,NSOUND.CVL})
        for driver in "$dir"/{EGRAPHIC.EXE,ISOUND.CVL,ASOUND.CVL,RSOUND.CVL}; do
            if [[ -f $driver ]]; then drivers+=("$driver"); fi
        done
        cp --update=none -t "$out" -- "$dir"/{CIV.EXE,FONTS.CV} "${drivers[@]}" \
            "$dir"/*.{PAL,PIC,TXT}
    elif [[ $kind == ext && $name != POP2 ]]; then
        # Keep existing files: they can be saved games or settings.
        find "$dir" -mindepth 1 -maxdepth 1 ! -iname '*.exe' \
            -exec cp -r --update=none -t "$out" {} +
    fi
    if [[ ${backend:-$default} == sdl3 ]]; then
        cp --update=none "$here/src/runtime/backend/sdl3/default.config" "$out/.stado-config"
    fi
    for program in "${programs[@]}"; do
        base=$(basename "$program")
        base=${base%.*}
        # Leave PRINCE.EXE available to RTLink even on case-insensitive hosts.
        options=(--target "$target" --backend "${backend:-$default}")
        if [[ $name == POP2 ]]; then
            if [[ $base == PRINCE ]]; then
                base=POP2
                for driver in "${drivers[@]}"; do options+=(--driver "$driver"); done
            else
                base=POP2-setup
            fi
        fi
        if [[ $name == CIV ]]; then
            for driver in "${drivers[@]}"; do options+=(--driver "$driver"); done
            if [[ $target == windows ]]; then base=CIV-native; fi
        fi
        # PIZZA replaces itself with GAME.
        if [[ $name/$base == SKUNNY/PIZZA ]]; then options+=(--join "$dir/GAME.EXE"); fi
        "$here/tools/build.sh" "${options[@]}" "$program" "$out/$base$suffix" || failed+=("$name/$base")
    done
done
if ((${#failed[@]})); then
    echo "Failed: ${failed[*]}" >&2
    exit 1
fi
