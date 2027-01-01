# Prince of Persia 2: The Shadow and the Flame

Native Linux SDL3 runs reach the rooftops, save two slots and reload
the second. The [optional corpus
target](ext/POP2/TARGET.md) uses a local installation. `--native --mouse`
checks INT 33h callback installation during the keyboard playthrough on
1.0 and 1.1-alt. No manual answer is supplied.

| Release | EXE bytes | MZ end (exclusive) | Entry CS:IP | Shared address | Instructions |
| --- | ---: | ---: | --- | --- | ---: |
| Initial (IR) | 290,415 | `0x2543d` | `2203:0678` | `2344:08f0` | 92,936 |
| 1.0 | 292,865 | `0x25a15` | `223e:0678` | `2382:08e8` | 95,071 |
| 1.1 | 259,583 | `0x271ab` | `220e:0678` | `251b:08e8` | 94,787 |
| 1.1-alt | 259,583 | `0x271ab` | `220e:0678` | `251b:08e8` | 95,824 |

Counts exclude external drivers. IR and original 1.1 counts predate
discovery of the resident mouse and audio handlers and the cutscene
callbacks.

The alternate 1.1 image has the same compressed code overlays, startup
data and opening resources. The reload screen differs. Check its own
scanlines and the same slot transfers and save digest.

## Reproduce

Use an original `PRINCE.EXE` with uppercase filenames. The
[probe](../tests/corpus/pop2.py) checks SHA-256 against the four known
images. Some IR and 1.0 distributions name the original `UNCRKD.EXE`;
check the hash before staging it as `PRINCE.EXE` in a separate directory.
See the [release comparison](https://github.com/ToolAssisted-run/SDLPoP2/blob/master/docs/VERSIONS.md).

```text
IR   bb8e9a3f3d648df6033557671aecb9e372de48c0af19e1feb76780afb1b01756
1.0  17d0ddcbe66bea2652aa566d0cf8dba631d8e14e7838257aa268793f1f742f26
1.1  c92298b62fc04fe66a0270fbaf082d7d7a5e37d0b5b7ed5adafccd43b26a67d7
1.1-alt daa7c40e48ef3785765d3c99141b924815cb512ba3c52d621303584010f36f48
```

From the repository root, using `corpus/ext/POP2/bin/` by default.
Set `POP2_DIR` to test another installation.

```sh
export CC=gcc-15
cargo build --offline --locked --bin stado
cargo test --offline --locked --lib rtlink
cargo test --offline --locked --lib rtlink::tests::installed_overlays -- --ignored
python3 -B tests/corpus/pop2.py --stado build/cargo/debug/stado --native
python3 -B tests/corpus/pop2.py --reference
```

With just the directory, the probe inspects the MZ, overlay descriptors,
relocations and call sites. `--stado` checks the eight calls to the shared
address, every gate destination, manifest closure and the rejection of truncated images,
bad descriptors, gates, fixups and compressed headers before output.
It also checks translation if the matching `SETUP.EXE` is present.

`--native` links the verified translation with the Linux SDL3 runtime and
a [test fixture](../tests/corpus/pop2.c). It uses `-O0` unless `STADO_OPT`
is set. SDL dummy drivers allow headless testing. The fixture injects SDL
keyboard events and checks timer and keyboard interrupts, PIT programming,
mode 13h, palette setup and hashes of stable RGB scanlines from the opening
level and manual prompt. It records file operations for the same checks as
the DOS fixture. It also checks startup rejection with a missing or modified
overlay executable. The production runner has no test hooks.

`--reference` needs GNU `as` and `ld` for x86 and DOSBox-X (`dosbox-x` on
`PATH` or `DOSBOX_X`; tested with 2024.03.01). Both tests check the release's
`PRINCE.DAT`, `KID.DAT`, `SEQUENCE.DAT`, `NIS.DAT`, `ROOFTOPS.DAT` and
`GUARD.DAT`. Versions 1.0 and 1.1 share these files. Each session uses a
fresh copy under `build/tmp`, a zeroed 32-byte `CONFIG.DAT` and empty DAT
indexes for `IBMSND.DAT` and `NISIBM.DAT`. `PRINCE NOLOADSOUND NOSOUNDS`
still opens both archives. Existing settings and saves stay untouched.

Add `--sound` for an installed configuration. The 1.1-alt runner with
`DSB_PRO.DRV`, `MSB_PRO.DRV` and `MMPU401.DRV` has 97,653 instructions
and zero trap sites. The game reads the selected drivers from disk. Only
an exact file match in live DOS memory can supply the `0100h` entry.
The native test also changes a description byte to check rejection.

Linux SDL3 and DOSBox-X passed save and reload with PC speaker, Sound
Blaster Pro, and Sound Blaster effects with either MT-32 or General MIDI
over MPU-401. The SDL fixture counts tones, PCM submissions, FM key-ons
and MIDI events. Its local MIDI sink received 92 MT-32 uploads per run.
Physical synthesizer playback and the CMS interface are unverified.

Manual Linux SDL3 checks on 1.1-alt covered the full attract loop (intro,
recorded demo, credits) and all 14 levels, started with `YIPPEEYAHOO
LEVELn` and driven by random keys. Alt-N stepped through consecutive
levels. Winning the game and its ending are unverified.

The [DOS fixture](../tests/corpus/pop2.s) sends scan codes on guest timer
ticks and records DOS seeks and save transfers. The first run skips the
intro and saves twice with Alt-G, naming the slots `ab` and `c`. All three
releases write the same 19,498-byte `PRINCE.SAV`: a 252-byte header and
two identical 9,623-byte records. The second run selects `c` with Alt-L,
Tab, Enter. The game seeks to byte 9,875, reads the record and writes it
back unchanged. Alt-Q exits with DOS status 0 in both runs. The load test
stops after the reload screen; it does not verify resumed play.
Expected save SHA-256:
`8dd746a6cf4b3796bf20f07fc2d177041d63a8e3a2bfe16875ecf73379b20922`.

## RTLink/Plus translation

The [overlay reader](../src/translator/rtlink.rs) recognizes this manager
by its resident layout and linker signature. The name and release hashes
are used only for staging and testing. The translator gives each bank
separate instruction keys while preserving guest CS:IP and the original
resident MZ size. The translated DOS manager performs file I/O, expansion,
relocation and bank switching at runtime.

1. **Map the overlays.** The [MZ reader](../src/translator/mz.rs) stops
   before the first overlay relocation table. Relative to the entry CS,
   `0b17` holds the count and `0b1b` starts 16 descriptors of 18 bytes
   each, numbered 2–17. The first word is the link segment. The 24-bit
   file paragraph at `+0x04` locates
   the relocation table. The word at `+0x0a` counts offset/segment pairs.
   The payload starts on the next paragraph boundary after the pairs;
   the word at `+0x10` gives its size in paragraphs. Each fixup points to
   a word at `(segment - link_segment) * 16 + offset` within the expanded
   overlay. Add the program load segment to that word. The manager at
   `CS:01bc` handles up to 88 fixups per read.
2. **Initialize the data segment.** Flag `01h` at `+0x07` selects overlay
   17 for startup. It carries 161 relocations. Allow a short final file
   paragraph and zero-fill up to the paragraph count at `+0x08`.
   The Microsoft runtime's DGROUP begins `0x2940` bytes into this
   overlay, at file `0x44540`, `0x45050` or `0x3ce40` respectively.
   The game reopens its own EXE and seeks first to each payload, then
   back to its relocation table. Before the guest starts, the
   [runtime](../src/runtime/rtlink.h) checks the length and FNV-1a checksum
   of the executable on D: and records its DOS path in the
   [environment](../src/runtime/environment.h). Keep the matching file on D:.
3. **Track which code occupies each address.** The ten-byte gates at
   `CS:0cbd` call `CS:0558`, then jump far. The word following each jump
   selects a zero-based descriptor index. There are 36 gates in IR and 40
   in each later version. The loader evicts overlapping ranges, marks the
   selected descriptor loaded (flag `02h`) and follows the dependency at
   `+0x0c` where present: overlays 8 and 9 also need index 5 (overlay 7).
   [Discovery](../src/translator/rtlink/flow.rs) resolves Microsoft C
   callbacks, driver records and near switch tables. The verifier replays
   discovery. Dispatch reads the live loaded bits, including on returns;
   computed calls and jumps and direct transfers into overlays are checked
   against their verified destinations.
4. **Expand compressed code in 1.1.** IR and 1.0 store all 15 code
   overlays raw. In 1.1, overlays 2–15 have flag `20h` set and start with
   `b5 9c`. The manager calls `22f2:1296` at `CS:034e` before relocation.
   Overlay 16 is still raw. Across the 15 code overlays, 67,632 stored
   bytes expand to 107,856 bytes with 2,577 fixups. Static
   [expansion](../src/translator/rtlink/expand.rs) uses adaptive prefix
   codes and overlapping dictionary copies. A partial compressed paragraph
   leaves its unused tail unchanged. The installed test checks CRCs of all
   14 compressed outputs and of the relocated ranges used at startup.

Both DOS sessions select **17, 2, 3, 4, 12** in that order. Overlay 3
replaces 2 at the first paragraph beyond the resident image. Eight
relocated resident far calls reference the shared address in each
release. In 1.0 the first is at load-relative `0xe87`. The destination
`2382:08e8` maps to file `0x27008` in overlay 2 and `0x2e098` in overlay 3.
Inspecting memory just before the relocation reads confirmed the function
prologue in overlay 3 in all three releases. The release comparison names
the 1.1 routine `find_opponent`. In 1.0, 172 of 175 relocated far-call
patterns into the code overlays land in overlapping ranges. These counts
come from the relocation table; they do not imply every path runs.

In 1.0 the palette path starts at load-relative `0x17c97`. The keyboard
handler at `0x158f` reads port `60h` and chains to the BIOS. DOS direct
console input (`INT 21h AH=06h`) consumes the resulting BIOS buffer,
including the second byte of an Alt command. The timer vector swap at
`0x1918b` precedes PIT writes to `43h` and `40h`. See the
[RTLink layout reference](https://github.com/Supermedo/prince-of-persia-2-windows/blob/main/recomp/image.py).

## Optional setup utility

The silent test needs no `SETUP.EXE`. The 1.0 and 1.1 utilities translate
after EXEPACK expansion. The 1.1 Linux runner opens the hardware menu
with the supplied `SETUP.CFG` and saved the speaker and MPU-401 settings
used above. IR is unverified.
