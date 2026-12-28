#!/usr/bin/env python3
"""Compare translated 386 real-mode instructions with DOSBox-X."""

import argparse
from pathlib import Path
from random import Random
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from harness import ROOT, SCRATCH, find_dosbox, run_dosbox

ALL = 0x8D5
SZP = 0xC4
CODE = 0x100
MEMORY = 64
RECORD = 2 + 32 + MEMORY
SPECIAL = (0, 1, 0x7FFF, 0x8000, 0xFFFF, 0x10000, 0x7FFFFFFF, 0x80000000, 0xFFFFFFFF)


def instructions():
    """Yield encoding, mask of defined flags and register overrides.

    BX addresses the middle of the scratch memory. Registers follow the
    encoding order EAX, ECX, EDX, EBX, ESP, EBP, ESI, EDI."""
    d = b"\x66"
    for size in (b"", d):
        for op in range(8):  # ADD OR ADC SBB AND SUB XOR CMP
            flags = ALL if op not in (1, 4, 6) else ALL & ~0x10
            code = op * 8
            yield size + bytes([code + 1, 0xC2]), flags, {}  # EDX,EAX
            yield size + bytes([code + 1, 0x07]), flags, {}  # [BX],EAX
            yield size + bytes([code + 3, 0x4F, 4]), flags, {}  # ECX,[BX+4]
            yield size + bytes([0x83, 0xC6 | code, 0x85]), flags, {}  # ESI,-7Bh
        for n in (0, 1, 7, 15, 16, 17, 31, 32, 33):
            for op in (0, 1, 2, 3, 4, 5, 7):
                if not size and n % 32 > 15:
                    continue
                flags = 0x8D5 if not n % 32 else 1 if op < 4 else SZP | 1
                if n % 32 == 1:
                    flags |= 0x800
                yield size + bytes([0xC1, 0xC0 | op << 3 | 5, n]), flags, {}  # EBP
                yield size + bytes([0xD3, 0x07 | op << 3]), flags, {1: n}  # [BX],CL
            for op in (0xA4, 0xAC):  # SHLD SHRD
                if n % 32 < (32 if size else 16):
                    flags = SZP | 1 if n % 32 else ALL
                    yield size + bytes([0x0F, op, 0xFA, n]), flags, {}  # EDX,EDI
                    yield size + bytes([0x0F, op + 1, 0x07]), flags, {1: n}
        for op in range(4):  # BT BTS BTR BTC
            yield size + bytes([0x0F, 0xBA, 0xE2 | op << 3, 21]), 1, {}
            yield size + bytes([0x0F, 0xA3 | op << 3, 0xC2]), 1, {}
            for index in (0, 5, 37, 0xFFFFFFF0, 0xFFFFFFFF):
                yield size + bytes([0x0F, 0xA3 | op << 3, 0x07]), 1, {0: index}
        for op in (0xBC, 0xBD):  # BSF BSR
            for value in (1, 0x80000000, 0x12340000, 0x8001):
                value |= 0x4000 if not size else 0
                yield size + bytes([0x0F, op, 0xD0]), 0x40, {0: value}
        for op in (0xB6, 0xB7, 0xBE, 0xBF):  # MOVZX MOVSX
            if size or op in (0xB6, 0xBE):
                yield size + bytes([0x0F, op, 0xD0]), ALL, {}
                yield size + bytes([0x0F, op, 0x4F, 3]), ALL, {}
        yield size + b"\x0f\xaf\xd0", 0x801, {}  # IMUL EDX,EAX
        yield size + b"\x6b\xd0\xf1", 0x801, {}  # IMUL EDX,EAX,-15
        for op in (4, 5):  # MUL IMUL
            yield size + bytes([0xF7, 0xC1 | op << 3]), 0x801, {}
        yield size + b"\xf7\xf1", 0, {2: 5, 1: 0x7FFF7FFF}  # DIV ECX
        yield size + b"\xf7\xf9", 0, {2: 0xFFFFFFFF, 1: 0x12347001}  # IDIV ECX
        for op in (0x40, 0x48):
            yield size + bytes([op | 6]), ALL, {}
            yield size + bytes([op | 5]), ALL, {5: 0x7FFFFFFF}
        yield size + b"\xf7\xda", ALL, {}  # NEG
        yield size + b"\xf7\x17", ALL, {}  # NOT [BX]
        yield size + b"\x87\x1f", ALL, {}  # XCHG [BX],EBX
        yield size + b"\x92", ALL, {}
        yield size + b"\x8d\x78\x81", ALL, {}  # LEA EDI,[BX+SI-7Fh]
        yield size + b"\x98", ALL, {}
        yield size + b"\x99", ALL, {}
        yield size + b"\x50" + size + b"\x5f", ALL, {}  # PUSH; POP
        yield size + b"\xff\x37" + size + b"\x8f\x47\x08", ALL, {}
        yield size + b"\x6a\x80" + size + b"\x58", ALL, {}
        yield size + b"\x1e" + size + b"\x0f\xa9", ALL, {}  # PUSH DS; POP GS
        yield b"\x1e\x0f\xa1\x64" + size + b"\x8b\x07", ALL, {}  # MOV EAX,FS:[BX]
        yield size + b"\x60" + size + b"\x61", ALL, {}
    for cc in range(16):
        yield bytes([0x0F, 0x90 | cc, 0xC5]), ALL, {}  # CH
    for repeat, op in ((b"", 0xA5), (b"\xf3", 0xA5), (b"\xf3", 0xAB), (b"\xf3", 0xAD),
                       (b"\xf3", 0xA7), (b"\xf2", 0xA7), (b"\xf2", 0xAF), (b"", 0xAF)):
        yield b"\x1e\x07" + repeat + d + bytes([op]), ALL, {1: 4, 6: "low", 7: "bx"}
    # The CPU identity is a 386: no writable AC or CPUID flag.
    yield b"\x9c\x58\x25\x00\xf0", 0, {}


def probe(seed):
    rnd = Random(seed)
    code = bytearray(b"\x0e\x1f\x0e\x07\xfc")  # DS=ES=CS
    masks = []

    def call(target):
        code.extend(b"\xe8" + struct.pack("<H", target - (CODE + len(code) + 3) & 0xFFFF))

    template = rnd.randbytes(MEMORY)
    # Data precedes the code: template, live memory, output stack area.
    memory = 0x40
    for insn, mask, fixed in instructions():
        regs = [rnd.choice(SPECIAL) if rnd.random() < 0.3 else rnd.getrandbits(32)
                for _ in range(8)]
        regs[3] = regs[3] & 0xFFFF0000 | memory + 16
        for r, value in fixed.items():
            if value in ("low", "bx"):
                value = memory + (0 if value == "low" else 16)
            regs[r] = value
        call(INIT)
        for r, value in enumerate(regs):
            if r != 4:
                code += bytes([0x66, 0xB8 + r]) + struct.pack("<I", value)
        code += b"\x68" + struct.pack("<H", 0x202 | rnd.getrandbits(16) & ALL) + b"\x9d"
        code += insn
        call(SAVE)
        masks.append((insn, mask))
    code += b"\xb0\x00\xb4\x4c\xcd\x21"
    data = bytearray(CODE)
    data[:MEMORY] = template
    # Restore memory: MOV SI,0; MOV DI,40h; MOV CX,20h; REP MOVSW; RET
    init = b"\xfc\xbe\x00\x00\xbf\x40\x00\xb9\x20\x00\xf3\xa5\xc3"
    # PUSHF; PUSHAD; write memory then registers; restore the stack.
    save = (b"\x9c\x66\x60\x0e\x1f\xb4\x40\xbb\x01\x00\xb9" + struct.pack("<H", MEMORY)
            + b"\xba" + struct.pack("<H", memory) + b"\xcd\x21"
            + b"\xb4\x40\xb9\x22\x00\x8b\xd4\x16\x1f\xcd\x21\x0e\x1f\x83\xc4\x22\x0e\x07\xfc\xc3")
    data[INIT:INIT + len(init)] = init
    data[SAVE:SAVE + len(save)] = save
    image = bytes(data + code)
    size = 32 + len(image)
    header = struct.pack("<14H", 0x5A4D, size % 512, (size + 511) // 512, 0, 2,
                         0x1100, 65535, 0x1000, 0x1000, 0, CODE, 0, 28, 0)
    return header + bytes(4) + image, masks


INIT, SAVE = 0x80, 0x90


def records(data, count):
    if len(data) != count * RECORD:
        raise SystemExit(f"expected {count} records, got {len(data) / RECORD}")
    for at in range(0, len(data), RECORD):
        memory = data[at:at + MEMORY]
        words = list(struct.unpack_from("<8IH", data, at + MEMORY))
        yield memory, words[7::-1], words[8]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dosbox-x", type=Path)
    parser.add_argument("--seed", type=int, default=1)
    args = parser.parse_args()
    try:
        reference = find_dosbox(args.dosbox_x)
    except ValueError as exc:
        parser.error(str(exc))
    SCRATCH.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        work = Path(tmp) / "work"
        work.mkdir()
        image, cases = probe(args.seed)
        exe = work / "I386.EXE"
        exe.write_bytes(image)
        native = Path(tmp) / "native"
        subprocess.run([ROOT / "tools/build.sh", exe, native], check=True)
        code, log, _, _ = run_dosbox(reference, work, exe.name)
        if code:
            raise SystemExit(f"DOSBox-X exit {code}")
        result = subprocess.run([native], cwd=tmp, capture_output=True, timeout=10, check=True)
        failed = 0
        pairs = zip(cases, records(log, len(cases)), records(result.stdout, len(cases)))
        for (insn, mask), (mem, regs, flags), (mem2, regs2, flags2) in pairs:
            regs[4] = regs2[4] = 0  # loaders choose different stacks
            if mem != mem2 or regs != regs2 or (flags ^ flags2) & mask:
                failed += 1
                print(insn.hex(), f"flags {flags & mask:04x} {flags2 & mask:04x}",
                      [f"{a:x}!={b:x}" for a, b in zip(regs, regs2) if a != b],
                      "memory differs" if mem != mem2 else "")
        if failed:
            raise SystemExit(f"{failed} of {len(cases)} cases differ")
    print(f"386 instructions: {len(cases)} cases matched DOSBox-X")


if __name__ == "__main__":
    main()
