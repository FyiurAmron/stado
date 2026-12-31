# Scorched Earth 1.5

Version 1.50. Its data files are not in the repository. Copy them to `bin/`.
`SCORCH.EXE` is 413328 bytes, SHA-256:

```
5c3b29d58aed4095b254439909129aa5078708ed6ac58d083c230b4a89aa63eb
```

From the repository root:

```sh
./tools/build_linux.sh SCORCH.15
cd build/linux/SCORCH.15
./SCORCH
```

Requires the `sdl3` backend. `GRAPHICS_MODE` in `SCORCH.CFG` selects one of
nine VGA and VBE resolutions, `POINTER` the mouse or joystick. All resolutions
draw the menu with an aligned mouse pointer. Rounds were played at 360x480 on
Linux and under Wine. Audible sound, the joystick and saved games are untested.

An unmasked x87 exception ends the runner with a diagnostic instead of the
game's own error message.
