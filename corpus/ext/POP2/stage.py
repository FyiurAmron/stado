"""Stage a local installation or the minimal silent rooftops fixture."""

import argparse
import hashlib
from pathlib import Path
import struct
import zlib

RELEASES = {
    "bb8e9a3f3d648df6033557671aecb9e372de48c0af19e1feb76780afb1b01756": "IR",
    "17d0ddcbe66bea2652aa566d0cf8dba631d8e14e7838257aa268793f1f742f26": "1.0",
    "c92298b62fc04fe66a0270fbaf082d7d7a5e37d0b5b7ed5adafccd43b26a67d7": "1.1",
    "daa7c40e48ef3785765d3c99141b924815cb512ba3c52d621303584010f36f48": "1.1-alt",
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


def executable(directory):
    image = (directory / "PRINCE.EXE").read_bytes()
    digest = hashlib.sha256(image).hexdigest()
    if digest not in RELEASES:
        raise ValueError(f"unknown PRINCE.EXE SHA-256 {digest}; see corpus/POP2.md")
    return image, RELEASES[digest]


def checked(path, crc):
    data = path.read_bytes()
    if zlib.crc32(data) != crc:
        raise ValueError(f"{path}: expected CRC32 {crc:08x}")
    return data


def resources(directory, image, version):
    column = 0 if version == "IR" else 1
    files = {name: checked(directory / name, crc[column]) for name, crc in DATA.items()}
    files["PRINCE.EXE"] = image
    files["CONFIG.DAT"] = bytes(32)
    # Even silent startup opens both sound archives. Supply empty DAT indexes.
    files["IBMSND.DAT"] = files["NISIBM.DAT"] = struct.pack("<IHH", 6, 2, 0)
    return files


def installed(directory):
    files = {}
    for folder, patterns in (("", ("*.DAT", "DIGI.DRV", "MIDI.DRV", "PRESETS.DEF", "SETUP.EXE", "SETUP.CFG")),
                             ("SNDDRVRS", ("*.DRV", "*.DEF"))):
        for pattern in patterns:
            for path in (directory / folder).glob(pattern):
                if path.is_file() and not path.is_symlink():
                    files[str(path.relative_to(directory))] = path.read_bytes()
    return files


def stage(directory, out, full=False):
    if out.is_symlink() or out.resolve() == directory.resolve():
        raise ValueError("choose a separate output directory")
    image, version = executable(directory)
    files = resources(directory, image, version)
    if full:
        for name in ("IBMSND.DAT", "NISIBM.DAT", "CONFIG.DAT"):
            del files[name]
        files.update(installed(directory))
    files[".stado-config"] = Path(__file__).with_name(".stado-config").read_bytes()
    out.mkdir(parents=True, exist_ok=True)
    # Rebuilding must never replace a save, an existing configuration or a
    # different release's resources. Check everything before adding new files.
    missing = []
    for name, data in files.items():
        path = out / name
        if path.is_symlink() or path.parent.is_symlink():
            raise ValueError(f"refusing symbolic link: {path}")
        if full and (out / "CONFIG.DAT").exists() and name in ("DIGI.DRV", "MIDI.DRV", "PRESETS.DEF"):
            continue
        if not path.exists():
            missing.append(path)
        elif name not in ("CONFIG.DAT", ".stado-config", "SETUP.DAT", "DIGI.DRV",
                          "MIDI.DRV", "PRESETS.DEF") and path.read_bytes() != data:
            raise ValueError(f"{path} differs; move the old build aside before switching releases")
    for path in missing:
        path.parent.mkdir(exist_ok=True)
        with path.open("xb") as f:
            f.write(files[str(path.relative_to(out))])
    return version


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--full", action="store_true")
    args = parser.parse_args()
    try:
        print(f"Staged POP2 {stage(args.directory, args.out, args.full)} in {args.out}")
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
