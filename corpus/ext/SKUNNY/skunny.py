"""Exercise SKUNNY runners without changing the original game data."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests"))
from harness import ROOT, command




def check(directory, wine, console):
    scratch = ROOT / "build/tmp"
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch) as work:
        data = Path(work)
        shutil.copytree(Path(__file__).resolve().parent / "bin", data, dirs_exist_ok=True,
                        ignore=shutil.ignore_patterns("*.EXE"))
        config = data / "PIZZA.GAM"
        original = config.read_bytes()

        def run(name, keys, status):
            env = dict(os.environ, STADO_SDL_WINDOW="0")
            runner = directory / (name + (".exe" if wine else ""))
            result = subprocess.run(command(runner, env, wine), cwd=data, env=env,
                                    input=keys, capture_output=True, timeout=30)
            if result.returncode != status or (status != 125 and result.stderr):
                raise ValueError(f"{name}: {result.returncode}, {result.stderr!r}")
            return result

        help_text = run("HELPME", b"\0P\x1bn", 3).stdout
        for marker in (b"Copysoft Trouble Shooting Guide", b"Conventional Memory",
                       b"Would you like to setup your SOUND BLASTER"):
            if marker not in help_text:
                raise ValueError(f"HELPME: missing {marker!r}")
        if config.read_bytes() != original:
            raise ValueError("HELPME changed settings after declining setup")
        if console and b"requires the sdl3 backend" not in run("PIZZA", b"", 125).stderr:
            raise ValueError("PIZZA: missing console graphics diagnostic")
        for missing in (False, True): # without settings, GAME closes a null FILE
            if missing:
                config.unlink()
            if b"Please Execute PIZZA.EXE" not in run("GAME", b"", 0).stdout:
                raise ValueError(f"GAME did not reject direct launch, {missing=}")
    print("SKUNNY help, configuration and launch checks passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--wine", action="store_true")
    parser.add_argument("--console", action="store_true")
    args = parser.parse_args()
    check(args.directory.resolve(), args.wine, args.console)
