# Sid Meier's Civilization

`CIV.EXE` is the English DOS v5 patch (474.05/475.05). Copy `MISC.EXE`,
`MGRAPHIC.EXE`, `NSOUND.CVL` and these files to `bin/`, keeping uppercase names:

```
FONTS.CV   INTRO.TXT  CREDITS.TXT  STORY.TXT  KING.TXT  BLURB0.TXT
LOGO.PIC   BIRTH0.PIC BIRTH1.PIC   BIRTH2.PIC TORCH.PIC MAP.PIC
DOCKER.PIC SP299.PIC  TER257.PIC   SP257.PIC  DIFFS.PIC GOVT0A.PIC
KING00.PIC KING08.PIC BIRTH1.PAL   SP256.PAL  BACK0A.PAL
```

From the repository root:

```sh
./tools/build_linux.sh CIV
(cd build/linux/CIV && ./CIV)
```

For Windows, use `./tools/build_windows.sh CIV` and run
`build/windows/CIV/CIV-native.exe`. The game checks for the original
`CIV.EXE` at startup. Run from the build directory, where saves are kept.

Select **1** (VGA), **1** (no sound), then **1** for mouse and keyboard
or **2** for keyboard only. During the credits, press **E** for Earth or
**L** to load. At the title menu, click a choice or confirm the highlighted
choice with **Enter**. After the first turn, **Shift-S** saves the game.
Use **Alt-Q**, Down and Enter to quit. The normal exit status is 3.

The [compatibility tests](CIVILIZATION.md) cover the first turn and save/reload
in silent VGA mode on Linux with both input modes, on 475.01 and v5.
EGA and Tandy translate with no sound but gameplay is unverified. Sound
drivers are unsupported. The corpus runner includes only silent VGA.
