# stado - STAtic DOs recompiler

`stado` (pronounced *sta-doh*) is a static (no runtime inspection) DOS
(no Win32/Linux input binary support planned) recompiler
(i.e. binary-to-binary compiler).

It recompiles 16-bit real-mode DOS MZ and 32-bit DOS/4GW executables into native
x86-64 binaries for Linux and Windows by generating C that strictly matches
the disassembled input binary with a cut on the OS integration seam, and then
links a runtime for DOS and BIOS services on that seam. The final binary then
runs natively without a DOS emulator. Programs that check for the original
EXE at startup, such as Civilization, still need that file.

The main goal of `stado` is being a fast (Rust and C), performance-focused
(support for features added only as-needed) static recompiler for hot-path
executables used in other DOS reverse-engineering projects, e.g. compilers.

Full support of DOS/BIOS interface is not a goal. Any feature introducing
performance regressions for existing core corpus executables on Linux
with the `mini` backend will be rejected.

## Copyright and licensing

`stado` is licensed under [MIT license](LICENSE).

All files in `corpus/` are the property of their respective owners and are
used and provided for research purposes only.

If you're the copyright owner of any corpus file and wish to request its
removal, simply open a [GitHub issue](https://github.com/FyiurAmron/stado/issues)
with the relevant details.

## Targets and backends

| Target | Backend | Text output | Graphics | Mouse | PC speaker | PCM | MIDI |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Linux x64 | `mini` | ANSI terminal | None | None | None | None | None |
| Win x64 | `mini` | Win32 console | None | None | None | None | None |
| Linux x64 | `sys` | ANSI terminal | None | Terminal | Console/bell\* | ALSA | ALSA |
| Win x64 | `sys` | Win32 console | None | Console | Bell\* | WinMM | WinMM |
| Linux x64 | `sdl3` | SDL3 window | VGA+VBE | Window | Square wave\* | SDL3 | ALSA |
| Win x64 | `sdl3` | SDL3 window | VGA+VBE | Window | Square wave\* | SDL3 | WinMM |

\* including PWM support for sample playback

See [audio](docs/audio.md), [mouse](docs/mouse.md), [video](docs/video.md), [expanded memory](docs/memory.md) and [SDL3 settings](docs/config.md) configuration.

The target and backend are selected at compile time. Generated C is independent
of both.

## Build and run

Requires Linux x86-64, Bash, GNU coreutils, Rust 1.85+ with Cargo, and finally
Clang or GCC 15+ with `musttail` support for actual recompilation.

Additional requirements:

- Windows target on Linux: MinGW-w64 GCC 15+ and binutils.
- `mini`: no extra libraries.
- Linux `sys` and `sdl3`: `pkg-config` and ALSA development files
  (`libasound` >= 1.2, < 2). `sys` also uses POSIX threads.
- Windows `sys` and `sdl3`: WinMM (included with MinGW-w64 and Windows).
- `sdl3`: SDL >= 3.2, < 4. Use development files on Linux and matching
  MinGW-w64 headers, import library and DLL on Windows. Nuked OPL3 1.8
  is vendored at [267ec68](https://github.com/nukeykt/Nuked-OPL3/tree/267ec689abd2792469698a85bec1ebb4d57254ce).

From the repository root, run:

```sh
cargo fetch --locked
./tools/build.sh path/to/PROGRAM.EXE build/tmp/program
build/tmp/program
```

The default target is `linux` and the default backend is `mini`.

```sh
./tools/build.sh [--target linux|windows] [--backend mini|sys|sdl3] INPUT.EXE OUTPUT
```

Pass DOS arguments directly to the executable. Use DOS 8.3 filenames.
`C:` maps to the working directory. `D:` is read-only and defaults to the
original EXE directory on Linux and the native executable directory on
Windows. Set `TPC_DIR` to an absolute host path to override it. No sandboxing
is performed.

`tools/build.sh` writes generated C, the relocated image and
`manifest.tsv` to `OUTPUT.gen/`. Both the executable and generated sources
contain original program bytes. `CC` selects the Linux compiler, `WINCC`
selects the Windows cross-compiler and `STADO_OPT` sets the optimization
level (default `-O3`). Generated C files compile in parallel (up to 8 jobs
by default, limited by available CPUs). Set `STADO_JOBS=1` for serial
compilation or choose another positive job count. The translator uses Cargo's
release profile by default. Set `STADO_PROFILE=dev` for debugging.
If installed, `ccache` stores generated objects locally in `build/ccache/`.
Set `CCACHE_DISABLE=1` to bypass it.

## Translation

1. The Rust front end uses Capstone to decode instructions from the entry
   point and relocated far transfers. It follows direct branches and calls,
   then resolves known jump tables, callbacks and function pointers
   iteratively.
2. The generator applies MZ relocations, verifies the control-flow graph and
   emits C. MZ blocks can share a C function. Direct transfers use local
   jumps or tail calls.
   Returns and indirect transfers dispatch by guest `CS:IP`.
3. The runtime maintains x86 registers, flags and guest memory. Interrupts
   invoke native services or branch to installed guest handlers.

The translator expands EXEPACK programs with a 16-byte header at build time.
Microsoft LINK overlays can share a single load window. Runtime unpacking is
unsupported. Self-modifying code is limited to DOS/4GW `ADD` constants and
byte raster operations in graphics drivers (`MOV`, `AND`, `OR`, `XOR`).
Unsupported instructions and unresolved indirect sites stop generation.
Discovery can miss individual destinations. A transfer to an uncompiled
address or an unsupported runtime service prints registers and exits with
status 125.

## Tests

```sh
cargo test --offline --locked
tests/runtime/runtime.sh
python3 -B tests/translator/branches.py  # requires DOSBox-X
python3 -B tests/translator/ticks.py     # requires DOSBox-X
```

Platform and backend tests require no DOS executables. Windows tests use Wine.

```sh
tests/runtime/platform.sh linux mini
tests/runtime/platform.sh linux sys
tests/runtime/platform.sh linux sdl3
tests/runtime/platform.sh windows mini
tests/runtime/platform.sh windows sys
tests/runtime/platform.sh windows sdl3
```

See the [test corpus](corpus/README.md) for attached corpus checks and
performance benchmarks.
