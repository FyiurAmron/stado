# Skunny: Save Our Pizzas!

Registered version 1.1. Its data files are not in the repository. Copy them
to `bin/`, then run from the repository root:

```sh
src=corpus/ext/SKUNNY/bin
out=$PWD/build/skunny
./tools/build.sh --backend sdl3 --join "$src/GAME.EXE" "$src/PIZZA.EXE" "$out/PIZZA"
./tools/build.sh --backend sdl3 "$src/HELPME.EXE" "$out/HELPME"
./tools/build.sh --backend sdl3 "$src/GAME.EXE" "$out/GAME"
python3 -B corpus/ext/SKUNNY/skunny.py "$out"
work=$(mktemp -d build/tmp/skunny.XXXXXXXX)
cp "$src"/*.{GAM,INS,LID,MKB,TXT} "$work/"
(cd "$work" && STADO_SDL_WINDOW=1 "$out/PIZZA")
```

The experimental [`--join`](../../../docs/join.md) option links PIZZA and GAME
into one runner. The standalone `GAME` build tests the direct-launch
diagnostic. No DOS executables are needed in the working directory.
Keep that directory to retain settings.

Press Space through the intro, Enter to start, and use the arrow keys to
move. Escape followed by Y returns to the menu. VGA mode 13h requires SDL3.
In Game Setup, select Music for AdLib and Sound Blaster Effects for digital
audio (`220h`, IRQ 7, DMA 1). Select Joystick and calibrate it before play.
See [audio and joystick support](../../../docs/audio.md) for limitations.
