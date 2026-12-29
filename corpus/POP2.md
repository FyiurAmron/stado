# Prince of Persia 2: The Shadow and the Flame

All three English DOS releases reach the rooftops and save in DOSBox-X.
On Linux, `mini`, `sys` and `sdl3` all stop during translation of
`PRINCE.EXE`. The first rejected far call goes into a memory range shared
by two RTLink/Plus overlays. No game runner is produced. Keep this probe
outside `corpus/ext` while the [corpus build](../tools/build_corpus.sh)
requires every executable to translate.

| Release | EXE bytes | MZ end (exclusive) | Entry CS:IP | `target … outside load module` |
| --- | ---: | ---: | --- | --- |
| Initial (IR) | 290,415 | `0x2543d` | `2203:0678` | `2344:08f0` |
| 1.0 | 292,865 | `0x25a15` | `223e:0678` | `2382:08e8` |
| 1.1 | 259,583 | `0x271ab` | `220e:0678` | `251b:08e8` |

## Reproduce

Use an original `PRINCE.EXE` with uppercase filenames. The
[probe](../tests/corpus/pop2.py) checks SHA-256 against the three known
images. Some IR and 1.0 distributions name the original `UNCRKD.EXE`;
check the hash before staging it as `PRINCE.EXE` in a separate directory.
See the [release comparison](https://github.com/ToolAssisted-run/SDLPoP2/blob/master/docs/VERSIONS.md).

```text
IR   bb8e9a3f3d648df6033557671aecb9e372de48c0af19e1feb76780afb1b01756
1.0  17d0ddcbe66bea2652aa566d0cf8dba631d8e14e7838257aa268793f1f742f26
1.1  c92298b62fc04fe66a0270fbaf082d7d7a5e37d0b5b7ed5adafccd43b26a67d7
```

From the repository root, for one installation at a time:

```sh
game=/path/to/pop2
cargo build --locked --bin stado
python3 -B tests/corpus/pop2.py "$game" --stado build/cargo/debug/stado
python3 -B tests/corpus/pop2.py "$game" --reference
```

With just the directory, the probe inspects the MZ, overlay descriptors,
relocations and call sites. `--stado` checks the exact diagnostic with the
complete file and with only the declared MZ. It also checks the unpacker
manifest if the matching `SETUP.EXE` is present. To see the failure in
the build, run `./tools/build.sh --backend sdl3 "$game/PRINCE.EXE" build/tmp/prince`.
Changing the backend leaves the diagnostic unchanged.

`--reference` needs GNU `as` and `ld` for x86 and DOSBox-X (`dosbox-x` on
`PATH` or `DOSBOX_X`; tested with 2024.03.01). It checks the release's
`PRINCE.DAT`, `KID.DAT`, `SEQUENCE.DAT`, `NIS.DAT`, `ROOFTOPS.DAT` and
`GUARD.DAT`. Versions 1.0 and 1.1 share these files. Each session uses a
fresh copy under `build/tmp`, a zeroed 32-byte `CONFIG.DAT` and empty DAT
indexes for `IBMSND.DAT` and `NISIBM.DAT`. `PRINCE NOLOADSOUND NOSOUNDS`
still opens both archives. Existing settings and saves stay untouched.

The [DOS fixture](../tests/corpus/pop2.s) sends scan codes on guest timer
ticks and records DOS seeks and save transfers. The first run skips the
intro and saves twice with Alt-G, naming the slots `ab` and `c`. All three
releases write the same 19,498-byte `PRINCE.SAV`: a 252-byte header and
two identical 9,623-byte records. The second run selects `c` with Alt-L,
Tab, Enter. The game seeks to byte 9,875, reads the record and writes it
back unchanged. Alt-Q exits with DOS status 0 in both runs. The load test
ends at the manual-symbol prompt; it does not verify resumed play.

## What blocks translation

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
   back to its relocation table. The [runtime](../src/runtime/common/loader.c)
   supplies `D:\TPC.EXE` in the default environment. [`--join`](../docs/join.md)
   replaces the process and disallows opening registered images. Embed
   the overlay data or provide equivalent loader operations.
3. **Track which code occupies each address.** The ten-byte gates at
   `CS:0cbd` call `CS:0558`, then jump far. The word following each jump
   selects a zero-based descriptor index. There are 36 gates in IR and 40
   in each later version. The loader evicts overlapping ranges, marks the
   selected descriptor loaded (flag `02h`) and follows the dependency at
   `+0x0c` where present: overlays 8 and 9 also need index 5 (overlay 7).
   [Discovery](../src/translator/discover.rs) and dispatch need to retain
   overlay identity across direct calls, indirect transfers and returns.
4. **Expand compressed code in 1.1.** IR and 1.0 store all 15 code
   overlays raw. In 1.1, overlays 2–15 have flag `20h` set and start with
   `b5 9c`. The manager calls `22f2:1296` at `CS:034e` before relocation.
   Overlay 16 is still raw. Across the 15 code overlays, 67,632 stored
   bytes expand to 107,856 bytes with 2,577 fixups.

Both DOS sessions select **17, 2, 3, 4, 12** in that order. Overlay 3
replaces 2 at the first paragraph beyond the resident image. Eight
relocated resident far calls reference the rejected address in each
release. In 1.0 the first is at load-relative `0xe87`. The destination
`2382:08e8` maps to file `0x27008` in overlay 2 and `0x2e098` in overlay 3.
Inspecting memory just before the relocation reads confirmed the function
prologue in overlay 3 in all three releases. The release comparison names
the 1.1 routine `find_opponent`. In 1.0, 172 of 175 relocated far-call
patterns into the code overlays land in overlapping ranges. These counts
come from the relocation table; they do not imply every path runs.

A separate experiment mapped overlays 3, 4, 12 and 17 at their link
segments, merged their fixups with the MZ table and filled gaps with zero.
Static discovery walked into the start of the data overlay and rejected
`2dc2:09d0` (IR) and `2dfe:0a10` (1.0). A single snapshot cannot represent
the other occupants required by the gates. Mapping only overlay 2 or 3
alongside the IR resident image also exposed an out-of-range slice in
[indirect call discovery](../src/translator/indirect.rs#L1131). The
original executables all produce the diagnostics in the first table.

Start with the silent 1.0 test on `sdl3`. Check VGA mode 13h and the
`INT 10h AX=1012h` palette call at load-relative `0x17c97` onward, the
keyboard handler at `0x158f` (port `60h` and a chained far call), and
the timer vector swap at `0x1918b` followed by PIT writes to `43h` and
`40h`. These paths remain untested natively. See the
[RTLink layout reference](https://github.com/Supermedo/prince-of-persia-2-windows/blob/main/recomp/image.py).

## Optional setup utility

`SETUP.EXE` is unnecessary for the silent test. Its EXEPACK stub copies
itself and executes `RETF` into the copy. All three Linux backends exit
125 with `unknown indirect destination`. The last column is from a
separate offline expansion of each stub and its relocation table.

| Release | Instructions translated | Runner trap CS:IP | First invalid instruction after expansion |
| --- | ---: | --- | --- |
| IR | 17 | `21df:0032` | `0a76:6ef1` |
| 1.0 | 18 | `233b:0034` | `0000:4dc1` |
| 1.1 | 17 | `21ef:0032` | `0a8b:6e9b` |

```sh
for backend in mini sys sdl3; do
    out="build/tmp/pop2-setup-$backend"
    ./tools/build.sh --backend "$backend" "$game/SETUP.EXE" "$out"
    python3 -B tests/corpus/pop2.py "$game" --setup-runner "$out"
done
```
