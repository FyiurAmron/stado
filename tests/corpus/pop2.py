#!/usr/bin/env python3
"""Probe a local English DOS Prince of Persia 2 release. See corpus/POP2.md."""

import argparse
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
from typing import NamedTuple
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from harness import SCRATCH, find_dosbox

RELEASES = {
    "bb8e9a3f3d648df6033557671aecb9e372de48c0af19e1feb76780afb1b01756": "IR",
    "17d0ddcbe66bea2652aa566d0cf8dba631d8e14e7838257aa268793f1f742f26": "1.0",
    "c92298b62fc04fe66a0270fbaf082d7d7a5e37d0b5b7ed5adafccd43b26a67d7": "1.1",
}
# SETUP.EXE CRC32, translated instructions, destination of the unpacker's RETF.
SETUP = {
    "IR": (0x07750100, 17, "21df:0032 (site 0x11d22)"),
    "1.0": (0x2ad03ed9, 18, "233b:0034 (site 0x132e4)"),
    "1.1": (0xe315fc03, 17, "21ef:0032 (site 0x11e22)"),
}
# CRC32 of the six resources for the opening level: IR, then 1.0/1.1.
DATA = {
    "PRINCE.DAT": (0xf11f81e1, 0x8ce01a9e),
    "KID.DAT": (0xbc013e5f, 0xbc013e5f),
    "SEQUENCE.DAT": (0x40cc8a37, 0x6db2e7a0),
    "NIS.DAT": (0x9c19097d, 0x046e42ea),
    "ROOFTOPS.DAT": (0xaef22fe3, 0x9e155f10),
    "GUARD.DAT": (0x06f706a1, 0x06f706a1),
}
SAVE_SHA256 = "8dd746a6cf4b3796bf20f07fc2d177041d63a8e3a2bfe16875ecf73379b20922"
LOAD_ORDER = (17, 2, 3, 4, 12)
SLOT_SIZE = 9623
TRACE_CAPACITY = 2048


class Overlay(NamedTuple):
    base: int
    size: int
    table: int
    count: int
    payload: int
    stored: int
    flags: int

    def contains(self, address):
        return self.base <= address < self.base + self.size


def relocations(image, at, count):
    for off, seg in struct.iter_unpack("<HH", image[at:at + 4 * count]):
        yield seg * 16 + off


def overlays(image, manager, end):
    # RTLink stores file and memory sizes in paragraphs. Relocation addresses
    # use the same link-time segment coordinates as the resident image.
    records, = struct.unpack_from("<H", image, manager + 0xb17)
    parts = {}
    cursor = end
    for i in range(records):
        at = manager + 0xb1b + 18 * i
        seg, _, low, high, flags, size, n, _, number, stored = struct.unpack_from(
            "<HHHBB5H", image, at)
        pos = (low + (high << 16)) * 16
        payload = pos + (n + 3) // 4 * 16
        part = Overlay(seg * 16, size * 16, pos, n, payload, stored * 16, flags)
        if number != i + 2 or pos != (cursor + 15) // 16 * 16:
            raise ValueError(f"unexpected descriptor {i} at {at:#x}")
        if any(not (part.contains(r) and part.contains(r + 1))
               for r in relocations(image, pos, n)):
            raise ValueError(f"relocation outside overlay {number}")
        parts[number] = part
        cursor = payload + part.stored
    # The last data paragraph is only partially present on disk.
    if records != 16 or not 0 <= cursor - len(image) < 16:
        raise ValueError("unexpected RTLink overlay extent")
    return parts


def inspect(image, version):
    header = struct.unpack_from("<14H", image)
    _, last, pages, count, paragraphs = header[:5]
    ip, cs, table = header[10:13]
    start = paragraphs * 16
    end = (pages - 1) * 512 + (last or 512)
    manager = start + cs * 16
    print(f"PRINCE.EXE {version}: {len(image)} bytes, MZ ends at {end:#x}, "
          f"entry {cs:04x}:{ip:04x}, {count} relocations")
    parts = overlays(image, manager, end)
    code = [parts[n] for n in range(2, 17)]
    print(f"RTLink: {len(code)} code overlays ({sum(bool(p.flags & 0x20) for p in code)} "
          f"compressed), {sum(p.stored for p in code)} stored / {sum(p.size for p in code)} "
          f"expanded bytes, {sum(p.count for p in code)} relocations")
    data = parts[17]
    print(f"Startup data: file {data.payload:#x}, segment {data.base // 16:04x}, "
          f"{data.size} bytes in memory, {data.count} relocations")

    # Each gate calls the manager, then jumps far. The word after the jump
    # selects the descriptor by zero-based index.
    gate = 0xcbd
    while image[manager + gate] == 0xe8:
        delta, op, off, seg, index = struct.unpack_from("<hB3H", image, manager + gate + 1)
        if (gate + 3 + delta != 0x558 or op != 0xea or index >= len(parts)
                or not parts[index + 2].contains(seg * 16 + off)):
            raise ValueError(f"unexpected overlay gate at {cs:04x}:{gate:04x}")
        gate += 10
    sites = {}
    for r in relocations(image, table, count):
        if r < 3 or image[start + r - 3] != 0x9a:
            continue
        off, seg = struct.unpack_from("<HH", image, start + r - 2)
        if parts[2].base <= seg * 16 + off < data.base:
            sites.setdefault((seg, off), []).append(r - 3)
    shared = sum(len(refs) for (seg, off), refs in sites.items()
                 if sum(p.contains(seg * 16 + off) for p in code) > 1)
    print(f"{(gate - 0xcbd) // 10} gates; {sum(map(len, sites.values()))} relocated "
          f"far-call patterns to {len(sites)} distinct overlay addresses; "
          f"{shared} calls into overlapping ranges")
    target = ((end - start + 15) // 16, 0x8f0 if version == "IR" else 0x8e8)
    seg, off = target
    owners = [n for n, part in parts.items() if part.contains(seg * 16 + off)]
    if owners != [2, 3] or len(sites.get(target, [])) != 8:
        raise ValueError("unexpected references to the rejected target")
    address = f"{seg:04x}:{off:04x}"
    print(f"{address}: 8 resident calls, first at {min(sites[target]):#x}; "
          "overlays 2 and 3 share this address")
    return end, address, parts


def checked(path, crc):
    data = path.read_bytes()
    if zlib.crc32(data) != crc:
        raise ValueError(f"{path}: expected CRC32 {crc:08x}")
    return data


def translate(stado, directory, version, image, end, address):
    expected = f"stado: target {address} outside load module\n".encode()
    for label, data in (("full EXE", image), ("first MZ", image[:end])):
        with TemporaryDirectory(dir=SCRATCH) as tmp:
            exe = Path(tmp) / "PRINCE.EXE"
            exe.write_bytes(data)
            result = subprocess.run([stado, exe, Path(tmp) / "gen"], capture_output=True,
                                    timeout=120)
            if result.returncode != 1 or result.stderr != expected:
                raise ValueError(f"{label}: exit {result.returncode}, {result.stderr[:500]!r}")
    print(f"Full EXE and first MZ: {expected.decode().strip()}")
    setup = directory / "SETUP.EXE"
    if setup.is_file():
        crc, count, _ = SETUP[version]
        data = checked(setup, crc)
        with TemporaryDirectory(dir=SCRATCH) as tmp:
            exe = Path(tmp) / "SETUP.EXE"
            exe.write_bytes(data)
            out = Path(tmp) / "gen"
            result = subprocess.run([stado, exe, out], capture_output=True, timeout=120)
            if result.returncode:
                raise ValueError(f"SETUP.EXE: exit {result.returncode}, {result.stderr[:500]!r}")
            rows = (out / "manifest.tsv").read_bytes().splitlines()[1:]
            if len(rows) != count or rows[-1].split(b"\t")[1] != b"retf":
                raise ValueError("unexpected SETUP.EXE unpacker manifest")
        print(f"SETUP.EXE: {count} instructions through RETF")


def startup(runner, version):
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        env = dict(os.environ, STADO_SDL_WINDOW="0", TPC_DIR=tmp, TMPDIR=tmp)
        result = subprocess.run([runner.resolve()], cwd=tmp, env=env, input=b"",
                                capture_output=True, timeout=10)
    expected = f"stado: unknown indirect destination at {SETUP[version][2]}"
    if (result.returncode != 125 or result.stdout
            or not result.stderr.startswith(expected.encode() + b"\n")):
        raise ValueError(f"{runner}: exit {result.returncode}, {result.stderr[:500]!r}")
    print(f"{runner}: exit 125, {expected}")


def check_trace(trace, parts, reload):
    calls = list(struct.iter_unpack("<4H", trace))
    if not calls or calls[0][0] != 0x4200 or len(calls) >= TRACE_CAPACITY:
        raise ValueError("invalid or full DOS trace")
    # The first absolute seek loads the startup data. For each overlay the
    # manager seeks to its payload, then back to the relocation table.
    exe = calls[0][1]
    seeks = [cx << 16 | dx for ax, bx, cx, dx in calls if ax == 0x4200 and bx == exe]
    expected = [pos for n in LOAD_ORDER for pos in (parts[n].payload, parts[n].table)]
    if seeks != expected:
        raise ValueError(f"unexpected EXE seeks: {seeks}")
    transfers = []
    for i, (ax, bx, cx, _) in enumerate(calls):
        if ax == 0x4200:
            continue
        if reload and calls[i - 1] != (0x4200, bx, 0, 252 + SLOT_SIZE):
            raise ValueError("expected a seek to the second save slot")
        transfers.append((ax >> 8, cx))
    if transfers != [(0x3f if reload else 0x40, SLOT_SIZE), (0x40, SLOT_SIZE)]:
        raise ValueError(f"unexpected save transfers: {transfers}")


def play(dosbox, files, parts, saved=None):
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        work = Path(tmp) / "GAME"
        work.mkdir()
        for name, data in files.items():
            (work / name).write_bytes(data)
        save = work / "PRINCE.SAV"
        if saved is not None:
            save.write_bytes(saved)
        source = Path(__file__).with_suffix(".s").resolve()
        tools = dict(os.environ, TMPDIR=tmp)
        subprocess.run(["as", "--32", "--defsym", f"reload={int(saved is not None)}",
                        "--defsym", f"slot_size={SLOT_SIZE}",
                        "--defsym", f"capacity={TRACE_CAPACITY}", source, "-o", "keys.o"],
                       cwd=tmp, env=tools, check=True)
        subprocess.run(["ld", "-m", "elf_i386", "--oformat", "binary", "-Ttext", "0x100",
                        "keys.o", "-o", work / "KEYS.COM"], cwd=tmp, env=tools, check=True)
        # Only dump the trace if the game itself returned DOS status zero.
        args = [dosbox, "-defaultconf", "-defaultmapper", "-fastlaunch", "-silent",
                "-set", "cpu cycles=12000", "-set", "cpu turbo=true",
                "-set", "cpu stop turbo on key=false", "-c", "mount c GAME", "-c", "c:",
                "-c", "date 01-01-1994", "-c", "time 12:00:00", "-c", "KEYS.COM",
                "-c", "PRINCE NOLOADSOUND NOSOUNDS", "-c", "if errorlevel 1 exit",
                "-c", "KEYS.COM dump >TRACE.BIN", "-c", "exit"]
        env = dict(TZ="UTC", LC_ALL="C", HOME=tmp, TMPDIR=tmp,
                   SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
        subprocess.run(args, cwd=tmp, env=env, stdin=subprocess.DEVNULL, check=True, timeout=60,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        trace = work / "TRACE.BIN"
        if not trace.is_file():
            raise ValueError("PRINCE did not exit cleanly under DOSBox-X")
        check_trace(trace.read_bytes(), parts, saved is not None)
        return save.read_bytes()


def reference(directory, version, image, parts):
    dosbox = find_dosbox()
    column = 0 if version == "IR" else 1
    files = {name: checked(directory / name, crc[column]) for name, crc in DATA.items()}
    files["PRINCE.EXE"] = image
    files["CONFIG.DAT"] = bytes(32)
    # Even silent startup opens both sound archives. Supply empty DAT indexes.
    files["IBMSND.DAT"] = files["NISIBM.DAT"] = struct.pack("<IHH", 6, 2, 0)
    saved = play(dosbox, files, parts)
    digest = hashlib.sha256(saved).hexdigest()
    if digest != SAVE_SHA256:
        raise ValueError(f"unexpected PRINCE.SAV: {len(saved)} bytes, SHA-256 {digest}")
    print(f"DOSBox-X: overlays {LOAD_ORDER}, saved ab and c ({len(saved)} bytes)")
    if play(dosbox, files, parts, saved) != saved:
        raise ValueError("PRINCE.SAV changed on load")
    print("DOSBox-X: read and rewrote slot c, save unchanged; quit at the manual prompt")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="directory containing PRINCE.EXE")
    parser.add_argument("--stado", type=Path, help="check translation and optional SETUP.EXE")
    parser.add_argument("--setup-runner", type=Path, action="append", default=[],
                        help="check a native Linux SETUP runner (repeatable)")
    parser.add_argument("--reference", action="store_true", help="save and load under DOSBox-X")
    args = parser.parse_args()
    try:
        image = (args.directory / "PRINCE.EXE").read_bytes()
        digest = hashlib.sha256(image).hexdigest()
        if digest not in RELEASES:
            raise ValueError(f"unknown PRINCE.EXE SHA-256 {digest}; see corpus/POP2.md")
        version = RELEASES[digest]
        end, address, parts = inspect(image, version)
        if args.stado or args.setup_runner or args.reference:
            SCRATCH.mkdir(parents=True, exist_ok=True)
        if args.stado:
            translate(args.stado.resolve(), args.directory, version, image, end, address)
        for runner in args.setup_runner:
            startup(runner, version)
        if args.reference:
            reference(args.directory, version, image, parts)
    except (OSError, ValueError, struct.error, subprocess.SubprocessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
