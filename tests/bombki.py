"""Optional native playthrough using a BOMBKI runner."""
import pathlib
import subprocess
import sys
import tempfile


def check(runner):
    # KeyPressed leaves the first letter pending; ReadKey after the
    # introduction consumes the space before the first movement command.
    commands = b"CZLOWIEK\r\nTEX\x7fST\n POLNOC\nEXIT\nPOLODNIE\nEXIT\n"
    scratch = pathlib.Path(__file__).resolve().parents[1] / "build/tmp"
    scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=scratch) as work:
        run = subprocess.run([runner], cwd=work, input=commands, capture_output=True,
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
    check(pathlib.Path(sys.argv[1]).resolve())
