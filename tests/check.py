#!/usr/bin/env python3
"""Compare TPC.EXE under DOSBox-X with OUTPUT built from OUTDIR.

Use --control TPC.EXE to repeat stock only. Run audit.py separately for
static checks; this test rejects traps on executed paths, including errors.
"""

import argparse
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter
from runner import command


ROOT = Path(__file__).resolve().parents[1]
SCRATCH = ROOT / "build/tmp/static-check"
STAMP = 946684800  # DOS date 2000-01-01 at midnight UTC


def load_case():
    # Split the work to fit TPC's statement buffer and 64 KiB code segment.
    body = "".join(f"x := x xor {i};\n" for i in range(1000))
    source = "program Load; var x: Integer;\n"
    source += "".join(f"procedure P{n}; begin\n{body}end;\n" for n in range(4))
    source += "begin x := 0; P0; P1; P2; P3; WriteLn(x) end.\n"
    return "load", ["LOAD.PAS"], {"LOAD.PAS": source.encode("ascii")}, {"LOAD.EXE"}


def cases(tp55, fixtures, selected):
    """Yield name, command tail, input sources and required output names."""
    yield "program", ["HELLO.PAS"], {
        "HELLO.PAS": b"program Hello;\nbegin\n  WriteLn('Hello')\nend.\n",
    }, {"HELLO.EXE"}
    yield "syntax", ["BAD.PAS"], {
        "BAD.PAS": b"program Bad;\nbegin\n  WriteLn(1 + );\nend.\n",
    }, set()
    unit = b"""unit MathU;
interface
function Twice(x: Integer): Integer;
implementation
function Twice(x: Integer): Integer;
begin Twice := x * 2 end;
end.
"""
    yield "unit", ["MATHU.PAS"], {"MATHU.PAS": unit}, {"MATHU.TPU"}
    yield "make", ["/M", "/GD", "APP.PAS"], {
        "MATHU.PAS": unit,
        "PRINTU.PAS": b"""unit PrintU;
interface
procedure Show(x: Integer);
implementation
uses MathU;
procedure Show(x: Integer);
begin WriteLn(Twice(x)) end;
end.
""",
        "APP.PAS": b"program App;\nuses PrintU;\nbegin Show(21) end.\n",
    }, {"APP.EXE", "APP.MAP", "MATHU.TPU", "PRINTU.TPU"}

    yield load_case()
    if fixtures is None:
        return
    # A1, A5, A6 and BU use language features absent from TP 5.5.
    for i in ((2, 3, 4, 8) if tp55 else range(1, 9)):
        name = f"A{i}"
        if selected and selected != name:
            continue
        main = name + ".PAS"
        sources = {main: (fixtures / "large" / main).read_bytes()}
        outputs = {name + ".EXE", name + ".MAP"}
        if i in (7, 8):
            dep = "BU" if i == 7 else "CU"
            source = dep + ".PAS"
            sources[source] = (fixtures / "units" / source).read_bytes()
            outputs.add(dep + ".TPU")
        yield name, ["/M", "/GD", main], sources, outputs


def find_dosbox(path=None):
    reference = path or os.getenv("DOSBOX_X") or shutil.which("dosbox-x")
    if not reference:
        raise ValueError("install dosbox-x on PATH, supply --dosbox-x PATH or set DOSBOX_X")
    reference = Path(reference).resolve()
    if not reference.is_file() or not os.access(reference, os.X_OK):
        raise ValueError(f"expected a DOSBox-X executable at {reference}")
    return reference


def run_dosbox(runner, work, command):
    # DOSBox-X reports its own status to the host. Capture the guest ERRORLEVEL
    # before any other DOS command; only 0 and 1 are valid for these cases.
    batch = f"""@echo off
{command} >GUEST.LOG
if errorlevel 2 goto failed
if errorlevel 1 goto error
echo 0>EXIT.TXT
goto done
:error
echo 1>EXIT.TXT
goto done
:failed
echo unexpected>EXIT.TXT
:done
exit
"""
    home = work.parent
    script, log, status = (work / name for name in ("RUN.BAT", "GUEST.LOG", "EXIT.TXT"))
    script.write_bytes(batch.replace("\n", "\r\n").encode("ascii"))
    env = dict(TZ="UTC", LC_ALL="C", HOME=str(home), TMPDIR=str(home),
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    args = [runner, "-defaultconf", "-defaultmapper", "-fastlaunch", "-silent",
            "-set", "cpu cycles=30000", "-c", f"mount c {work.name}", "-c", "c:", "-c", "RUN.BAT"]
    start = perf_counter()
    proc = subprocess.run(args, cwd=home, env=env, stdin=subprocess.DEVNULL,
                          capture_output=True, timeout=15)
    ms = 1000 * (perf_counter() - start)
    if proc.returncode or not log.is_file() or not status.is_file():
        raise ValueError(f"DOSBox-X failed (host exit {proc.returncode}): {proc.stderr[-1500:]!r}")
    level = status.read_bytes().strip()
    if level not in (b"0", b"1"):
        raise ValueError(f"unexpected DOS ERRORLEVEL: {level!r}, log={log.read_bytes()!r}")
    return int(level), log.read_bytes(), ms, {script, log, status}


def run(runner, compiler, case, stock, wine=False):
    name, args, sources, outputs = case
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        work = Path(tmp) / "work"
        work.mkdir()
        shutil.copyfile(compiler.with_name("TURBO.TPL"), work / "TURBO.TPL")
        if stock:
            shutil.copyfile(compiler, work / "TPC.EXE")
        for filename, data in sources.items():
            (work / filename).write_bytes(data.replace(b"\r\n", b"\n").replace(b"\n", b"\r\n"))
        inputs = set(work.iterdir())
        # TPC embeds the source mtime in TPUs. Never mask output bytes.
        for path in inputs:
            os.utime(path, (STAMP, STAMP))
        if stock:
            code, log, ms, artifacts = run_dosbox(runner, work, "TPC.EXE " + " ".join(args))
            inputs.update(artifacts)
        else:
            env = {"TZ": "UTC", "LC_ALL": "C", "TPC_DIR": str(work), "TMPDIR": tmp}
            cmd = command(runner, env, wine)
            if wine:
                env["TPC_DIR"] = "Z:" + str(work).replace("/", "\\")
            start = perf_counter()
            proc = subprocess.run([*cmd, *args], cwd=work, env=env, stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=15)
            ms = 1000 * (perf_counter() - start)
            code, log = proc.returncode, proc.stdout
            if proc.stderr:
                raise ValueError(f"{runner}: exit {code}, stderr={proc.stderr!r}")
        created = set(work.iterdir()) - inputs
        files = {path.name.upper(): path.read_bytes() for path in created}

    invalid = name == "syntax"
    if (code != int(invalid) or b"untranslated" in log.lower()
            or files.keys() != outputs or len(files) != len(created) or not all(files.values())
            or not log.startswith(b"Turbo Pascal")
            or (b"Error 42:" if invalid else b" bytes code, ") not in log):
        raise ValueError(f"{runner}: exit {code}, files={sorted(files)}, stdout={log!r}")
    if not invalid:
        # Only transient progress redraws and the optional elapsed time vary.
        # Preserve CRLF-terminated summaries and the full syntax diagnostic.
        log = re.sub(rb"[A-Z0-9]+\.PAS\(\d+\)\r(?!\n)", b"", log)
        log = re.sub(rb"(?<= lines, )\d+\.\d+ seconds, ", b"", log)
    return {"stdout": log, **files}, ms


def compare(expected, actual):
    for name, data in expected.items():
        other = actual[name]
        if data == other:
            continue
        if name == "stdout":
            raise ValueError(f"expected stdout={data!r}, got {other!r}")
        pos = next((i for i, pair in enumerate(zip(data, other)) if pair[0] != pair[1]),
                   min(len(data), len(other)))
        raise ValueError(f"{name} differs at 0x{pos:x}: "
                         f"expected {data[pos:pos+8].hex()} ({len(data)} bytes), "
                         f"got {other[pos:pos+8].hex()} ({len(other)} bytes)")


def check(reference, native, compiler, case, repeat, wine=False):
    samples = ([], [])
    expected = None
    for i in range(repeat):
        # Alternate order to distribute cache effects. Check every timed run.
        for side in (i % 2, 1 - i % 2):
            stock = side == 0 or native is None
            result, ms = run(reference if stock else native, compiler, case, stock, wine)
            samples[side].append(ms)
            if expected is None:
                expected = result
            else:
                compare(expected, result)
    return tuple(map(median, samples))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("compiler", metavar="TPC.EXE", type=Path)
    parser.add_argument("output", metavar="OUTPUT", type=Path, nargs="?")
    parser.add_argument("outdir", metavar="OUTDIR", type=Path, nargs="?")
    parser.add_argument("--fixtures", type=Path, help="optional directory with large/ and units/")
    parser.add_argument("--dosbox-x", type=Path, help="DOSBox-X executable (default: DOSBOX_X or PATH)")
    parser.add_argument("--case", help="program, syntax, unit, make, load or A1 through A8")
    parser.add_argument("--control", action="store_true", help="compare two stock runs only")
    parser.add_argument("--wine", action="store_true", help="run a Windows OUTPUT under Wine")
    parser.add_argument("--repeat", type=int, default=3, help="pairs per case (default: 3)")
    opts = parser.parse_args()
    if opts.repeat < 1:
        parser.error("--repeat must be positive")
    SCRATCH.mkdir(parents=True, exist_ok=True)
    try:
        reference = find_dosbox(opts.dosbox_x)
    except ValueError as exc:
        parser.error(str(exc))
    compiler = opts.compiler.resolve()
    if not compiler.is_file():
        parser.error(f"missing compiler {compiler}")
    native = None
    if opts.control:
        if opts.output or opts.outdir:
            parser.error("--control takes only TPC.EXE")
    else:
        if not opts.output or not opts.outdir:
            parser.error("provide OUTPUT and OUTDIR or explicitly select --control")
        native = opts.output.resolve()
        if not native.is_file() or native.samefile(reference):
            parser.error(f"expected a separate static executable at {native}")
        if not (opts.outdir / "manifest.tsv").is_file():
            parser.error(f"missing generator manifest in {opts.outdir}")
    tp55 = b"Turbo Pascal Version 5.5" in compiler.read_bytes()
    tests = [case for case in cases(tp55, opts.fixtures, opts.case) if not opts.case or case[0] == opts.case]
    if not tests:
        parser.error(f"unknown or unsupported case for {compiler}: {opts.case}")
    label = "control" if opts.control else "wine" if opts.wine else "static"
    print(f"{opts.repeat} pairs per case; median subprocess wall time (ms), staging excluded")
    for case in tests:
        try:
            ref, test = check(reference, native, compiler, case, opts.repeat, opts.wine)
        except (OSError, ValueError, subprocess.TimeoutExpired) as exc:
            raise SystemExit(f"{compiler} {case[0]}: {exc}") from exc
        print(f"{compiler.parent.name} {case[0]}: matched; DOSBox-X={ref:.3f} {label}={test:.3f}",
              flush=True)


if __name__ == "__main__":
    main()
