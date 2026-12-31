"""Build a three-image runner from synthetic MZ inputs with overlapping IPs."""
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]


def image(code):
    size = 32 + len(code)
    header = struct.pack("<14H", 0x5a4d, size, 1, 0, 2, 256, 65535,
                         0, 0x1000, 0, 0, 0, 28, 0)
    return header + bytes(4) + code


def main():
    scratch = ROOT / "build/tmp"
    scratch.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=scratch) as tmp:
        work = Path(tmp)
        inputs = work / "inputs"
        inputs.mkdir()
        # Look up both names via DOS AH=43h. Each input starts at CS:0000.
        code = bytearray(b"\x0e\x1f")  # PUSH CS; POP DS
        names = b"B.EXE\0C.EXE\0"
        for offset in (34, 40):
            code += b"\xba" + struct.pack("<H", offset) + b"\xb8\0\x43\xcd\x21"
            code += bytes([0x72, 28 - len(code) - 2])  # JC failure
        code += b"\xb0\0\xb4\x4c\xcd\x21"
        code += b"\xb0\x01\xb4\x4c\xcd\x21"
        (inputs / "A.EXE").write_bytes(image(code + names))
        for name in ("b.exe", "C.EXE"):
            (inputs / name).write_bytes(image(b"\xb0\x02\xb4\x4c\xcd\x21"))
        build = [ROOT / "tools/build.sh", "--join", inputs / "b.exe", "--join",
                 inputs / "C.EXE", inputs / "A.EXE"]
        runner = work / "runner"
        for jobs, profile in (("1", "dev"), ("2", "release"), ("1", "release")):
            env = dict(os.environ, STADO_JOBS=jobs, STADO_PROFILE=profile)
            if profile == "dev":
                env["CCACHE_DISABLE"] = "1"
            subprocess.run([*build, runner], env=env, check=True)
            subprocess.run([runner], cwd=work, timeout=5, check=True)
            if profile == "dev":
                baseline = runner.read_bytes()
            elif runner.read_bytes() != baseline:
                raise ValueError("build settings changed the native runner")
        for jobs in ("0", "-1", "many"):
            result = subprocess.run([*build, runner], env=dict(os.environ, STADO_JOBS=jobs),
                                    capture_output=True)
            if result.returncode != 2 or b"STADO_JOBS" not in result.stderr:
                raise ValueError(f"accepted invalid STADO_JOBS={jobs!r}")
        for args, message in [
            ([*build, inputs / "b.exe"], b"replace an input"),
            ([*build[:4], inputs / "b.exe", build[-1], runner], b"duplicate linked DOS name"),
        ]:
            result = subprocess.run(args, capture_output=True)
            if not result.returncode or message not in result.stderr:
                raise ValueError(f"expected {message!r}, got {result.stderr!r}")
    print("Three-image build, DOS lookup and input validation passed")


if __name__ == "__main__":
    main()
