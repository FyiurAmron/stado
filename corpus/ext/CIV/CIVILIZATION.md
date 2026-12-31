# Civilization compatibility

The [target](README.md) includes the English DOS v5 executable from
`CIVV05.ZIP` (305,030 bytes, SHA-256
`22de2748e3089793644c7e501e2a95b553010ddec34a7ff42f4395cf779c9c2a`).
The patch replaces only `CIV.EXE`, so `INTRO.TXT` can still show an earlier
version. The tests also accept a directory containing English DOS 475.01.

## Reproduce

```sh
CC=gcc-15 ./tools/build_linux.sh CIV
python3 -B corpus/ext/CIV/civ.py --stado build/cargo/release/stado
python3 -B corpus/ext/CIV/civ.py --native build/linux/CIV/CIV --reference
```

Use `--graphics mcga` or `--graphics ega` with `--native` and `--reference`
to change the default VGA selection. For EGA, add `EGRAPHIC.EXE` and
`SPRITES.PIC` to `bin/` before building. EGA has a distinct MAP checksum
and, on 475.01, a distinct SVE checksum.

Add `ISOUND.CVL` before building for PC speaker sound (choice 2). Test with
`--sound speaker`. The Linux fixture checks for nonzero SDL samples during
the new game. Enabling sound sets bit 4 at SVE offset 35492 in DOSBox-X.
For AdLib/Sound Blaster (choice 4), add `ASOUND.CVL` and use `--sound adlib`.
The driver probes auxiliary ports before checking the OPL timers at `388h`.
For Roland MT-32 (choice 5), add `RSOUND.CVL` and configure
[MIDI output](../../../docs/audio.md) with `STADO_MIDI` and `STADO_MT32=1`.
The Linux `--sound mt32` fixture intercepts ALSA sequencer output to check
timbre uploads and note events without sending them to a device. Playback
on a synthesizer remains unverified.

On Linux, both 475.01 and v5 matched DOSBox-X through the first turn and
reload with both input modes in all 12 combinations. To repeat for v5:

```sh
for graphics in vga mcga ega; do
    for sound in none speaker adlib mt32; do
        python3 -B corpus/ext/CIV/civ.py --native build/linux/CIV/CIV \
            --reference --graphics "$graphics" --sound "$sound" || exit 1
    done
done
```

Pass a 475.01 installation directory as the first argument to test that
revision. Build its own runner with `tools/build.sh --backend sdl3` and the
one `--driver` argument per module listed below. Use the same installation for
translation and the playthrough.

475.01 has 165 reachable LINK calls. A jump skips the only call to overlay
16, which contains two more calls. The executable layout and offsets below
describe v5.

With just the directory, the probe inspects `CIV.EXE`. `--stado` compares
the generated files from the original EXE and an independent Python
expansion, ignoring the temporary input path. It checks all 169 LINK calls
and their continuations, the silent VGA drivers' 65 distinct entry points, the
resident mouse handler and the absence of translation traps. Negative cases
include missing drivers, missing overlay 23, a bad offset and a bad nested
call. The final standalone probes report which routines can be translated
in isolation. If `EGRAPHIC.EXE` or `TGRAPHIC.EXE` is present, the probe
also translates the game with that driver and `NSOUND.CVL`.

The playthroughs stage fresh directories under `build/tmp` with `CIV.EXE`,
`MISC.EXE`, `MGRAPHIC.EXE`, `NSOUND.CVL`, the selected drivers and the
[required data files](README.md). Setup checks for several
files, including `DOCKER.PIC`, even when it never opens them. The tests
leave the installation and the build directory's saves and settings alone.

`--native` needs Linux, a dynamically linked SDL3 runner, a C compiler and
`pkg-config` for SDL3. The [test helper](civ.c)
uses `LD_PRELOAD` to send SDL events with dummy video and audio drivers.
It watches 320x200 texture uploads to time the input. With keyboard only,
Space skips the credits and E and Enter select Earth at the title menu.
With the mouse enabled, Enter skips the credits. Before each left click,
the test waits for the game to draw its cursor over Earth or Warlord.
It waits for each competition, tribe and name prompt before pressing Enter.
The game uses DOS time to seed its random generator, so the helper starts
the wall clock at 2026-12-30 12:00:00 UTC. For each new game, it rounds
time down to milliseconds to exercise the palette fade on a coarse host
clock. Reload uses full resolution. The test requires exit status 3,
empty stderr and the reference SHA-256 digests of the SVE and MAP files.
Passing both flags also compares those bytes with a fresh
DOSBox-X run.

`--reference` needs GNU `as` and `ld` for x86 and DOSBox-X (`dosbox-x` on
`PATH` or `DOSBOX_X`; tested with 2024.03.01). The
[keyboard fixture](civ.s) queues keys on BIOS
timer ticks. By default it selects VGA, no sound and keyboard only (`1`, `1`, `2`),
then Earth, Warlord, seven civilizations and Caesar of the Romans. It
passes the first turn and saves to slot 0. Shift-S is disabled on turn
zero. The test checks the state at 3980 BC, reloads in separate sessions
with the original and expanded EXEs and saves to slot 1. Both `CIVIL1.SVE`
and `CIVIL1.MAP` must match slot 0 byte for byte. Alt-Q and confirmation
return DOS status 3 on each run.

Separate DOSBox-X startup checks reached the difficulty screen with VGA,
MCGA, EGA and Tandy (graphics choices 1-4, machines `svga_s3`, `vgaonly`,
`ega` and `tandy` respectively). EGA and Tandy also read `SPRITES.PIC`.

## Static expansion and discovery

The [MZ reader](../../../src/translator/mz.rs) uses the original page count to
find the overlays at file offset `0x2b800`, after the 177,951-byte packed
MZ. It keeps each numbered module's bytes and relocation offsets separate.
The [EXEPACK decoder](../../../src/translator/exepack.rs) reads the 16-byte `RB`
header at `0x2a220`, processes the fill and literal commands backwards and
restores the original entry, stack and relocation sites. Discovery starts
at `2045:2e7f`; the unpacker at `2a02:0010` never runs. The 18-byte EXEPACK
variant remains unsupported.

With numbered overlays present, [discovery](../../../src/translator/discover.rs)
treats `INT 3Fh` and its inline byte and word as a five-byte call. It checks
the overlay number and offset and records the continuation as a return root.
For example, the call at image offset `0x2c4e` targets overlay 20, offset
`0x0ca9`, and resumes at `0x2c53`. Inside that overlay the call at `0x0cd1`
targets overlay 14. Following the calls back into resident code and
repeating discovery finds 149 resident calls and 20 nested calls to 83
distinct destinations. Static verification repeats discovery and checks the
combined graph. With all seven modules the v5 build reports 97,762
instructions, 7,652 roots, 400 seams and zero trap sites.

All 23 overlays share frame `2374` and a 9,648-byte window (rounded to a
paragraph). The [translator](../../../src/translator/overlays.rs) assigns separate
block ranges after the 203,584 resident bytes. These ranges appear in
`manifest.tsv`. Guest code still sees the shared window. The
[dispatcher](../../../src/runtime/mslink.h) copies pre-relocated bytes when the
module changes and keeps up to 16,384 return records. A synthetic far return
stub lets `RETF n` clean up arguments before the caller's module is restored.
The new game exercises overlay 5 calling 23, and reload exercises 11 calling
7. The original `CIV.EXE` must still be present for startup checks.

## DOS drivers

The corpus build passes `--driver FILE` once per module. The
[translator](../../../src/translator/drivers.rs) follows the relocated export
directory at `0x28` instead of starting in the label at `0000:0010`. It
recognizes the installer that fills seven-byte slots at `0000:076d` and
both patched far jumps and calls through the wrapper at `0000:0732`.

| Module | Slots | Distinct compiled entries |
| --- | --- | ---: |
| `MGRAPHIC.EXE` | 0-51 | 52 |
| `EGRAPHIC.EXE` | 0-51 | 52 |
| `MISC.EXE` | 90-97 | 7 |
| `NSOUND.CVL` | 100-110 | 6 |
| `ISOUND.CVL` | 100-110 | 7 |
| `ASOUND.CVL` | 100-110 | 7 |
| `RSOUND.CVL` | 100-110 | 6 |

`INT 21h AX=4B03h` keeps the resident program running. The
[loader](../../../src/runtime/driver_table.h) compares the whole file with the
build input, checks the allocation, copies the module and applies the
caller-supplied relocation factor. Each call checks that the installed
pointer selects the expected export of a loaded module. Alternative modules
can supply the same slot; the installed far pointer selects one. Freeing the
allocation or shrinking it past a loaded byte invalidates the mapping.
Each module has one live instance. `--driver` requires a single-window
LINK program and cannot be combined with
[`--join`](../../../docs/join.md).

`MGRAPHIC.EXE` sets mode 13h and patches byte drawing operations. The
translator emits native MOV, AND, OR and XOR variants; an unknown opcode
traps. Initialization also depends on the BIOS diskette motor countdown at
`0x440`, PIT mode 3, VGA retrace timing and the timer callbacks into
`NSOUND.CVL` even with sound disabled.

With mouse input selected, `INT 33h AX=000Ch` at `1010:1664` registers
`1010:17db` for movement and both edges of the left and right buttons.
The game derives its horizontal scale from the centered position just
after reset. The [mouse driver](../../../docs/mouse.md) dispatches events to the
translated handler, which records clicks and redraws the cursor through
`MGRAPHIC.EXE`. Before the optional far call at `1010:1806`, the handler
tests both words of an initially null pointer.

The title transition measures two delay loops, and the introduction
measures how many palette writes fit between retraces. Timing these with
the host clock alone can give identical loop counts or too few writes
for the subsequent divisions. In programs that poll VGA status, the first VGA status
read or PIT latch with interrupts disabled starts a clock shared by the raster and
PIT. Each port transfer takes 500 ns and each translated instruction
adds 50 ns. Enabling interrupts restores host timing. The Linux
[synthetic test](../../../tests/translator/overlays.py) checks the loop measurements
with two clock resolutions, plus nested switching, relocation, both slot
forms and rejected changes to files and code without requiring an installation.

See also the [civd technical notes](https://sjmelia.github.io/civd/book/)
and [executable checksums](https://github.com/sjmelia/civd/blob/main/civ.sha256).
