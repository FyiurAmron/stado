# Prince of Persia 2: The Shadow and the Flame

This optional target exercises the silent VGA opening level, two saves and a
reload up to the original manual-symbol prompt. Put a lawfully obtained English DOS installation (IR, 1.0 or 1.1) in the
Git-ignored `corpus/ext/POP2/bin/` directory. Set `POP2_DIR` to use another
directory. The silent opening level needs only these uppercase names:
`PRINCE.EXE`, `PRINCE.DAT`, `KID.DAT`, `SEQUENCE.DAT`, `NIS.DAT`,
`ROOFTOPS.DAT` and `GUARD.DAT`. The [staging script](stage.py) checks the
EXE's SHA-256 and each resource's CRC32. Keep the game files, generated
sources and runners private.

From the repository root, with the Linux SDL3 toolchain installed:

```sh
./tools/build_linux.sh POP2
cd build/linux/POP2
STADO_SDL_WINDOW=1 ./POP2 NOLOADSOUND NOSOUNDS
```

The original manager reopens the staged `PRINCE.EXE` on the read-only DOS
drive D:. Leave `TPC_DIR` unset, or point it at this same absolute directory.
The host directory must stay stable while the game runs. The runner is named
`POP2` (`POP2.exe` on Windows) so it can coexist with the DOS executable.
On Windows launch `POP2.exe NOLOADSOUND NOSOUNDS` from `build\windows\POP2`.

Press Space through the intro. At the rooftops press Alt-G, type `ab` and
press Enter. Use Alt-G, Tab, `c`, Enter to save a second slot. Alt-Q exits.
Relaunch and use Alt-L, Tab, Enter to load `c`. The game requests a symbol
from the manual. The automated test quits there with Alt-Q.

The supplied `.stado-config` selects keyboard input with `mouse.enabled = off`.
Use `STADO_MOUSE_ENABLED=on` to enable the resident INT 33h callbacks.
Leave the sound options
on the command line: the build stages empty sound indexes and a fresh zeroed
`CONFIG.DAT`. Existing settings and saves are kept. Move the old output
directory aside before changing releases. Bulk builds skip POP2 when
any required installation file is missing.

See [the probe notes](../../POP2.md) for automated tests, overlay details
and limitations. Later levels, sound and the setup utility are outside this
target.
