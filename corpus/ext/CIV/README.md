# Sid Meier's Civilization

`CIV.EXE` is the English DOS v5 patch (474.05/475.05). Copy `MISC.EXE`,
`MGRAPHIC.EXE`, `NSOUND.CVL` and these files to `bin/`, keeping uppercase names:

```
FONTS.CV   INTRO.TXT  CREDITS.TXT  STORY.TXT  KING.TXT  BLURB0.TXT
LOGO.PIC   BIRTH0.PIC BIRTH1.PIC   BIRTH2.PIC TORCH.PIC MAP.PIC
DOCKER.PIC SP299.PIC  TER257.PIC   SP257.PIC  DIFFS.PIC GOVT0A.PIC
KING00.PIC KING08.PIC BIRTH1.PAL   SP256.PAL  BACK0A.PAL
```

For additional menu choices, copy these files to `bin/` before building:

| Menu | Choice | Additional files |
| --- | --- | --- |
| Graphics | **1** VGA or **2** MCGA | None |
| Graphics | **3** EGA | `EGRAPHIC.EXE`, `SPRITES.PIC` |
| Sound | **1** No sound | None |
| Sound | **2** PC speaker | `ISOUND.CVL` |
| Sound | **4** AdLib/Sound Blaster | `ASOUND.CVL` |
| Sound | **5** Roland MT-32 | `RSOUND.CVL` |

For MT-32, set `STADO_MIDI` to the [MIDI destination](../../../docs/audio.md)
and `STADO_MT32=1` to enable instrument uploads.

From the repository root:

```sh
./tools/build_linux.sh CIV
(cd build/linux/CIV && ./CIV)
```

For Windows, use `./tools/build_windows.sh CIV` and run
`build/windows/CIV/CIV-native.exe`. The game checks for the original
`CIV.EXE` at startup. Run from the build directory, where saves are kept.

Select graphics and sound, then **1** for mouse and keyboard
or **2** for keyboard only. During the credits, press **E** for Earth or
**L** to load. At the title menu, click a choice or confirm the highlighted
choice with **Enter**. After the first turn, **Shift-S** saves the game.
Use **Alt-Q**, Down and Enter to quit. The normal exit status is 3.

The [Linux tests](CIVILIZATION.md) matched DOSBox-X saves through the first
turn and reload for all 12 graphics and sound combinations above, with both
input modes on 475.01 and v5. MT-32 tests verified instrument uploads and
note events. Playback on a synthesizer remains unverified.
