#!/usr/bin/env python3
"""Build, profile or compare Linux mini runners on the same host."""

import argparse
import os
from pathlib import Path
from statistics import median
import subprocess
from tempfile import mkdtemp

from check import ROOT, SCRATCH, compare, load_case, run


def benchmark(compiler, before, after):
    case = load_case()
    runners = (before, after)
    if before.samefile(after):
        raise ValueError(f"{before} and {after} are the same runner")
    # Warm both binaries. Staging and output checks are outside run's timer.
    expected, _ = run(before, compiler, case, False)
    compare(expected, run(after, compiler, case, False)[0])
    samples = ([], [])
    for i in range(20):
        for side in (i % 2, 1 - i % 2):
            output, ms = run(runners[side], compiler, case, False)
            compare(expected, output)
            samples[side].append(ms)
    return samples


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("build").add_argument("directory", type=Path)
    profile = commands.add_parser("profile", help="profile the load case with Valgrind Callgrind")
    profile.add_argument("directory", type=Path, help="directory produced by build")
    diff = commands.add_parser("compare")
    diff.add_argument("before", type=Path)
    diff.add_argument("after", type=Path)
    args = parser.parse_args()
    SCRATCH.mkdir(parents=True, exist_ok=True)
    targets = sorted((ROOT / "corpus/core").glob("*/README.md"))
    if not targets:
        parser.error("no core targets")
    failed = []
    if args.action == "profile":
        profiles = Path(mkdtemp(prefix="callgrind.", dir=SCRATCH)).resolve()
    for target in targets:
        name = target.parent.name
        directory = Path(os.getenv(f"{name.upper()}_DIR", target.parent / "bin")).resolve()
        compiler = directory / "TPC.EXE"
        if not compiler.is_file() or not (directory / "TURBO.TPL").is_file():
            parser.error(f"{name}: need TPC.EXE and TURBO.TPL in {directory}")
        if args.action == "build":
            command = [ROOT / "tools/build.sh", compiler, args.directory / name]
            subprocess.run(command, check=True)
            continue
        if args.action == "profile":
            runner = args.directory.resolve() / name
            case = load_case()
            expected, _ = run(runner, compiler, case, False)
            report = profiles / name
            output, _ = run(runner, compiler, case, False, callgrind=report)
            compare(expected, output)
            print(f"{name}: callgrind_annotate {report}", flush=True)
            continue
        old, new = benchmark(compiler, args.before.resolve() / name,
                             args.after.resolve() / name)
        slower = sum(b > a for a, b in zip(old, new))
        change = median(b / a - 1 for a, b in zip(old, new))
        print(f"{name}: {median(old):.3f} -> {median(new):.3f} ms; "
              f"paired median {change:+.2%}, slower in {slower}/20", flush=True)
        # One-sided sign test: P(X >= 16 | n=20, p=0.5) = 0.00591.
        if slower >= 16:
            failed.append(name)
    if failed:
        raise SystemExit("runtime regression: " + ", ".join(failed))


if __name__ == "__main__":
    main()
