#!/usr/bin/env python3
"""Check Doom shareware 1.9. See corpus/ext/DOOM/DOOM.md."""

import argparse
from collections import Counter
import csv
import hashlib
import os
from pathlib import Path
import re
import shlex
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests"))
from harness import SCRATCH, command, find_dosbox, run_dosbox

GAME = Path(__file__).resolve().parent / "bin"
EXE_SHA256 = "b8020523561a5ad9706e009a52d61c578f37faafd85ac471962308406292ce27"
WAD_CRC32 = 0x162b696a
DEMOS = (("demo1", 5026), ("demo2", 3836), ("demo3", 2134))


def walk(code, base, entry):
    """Follow only direct edges, assuming that calls return."""
    import capstone as cs
    from capstone.x86 import X86_OP_IMM

    decoder = cs.Cs(cs.CS_ARCH_X86, cs.CS_MODE_32)
    decoder.detail = True
    seen, pending, indirect, interrupts = set(), [base + entry], Counter(), Counter()
    while pending:
        pc = pending.pop()
        while pc not in seen:
            offset = pc - base
            if not 0 <= offset < len(code):
                raise ValueError(f"direct edge outside object 1 at {pc:#x}")
            insn = next(decoder.disasm(code[offset:offset + 15], pc, 1), None)
            if insn is None:
                raise ValueError(f"cannot decode object 1 at {offset:#x}")
            seen.add(pc)
            if insn.mnemonic == "int":
                interrupts[insn.operands[0].imm] += 1
            if (insn.group(cs.CS_GRP_BRANCH_RELATIVE) or insn.group(cs.CS_GRP_CALL)
                    or insn.group(cs.CS_GRP_JUMP)):
                if len(insn.operands) == 1 and insn.operands[0].type == X86_OP_IMM:
                    pending.append(insn.operands[0].imm)
                else:
                    indirect[insn.mnemonic] += 1
            if insn.mnemonic in ("jmp", "ljmp", "ret", "retf", "iret", "iretd",
                                 "int3", "hlt", "ud2"):
                break
            pc += insn.size
    return seen, [
        f"direct walk: {len(seen)} instructions, {indirect['call']} indirect calls, "
        f"{indirect['jmp']} indirect jumps",
        *(f"INT {n:02x}h: {count} sites" for n, count in sorted(interrupts.items())),
    ]


def inspect(image):
    """The layout and fixup encodings below apply to the pinned EXE only."""
    import capstone as cs
    from capstone.x86 import X86_INS_ADD, X86_OP_IMM, X86_OP_REG, X86_REG_EBP

    def dword(at):
        return struct.unpack_from("<I", image, at)[0]

    last, pages = struct.unpack_from("<HH", image, 2)
    end = (pages - 1) * 512 + (last or 512)
    inner = dword(end + 0x1c)  # BW header points to the second MZ.
    le = inner + dword(inner + 0x3c)
    print(f"Outer MZ: {end} bytes, second MZ at {inner:#x}, LE at {le:#x}")
    pages, obj, eip, stack, esp, page_size = struct.unpack_from("<6I", image, le + 0x14)
    print(f"LE: {pages} pages, EIP {obj}:{eip:08x}, ESP {stack}:{esp:08x}")
    # The physical pages in this executable are consecutive, in logical order.
    data = inner + dword(le + 0x80)
    objects = le + dword(le + 0x40)
    bases = []
    for i in range(dword(le + 0x44)):
        size, base, flags, first, n = struct.unpack_from("<5I", image, objects + 24 * i)
        bases.append(base)
        print(f"Object {i + 1}: file {data + (first - 1) * page_size:#x}, pages={n}, "
              f"base {base:#x}, size {size:#x}, flags {flags:#x}")
    code = bytearray(image[data:data + dword(objects)])

    table, records = le + dword(le + 0x68), le + dword(le + 0x6c)
    fixups = set()
    count = 0
    for page in range(pages):
        at = records + dword(table + page * 4)
        stop = records + dword(table + page * 4 + 4)
        while at < stop:
            kind, flags, offset, target = struct.unpack_from("<BBhB", image, at)
            if kind not in (5, 7) or flags not in (0, 0x10):
                raise ValueError(f"unexpected LE fixup at {at:#x}")
            width = 4 if flags & 0x10 else 2
            dest = int.from_bytes(image[at + 5:at + 5 + width], "little")
            # A fixup spanning two pages is listed twice, once at a negative offset.
            fixups.add((page * page_size + offset, kind, target, dest))
            count += 1
            at += 5 + width
    print(f"LE fixups: {count} records, {len(fixups)} unique")
    patches = []
    decoder = cs.Cs(cs.CS_ARCH_X86, cs.CS_MODE_32)
    decoder.detail = True
    for src, kind, target, dest in sorted(fixups):
        if src < len(code):
            width = 4 if kind == 7 else 2
            value = bases[target - 1] + dest
            code[src:src + width] = value.to_bytes(4, "little")[:width]
        if kind != 7 or target != 1 or not 1 <= src < len(code) - 5:
            continue
        # MOV EAX, <address>; MOV [EAX], EBX updates the immediate of ADD EBP, imm32.
        if code[src - 1] != 0xb8 or code[src + 4:src + 6] != b"\x89\x18" or dest < 2:
            continue
        add = next(decoder.disasm(code[dest - 2:dest + 4], dest - 2, 1), None)
        if (add and add.id == X86_INS_ADD and add.imm_offset == 2 and add.imm_size == 4
                and add.operands[0].type == X86_OP_REG and add.operands[0].reg == X86_REG_EBP
                and add.operands[1].type == X86_OP_IMM and add.operands[1].imm == 0x12345678):
            patches.append((src + 4, dest - 2))
            print(f"Object 1: store at {src + 4:05x} patches ADD at {dest - 2:05x} "
                  f"(immediate {dest:05x})")
    seen, lines = walk(code, bases[obj - 1], eip)
    expected = [
        f"DOS/4GW LE at {le:#x}: {len(bases)} objects, {pages} pages, "
        f"{count} fixup records ({len(fixups)} unique)",
        f"entry {obj}:{eip:08x} (preferred {bases[obj - 1] + eip:#010x}), "
        f"stack {stack}:{esp:08x} (preferred {bases[stack - 1] + esp:#010x})",
        *lines,
    ]
    print("\n".join(expected))
    return end, expected, patches, seen


def check_manifest(path, patches, seen):
    with path.open() as f:
        rows = list(csv.DictReader(f, delimiter="\t"))
    code = {int(row["at"], 16): row for row in rows}
    if len(code) != len(rows) or any(addr + 0x100000 not in code for addr in seen):
        raise ValueError("missing relocated instruction or duplicate manifest row")
    for at, row in code.items():
        if row["kind"] not in ("native", "seam"):
            raise ValueError(f"untranslated instruction at {at:#x}")
        if row["targets"]:
            for dest in row["targets"].split(","):
                if int(dest, 16) not in code:
                    raise ValueError(f"open transfer at {at:#x} to {dest}")
        elif row["mnemonic"] in ("jmp", "call"):
            raise ValueError(f"missing destinations at {at:#x}")
    if len(patches) != 6:
        raise ValueError("expected six mutable operands")
    for store, add in patches:
        for pc, op in ((store, "mov"), (add, "add")):
            row = code.get(0x110000 + pc)
            if not row or (row["kind"], row["mnemonic"]) != ("seam", op):
                raise ValueError(f"missing {op} for mutable operand at {pc:x}")
    print(f"Manifest: {len(rows)} instructions, closed transfer edges, six mutable operands")


def compare(stado, exe, stub, expected, patches, seen):
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        work = Path(tmp)
        control = work / "DOOM.EXE"
        control.write_bytes(stub)

        out = work / "full"
        proc = subprocess.run([stado, exe, out], capture_output=True, timeout=120)
        full = proc.stderr.decode().splitlines()
        if (proc.returncode or full[:len(expected)] != expected
                or not any(line.endswith(", 0 unresolved calls, 0 unresolved jumps") for line in full)
                or "mutable ADD operands: 6" not in full
                or "interrupt handlers: 17, interrupt table thunks: 1" not in full):
            raise ValueError(f"unexpected full EXE diagnostics: {full!r}")
        print("\n".join(full[len(expected):]))
        check_manifest(out / "manifest.tsv", patches, seen)
        proc = subprocess.run([stado, control, work / "stub"], capture_output=True, timeout=120)
        outer = proc.stderr.decode().splitlines()
        if proc.returncode != 1 or (work / "stub").exists():
            raise ValueError(f"outer MZ: exit {proc.returncode}, {proc.stderr!r}")
    if (not outer or not outer[0].startswith("stado: static verification failed")
            or [line for line in outer[1:] if not line.startswith(" ")] != [
                "dynamic code (8):", "unresolved indirect (25):", "unsupported instruction (55):"]):
        raise ValueError(f"unexpected outer MZ diagnostics: {outer!r}")
    print("stado matched the LE layout, fixup counts and direct walk.")
    print("Outer MZ verification diagnostics:")
    for line in outer[1:]:
        if not line.startswith(" "):
            print(f"  {line}")


def record(runner, wad):
    """Run the production binary with keyboard and mouse input."""
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        work = Path(tmp) / "game"
        work.mkdir()
        (work / "DOOM1.WAD").write_bytes(wad)
        helper = Path(tmp) / "input.so"
        flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "sdl3"], text=True)
        env = dict(os.environ, HOME=tmp, TMPDIR=tmp, TPC_DIR=str(work), STADO_LE_MEMORY_MB="16")
        subprocess.run([os.environ.get("CC", "cc"), "-std=gnu11", "-shared", "-fPIC",
                        Path(__file__).with_suffix(".c").resolve(), "-o", helper,
                        *shlex.split(flags), "-ldl"], check=True, env=env)
        # Relative mode prevents the dummy pointer's initial (0,0) from
        # turning the player before the first keyboard event.
        env.update(LD_PRELOAD=str(helper), STADO_SDL_WINDOW="1", STADO_FILTER="nearest",
                   STADO_MOUSE_GRAB="1", STADO_SCALE="2", STADO_FULLSCREEN="0",
                   SDL_VIDEO_DRIVER="dummy", SDL_AUDIO_DRIVER="dummy")
        args = [runner, "-nosound", "-warp", "1", "1", "-skill", "3", "-record", "MOVE"]
        proc = subprocess.run(args, cwd=work, env=env, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=90)
        log = proc.stdout + proc.stderr
        if (proc.returncode != 1 or b"Mouse: detected" not in log
                or b"SDL3: E1M1 opening view matched" not in log
                or b"Demo MOVE.lmp recorded" not in log):
            raise ValueError(f"recording: exit {proc.returncode}, output ends with {log[-500:]!r}")
        demo = (work / "MOVE.LMP").read_bytes()
        if (len(demo) < 14 or (len(demo) - 14) % 4 or demo[-1] != 128
                or tuple(demo[:13]) != (109, 2, 1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0)):
            raise ValueError("unexpected single-player E1M1 recording")
        events = struct.iter_unpack("<bbbB", demo[13:-1])
        for device, direction in (("keyboard", 1), ("mouse", -1)):
            if not (any(f * direction > 0 for f, _, _, _ in events)
                    and any(t * direction < 0 for _, _, t, _ in events)
                    and any(b & 1 for _, _, _, b in events)):
                raise ValueError(f"{device}: expected movement, turn and attack in sequence")
        print("Linux SDL3: E1M1 opening view matched; recorded keyboard and mouse input", flush=True)
        return demo


def timedemos(image, wad, runner=None, wine=False, recording=None):
    label = "native" if runner else "DOSBox-X"
    if not runner:
        dosbox = find_dosbox()
    # Vanilla timedemo exits via I_Error on success too. Check the game tics,
    # which are fixed by the demo input, not the host-dependent real tics.
    demos = list(DEMOS)
    if recording:
        demos.append(("MOVE", (len(recording) - 14) // 4))
    for demo, tics in demos:
        with TemporaryDirectory(dir=SCRATCH) as tmp:
            work = Path(tmp) / "game"
            work.mkdir()
            (work / "DOOM1.WAD").write_bytes(wad)
            if demo == "MOVE":
                (work / "MOVE.LMP").write_bytes(recording)
            if runner:
                # The native program needs only the external WAD. Keep both
                # DOS drives and the backend's configuration in the scratch area.
                env = dict(os.environ, HOME=tmp, TMPDIR=tmp, TPC_DIR=str(work), STADO_LE_MEMORY_MB="16",
                           SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
                args = command(runner, env, wine) + ["-nosound", "-timedemo", demo]
                proc = subprocess.run(args, cwd=work, env=env, stdin=subprocess.DEVNULL,
                                      capture_output=True, timeout=240)
                status, log = proc.returncode, proc.stdout + proc.stderr
            else:
                (work / "DOOM.EXE").write_bytes(image)
                guest = f"DOOM -nosound -timedemo {demo}"
                status, log, _, _ = run_dosbox(dosbox, work, guest, cycles="max", timeout=120)
            match = re.search(rb"timed (\d+) gametics in \d+ realtics", log)
            if status != 1 or not match or int(match[1]) != tics:
                raise ValueError(f"{demo}: {label} exit {status}, output ends with {log[-300:]!r}")
            print(f"{label} {demo}: {tics} game tics, exit {status}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stado", type=Path,
                        help="check LE discovery and the separate outer MZ diagnostics")
    parser.add_argument("--reference", action="store_true",
                        help="run all three demos with DOSBox-X and DOOM1.WAD")
    parser.add_argument("--native", type=Path, help="check the three silent timedemos with an SDL3 runner")
    parser.add_argument("--record", action="store_true",
                        help="also record and replay keyboard and mouse input with a Linux SDL3 runner")
    parser.add_argument("--wine", action="store_true", help="use Wine for a Windows --native runner")
    args = parser.parse_args()
    if args.wine and not args.native:
        parser.error("--wine requires --native")
    if args.record and (not args.native or args.wine):
        parser.error("--record requires a Linux --native runner")
    try:
        exe = GAME / "DOOM.EXE"
        image = exe.read_bytes()
        if hashlib.sha256(image).hexdigest() != EXE_SHA256:
            raise ValueError("DOOM.EXE is not shareware 1.9")
        if args.reference or args.native:
            wad = (GAME / "DOOM1.WAD").read_bytes()
            if zlib.crc32(wad) != WAD_CRC32:
                raise ValueError("DOOM1.WAD is not shareware 1.9")
        if args.stado or not args.native:
            end, expected, patches, seen = inspect(image)
        if args.stado or args.reference or args.native:
            SCRATCH.mkdir(parents=True, exist_ok=True)
        if args.stado:
            compare(args.stado.resolve(), exe, image[:end], expected, patches, seen)
        recording = record(args.native.resolve(), wad) if args.record else None
        if args.reference:
            timedemos(image, wad, recording=recording)
        if args.native:
            timedemos(image, wad, args.native.resolve(), args.wine, recording)
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
