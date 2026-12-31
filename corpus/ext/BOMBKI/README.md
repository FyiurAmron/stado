# BOMBKI

`BOMBKI.EXE` is Ceta 0.86 (23.05.99), 141264 bytes, SHA-256:

```
6afe6910cb6624ace1c38827e33df63fc3e55e1a69a97080a180a5e394c0f176
```

From the project root on Linux x86-64, with Cargo dependencies cached:

```sh
exe=corpus/ext/BOMBKI/bin/BOMBKI.EXE
out=build/tmp/bombki
./tools/build.sh "$exe" "$out"
python3 tests/corpus/audit.py "$exe" "$out" "$out.gen"
python3 corpus/ext/BOMBKI/bombki.py "$out"
"$out"
```

Use an ANSI terminal with at least 80 columns and 25 rows. Type uppercase
commands. The first key at the title screen remains buffered for the race
prompt, so start typing `CZLOWIEK` there. Enter a name, then press Space
after the introduction. Try `POLNOC`, `EXIT` and `POLODNIE`. `EXIT` lists
exits. Ctrl-C stops the runner.

On Linux x86-64 with GCC 15.2 at `-O0`, generation found 30841 instructions
and zero trap sites. The ELF audit and native check passed. The latter
exercises character creation, movement and listing exits.

Redirected video writes form a CP852 transcript. The runner stops at the end
of redirected BIOS keyboard input. Interactive output uses UTF-8. Speaker
tones use the Linux console when available and fall back to a terminal bell.
Delay timing depends on host scheduling. The check covers the opening rooms
only.
