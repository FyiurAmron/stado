#!/usr/bin/env python3
"""Verify signed short and near Jcc against x86 flag rules and DOSBox-X."""

import argparse
from itertools import product
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from harness import ROOT, SCRATCH, find_dosbox, run_dosbox


def probe():
    code = bytearray()
    expected = bytearray()
    for sf, of, zf, near in product((0, 1), repeat=4):
        flags = 0x202 | sf << 7 | of << 11 | zf << 6
        # JL, JGE, JLE, JG. POPF can set combinations that CMP cannot.
        conditions = (sf != of, sf == of, zf or sf != of, not zf and sf == of)
        for i, taken in enumerate(conditions):
            code += b"\xb8" + struct.pack("<H", flags) + b"\x50\x9d"  # MOV AX; PUSH AX; POPF
            code += b"\xb2\x31"  # MOV DL,'1'
            code += bytes([0x0f, 0x8c + i, 2, 0]) if near else bytes([0x7c + i, 2])
            code += b"\xb2\x30\xb4\x02\xcd\x21"  # MOV DL,'0'; write DL
            expected += b"1" if taken else b"0"
    code += b"\xb0\x00\xb4\x4c\xcd\x21"
    size = 32 + len(code)
    header = struct.pack("<14H", 0x5a4d, size % 512, (size + 511) // 512, 0, 2,
                         256, 65535, 0, 0x1000, 0, 0, 0, 28, 0)
    return header + bytes(4) + code, bytes(expected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dosbox-x", type=Path)
    try:
        reference = find_dosbox(parser.parse_args().dosbox_x)
    except ValueError as exc:
        parser.error(str(exc))
    SCRATCH.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        work = Path(tmp) / "work"
        work.mkdir()
        image, expected = probe()
        exe = work / "BRANCH.EXE"
        exe.write_bytes(image)
        native = Path(tmp) / "native"
        subprocess.run([ROOT / "tools/build.sh", exe, native], check=True)
        code, log, _, _ = run_dosbox(reference, work, exe.name)
        if code or log != expected:
            raise SystemExit(f"DOSBox-X exit {code}, expected {expected!r}, got {log!r}")
        result = subprocess.run([native], cwd=tmp, capture_output=True, timeout=5, check=True)
        if result.stdout != expected or result.stderr:
            raise SystemExit(f"expected {expected!r}, got {result.stdout!r}, {result.stderr!r}")
    print("Signed branches: all 64 cases matched x86 conditions and DOSBox-X")


if __name__ == "__main__":
    main()
