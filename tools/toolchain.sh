# Shared by build.sh and build_runtime.sh. Call build_runtime in a fresh
# directory. The generated objects use only cpu.h, independent of backend.
[[ $target =~ ^(linux|windows)$ && $backend =~ ^(mini|sys|sdl3)$ ]] || usage
opt="${STADO_OPT--O3}"
case "$opt" in
    -O[0123gsz]) ;;
    *) echo "STADO_OPT must be -O0, -O1, -O2, -O3, -Og, -Os or -Oz" >&2; exit 2 ;;
esac
runtime="$here/src/runtime"
runner=runner
if [[ $target == windows ]]; then
    cc=${WINCC:-x86_64-w64-mingw32-gcc}
    ar=${WINAR:-x86_64-w64-mingw32-ar}
    runner=runner.exe
else
    cc=${CC:-clang}
    ar=${AR:-ar}
    if [[ -z ${CC:-} ]] && ! command -v clang >/dev/null; then
        cc=gcc
    fi
fi
flags=(-std=gnu11 -Werror=attributes "$opt" -iquote "$runtime"
       -iquote "$runtime/platform/$target" "-DSTADO_${target^^}")
libs=()
backend_flags=()
implementation="$runtime/backend/console/$target.c"
if [[ $backend != mini ]]; then
    if [[ $backend == sdl3 ]]; then
        flags+=(-DSTADO_SDL3)
        implementation="$runtime/backend/sdl3/sdl3.c"
    else
        backend_flags+=(-DSTADO_SYS)
    fi
    if [[ $target == windows ]]; then
        libs=(-lwinmm)
        if [[ $backend == sdl3 ]]; then libs+=(-lSDL3); fi
    else
        packages=('alsa >= 1.2' 'alsa < 2')
        if [[ $backend == sdl3 ]]; then
            packages+=('sdl3 >= 3.2' 'sdl3 < 4')
        else
            backend_flags+=(-pthread)
            libs+=(-pthread)
        fi
        pkg-config --print-errors --exists "${packages[@]}"
        read -ra cflags <<< "$(pkg-config --cflags "${packages[@]}")"
        read -ra ldflags <<< "$(pkg-config --libs "${packages[@]}")"
        backend_flags+=("${cflags[@]}")
        libs+=("${ldflags[@]}")
    fi
fi

setup_compiler() {
    compiler=("$cc")
    if [[ ${CCACHE_DISABLE:-0} != 1 ]] && command -v ccache >/dev/null; then
        # Objects can contain guest bytes. Keep them local.
        export CCACHE_DIR="$here/build/ccache" CCACHE_TEMPDIR="$work"
        export CCACHE_REMOTE_STORAGE="" CCACHE_COMPILERCHECK=content
        compiler=(ccache "$cc")
    fi
}

# Give ccache one translation unit at a time. Expand the object globs only
# after all workers finish so archive and link order stay deterministic.
compile_sources() {
    printf '%s\0' "$@" | xargs -0 -n 1 -P "${jobs:-1}" -- "${compiler[@]}" "${flags[@]}" -c
}

build_runtime() {
    compile_sources "$runtime/common/"*.c "$runtime/platform/$target/"*.c
    "$ar" rcs libstado-common.a ./*.o
    "${compiler[@]}" "${flags[@]}" "${backend_flags[@]}" -c "$implementation" -o backend.o
    local objects=(backend.o)
    if [[ $backend != mini ]]; then
        "${compiler[@]}" "${flags[@]}" "${backend_flags[@]}" -c "$runtime/midi/$target.c" -o midi.o
        objects+=(midi.o)
    fi
    if [[ $backend == sdl3 ]]; then
        "${compiler[@]}" "${flags[@]}" -c "$runtime/backend/sdl3/nuked/opl3.c" -o opl3.o
        objects+=(opl3.o)
    fi
    "$ar" rcs "libstado-$backend.a" "${objects[@]}"
}
