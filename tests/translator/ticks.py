#!/usr/bin/env python3
"""Check that timer ticks reach a DOS program that waits for a key.

Its INT 1Ch handler stores a key in the BIOS buffer on the second tick of each
wait, so a read that holds up interrupts never ends. Compare with DOSBox-X."""

import argparse
import os
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from harness import ROOT, SCRATCH, find_dosbox, run_dosbox

STORE, HANDLER, COUNT, NEXT, KEYS, OLD, RESULT = 0x100, 0x120, 0x150, 0x152, 0x154, 0x160, 0x170
# AX, interrupt, IF of the caller, key. 0C07h drops a key typed ahead, but must
# keep the one that arrives while it waits.
READS = [
    (0x0000, 0x16, 1, 0x1E61),
    (0x1000, 0x16, 0, 0x3062),
    (0x0700, 0x21, 1, 0x2E63),
    (0x0C07, 0x21, 1, 0x2064),
    (0x0700, 0x21, 0, 0x1265),
]


def probe():
    def word(value):
        return struct.pack("<H", value & 0xFFFF)

    def store(at):  # CALL store
        return b"\xe8" + word(STORE - at - 3)

    main = bytearray(b"\xb8\x1c\x35\xcd\x21")  # get vector 1Ch
    main += b"\x2e\x89\x1e" + word(OLD) + b"\x2e\x8c\x06" + word(OLD + 2)
    main += b"\x0e\x1f\xba" + word(HANDLER) + b"\xb8\x1c\x25\xcd\x21"  # DS = CS; set it
    main += b"\x0e\x07\xfc\xbf" + word(RESULT)  # ES:DI = CS:RESULT; CLD
    expected = bytearray()
    for ax, number, enabled, key in READS:
        if ax == 0x0C07:
            main += b"\xb8\x78\x2d"  # MOV AX,"x"
            main += store(len(main)) + b"\x0e\x1f"  # PUSH CS; POP DS
        main += b"\xc7\x06" + word(COUNT) + word(0)  # MOV WORD [COUNT],0
        main += b"\xb8" + word(ax) + (b"\xfb" if enabled else b"\xfa")  # MOV AX,ax; STI or CLI
        main += bytes([0xCD, number, 0xAB])  # INT number; STOSW
        main += b"\x9c\x58\xfb\x25\x00\x02\xab"  # PUSHF; POP AX; STI; AND AX,200h; STOSW
        expected += word(key if number == 0x16 else ax & 0xFF00 | key & 0xFF)
        expected += word(enabled << 9)
    main += b"\x89\xe0\xab"  # MOV AX,SP; STOSW
    expected += word(0x1000)
    main += b"\xba" + word(RESULT) + b"\xb9" + word(len(expected))
    main += b"\xbb\x01\x00\xb4\x40\xcd\x21"  # write to stdout
    main += b"\xc5\x16" + word(OLD) + b"\xb8\x1c\x25\xcd\x21"  # LDS DX,[OLD]; set vector 1Ch
    main += b"\xb8\x00\x4c\xcd\x21"  # exit

    # AX to the BIOS key buffer: DS=40h; BX=[1Ch]; [BX]=AX; BX+=2;
    # if BX=[82h] then BX=[80h]; [1Ch]=BX; RET
    helper = (b"\xbb\x40\x00\x8e\xdb\x8b\x1e\x1c\x00\x89\x07\x83\xc3\x02"
              b"\x3b\x1e\x82\x00\x75\x04\x8b\x1e\x80\x00\x89\x1e\x1c\x00\xc3")
    # PUSH AX, BX, DS; INC WORD CS:[COUNT]; CMP WORD CS:[COUNT],2; JNE done;
    # MOV BX,CS:[NEXT]; ADD WORD CS:[NEXT],2; MOV AX,CS:[BX]; CALL store; done:
    handler = b"\x50\x53\x1e\x2e\xff\x06" + word(COUNT) + b"\x2e\x83\x3e" + word(COUNT) + b"\x02"
    handler += b"\x75\x11\x2e\x8b\x1e" + word(NEXT) + b"\x2e\x83\x06" + word(NEXT) + b"\x02"
    handler += b"\x2e\x8b\x07"
    handler += store(HANDLER + len(handler)) + b"\x1f\x5b\x58\xcf"  # POP DS, BX, AX; IRET

    code = bytearray(RESULT + len(expected))
    keys = word(KEYS) + b"".join(word(key) for *_, key in READS)
    for at, part in ((0, main), (STORE, helper), (HANDLER, handler), (NEXT, keys)):
        assert not any(code[at:at + len(part)]) and at + len(part) <= RESULT
        code[at:at + len(part)] = part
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
        exe = work / "TICKS.EXE"
        exe.write_bytes(image)
        native = Path(tmp) / "native"
        subprocess.run([ROOT / "tools/build.sh", exe, native], check=True)
        code, log, _, _ = run_dosbox(reference, work, exe.name)
        if code or log != expected:
            raise SystemExit(f"DOSBox-X exit {code}, expected {expected.hex()}, got {log.hex()}")
        # The pipe stays open and empty: end of input would end the program.
        idle, held = os.pipe()
        try:
            result = subprocess.run([native], cwd=tmp, stdin=idle, capture_output=True,
                                    timeout=5)
        except subprocess.TimeoutExpired:
            raise SystemExit("no timer tick arrived while the program waited for a key") from None
        finally:
            os.close(idle)
            os.close(held)
        if result.returncode or result.stdout != expected or result.stderr:
            raise SystemExit(f"exit {result.returncode}, expected {expected.hex()}, "
                             f"got {result.stdout.hex()}, {result.stderr!r}")
    print(f"Timer ticks: {len(READS)} BIOS and DOS key reads matched DOSBox-X")


if __name__ == "__main__":
    main()
