# Doom shareware 1.9 compatibility

The [external corpus target](README.md) builds a native x86-64
runner from the DOS/4GW Linear Executable (LE). On Linux with
SDL3, all three silent timedemos matched the DOSBox-X game-tic counts.
The runner reads the WAD and can run without the DOS executable or a DOS
emulator.

## Reproduce

`DOOM.EXE` has 709,905 bytes, SHA-256
`b8020523561a5ad9706e009a52d61c578f37faafd85ac471962308406292ce27`.
Copy `DOOM1.WAD` (4,196,020 bytes, CRC32 `162b696a`) here. From the
repository root, with SDL3 and the usual build dependencies:

```sh
CC=gcc-15 ./tools/build_linux.sh DOOM
python3 -B tests/corpus/doom.py --native build/linux/DOOM/DOOM
```

To inspect the image independently, install Python Capstone 5. The reference
run also needs DOSBox-X (`dosbox-x` on `PATH` or `DOSBOX_X`).

```sh
python3 -B tests/corpus/doom.py --stado build/cargo/debug/stado
python3 -B tests/corpus/doom.py --reference
```

Each run gets a fresh working directory. The native check uses SDL's dummy
drivers and places only the WAD in the guest directory. Doom reports timing
through `I_Error` and exits with status 1. The probe checks both the exit
status and the game-tic count; real tics depend on host speed.

| `-nosound -timedemo` | DOSBox-X | Native Linux, SDL3 |
| --- | ---: | ---: |
| `demo1` | 5,026 | 5,026 |
| `demo2` | 3,836 | 3,836 |
| `demo3` | 2,134 | 2,134 |

### Keyboard and mouse recording and replay

```sh
CC=gcc-15 python3 -B tests/corpus/doom.py \
    --native build/linux/DOOM/DOOM --record --reference
```

`--record` needs a Linux runner linked against shared SDL3, a C compiler
and `pkg-config` for SDL3. The [fixture](../../../tests/corpus/doom.c) uses
`LD_PRELOAD` to observe texture uploads and send SDL keyboard and mouse events.
It starts E1M1 with `-nosound -warp 1 1 -skill 3 -record MOVE`, leaving
mouse detection enabled. `STADO_MOUSE_GRAB=1` keeps the dummy pointer's
initial position from turning the player. Before moving, the test checks
the first 80 rows of the 320×200 view against DOSBox-X: FNV-1a `556d07ba`
over RGB bytes shifted right two bits to VGA precision. The lower rows
include animation. The view must change on moving forward and turning.
The game's recording must show forward motion, a right turn and firing
from the keyboard, then backward motion, a left turn and firing from the
mouse. The test replays the demo with the native runner and, with
`--reference`, DOSBox-X. The length depends on event timing; each replay
must report the recorded tic count.

Separate X11 keyboard tests produced 197 tics under DOSBox-X, 180 with
the native runner and `-nomouse`, and 303 with native mouse detection.
Native X11 mouse tests produced 292 tics with capture and 295 without it.
Both runners replayed all five recordings at their original lengths.
One complete opening frame also matched at VGA precision. Sound, networking
and full playthroughs remain unverified. Separate
DOSBox-X `-nomusic -warp 1 N` startup checks reached graphics on all nine maps.

## What stado loads

The [LE loader](../../../src/translator/le.rs) follows the BW header at `0xf2a4`
to the second MZ at `0x25214` and its LE header at `0x27acc`. It maps 108
pages starting at `0x42014` and zero-fills the rest of the virtual objects.
Object 2 is a 25-byte 16-bit interrupt stub. Seven fixups span pages and
occur twice: 12,104 records give 12,097 writes. Internal offset fixups
write the target base plus the target offset, truncated to the source width.

For static analysis, stado uses the preferred bases `0x10000`, `0x60000`
and `0x70000`. The entry is object 1 offset `0x40b48` (file `0x82b5c`),
and the declared stack top is object 3 offset `0x85e10`. Actual placement
and startup state depend on the extender. In a DOSBox-X entry trace the
bases were `0x1b8000`, `0x1fe000` and `0x1ff000`, and the word at object 2
offset `0xf` held `0xe002` for target 2:2. CS was `0170`, DS and SS were
`0178`, ES was `0028` and ESP was `0x284df0`, 32 bytes below the stack top.

`--stado` compares the LE layout, fixup counts and direct walk with an
independent Python probe. Truncating the EXE to its 62,116-byte outer MZ
still gives the loader's 8 dynamic code sites, 25 unresolved indirect
transfers and 56 unsupported instructions.

## Native translation

The direct walk finds 33,456 instructions, 81 indirect calls, nine indirect
jumps, 42 `INT 21h` sites and four `INT 31h` sites. For execution stado moves
the objects up together by 1 MiB to leave room for conventional memory and
VGA. It reapplies the dword fixups and reserves 32 bytes below the stack top.
The [translator](../../../src/translator/le/native.rs) follows relocated switch
tables, address-taken functions and 17 interrupt handlers. The expanded
graph has 72,618 instructions and 154 resolved indirect transfers. `--stado`
checks the manifest for missing destinations and untranslated instructions.

The translator emits native C blocks with enforced tail calls. Switches
check the table offset and destination. Mutable callback fields can use
a conservative set of relocated code addresses; calls outside the verified
set trap. Near returns must name a call continuation. The Watcom interrupt
helper uses a verified table of 256 `INT`/`RET` stubs. A saved host block
resumes only after the guest `IRETD` frame passes validation.

Six stores patch the immediate operand of `ADD EBP, imm32` at object 1
offsets `1bdfc`, `1be09`, `1c024`, `1c03e`, `1c294` and `1c2ae` (hex).
The generated blocks read these fields as mutable data. The loader also
allows a verified selector save in a data word embedded in the code object.
Other writes to executable objects trap. Unchained planar writes at
`0xa0000` and page flips go through the existing VGA implementation.

The [protected-mode runtime](../../../src/runtime/le.c) implements the subset of
DOS, BIOS and DPMI services needed here, including flat file buffers, memory
allocation and protected interrupt vectors. DPMI `0300h` supports a
register-only `INT 33h` frame with no stack arguments. The built-in mouse
driver leaves the optional SWIFT inquiry unclaimed. The runtime defers
nested IRQs. The default 16 MiB memory setting gives Doom an 8 MiB zone. Set
`STADO_LE_MEMORY_MB` to a whole number from 1 through 4096 to change the
linear memory ceiling. Imported LE modules, other page and fixup formats,
arbitrary self-modification, real-mode code execution and `--join` with
LE inputs remain unsupported.

An original synthetic LE exercises the loader, native blocks and rejection
paths without game files. It requires GNU `as`, `objcopy` and `objdump`:

```sh
CC=gcc-15 cargo test --offline --locked
CC=gcc-15 python3 -B tests/translator/le.py
```

The five LZEXE-packed utilities are separate targets. Each translated only
16 instructions and trapped with status 125 on launch. After offline
unpacking, unresolved indirect transfers remained in `DM` (2), `DWANGO` (1),
`IPXSETUP` (35), `SERSETUP` (30) and `SETUP` (2).
