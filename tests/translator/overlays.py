#!/usr/bin/env python3
"""Exercise Microsoft LINK overlay returns on Linux."""
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]


def mz(code, fixes, number=0):
    size = 64 + len(code)
    header = struct.pack("<14H", 0x5a4d, size % 512, (size + 511) // 512,
                         len(fixes), 4, 0x500, 0xffff, 0x300, 0x1000, 0, 0, 0, 28, number)
    for pos in fixes:
        header += struct.pack("<HH", pos, 0x100 if number else 0)
    return header.ljust(64, b"\0") + code


def recursive(depth):
    # Each call increments module-local data. Recursing into the active
    # overlay must preserve it. Check the last return record and restored SP.
    code = b"\xb9" + struct.pack("<H", depth)
    code += bytes.fromhex("cd3f010000 3d8000 750c 81fc0010 7506 b000 b44c cd21 b001 b44c cd21")
    code = code[:9] + struct.pack("<H", depth) + code[11:]
    body = bytes.fromhex("2eff061200 49 7405 cd3f010000 2ea11200 cb 0000 0000")
    return mz(code, []).ljust(512, b"\0") + mz(body, [0x14], 1)


def main():
    scratch = ROOT / "build/tmp"
    scratch.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=scratch) as tmp:
        work = Path(tmp)
        exe, runner = work / "MAIN.EXE", work / "runner"
        def run(status, message=b"", **env):
            result = subprocess.run([runner], cwd=work, capture_output=True, timeout=5,
                                    env={**os.environ, **env})
            if (result.returncode != status or message not in result.stderr
                    or (not message and result.stderr)):
                raise ValueError(f"exit {result.returncode} (expected {status}): {result.stderr!r}")

        for depth in (1, 128, 129, 512):
            exe.write_bytes(recursive(depth))
            subprocess.run([ROOT / "tools/build.sh", exe, runner], check=True)
            run(0)
    print("LINK recursion and return stack passed")


if __name__ == "__main__":
    main()
