# Excelsior Phase One: Lysandia

Version 2.0. Its data files are not in the repository. Copy them to `bin/`.
SHA-256:

```
041fe9e67a5dd9aefff378d8c0ba864b206862f20783b322d278a4f049f60909  ex.exe
355c3d313e348b3ea11400ee3f86e3f68a9aa9b3bd20090ef02eed02371d84fc  register.exe
4367d26e8611b558850f031662429fa2001e2fdc79c0b1f505c6639a8a310d08  upgrade.exe
```

From the repository root:

```sh
./tools/build_linux.sh EXCEL
cd build/linux/EXCEL
./ex
```

The game requires the `sdl3` backend for its font. `register` and `upgrade`
also run with `mini`. The Sound Blaster is on by default and needs no `-SB`
option. Alt-G toggles it, the speaker and the mouse. `-e` disables
expanded memory. `CT-VOICE.DRV` is [built in](../../../docs/audio.md).
Saves and `ex.cfg` go to the working directory.

Loading, saving, movement, the mouse, character creation, font animation, both
kinds of sound effects and quitting were tested on Linux, and loading and
quitting under Wine. Combat is untested, as is `upgrade` beyond its check for
version 1.0 files. Quitting returns status 1, as in the original.
