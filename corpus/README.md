# DOS test corpus

`core/` contains performance-critical programs. `ext/` contains additional
compatibility targets. Each target directory has a `README.md` listing the
required files and any test overrides. Per-item tests sit beside the README.
Put executables and data in `bin/`. Shared checks live in `tests/corpus/`.

## Core runtime benchmark (Linux, `mini`)

Only Linux `mini` builds of core programs must pass this performance check.
Changes to shared code and support for `ext/` programs are subject to it.

Use the same host, compiler, flags and DOS inputs for both builds. Run from
the repository root on an idle machine:

```sh
export CC=gcc STADO_OPT=-O3
python3 -B tests/corpus/bench.py build build/tmp/before
# Apply the change.
python3 -B tests/corpus/bench.py build build/tmp/after
python3 -B tests/corpus/bench.py compare build/tmp/before build/tmp/after
```

Each native TPC compiles 4,000 assignments. Only runner wall time counts.
After warmup, the test alternates execution order, checks output bytes and
reports paired timings per compiler. It fails if any candidate is slower
in at least 16 of 20 pairs (one-sided sign test). Investigate smaller
consistent slowdowns too. Use `check.py --case load` to verify against DOSBox-X.

## Compiler checks

From the repository root, for example with Turbo Pascal 7.0:

```sh
exe="${TP70_DIR:-corpus/core/tp70/bin}/TPC.EXE"
out=build/tmp/tp70/tpc
./tools/build.sh "$exe" "$out"
python3 tests/corpus/check.py "$exe" "$out" "$out.gen"
python3 tests/corpus/audit.py "$exe" "$out" "$out.gen"
python3 tests/corpus/mutation.py "$exe" "$out" "$out.gen"
```

To check a Windows runner under Wine:

```sh
exe="${TP70_DIR:-corpus/core/tp70/bin}/TPC.EXE"
out=build/tmp/tp70/tpc.exe
./tools/build.sh --target windows "$exe" "$out"
python3 -B tests/corpus/check.py --wine "$exe" "$out" "$out.gen"
```

Use `--backend sdl3` to check the SDL3 backend on either target.
`audit.py` applies to Linux `mini` executables only.

`check.py` compares exit status, diagnostics and output bytes with TPC under
DOSBox-X (`dosbox-x` on `PATH` or `DOSBOX_X`). `audit.py` checks the linked
ELF with GNU binutils. `mutation.py` checks the manifest against a separate
disassembly using Python Capstone 5.

To check relocation and indirect target discovery across all three versions:

```sh
cargo test --offline --locked -- --ignored
```
