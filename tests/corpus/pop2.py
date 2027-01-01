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

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from harness import ROOT, SCRATCH, find_dosbox

sys.path.insert(0, str(ROOT / "corpus/ext/POP2"))
from stage import checked, executable, resources, stage

# SETUP.EXE CRC32.
SETUP = {
    "IR": 0x07750100,
    "1.0": 0x2ad03ed9,
    "1.1": 0xe315fc03,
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
    # selects the descriptor by zero-based index. Static instruction keys
    # put each section in a separate paragraph-aligned range after the MZ.
    keys = {}
    key = (end - start + 15) // 16 * 16
    for n in range(2, 17):
        keys[n] = key
        key += parts[n].size
    jumps = {}
    gate = 0xcbd
    while image[manager + gate] == 0xe8:
        delta, op, off, seg, index = struct.unpack_from("<hB3H", image, manager + gate + 1)
        if (gate + 3 + delta != 0x558 or op != 0xea or index + 2 not in keys
                or not parts[index + 2].contains(seg * 16 + off)):
            raise ValueError(f"unexpected overlay gate at {cs:04x}:{gate:04x}")
        jumps[cs * 16 + gate + 3] = keys[index + 2] + seg * 16 + off - parts[index + 2].base
        gate += 10
    if len(jumps) != (36 if version == "IR" else 40):
        raise ValueError("unexpected RTLink gate count")
    sites = {}
    for r in relocations(image, table, count):
        if r < 3 or image[start + r - 3] != 0x9a:
            continue
        off, seg = struct.unpack_from("<HH", image, start + r - 2)
        if parts[2].base <= seg * 16 + off < data.base:
            sites.setdefault((seg, off), []).append(r - 3)
    shared = sum(len(refs) for (seg, off), refs in sites.items()
                 if sum(p.contains(seg * 16 + off) for p in code) > 1)
    print(f"{len(jumps)} gates; {sum(map(len, sites.values()))} relocated "
          f"far-call patterns to {len(sites)} distinct overlay addresses; "
          f"{shared} calls into overlapping ranges")
    target = ((end - start + 15) // 16, 0x8f0 if version == "IR" else 0x8e8)
    seg, off = target
    owners = [n for n, part in parts.items() if part.contains(seg * 16 + off)]
    if owners != [2, 3] or len(sites.get(target, [])) != 8:
        raise ValueError("unexpected references to the shared target")
    address = f"{seg:04x}:{off:04x}"
    print(f"{address}: 8 resident calls, first at {min(sites[target]):#x}; "
          "overlays 2 and 3 share this address")
    return end, manager, parts, sites[target], keys[3] + off, jumps


def malformed(image, end, manager, parts):
    yield image[:end], "truncated relocation table"
    yield image[:-16], "truncated payload"
    errors = {
        manager + 0xb1b + 14: "invalid or unsupported descriptor",
        manager + 0xcbd + 8: "invalid gate",
        parts[2].table + 2: "relocation outside section",
    }
    if parts[2].flags & 0x20:
        errors[parts[2].payload] = "unsupported compressed header"
    for pos, diagnostic in errors.items():
        yield image[:pos] + b"\xff\xff" + image[pos + 2:], diagnostic


def translate(stado, directory, version, image, layout, native, mouse, sound):
    end, manager, parts, refs, target, jumps = layout
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        work = Path(tmp)
        exe = work / "PRINCE.EXE"
        out = work / "gen"
        for data, why in malformed(image, end, manager, parts):
            exe.write_bytes(data)
            result = subprocess.run([stado, exe, out], capture_output=True, timeout=120)
            if (out.exists() or result.returncode != 1 or why.encode() not in result.stderr
                    or not result.stderr.startswith(b"stado: RTLink/Plus:")):
                raise ValueError(f"expected rejection ({why}), got {result.stderr[:500]!r}")
        exe.write_bytes(image)
        options = [arg for name in ("DSB_PRO.DRV", "MSB_PRO.DRV", "MMPU401.DRV")
                   for arg in ("--driver", directory / "SNDDRVRS" / name)] if sound else []
        subprocess.run([stado, *options, exe, out], check=True, timeout=120)
        rows = (out / "manifest.tsv").read_text().splitlines()[1:]
        graph = {int(at, 16): (op, kind, dst) for at, op, kind, dst
                 in (row.split("\t") for row in rows)}
        if len(graph) != len(rows):
            raise ValueError("duplicate manifest keys")
        for at, (op, kind, dst) in graph.items():
            if (kind not in ("seam", "native")
                    or (kind == "native" and op in ("call", "lcall", "jmp", "ljmp") and not dst)
                    or (dst and any(int(d, 16) not in graph for d in dst.split(",")))):
                raise ValueError(f"unresolved manifest entry at {at:#x}: {op} {kind} {dst}")
        for at, dest in jumps.items():
            if graph.get(at) != ("ljmp", "native", f"{dest:x}"):
                raise ValueError(f"gate jump at {at:#x} should select {dest:#x}")
        if any(graph.get(at) != ("lcall", "native", f"{target:x}") for at in refs):
            raise ValueError("expected eight native calls to overlay 3")
        print(f"Verified {len(rows)} instructions, overlay 3 key {target:#x}; malformed inputs rejected")
        if native:
            script = Path(__file__).with_suffix(".sh").resolve()
            subprocess.run(["bash", script, str(SLOT_SIZE), str(TRACE_CAPACITY)], cwd=work,
                           env=dict(os.environ, TMPDIR=tmp), check=True)
            sessions("Linux SDL3", lambda saved: play_native(work / "probe", directory, parts, saved, version, mouse, sound))
    setup = directory / "SETUP.EXE"
    if setup.is_file():
        crc = SETUP[version.removesuffix("-alt")]
        data = checked(setup, crc)
        with TemporaryDirectory(dir=SCRATCH) as tmp:
            exe = Path(tmp) / "SETUP.EXE"
            exe.write_bytes(data)
            out = Path(tmp) / "gen"
            result = subprocess.run([stado, exe, out], capture_output=True, timeout=120)
            if result.returncode or b"0 trap sites" not in result.stderr:
                raise ValueError(f"unexpected SETUP.EXE result: {result.stderr[:500]!r}")
        print("SETUP.EXE: verified translation")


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


def sound_files(directory):
    config = (directory / "CONFIG.DAT").read_bytes()
    names = ["CONFIG.DAT", "DIGISND.DAT", "MIDISND.DAT", "IBMSND.DAT",
             "NISDIGI.DAT", "NISMIDI.DAT", "NISIBM.DAT", "NIS3VC.DAT"]
    if config[6]:
        names.append("DIGI.DRV")
    if config[8]:
        names.extend(["MIDI.DRV", "PRESETS.DEF"])
    return {name: (directory / name).read_bytes() for name in names}


def play_native(runner, directory, parts, saved, version, mouse, sound):
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        work = Path(tmp)
        save = work / "PRINCE.SAV"
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(("STADO_", "POP2_"))}
        env.update(TPC_DIR=tmp, HOME=tmp, TMPDIR=tmp, STADO_SDL_WINDOW="1",
                   SDL_VIDEO_DRIVER="dummy", SDL_AUDIO_DRIVER="dummy")
        args = [runner, "NOLOADSOUND", "NOSOUNDS"]
        if mouse:
            env["STADO_MOUSE_ENABLED"] = "on"
        if saved is not None:
            env["POP2_RELOAD"] = "1"
            if version == "1.1-alt":
                env["POP2_ALT"] = "1"
            save.write_bytes(saved)
        stage(directory, work)
        if sound:
            args = [runner]
            for name, data in sound_files(directory).items():
                (work / name).write_bytes(data)
            config = (work / "CONFIG.DAT").read_bytes()
            env.update(POP2_MUSIC=str(config[8]), POP2_DIGITAL=str(config[6]), STADO_MT32="1")
        if saved is None:
            # Test a missing EXE, then an intact MZ with a changed overlay.
            exe = work / "PRINCE.EXE"
            original = exe.read_bytes()
            exe.unlink()
            changed = original[:-1] + bytes([original[-1] ^ 1])
            for data, why in ((None, b"unavailable on D:"), (changed, b"differs from translated input")):
                if data is not None:
                    exe.write_bytes(data)
                wrong = subprocess.run(args, cwd=tmp, env=env, input=b"",
                                       capture_output=True, timeout=5)
                if wrong.returncode != 125 or why not in wrong.stderr:
                    raise ValueError(f"expected {why!r}, got {wrong.stderr[:500]!r}")
            exe.write_bytes(original)
            if sound and (work / "DIGI.DRV").is_file():
                driver = work / "DIGI.DRV"
                original = driver.read_bytes()
                # The guest skips the description, but it is part of the driver identity.
                driver.write_bytes(bytes([original[0] ^ 1]) + original[1:])
                wrong = subprocess.run(args, cwd=tmp, env=env, input=b"",
                                       capture_output=True, timeout=10)
                if wrong.returncode != 125 or b"unexpected overlay destination" not in wrong.stderr:
                    raise ValueError(f"changed driver accepted: {wrong.stderr[:500]!r}")
                driver.write_bytes(original)
        result = subprocess.run(args, cwd=tmp, env=env, input=b"", stdout=subprocess.PIPE,
                                timeout=45)
        if result.returncode:
            raise ValueError(f"native status {result.returncode}: {result.stdout[-300:]!r}")
        check_trace(result.stdout, parts, saved is not None)
        return save.read_bytes()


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
                        "--defsym", f"mt32={int(files['CONFIG.DAT'][8] == 40)}",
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
                 "-c", "PRINCE" if "DIGISND.DAT" in files else "PRINCE NOLOADSOUND NOSOUNDS",
                 "-c", "if errorlevel 1 exit",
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


def sessions(label, run):
    saved = run(None)
    digest = hashlib.sha256(saved).hexdigest()
    if digest != SAVE_SHA256:
        raise ValueError(f"unexpected PRINCE.SAV: {len(saved)} bytes, SHA-256 {digest}")
    print(f"{label}: overlays {LOAD_ORDER}, saved ab and c ({len(saved)} bytes)")
    if run(saved) != saved:
        raise ValueError("PRINCE.SAV changed on load")
    print(f"{label}: read and rewrote slot c, save unchanged; quit normally")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, nargs="?",
                        default=os.getenv("POP2_DIR") or ROOT / "corpus/ext/POP2/bin",
                        help="directory containing PRINCE.EXE (default: POP2_DIR or corpus/ext/POP2/bin)")
    parser.add_argument("--stado", type=Path, help="check translation and optional SETUP.EXE")
    parser.add_argument("--reference", action="store_true", help="save and load under DOSBox-X")
    parser.add_argument("--native", action="store_true", help="run the Linux SDL3 test with --stado")
    parser.add_argument("--mouse", action="store_true", help="enable SDL mouse input in the native test")
    parser.add_argument("--sound", action="store_true", help="use installed sound drivers and configuration")
    args = parser.parse_args()
    if args.native and not args.stado:
        parser.error("--native requires --stado")
    try:
        image, version = executable(args.directory)
        layout = inspect(image, version)
        if args.stado or args.reference:
            SCRATCH.mkdir(parents=True, exist_ok=True)
        if args.stado:
            translate(args.stado.resolve(), args.directory, version, image, layout, args.native, args.mouse, args.sound)
        if args.reference:
            dosbox = find_dosbox()
            files = resources(args.directory, image, version)
            if args.sound:
                files.update(sound_files(args.directory))
            sessions("DOSBox-X", lambda saved: play(dosbox, files, layout[2], saved))
    except (OSError, ValueError, struct.error, subprocess.SubprocessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
