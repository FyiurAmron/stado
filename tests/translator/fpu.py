#!/usr/bin/env python3
"""Compare x87 instructions, their emulator interrupts and the INT 3Eh functions
with DOSBox-X. --borland names a program that contains Borland's INT 3Eh handler
for a present coprocessor. Its code is recompiled as the reference for INT 3Eh."""

import argparse
from pathlib import Path
import re
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from harness import ROOT, SCRATCH, find_dosbox, run_dosbox

LIBRARY, ENTRY, DATA, RESULT = 0x1f0, 0x500, 0xc000, 0xd000
# Offset in the Borland segment of each function's entry, from its dispatch table.
FUNCTIONS = range(0xec, 0x100, 2)


def ext(exponent, mantissa):
    return struct.pack("<QH", mantissa, exponent)


ONE = 1 << 63
SPECIAL = [
    None, ext(0, 0), ext(0x8000, 0), ext(0, 1), ext(0x8000, 1 << 62),
    ext(0x7fff, ONE), ext(0xffff, ONE), ext(0x7fff, 3 << 62), ext(0xffff, 3 << 62),
    ext(0x403e, ONE), ext(0x4040, ONE), ext(0xc043, ONE + 12345), ext(0x3fff, ONE),
    ext(0xbfff, ONE), ext(0x3fff, ONE + 1), ext(0x3ffe, 2 * ONE - 1), ext(0x3fff, ONE + (1 << 48)),
    ext(0x3ffe, 0xc90fdaa22168c235), ext(0x3fff, 0xc90fdaa22168c235),
    ext(0xc000, 0xc90fdaa22168c235), ext(0x3ffe, ONE), ext(0xbffe, ONE), ext(0x3ffe, ONE + 1),
]


def operands():
    yield from SPECIAL
    seed = 1
    for _ in range(100):
        seed = (seed * 6364136223846793005 + 1442695040888963407) % (1 << 64)
        yield ext(0x3ff8 + (seed >> 8) % 11 | seed >> 1 & 0x8000, seed | ONE)


def mz(code):
    size = 32 + len(code)
    header = struct.pack("<14H", 0x5a4d, size % 512, (size + 511) // 512, 0, 2, 4096, 65535,
                         0, 0xff00, 0, ENTRY, 0, 28, 0)
    return header + bytes(4) + code


def build(body, data, count, library=b""):
    code = bytearray(LIBRARY) + library.ljust(ENTRY - LIBRARY, b"\0")
    code += b"\x0e\x1f\x0e\x07" + body  # PUSH CS; POP DS; PUSH CS; POP ES
    code += b"\xb4\x40\xbb\x01\x00\xb9" + struct.pack("<H", count)
    code += b"\xba" + struct.pack("<H", RESULT) + b"\xcd\x21\xb0\x00\xb4\x4c\xcd\x21"
    assert len(code) <= DATA and len(data) <= RESULT - DATA and RESULT + count <= 0xf000
    return mz(bytes(code).ljust(DATA, b"\0") + data)


def interrupt(insn):
    """Encode a prefixed x87 instruction as Borland's linker does."""
    override = {0x3e: 0, 0x36: 0x40, 0x2e: 0x80, 0x26: 0xc0}.get(insn[0])
    if override is None:
        return bytes([0xcd, insn[0] - 0xa4]) + insn[1:]
    return bytes([0xcd, 0x3c, insn[1] & 0x3f | override]) + insn[2:]


def instructions():
    """Return instructions with their operands: b in ST0 and a in ST1."""
    at = lambda n: struct.pack("<H", DATA + n)
    numbers = struct.pack("<fdhhiqd", 1.75, -0.3, -77, 0, 100001, -(10**15), 9.5)
    numbers = numbers + bytes.fromhex("78563412907856341280")
    # f32 at 0, f64 at 4, i16 at 12, i32 at 16, i64 at 20 and BCD at 36
    assert len(numbers) == 46
    cases = []
    for esc in (0xd8, 0xdc, 0xde):
        for reg in (0, 1, 4, 5, 6, 7):
            cases.append(bytes([esc, 0xc1 | reg << 3]))
    cases += [bytes.fromhex(s) for s in (
        "d8d1", "d8d9", "ded9", "d9c1", "d9c9", "d9e0", "d9e1", "d9e4", "d9e5", "d9e8", "d9e9",
        "d9ea", "d9eb", "d9ec", "d9ed", "d9ee", "d9fa", "d9fc", "d9fd", "d9f8", "d9f5", "d9f3",
        "d9f4", "d9f7", "d9f6", "ddd1", "ddd9", "dde1", "dde9", "dae9", "ddc1")]
    for reg in range(8):
        cases += [bytes([0xd8, 0x06 | reg << 3]) + at(0),
                  bytes([0x26, 0xdc, 0x06 | reg << 3]) + at(4),
                  bytes([0x2e, 0xde, 0x06 | reg << 3]) + at(12),
                  bytes([0x3e, 0xda, 0x06 | reg << 3]) + at(16)]
    cases += [b"\xd9\x07", b"\xdd\x47\x04", b"\xdf\x40\x0c", b"\x26\xdb\x05", b"\xdf\x6d\x14",
              b"\xdf\x67\x24", b"\x36\xdd\x46\x00", b"\xdd\x46\x00"]
    return numbers, cases


def instruction_image(emulated):
    numbers, cases = instructions()
    a, b = ext(0x4001, 0xe4c1234567890123), ext(0x3ffd, 0xaaaaaaaaaaaaaaab)
    data = numbers.ljust(64, b"\0") + a + b
    body, out = bytearray(), RESULT

    def x87(insn):
        nonlocal body
        body += interrupt(insn) if emulated else b"\x9b" + insn

    def store(insn, size):
        nonlocal out
        x87(insn + struct.pack("<H", out))
        out += size

    for insn in cases:
        body += b"\xbb" + struct.pack("<H", DATA) + b"\x31\xf6"  # BX = data, SI = 0
        body += b"\xbf" + struct.pack("<H", DATA + (16 if insn[0] == 0x26 else 0))
        body += b"\x89\xe5\x83\xed\x08"  # BP = SP - 8
        body += b"\xc7\x46\x00\x00\x00\xc7\x46\x02\x00\x00\xc7\x46\x04\x00\x00\xc7\x46\x06\x08\x40"
        x87(b"\xdb\xe3")
        x87(b"\xdb\x2e" + struct.pack("<H", DATA + 64))
        x87(b"\xdb\x2e" + struct.pack("<H", DATA + 74))
        x87(insn)
        store(b"\xdd\x3e", 2)
        for _ in range(3):
            store(b"\xdb\x3e", 10)
    # Stores and rounding control, then the presence report in AX.
    for control in (0x37f, 0x77f, 0xb7f, 0xf7f, 0x07f, 0x27f):
        body += b"\xc7\x06" + struct.pack("<HH", DATA + 100, control)
        x87(b"\xdb\xe3")
        x87(b"\xd9\x2e" + struct.pack("<H", DATA + 100))
        x87(b"\xdb\x2e" + struct.pack("<H", DATA + 64))
        x87(b"\xdb\x2e" + struct.pack("<H", DATA + 74))
        x87(b"\xde\xf9")
        for insn, size in ((b"\xd9\x16", 4), (b"\xdd\x16", 8), (b"\xdf\x16", 2), (b"\xdb\x16", 4),
                           (b"\xd9\x3e", 2)):
            store(insn, size)
        x87(b"\xd9\xc0")
        store(b"\xdf\x3e", 8)
        store(b"\xdf\x36", 10)
    body += b"\xcd\x11\x25\x02\x00\xa3" + struct.pack("<H", out)  # INT 11h; AND AX,2
    out += 2
    return build(bytes(body), data, out - RESULT)


def borland(path):
    """Cut the handler's functions and constants out of a Borland program."""
    raw = path.read_bytes()
    # MOV CL,0; JMP; MOV CL,2; JMP; MOV CL,4; WAIT; FXAM
    match = re.search(rb"\xb1\x00\xeb\x06\xb1\x02\xeb\x02\xb1\x04\x9b\xd9\xe5", raw)
    if not match:
        raise ValueError(f"no Borland INT 3Eh handler in {path}")
    base = match.start() - 0x222
    # CBW; XCHG AX,SI; PUSH CX; CALL CS:[SI+table]
    call = re.compile(rb"\x98\x96\x51\x2e\xff\x94(..)", re.S).search(raw, base)
    table = base + struct.unpack("<H", call[1])[0]
    offsets = {n: struct.unpack_from("<H", raw, table + n - 256)[0] for n in FUNCTIONS}
    assert min(offsets.values()) == 0x222 and max(offsets.values()) < 0x4e0
    return raw[base + LIBRARY:base + 0x4e0], offsets


def function_images(path):
    library, offsets = borland(path)
    for function in FUNCTIONS:
        values = list(operands())
        data = b"".join(value or bytes(10) for value in values)
        images = []
        for direct in (True, False):
            body, out = bytearray(), RESULT
            for i, value in enumerate(values):
                body += b"\xdb\xe3\xd9\xe8\xd9\xeb"  # FNINIT; FLD1; FLDPI
                if value:
                    body += b"\xdb\x2e" + struct.pack("<H", DATA + 10 * i)
                else:
                    body += b"\xdd\xc0"  # FFREE ST(0)
                if direct:
                    here = ENTRY + 4 + len(body) + 3
                    body += b"\xe8" + struct.pack("<h", offsets[function] - here)
                else:
                    body += bytes([0xcd, 0x3e, function, 0x90])
                for insn in (b"\xdd\x3e", b"\xd9\x3e"):
                    body += insn + struct.pack("<H", out)
                    out += 2
                for _ in range(3):
                    body += b"\xdb\x3e" + struct.pack("<H", out)
                    out += 10
            images.append(build(bytes(body), data, out - RESULT, library))
        yield function, values, images


def translate(tmp, name, image):
    exe, native = tmp / f"{name}.EXE", tmp / name
    exe.write_bytes(image)
    built = subprocess.run([ROOT / "tools/build.sh", exe, native], capture_output=True, text=True)
    if built.returncode:
        raise SystemExit(f"{name}: {built.stderr}")
    result = subprocess.run([native], cwd=tmp, capture_output=True, timeout=10)
    if result.returncode or result.stderr:
        raise SystemExit(f"{name}: exit {result.returncode}, {result.stderr!r}")
    return result.stdout


def differences(a, b, size):
    if len(a) != len(b):
        raise SystemExit(f"output sizes {len(a)} and {len(b)}")
    return [i for i in range(len(a) // size) if a[i * size:][:size] != b[i * size:][:size]]


def compare(native, expected, cases):
    """Allow for two deviations of DOSBox-X: it has no stack faults and keeps
    stale condition codes where the 387 leaves C0, C2 and C3 undefined."""
    if len(native) != len(expected):
        raise SystemExit(f"output sizes {len(native)} and {len(expected)}")
    empty = ext(0xffff, 3 << 62)
    for i, insn in enumerate(cases):
        esc, modrm = insn[-2:] if insn[-1] >= 0xc0 else insn[insn[0] < 0xd8:][:2]
        tests = (esc in (0xd8, 0xda, 0xdc, 0xde) and modrm >> 4 & 3 == 1
                 or esc == 0xdd and modrm >= 0xe0 or (esc, modrm) == (0xda, 0xe9)
                 or esc == 0xd9 and modrm in (0xe4, 0xe5, 0xf5, 0xf8))
        mask = 0xffff if tests else 0xbaff
        a, b = native[32 * i:][:32], expected[32 * i:][:32]
        status = [struct.unpack_from("<H", x)[0] & mask for x in (a, b)]
        fields = [(a[n:n + 10], b[n:n + 10]) for n in (2, 12, 22)]
        if status[0] != status[1] or any(x != y and x != empty for x, y in fields):
            raise SystemExit(f"{insn.hex()}: {a.hex()}, DOSBox-X {b.hex()}")
    at = 32 * len(cases)
    if native[at:] != expected[at:]:
        raise SystemExit(f"stores: {native[at:].hex()}, DOSBox-X {expected[at:].hex()}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dosbox-x", type=Path)
    parser.add_argument("--borland", type=Path)
    args = parser.parse_args()
    try:
        reference = find_dosbox(args.dosbox_x)
    except ValueError as exc:
        parser.error(str(exc))
    SCRATCH.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=SCRATCH) as name:
        tmp = Path(name)
        work = tmp / "work"
        work.mkdir()

        def dosbox(image):
            (work / "FPU.EXE").write_bytes(image)
            code, log, _, _ = run_dosbox(reference, work, "FPU.EXE")
            if code:
                raise SystemExit(f"DOSBox-X exit {code}")
            return log

        image = instruction_image(False)
        native = translate(tmp, "NATIVE", image)
        if native != translate(tmp, "EMULATED", instruction_image(True)):
            raise SystemExit("emulator interrupts differ from native x87")
        expected = dosbox(image)
        _, cases = instructions()
        compare(native, expected, cases)
        print(f"x87: {len(cases)} instructions in both encodings match DOSBox-X")
        if not args.borland:
            return
        for function, values, (direct, shortcut) in function_images(args.borland):
            want = translate(tmp, f"D{function:X}", direct)
            got = translate(tmp, f"S{function:X}", shortcut)
            bad = differences(got, want, 34)
            if bad:
                i = bad[0]
                raise SystemExit(f"INT 3E {function:X}, operand {values[i]}: "
                                 f"{got[34 * i:][:34].hex()}, handler {want[34 * i:][:34].hex()}")
            off = differences(dosbox(direct), want, 34)
            print(f"INT 3E {function:X}: {len(values)} operands match the handler, "
                  f"{len(values) - len(off)} are identical in DOSBox-X")


if __name__ == "__main__":
    main()
