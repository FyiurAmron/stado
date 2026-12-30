#!/usr/bin/env python3
"""Exercise a statically translated INT 33h callback on a Linux terminal."""
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]


def main():
    scratch = ROOT / "build/tmp"
    scratch.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=scratch) as tmp:
        work = Path(tmp)
        obj, raw = work / "mouse.o", work / "mouse.bin"
        exe, runner = work / "MOUSE.EXE", work / "runner"
        subprocess.run(["as", "--32", Path(__file__).with_suffix(".s"), "-o", obj], check=True)
        subprocess.run(["ld", "-m", "elf_i386", "-Ttext", "0", "-e", "0", "--oformat", "binary",
                        obj, "-o", raw], check=True)
        code = raw.read_bytes()
        header = struct.pack("<14H", 0x5a4d, 32 + len(code), 1, 0, 2, 256, 65535,
                             0, 0x1000, 0, 0, 0, 28, 0)
        exe.write_bytes(header + bytes(4) + code)
        subprocess.run([ROOT / "tools/build.sh", "--backend", "sys", exe, runner], check=True)
        master, slave = pty.openpty()
        try:
            with subprocess.Popen([runner], cwd=work, stdin=slave, stdout=slave,
                                  stderr=subprocess.PIPE, env=dict(os.environ, TERM="xterm")) as p:
                try:
                    # The guest prints '!' only after it has installed the handler.
                    while p.poll() is None:
                        ready, _, _ = select.select([master, p.stderr], [], [], 5)
                        if not ready or p.stderr in ready:
                            break
                        if b"!" in os.read(master, 4096):
                            os.write(master, b"\x1b[<0;11;6M\x1b[<0;11;6m")
                            break
                    _, errors = p.communicate(timeout=5)
                    if p.returncode or errors:
                        raise ValueError(f"exit {p.returncode}: {errors!r}")
                finally:
                    if p.poll() is None:
                        p.kill()
        finally:
            os.close(master)
            os.close(slave)
    print("INT 33h callback, click, far return and handler exchange passed")


if __name__ == "__main__":
    main()
