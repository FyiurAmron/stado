# Prince of Persia 2: The Shadow and the Flame

This optional target runs the VGA game with its original sound drivers.
Put a lawfully obtained English DOS installation (IR, 1.0 or 1.1) in the
Git-ignored `corpus/ext/POP2/bin/` directory. Set `POP2_DIR` to use another
directory. The silent opening level needs only these uppercase names:
`PRINCE.EXE`, `PRINCE.DAT`, `KID.DAT`, `SEQUENCE.DAT`, `NIS.DAT`,
`ROOFTOPS.DAT` and `GUARD.DAT`. The [staging script](stage.py) checks the
EXE's SHA-256 and the CRC32 of each of these resources. Keep the game files, generated
sources and runners private.

From the repository root, with the Linux SDL3 toolchain installed:

```sh
./tools/build_linux.sh POP2
cd build/linux/POP2
STADO_SDL_WINDOW=1 ./POP2
```

If the installation has a `SNDDRVRS` directory, the build copies its data,
setup files and configuration, compiles the Sound Blaster Pro and MPU-401
drivers into the runner, and builds `POP2-setup`. Run the setup utility in
this directory to choose PC speaker, Sound Blaster Pro, Roland MT-32 or
General MIDI. Set `STADO_MT32=1` for a real MT-32. Without `SNDDRVRS` the
build is silent: start it with `./POP2 NOLOADSOUND NOSOUNDS`.

The original manager reopens the staged `PRINCE.EXE` on the read-only DOS
drive D:. Leave `TPC_DIR` unset, or point it at this same absolute directory.
The host directory must stay stable while the game runs. The runner is named
`POP2` (`POP2.exe` on Windows) so it can coexist with the DOS executable.
On Windows launch `POP2.exe` from `build\windows\POP2`.

Press Space through the intro. At the rooftops press Alt-G, type `ab` and
press Enter. Use Alt-G, Tab, `c`, Enter to save a second slot. Alt-Q exits.
Relaunch and use Alt-L, Tab, Enter to load `c`. The game requests a symbol
from the manual. The automated test quits there with Alt-Q.

The supplied `.stado-config` selects keyboard input with `mouse.enabled = off`.
Use `STADO_MOUSE_ENABLED=on` to enable the resident INT 33h callbacks.
A silent build stages empty sound indexes and a zeroed `CONFIG.DAT`.
Existing settings and saves are kept. Move the old output directory aside before changing releases. Bulk builds skip POP2 when
any required installation file is missing.

See [the probe notes](../../POP2.md) for automated tests, overlay details
and limitations. The CMS101 MIDI interface is unsupported.
