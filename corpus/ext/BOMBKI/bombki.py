"""Optional native playthrough using a BOMBKI runner."""
import argparse
import os
import pathlib
import subprocess
import sys
import tempfile
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[3] / "tests"))
from harness import ROOT, command


def check(runner, wine=False):
    # KeyPressed leaves the first letter pending; ReadKey after the
    # introduction consumes the space before the first movement command.
    commands = b"CZLOWIEK\r\nTEX\x7fST\n POLNOC\nEXIT\nPOLODNIE\nEXIT\n"
    scratch = ROOT / "build/tmp"
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch) as work:
        env = os.environ.copy()
        env["STADO_SDL_WINDOW"] = "0"
        run = subprocess.run(command(runner, env, wine), cwd=work, env=env,
                             input=commands, capture_output=True,
                             timeout=15, check=True)
    if run.stderr or b"\x1b[" in run.stdout:
        raise ValueError(f"unexpected diagnostics or terminal controls: {run.stderr!r}")
    text = run.stdout.decode("cp852")
    for marker in ("0.86", "CZLOWIEK\n", "WITAJ", ">POLNOC", ">EXIT",
                   "POLNOC-MIASTO", ">POLODNIE", ">EXIT", "WYJSCIE-POLNOC", ">"):
        _, found, text = text.partition(marker)
        if not found:
            raise ValueError(f"missing game output {marker!r}")
    print("BOMBKI: character creation, movement, exits and redirected EOF passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wine", action="store_true")
    parser.add_argument("runner", type=pathlib.Path)
    args = parser.parse_args()
    check(args.runner.resolve(), args.wine)
