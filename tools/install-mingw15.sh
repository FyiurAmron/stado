#!/usr/bin/env bash
# Ubuntu 26.04 amd64. Run as the owner of the old toolchain, without sudo.
# --check downloads, simulates apt and probes the staged compiler only.
set -euo pipefail
export LC_ALL=C
fail() { echo "$*" >&2; exit 1; }
(( EUID != 0 )) || fail "Run as your normal user. Only apt needs sudo."
[[ $# == 0 || ( $# == 1 && $1 == --check ) ]] || fail "Usage: $0 [--check]"
. /etc/os-release
[[ $ID == ubuntu && $VERSION_ID == 26.04 && $(dpkg --print-architecture) == amd64 ]] ||
    fail "Expected Ubuntu 26.04 amd64"

build=$(cd -- "$(dirname -- "$0")/.." && pwd -P)/build
export TMPDIR="$build/tmp"
cache="$TMPDIR/mingw15"
mkdir -p "$cache"
work=$(mktemp -d "$TMPDIR/mingw-install.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
target=x86_64-w64-mingw32
old="$HOME/.local/opt/mingw64/usr"
wrapper="$HOME/.local/bin/$target-gcc"
files=(lib/gcc/"$target"/13-posix bin/"$target"-{cpp,gcc,gcc-13,gcc-ar,gcc-nm,gcc-ranlib,gcov,gcov-dump,gcov-tool,lto-dump}-posix)

# Only retire the exact GCC 13 installation inspected on this host. Leave
# the shared sysroot, SDL, binutils and unrelated files alone.
check_old() {
    [[ -f $wrapper && ! -L $wrapper ]] || fail "Unexpected wrapper: $wrapper"
    [[ $(sha256sum < "$wrapper") == 26e90525b384cc28db0998cf65227341d00a9e6e024f237850036d4b7e70f45b* ]] ||
        fail "Local compiler wrapper changed; refusing removal"
    local sum
    sum=$(tar --sort=name --mtime=@0 --owner=0 --group=0 -cf - -C "$old" "${files[@]}" | sha256sum)
    [[ $sum == c88635dba01c36f8f700683cf0c8867f7757dd3042dfd01f7159037ca84a69b8* ]] ||
        fail "Local GCC 13 files changed; refusing removal"
}
retire=false
if [[ -e $wrapper || -e $old/lib/gcc/$target/13-posix ]]; then
    check_old
    retire=true
fi

fetch() {
    local dest="$cache/$1" hash=$2 url=$3
    if [[ ! -f $dest ]] || ! echo "$hash  $dest" | sha256sum --check --status; then
        curl --proto '=https' --proto-redir '=https' -fsSL --retry 3 "$url" -o "$work/$1"
        echo "$hash  $work/$1" | sha256sum --check
        mv -T "$work/$1" "$dest"
    fi
}

# Debian sid 20260129, gcc-mingw-w64 15.2.0-12+28.3. No Debian apt source.
snapshot=https://snapshot.debian.org/file
fetch base.deb b333fc8aa2008ba4cf9b21da1ade5142a98521f74c586cbfb939b4c619a46726 \
    "$snapshot/8499f3be2a6f1c1dcded2075832cc4ec340ae19e"
fetch gcc.deb 6c5de05022b7dd7ea62810f900e21ce55f89c13165787372ef32d299c711f471 \
    "$snapshot/3126f7e2cdd98079976c42a36c4dfe7c49bf9369"
fetch runtime.deb 95ea8e00e4025c187c4972e348dbf398d73f7475876c49454ed78f2fffc90415 \
    "$snapshot/cd72ff607de9c4aaaeb5b2bf4b1221bd81e2f7c6"
fetch sdl.tar.gz ae41d22d9ce52214e9d691415caaa1205d9e3eedd0a903a87b0202dba73975c0 \
    https://github.com/libsdl-org/SDL/releases/download/release-3.4.22/SDL3-devel-3.4.22-mingw.tar.gz

# Give dpkg ownership of the Windows SDL files, separate from native SDL.
pkg="$work/sdl"
prefix="$pkg/usr/$target"
mkdir -p "$pkg/DEBIAN" "$prefix"
tar -xzf "$cache/sdl.tar.gz" -C "$prefix" --strip-components=2 "SDL3-3.4.22/$target/"
# Skunny asks GCC for both the import library and DLL via -print-file-name.
ln -s ../bin/SDL3.dll "$prefix/lib/SDL3.dll"
cat > "$pkg/DEBIAN/control" <<'EOF'
Package: libsdl3-mingw-w64-x86-64
Version: 3.4.22-1local1
Architecture: amd64
Maintainer: Local administrator <root@localhost>
Depends: mingw-w64-x86-64-dev
Description: SDL3 development files and DLL for Windows x64
EOF
dpkg-deb --root-owner-group --build "$pkg" "$work/sdl.deb"
packages=("$cache"/{base,runtime,gcc}.deb "$work/sdl.deb")
apt=(apt-get --no-install-recommends --no-remove install "${packages[@]}")
apt-get -s "${apt[@]:1}"

cat > "$work/probe.c" <<'EOF'
#include <SDL3/SDL.h>
#if !defined(_WIN64) || __GNUC__ != 15 || !__has_attribute(musttail)
#error Expected Windows x64 GCC 15 with musttail
#endif
__attribute__((noinline)) int next(int n) { return n; }
int block(int n) { __attribute__((musttail)) return next(n); }
int main(void) { return block(SDL_GetVersion() != SDL_VERSION); }
EOF
probe() {
    local file path
    for file in libSDL3.dll.a SDL3.dll; do
        path=$("$@" -print-file-name="$file")
        [[ $path == /* && -f $path ]] || fail "Cannot locate $file"
    done
    "$@" -std=gnu11 -O3 -Werror=attributes "$work/probe.c" -lSDL3 -o "$work/probe.exe"
    file "$work/probe.exe" | grep 'PE32+.*x86-64'
}

if [[ ${1:-} == --check ]]; then
    stage="$work/stage"
    for deb in "${packages[@]}"; do dpkg-deb -x "$deb" "$stage"; done
    sys="$old/$target"
    [[ -x $sys/bin/as ]] || sys="/usr/$target"
    probe "$stage/usr/bin/$target-gcc-posix" \
        -B"$stage/usr/lib/gcc/$target/15-posix/" -B"$stage/usr/$target/lib/" \
        -B"$sys/bin/" -B"$sys/lib/" -isystem "$stage/usr/$target/include" -isystem "$sys/include"
    echo "Package simulation and staged compiler check passed. Nothing installed."
    exit 0
fi

sudo "${apt[@]}"
[[ $(dpkg-query -W -f='${Version}' gcc-mingw-w64-x86-64-posix) == 15.2.0-12+28.3 ]] ||
    fail "Unexpected GCC package version"
probe "/usr/bin/$target-gcc"
if $retire; then
    check_old
    rm -- "$wrapper"
    (cd "$old" && rm -r -- "${files[@]}")
fi
hash -r
command -v "$target-gcc"
echo "Installed MinGW-w64 GCC 15.2.0 (POSIX) and SDL3 3.4.22. Run hash -r in existing Bash shells."
