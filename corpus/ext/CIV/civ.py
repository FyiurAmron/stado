#!/usr/bin/env python3
"""Check DOS Civilization. See corpus/ext/CIV/CIVILIZATION.md."""

import argparse
import hashlib
import os
from pathlib import Path
import re
import shlex
import shutil
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests"))
from harness import SCRATCH, find_dosbox

GAME = Path(__file__).resolve().parent / "bin"
V1 = "68c4ef132963b066fbeb42314047856ff8f9792a5fde2bdbc05bb23a0ec54970"
V5 = "22de2748e3089793644c7e501e2a95b553010ddec34a7ff42f4395cf779c9c2a"
SILENT = ("MISC.EXE", "MGRAPHIC.EXE", "NSOUND.CVL")
# Unmodified DOSBox-X, clock set to 2026-12-30 12:00:00.
SAVE_SHA256 = {
    "SVE": "db29d82a7fd6c8060065259befb51ab7883c9f23e789f914ec0f75e47d33d1e1",
    "MAP": "28af19f0c9a533350d2a93d1eabac3b33628821c35be1ded640912d339ca5e2e",
}
DRIVERS = {
    "MISC.EXE": 0xd3028214,
    "NSOUND.CVL": 0x9318cc55,
    "ISOUND.CVL": 0x2a7618bc,
    "ASOUND.CVL": 0xc903b4dd,
    "RSOUND.CVL": 0x5be5c1c9,
    "MGRAPHIC.EXE": 0x636f5f27,
    "EGRAPHIC.EXE": 0xcfdbd350,
    "TGRAPHIC.EXE": 0xee1cf4b0,
}
# The setup disk checks also search for files that this playthrough never opens.
DATA = """FONTS.CV INTRO.TXT CREDITS.TXT STORY.TXT KING.TXT BLURB0.TXT LOGO.PIC
BIRTH0.PIC BIRTH1.PIC BIRTH2.PIC TORCH.PIC MAP.PIC DOCKER.PIC SP299.PIC TER257.PIC
SP257.PIC DIFFS.PIC GOVT0A.PIC KING00.PIC KING08.PIC BIRTH1.PAL SP256.PAL BACK0A.PAL""".split()


def sectors(size):
    return (size + 511) // 512


def unpack(image):
    """Rebuild the resident MZ for this EXEPACK variant, before relocation."""
    header = struct.unpack_from("<14H", image)
    start = header[4] * 16
    stub = start + header[11] * 16
    ip, cs, _, length, sp, ss, paragraphs, _ = struct.unpack_from("<8H", image, stub)
    packed = image[start:stub].rstrip(b"\xff")
    body = bytearray(paragraphs * 16)
    src, dst = len(packed), len(body)
    # Commands run backwards. The low bit marks the last run; the prefix
    # before it is already in place in the DOS load image.
    while True:
        size, op = struct.unpack_from("<HB", packed, src - 3)
        src -= 3
        dst -= size
        if op in (0xb0, 0xb1):
            src -= 1
            body[dst:dst + size] = packed[src:src + 1] * size
        elif op in (0xb2, 0xb3):
            src -= size
            body[dst:dst + size] = packed[src:src + size]
        else:
            raise ValueError(f"unknown EXEPACK command {op:#x}")
        if op & 1:
            break
    if src != dst:
        raise ValueError("EXEPACK prefix length mismatch")
    body[:dst] = packed[:src]

    # This stub's relocation table follows its code and error message.
    # Each 64 KiB block has a count followed by 16-bit offsets.
    table = bytearray()
    at = stub + 0x125
    for block in range(16):
        count, = struct.unpack_from("<H", image, at)
        at += 2
        for offset in struct.unpack_from(f"<{count}H", image, at):
            table += struct.pack("<HH", offset, block * 0x1000)
        at += 2 * count
    if at != stub + length:
        raise ValueError("EXEPACK relocation table length mismatch")
    # Keep the word following the MZ header (1) ahead of the fixups.
    skip = sectors(30 + len(table)) * 512
    total = skip + len(body)
    extra = ss + (sp + 15) // 16 - paragraphs
    mz = struct.pack("<15H", 0x5a4d, total % 512, sectors(total), len(table) // 4,
                     skip // 16, extra, 0xffff, ss, sp, 0, ip, cs, 30, 0, 1)
    print(f"EXEPACK: entry {header[11]:04x}:{header[10]:04x} -> {cs:04x}:{ip:04x}, "
          f"{len(body)} bytes, {len(table) // 4} relocations")
    return (mz + table).ljust(skip, b"\0") + body


def check_exe(image):
    digest = hashlib.sha256(image).hexdigest()
    if digest not in (V1, V5):
        raise ValueError(f"unknown CIV.EXE SHA-256 {digest}; expected 475.01 or v5")
    return digest


def inspect(image):
    v1 = check_exe(image) == V1
    resident = unpack(image)
    last, pages = struct.unpack_from("<HH", image, 2)
    end = (pages - 1) * 512 + (last or 512)
    print(f"Packed MZ: {end} bytes, first overlay at {pages * 512:#x}")
    parts = {0: resident[struct.unpack_from("<H", resident, 8)[0] * 16:]}
    frames = set()
    relocations = 0
    last_overlay = at = pages * 512
    while at < len(image):
        last_overlay = at
        _, tail, blocks, count, skip = struct.unpack_from("<5H", image, at)
        table, number = struct.unpack_from("<HH", image, at + 24)
        stop = at + (blocks - 1) * 512 + (tail or 512)
        parts[number] = image[at + skip * 16:stop]
        for i in range(count):
            _, frame = struct.unpack_from("<HH", image, at + table + i * 4)
            frames.add(frame)
        relocations += count
        at += blocks * 512
    frame, = frames
    window = max(len(body) for number, body in parts.items() if number)
    print(f"Overlays: {len(parts) - 1}, {relocations} relocations, "
          f"frame {frame:04x}, {(window + 15) // 16 * 16} bytes rounded up")
    # The handler consumes three inline bytes before resuming the caller.
    calls = [(caller, match.start(), *struct.unpack_from("<BH", body, match.end()))
             for caller, body in parts.items() for match in re.finditer(rb"\xcd\x3f", body)]
    targets = {(number, ip) for _, _, number, ip in calls
               if number and ip < len(parts.get(number, b""))}
    nested = sum(c != 0 for c, _, _, _ in calls)
    expected = (24, 168, 21, 84) if v1 else (24, 169, 20, 83)
    if (len(parts), len(calls), nested, len(targets)) != expected:
        raise ValueError("unexpected module or INT 3Fh count")
    print(f"INT 3Fh patterns: {len(calls)} ({nested} in overlays), "
          f"{len(targets)} distinct in-range targets")
    expanded = resident.ljust(sectors(len(resident)) * 512, b"\0") + image[pages * 512:]
    # Compiler block ranges are paragraph aligned, in module-number order.
    if v1:
        # A short unconditional jump skips the only call to overlay 16.
        if parts[0][0x2781:0x2788] != bytes.fromhex("eb05 cd3f100000"):
            raise ValueError("unexpected overlay 16 guard")
        del parts[16]
        calls = [call for call in calls if 16 not in (call[0], call[2])]
    bases = {}
    end = 0
    for number in sorted(parts):
        bases[number] = (end + 15) & ~15
        end = bases[number] + len(parts[number])
    edges = {bases[c] + at: bases[n] + ip for c, at, n, ip in calls}
    return image[:last_overlay], expanded, edges, end


def driver(path):
    data = path.read_bytes()
    if zlib.crc32(data) != DRIVERS[path.name]:
        raise ValueError(f"unexpected {path.name} (expected CRC32 {DRIVERS[path.name]:08x})")
    return data


def check_manifest(path, edges, exports, mouse):
    instructions = set()
    targets = set()
    calls = {}
    for line in path.read_text().splitlines()[1:]:
        address, opcode, kind, dest = line.split("\t")
        at = int(address, 16)
        if kind == "trap" or at in instructions:
            raise ValueError(f"trap or duplicate instruction at {address}")
        instructions.add(at)
        if dest:
            targets.update(int(t, 16) for t in dest.split(","))
            if opcode == "int" and kind == "seam":
                calls[at] = int(dest, 16)
    if calls != edges:
        raise ValueError("generated LINK call graph differs from inline operands")
    # Resident mouse callback, cursor redraw and far return.
    missing = (targets | exports | {at + 5 for at in calls} | mouse) - instructions
    if missing:
        raise ValueError(f"missing destination, export, callback or continuation at {min(missing):#x}")


def generate(stado, name, image, drivers=(), outputs=None, graph=None):
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        exe, out = Path(tmp) / name, Path(tmp) / "gen"
        exe.write_bytes(image)
        options = [arg for path in drivers for arg in ("--driver", path)]
        proc = subprocess.run([stado, *options, exe, out], capture_output=True, timeout=120)
        if proc.returncode == 0:
            if not (out / "manifest.tsv").is_file():
                raise ValueError(f"{name}: no manifest")
            if outputs is not None:
                # Only image.c embeds the temporary input path.
                for path in sorted(out.iterdir()):
                    data = path.read_bytes()
                    if path.name == "image.c":
                        data = re.sub(rb"^const char tpc_dir\[\].*$", b"", data, flags=re.M)
                    outputs[path.name] = hashlib.sha256(data).digest()
                check_manifest(out / "manifest.tsv", *graph)
            return b""
        if proc.returncode != 1 or not proc.stderr.startswith(b"stado: "):
            raise ValueError(f"{name}: exit {proc.returncode}, {proc.stderr[:500]!r}")
        if out.exists() and any(out.iterdir()):
            raise ValueError(f"{name}: generation left partial output")
        return proc.stderr


def compare(stado, directory, image, truncated, expanded, edges, end):
    drivers = [directory / name for name in SILENT]
    exports = set()
    for path in drivers:
        data = driver(path)
        start = struct.unpack_from("<H", data, 8)[0] * 16
        count, = struct.unpack_from("<H", data, start + 0x30)
        base = (end + 15) & ~15
        exports.update(base + ip for ip in struct.unpack_from(f"<{count}H", data, start + 0x32))
        end = base + len(data) - start
    v1 = check_exe(image) == V1
    mouse = {0x17cd} if v1 else {0x17db, 0x1821, 0x1829}
    generated = {}
    for label, exe in (("packed", image), ("expanded", expanded)):
        generated[label] = {}
        error = generate(stado, "CIV.EXE", exe, drivers, generated[label], (edges, exports, mouse))
        if error:
            raise ValueError(f"{label} CIV.EXE: {error[:500]!r}")
    if generated["packed"] != generated["expanded"]:
        raise ValueError("packed and independently expanded translations differ")
    print(f"Packed and expanded: identical translation, {len(edges)} LINK calls, "
          f"{len(set(edges.values()))} targets, "
          f"{len(exports)} distinct driver entries, no traps")
    error = generate(stado, "CIV.EXE", image)
    if not error.startswith(b"stado: missing --driver for slot "):
        raise ValueError(f"missing drivers: {error[:500]!r}")
    for name in ("EGRAPHIC.EXE", "TGRAPHIC.EXE"):
        graphics = directory / name
        if graphics.is_file():
            driver(graphics)
            error = generate(stado, "CIV.EXE", image, [drivers[0], graphics, drivers[2]])
            if error:
                raise ValueError(f"{name}: {error[:500]!r}")
            print(f"{name}: silent translation passed")
    if v1:
        return  # the malformed inputs below use v5 file offsets
    # Keep the first 22 modules. A reader that lost the original sector
    # boundaries or ignored the inline arguments would miss this reference.
    error = generate(stado, "CIV.EXE", truncated)
    if error != b"stado: INT 3Fh at 0x7551 references missing LINK overlay 23\n":
        raise ValueError(f"truncated CIV.EXE: {error[:500]!r}")
    print("Without the last overlay:", error.decode().strip())
    # This call used to lead discovery into the middle of a MOV. Make just
    # its inline offset invalid and require an error at the call itself.
    bad_target = bytearray(expanded)
    start = struct.unpack_from("<H", expanded, 8)[0] * 16
    struct.pack_into("<H", bad_target, start + 0x2c4e + 3, 0xffff)
    error = generate(stado, "CIV.EXE", bad_target)
    if error != b"stado: INT 3Fh at 0x2c4e: offset 0xffff outside LINK overlay 20\n":
        raise ValueError(f"bad overlay offset: {error[:500]!r}")
    print("Bad overlay offset:", error.decode().strip())
    # Follow the same call into overlay 20, which calls overlay 14 in turn.
    nested = bytearray(image)
    nested[0x46a00 + 0xcd1 + 2] = 254
    error = generate(stado, "CIV.EXE", nested)
    if error != b"stado: LINK overlay 20: INT 3Fh at 0xcd1 references missing LINK overlay 254\n":
        raise ValueError(f"nested call: {error[:500]!r}")
    print("Bad nested call:", error.decode().strip())
    print("Standalone probes (without the game's driver installer):")
    for name in DRIVERS:
        path = directory / name
        if not path.is_file():
            continue
        # The nominal MZ entry points into a text label. Try each exported
        # routine alone, with the original load image and fixups intact.
        data = bytearray(driver(path))
        if name == "MGRAPHIC.EXE":
            error = generate(stado, name, data)
            if error != b"stado: target 0000:5083 outside load module\n":
                raise ValueError(f"standalone {name}: {error[:500]!r}")
            print(f"Standalone {name}:", error.decode().strip())
        start = struct.unpack_from("<H", data, 8)[0] * 16
        cs, _, _, first, count = struct.unpack_from("<5H", data, start + 0x28)
        entries = set(struct.unpack_from(f"<{count}H", data, start + 0x32))
        failed = []
        for ip in sorted(entries):
            struct.pack_into("<HH", data, 20, ip, cs)
            error = generate(stado, name, data)
            if error:
                if not error.startswith(b"stado: static verification failed"):
                    raise ValueError(f"{name} entry {ip:04x}: {error[:500]!r}")
                failed.append(f"{ip:04x}")
        print(f"{name} slots {first}-{first + count - 1}: "
              f"{len(entries) - len(failed)}/{len(entries)} distinct entries generated"
              + (f"; failed at {', '.join(failed)}" if failed else ""))


GRAPHICS = {"vga": 1, "mcga": 2, "ega": 3}
SOUND = {"none": (1, "NSOUND.CVL"), "speaker": (2, "ISOUND.CVL"),
         "adlib": (4, "ASOUND.CVL"), "mt32": (5, "RSOUND.CVL")}


def stage(home, directory, image, graphics, sound):
    work = Path(home) / "GAME"
    work.mkdir()
    (work / "CIV.EXE").write_bytes(image)
    for name in SILENT:
        (work / name).write_bytes(driver(directory / name))
    module = SOUND[sound][1]
    (work / module).write_bytes(driver(directory / module))
    for name in DATA:
        shutil.copyfile(directory / name, work / name)
    if graphics == "ega":
        (work / "EGRAPHIC.EXE").write_bytes(driver(directory / "EGRAPHIC.EXE"))
        shutil.copyfile(directory / "SPRITES.PIC", work / "SPRITES.PIC")
    return work


def play(dosbox, directory, image, graphics, sound, saved=None):
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        work = stage(tmp, directory, image, graphics, sound)
        slot = int(saved is not None)
        if saved is not None:
            for ext, data in saved.items():
                (work / f"CIVIL0.{ext}").write_bytes(data)
        source = Path(__file__).with_suffix(".s").resolve()
        tools = dict(os.environ, TMPDIR=tmp)
        subprocess.run(["as", "--32", "--defsym", f"reload={slot}", "--defsym",
                        f"graphics={GRAPHICS[graphics]}", "--defsym", f"sound={SOUND[sound][0]}",
                        source, "-o", "keys.o"],
                       cwd=tmp, env=tools, check=True)
        subprocess.run(["ld", "-m", "elf_i386", "--oformat", "binary", "-Ttext", "0x100",
                        "keys.o", "-o", work / "KEYS.COM"], cwd=tmp, env=tools, check=True)
        # A normal quit returns DOS status 3. DOSBox-X reports only its own
        # status to the host, so leave a marker for that exact guest result.
        # EGA planar drawing needs more work per guest tick on 475.01.
        cycles = 20000 if graphics == "ega" else 12000
        args = [dosbox, "-defaultconf", "-defaultmapper", "-fastlaunch", "-silent",
                "-set", f"cpu cycles={cycles}", "-set", "cpu turbo=true",
                "-set", "cpu stop turbo on key=false", "-c", "mount c GAME", "-c", "c:",
                "-c", "date 12/30/2026", "-c", "time 12:00:00",
                "-c", "KEYS.COM", "-c", "CIV", "-c", "if errorlevel 4 exit",
                "-c", "if errorlevel 3 echo OK>EXIT.TXT", "-c", "exit"]
        env = dict(TZ="UTC", LC_ALL="C", HOME=tmp, TMPDIR=tmp,
                   SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
        subprocess.run(args, cwd=tmp, env=env, stdin=subprocess.DEVNULL, check=True, timeout=60,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        marker = work / "EXIT.TXT"
        if not marker.is_file() or marker.read_bytes().strip() != b"OK":
            raise ValueError(f"CIV did not exit with DOS status 3 after saving slot {slot}")
        return {ext: (work / f"CIVIL{slot}.{ext}").read_bytes() for ext in ("SVE", "MAP")}


def check_save(saved, label):
    state = saved["SVE"]
    turn, civ, human, _, year, level, players = struct.unpack_from("<4Hh2H", state)
    if (len(state) != 37856 or state[30:37] != b"Caesar\0" or state[140:147] != b"Romans\0"
            or (turn, civ, human, year, level, players) != (1, 1, 2, -3980, 1, 255)):
        raise ValueError(f"unexpected game state: {state[:16].hex()}")
    if struct.unpack_from("<2s3H", saved["MAP"]) != (b"X0", len(saved["MAP"]) - 4, 320, 200):
        raise ValueError("unexpected CIVIL0.MAP header")
    for ext, digest in SAVE_SHA256.items():
        got = hashlib.sha256(saved[ext]).hexdigest()
        if got != digest:
            raise ValueError(f"{label}: CIVIL0.{ext} differs from DOSBox-X: {got}")
    print(f"{label}: Romans, Warlord, turn {turn}, {-year} BC, saved slot 0", flush=True)


def reference(directory, image, expanded, graphics, sound):
    dosbox = find_dosbox()
    saved = play(dosbox, directory, image, graphics, sound)
    check_save(saved, "DOSBox-X")
    for name, exe in (("original", image), ("expanded", expanded)):
        if play(dosbox, directory, exe, graphics, sound, saved) != saved:
            raise ValueError(f"{name}: save changed after reload")
        print(f"DOSBox-X ({name}): reloaded and saved slot 1, SVE and MAP identical", flush=True)
    return saved


def native(runner, directory, image, expected, mouse, graphics, sound):
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        home = Path(tmp)
        helper = home / "input.so"
        flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "sdl3"], text=True)
        env = dict(os.environ, TMPDIR=tmp, HOME=tmp, TZ="UTC", LC_ALL="C")
        env.pop("STADO_MIDI", None)
        extra = []
        if sound == "mt32":
            extra.append(Path(__file__).with_name("midi.c").resolve())
            env.update(STADO_MIDI="0:0", STADO_MT32="1")
        subprocess.run([os.environ.get("CC", "cc"), "-std=gnu11", "-shared", "-fPIC",
                        Path(__file__).with_suffix(".c").resolve(), "-o", helper,
                        *extra, *shlex.split(flags), "-ldl"], check=True, env=env)
        choice, _ = SOUND[sound]
        env.update(CIV_GRAPHICS=str(GRAPHICS[graphics]), CIV_SOUND=str(choice),
                   LD_PRELOAD=str(helper), STADO_SDL_WINDOW="1", STADO_FILTER="nearest",
                   STADO_SCALE="2", STADO_ASPECT="square", STADO_FULLSCREEN="off", STADO_MOUSE_GRAB="off",
                   SDL_VIDEO_DRIVER="dummy", SDL_AUDIO_DRIVER="dummy")
        env.pop("CIV_RELOAD", None)
        env.pop("CIV_MOUSE", None)
        if mouse:
            env["CIV_MOUSE"] = "1"
        label = f"Linux SDL3 {graphics} {sound} " + ("mouse and keyboard" if mouse else "keyboard only")
        for slot in (0, 1):
            root = home / str(slot)
            root.mkdir()
            work = stage(root, directory, image, graphics, sound)
            if slot:
                env["CIV_RELOAD"] = "1"
                for ext, data in saved.items():
                    (work / f"CIVIL0.{ext}").write_bytes(data)
            # Keep stdin attached to a terminal so DOS reads use the SDL
            # window once it opens, just as in an interactive session.
            import pty
            master, slave = pty.openpty()
            try:
                proc = subprocess.run([runner], cwd=work, env=env, stdin=slave,
                                      capture_output=True, timeout=100)
            finally:
                os.close(master)
                os.close(slave)
            if proc.returncode != 3 or proc.stderr or b"SDL3: 320x200 map" not in proc.stdout:
                raise ValueError(f"{label} slot {slot}: exit {proc.returncode}, "
                                 f"output {proc.stdout[-200:]!r}, errors {proc.stderr[:500]!r}")
            if not slot and sound == "mt32":
                for event in (b"MIDI: note on", b"MIDI: timbre upload"):
                    if event not in proc.stdout:
                        raise ValueError(f"{label}: missing {event!r}")
            elif not slot and (b"SDL3: nonzero samples" in proc.stdout) != (sound != "none"):
                raise ValueError(f"{label}: unexpected audio activity or silence")
            result = {ext: (work / f"CIVIL{slot}.{ext}").read_bytes() for ext in SAVE_SHA256}
            if not slot:
                check_save(result, label)
                if expected is not None and result != expected:
                    raise ValueError("native save differs from DOSBox-X")
                saved = result
            elif result != saved or any((work / f"CIVIL0.{ext}").read_bytes() != data
                                        for ext, data in saved.items()):
                raise ValueError("native save changed after reload")
        print(f"{label}: reloaded slot 0, saved slot 1, SVE and MAP identical to DOSBox-X")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, nargs="?", default=GAME, help="directory containing CIV.EXE")
    parser.add_argument("--stado", type=Path, help="probe translation of the game and drivers")
    parser.add_argument("--reference", action="store_true", help="save and reload under DOSBox-X")
    parser.add_argument("--native", type=Path, help="exercise a Linux SDL3 runner")
    parser.add_argument("--graphics", choices=GRAPHICS, default="vga")
    parser.add_argument("--sound", choices=SOUND, default="none")
    parser.add_argument("--check-files", action="store_true", help="check the EXE and silent VGA drivers")
    args = parser.parse_args()
    if args.check_files and (args.native or args.reference or args.stado):
        parser.error("--check-files is a standalone check")
    try:
        image = (args.directory / "CIV.EXE").read_bytes()
        version = check_exe(image)
        if version == V1:
            SAVE_SHA256["SVE"] = "71843b1eff652bf8fb759a648217872ceea19f9f3860dce0f07c3a7239d2079e"
        if args.sound != "none":
            # DOSBox-X sets bit 4 at SVE offset 35492 with audio enabled.
            SAVE_SHA256["SVE"] = ("d17ad38dafa54c790f31d95e9123d89de9a6564459f05525ea3929f9323291ef"
                                  if version == V1 else
                                  "bcfb8fec904a8334c9a5fea5dbcdd55fa9eb73f598391842e44d87392a3ff45d")
        if args.graphics == "ega":
            SAVE_SHA256["MAP"] = "7894d5707ac529bc17b7d04ae85e4e75b6fe17c28f7388ed8a3bf07eb86ff177"
            if version == V1:
                SAVE_SHA256["SVE"] = ("7434f909ab308c62904a9e0a19358c426f69e016189cc5f105face283c1178ed"
                                      if args.sound == "none" else
                                      "2fefbc61934bd9134b8862b1b0bc3dadf58f4686a701c89203cbc61470e8eeaf")
        if args.check_files:
            for name in SILENT:
                driver(args.directory / name)
            for name in DATA:
                if not (args.directory / name).is_file():
                    raise ValueError(f"missing {name}")
            return
        truncated, expanded, edges, end = inspect(image)
        if args.stado or args.reference or args.native:
            SCRATCH.mkdir(parents=True, exist_ok=True)
        if args.stado:
            compare(args.stado.resolve(), args.directory, image, truncated, expanded, edges, end)
        saved = reference(args.directory, image, expanded, args.graphics, args.sound) if args.reference else None
        if args.native:
            for mouse in (False, True):
                native(args.native.resolve(), args.directory, image, saved, mouse, args.graphics, args.sound)
    except (OSError, ValueError, struct.error, subprocess.SubprocessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
