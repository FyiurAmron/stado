#!/usr/bin/env bash
# Link fixtures in place of generated code. No DOS images required.
set -euo pipefail
here=$(cd "$(dirname "$0")/../.." && pwd)
cd "$here"
usage() { echo "usage: $0 [linux|windows] [mini|sys|sdl3]" >&2; exit 2; }
[[ $# -le 2 ]] || usage
target=${1:-linux}
backend=${2:-mini}
source tools/toolchain.sh
mkdir -p build/tmp
work=$(mktemp -d "$here/build/tmp/platform.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
export TMPDIR="$work"
tools/build_runtime.sh "$target" "$backend" "$work"
if [[ ${CCACHE_DISABLE:-0} != 1 ]] && command -v ccache >/dev/null; then
    CCACHE_DISABLE=1 tools/build_runtime.sh "$target" "$backend" "$work/uncached"
    for lib in "$work"/libstado-*.a; do
        cmp "$lib" "$work/uncached/${lib##*/}"
    done
fi
fixtures=(files vga mouse)
launcher=(timeout 10)
if [[ $target == windows ]]; then
    export WINEPREFIX="$here/build/tmp/wine-platform" WINEDEBUG=-all
    launcher=(timeout 60 wine)
fi
if [[ $backend != mini ]]; then
    fixtures+=(midi)
    unset STADO_MIDI
    "$here/tools/build.sh" --target "$target" --backend "$backend" --capabilities |
        grep -q '"midi":true,"mouse":true'
fi
if [[ $backend == mini ]]; then
    fixtures+=(mini)
    "$here/tools/build.sh" --target "$target" --backend mini --capabilities |
        grep -q '"speaker":"none".*"mouse":false'
elif [[ $backend == sys ]]; then
    fixtures+=(sys mouse_tty)
    export ALSA_CONFIG_PATH="$work/alsa.conf" STADO_PCM=default
    cat > "$ALSA_CONFIG_PATH" <<EOF
pcm.null { type null }
pcm.!default { type file slave.pcm "null" file "$work/pcm.bin" format "raw" }
pcm.speaker { type file slave.pcm "null" file "$work/speaker.bin" format "raw" }
EOF
elif [[ $backend == sdl3 ]]; then
    fixtures+=(config sdl3)
    export STADO_SDL_WINDOW=1 SDL_VIDEO_DRIVER=dummy SDL_AUDIO_DRIVER=dummy
    if [[ $target == windows ]]; then
        cp "$("$cc" -print-file-name=SDL3.dll)" "$work/"
    fi
fi
cd "$work"
cp "$here/src/runtime/backend/sdl3/default.config" template
# Each backend implements exactly the backend.h entry points.
nm -A -g --defined-only "libstado-$backend.a" | awk '/:(backend|midi)\.o:/ && $2 == "T" {print $3}' | LC_ALL=C sort > exports
nm -u "libstado-$backend.a" > imports
if [[ $backend == mini ]]; then
    if grep -E ' (ioctl|__imp_MessageBeep|__imp_midiOut.*|snd_.*)$' imports; then
        echo "unexpected audio dependency in mini" >&2
        exit 1
    fi
elif [[ $target == linux ]]; then
    grep -q ' snd_seq_event_output_direct$' imports
else
    grep -q ' __imp_midiOutShortMsg$' imports
fi
diff -u - exports <<'EOF'
backend_audio
backend_cell
backend_cursor
backend_frame
backend_init
backend_joystick
backend_key
backend_midi_open
backend_midi_send
backend_midi_sysex
backend_mouse
backend_opl
backend_pcm
backend_pcm_control
backend_pcm_done
backend_scan
backend_shift
backend_speaker
backend_tone
backend_update
backend_wait
backend_window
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
    elif [[ $fixture == midi ]]; then
        wrap=(-Wl,--wrap=backend_midi_open,--wrap=backend_midi_send,--wrap=backend_midi_sysex)
    elif [[ $fixture == sys ]]; then
        wrap=(-Wl,--wrap=backend_pcm)
    elif [[ $fixture == vga ]]; then
        wrap=(-Wl,--wrap=backend_frame,--wrap=backend_mouse)
    elif [[ $fixture == mouse ]]; then
        wrap=(-Wl,--wrap=backend_mouse,--wrap=backend_cell,--wrap=backend_cursor)
    fi
    "$cc" "${flags[@]}" "${backend_flags[@]}" "$here/tests/runtime/$fixture.c" \
        "${wrap[@]}" libstado-common.a "libstado-$backend.a" "${libs[@]}" -o "$runner"
    if [[ $fixture == mouse_tty && $target == linux ]]; then
        python3 -B "$here/tests/runtime/mouse_tty.py" "./$runner"
    elif [[ $fixture == mini ]]; then
        "${launcher[@]}" "./$runner" > transcript
        printf '\a' | cmp - transcript
        echo "Silent PIT, speaker port and console BEL passed"
    else
        "${launcher[@]}" "./$runner"
    fi
    if [[ $fixture == sdl3 ]]; then
        STADO_MOUSE_GRAB=1 "${launcher[@]}" "./$runner"
        STADO_FILTER=xbr "${launcher[@]}" "./$runner"
        if command -v xvfb-run >/dev/null; then
            driver=x11
            if [[ $target == windows ]]; then driver=windows; fi
            STADO_FILTER=xbr STADO_TEST_GL=1 SDL_VIDEO_DRIVER=$driver \
                xvfb-run -a -s '-screen 0 1280x1024x24' "${launcher[@]}" "./$runner"
        fi
        STADO_PAD_SOUTH=space STADO_PAD_L1=space STADO_PAD_L2=alt \
            STADO_PAD_LEFT=left STADO_PAD_RIGHT=right STADO_PAD_UP=up STADO_PAD_DOWN=down \
            "${launcher[@]}" "./$runner"
    fi
    if [[ $fixture == sys ]]; then
        STADO_PCM=off "${launcher[@]}" "./$runner"
    fi
    if [[ $fixture == sys && $target == linux ]]; then
        python3 -B -c 'assert open("pcm.bin", "rb").read(16384) == bytes(range(256)) * 64'
        STADO_PCM=speaker "${launcher[@]}" "./$runner"
        python3 -B -c 'import struct
assert open("speaker.bin", "rb").read() == struct.pack("<4096h", *range(0, 16384, 4))'
    fi
    [[ $(<ORIGINAL) == original ]]
done

# Override only the archive members that use the experimental image registry.
"$cc" "${flags[@]}" -DSTADO_JOIN \
    "$here/tests/runtime/join.c" "$runtime/common/loader.c" "$runtime/common/paths.c" \
    libstado-common.a "libstado-$backend.a" "${libs[@]}" -o "$runner"
echo shadowed > J2.EXE
"${launcher[@]}" "./$runner"
[[ $(<J2.EXE) == shadowed ]]
