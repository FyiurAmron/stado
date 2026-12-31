# Doom shareware 1.9 (DOS/4GW)

`DOOM1.WAD` is not in the repository. Copy it to `bin/`.

On Linux x86-64, with the SDL3 backend dependencies installed:

```sh
CC=gcc-15 ./tools/build_linux.sh DOOM
python3 -B corpus/ext/DOOM/doom.py --native build/linux/DOOM/DOOM
```

The test uses SDL's dummy drivers and fresh directories for the three
`-nosound -timedemo` runs. Expected game tics: 5,026, 3,836 and 2,134.
Exit status 1 accompanies Doom's timing report. To see the output on a
display, run `./DOOM -nosound -timedemo demo3` from `build/linux/DOOM`.
To play the first level, run `./DOOM -nosound -warp 1 1 -skill 3`.
Add `--record` to the Linux Python test for the E1M1 keyboard, mouse and replay
check; `--reference` also replays the recording with DOSBox-X.

See [compatibility notes](DOOM.md) for checksums, the independent
LE probe, reference commands and limits. Sound, network play and the
separate setup utilities are outside the tested target.
