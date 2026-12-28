# stado - STAtic DOs recompiler

`stado` (pronounced *sta-doh*) is a static (no runtime inspection) DOS
(no Win32/Linux input binary support planned) recompiler
(i.e. binary-to-binary compiler).

It recompiles 16-bit real-mode DOS MZ executables into native x86-64 binaries
for Linux and Windows by generating C that strictly matches
the disassembled input binary with a cut on the OS integration seam, and then
links a runtime for DOS and BIOS services on that seam. The final binary then
runs natively without the original EXE, without any DOS emulator etc.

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

## Compatibility

`stado` targets mainly command-line and text-mode programs used on hot paths
of other projects. Currently, it supports integer and string operations,
segmented memory, DOS files and directories, memory allocation, clocks, keyboard
input and 80x25 color text output.

Code must be discoverable before execution. Self-modifying code, runtime
unpacking and overlays are unsupported. Programs that use x87 arithmetic,
graphics modes or other hardware services will require additional support.

## Targets and backends

| Target | Backend | Text output | PC speaker | PCM | MIDI |
| --- | --- | --- | --- | --- | --- |
| Linux x64 | `mini` | ANSI terminal | None | None | None |
| Win x64 | `mini` | Win32 console | None | None | None |
| Linux x64 | `sys` | ANSI terminal | Console/bell | ALSA | ALSA |
| Win x64 | `sys` | Win32 console | Bell | WinMM | WinMM |
| Linux x64 | `sdl3` | SDL3 window | Square wave | SDL3 | ALSA |
| Win x64 | `sdl3` | SDL3 window | Square wave | SDL3 | WinMM |

See [audio](docs/audio.md) configuration.

The target and backend are selected at compile time. Generated C is independent
of both. The runtime consists of a common library implementing DOS and BIOS
semantics and interchangeable backend libraries with the same interface.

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
./build.sh path/to/PROGRAM.EXE build/tmp/program
build/tmp/program
```

The default target is `linux` and the default backend is `mini`.

```sh
./build.sh [--target linux|windows] [--backend mini|sys|sdl3] INPUT.EXE OUTPUT
```

Pass DOS arguments directly to the executable. Use DOS 8.3 filenames.
`C:` maps to the working directory. `D:` is read-only and defaults to the
original EXE directory on Linux and the native executable directory on
Windows. Set `TPC_DIR` to an absolute host path to override it. No sandboxing
is performed.

`build.sh` writes generated C, the relocated image and
`manifest.tsv` to `OUTPUT.gen/`. Both the executable and generated sources
contain original program bytes. `CC` selects the Linux compiler, `WINCC`
selects the Windows cross-compiler and `STADO_OPT` sets the optimization
level (default `-O3`).

## Translation

1. The Rust front end uses Capstone to decode instructions from the entry
   point and relocated far transfers. It follows direct branches and calls,
   then resolves known jump tables, callbacks and function pointers
   iteratively.
2. The generator applies MZ relocations, verifies the control-flow graph and
   emits one C function per basic block. Direct transfers become tail calls.
   Returns and indirect transfers dispatch by guest `CS:IP`.
3. The runtime maintains x86 registers, flags and guest memory. Interrupts
   invoke native services or branch to installed guest handlers.

Unsupported instructions and unresolved indirect sites stop generation.
Discovery can miss individual destinations. A transfer to an uncompiled
address or an unsupported runtime service prints registers and exits with
status 125.

## Tests

```sh
cargo test --offline --locked
tests/runtime.sh
python3 -B tests/branches.py  # requires DOSBox-X
```

Platform and backend tests require no DOS executables. Windows tests use Wine.

```sh
tests/platform.sh linux mini
tests/platform.sh linux sys
tests/platform.sh linux sdl3
tests/platform.sh windows mini
tests/platform.sh windows sys
tests/platform.sh windows sdl3
```

See the [test corpus](corpus/README.md) for attached corpus checks and
performance benchmarks.
