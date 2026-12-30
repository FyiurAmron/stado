"""Shared by the test scripts: launch native, Wine and DOSBox-X programs."""

import os
from pathlib import Path
import shutil
import subprocess
from time import perf_counter

ROOT = Path(__file__).resolve().parents[1]
SCRATCH = ROOT / "build/tmp/static-check"


def command(runner, env, wine):
    """Use an isolated Wine prefix for a Windows build."""
    if not wine:
        return [runner]
    prefix = ROOT / "build/tmp/wine-platform"
    env.update({k: v for k, v in os.environ.items() if k not in env})
    env.update(WINEDEBUG="-all", WINEPREFIX=str(prefix), TZ="UTC", LC_ALL="C",
               TMPDIR=str(ROOT / "build/tmp"))
    if not shutil.which("wine"):
        raise ValueError("--wine requires Wine")
    if not (prefix / "system.reg").exists():
        subprocess.run(["wineboot", "-u"], env=env, check=True, timeout=90,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return ["wine", runner]


def find_dosbox(path=None):
    reference = path or os.getenv("DOSBOX_X") or shutil.which("dosbox-x")
    if not reference:
        raise ValueError("install dosbox-x on PATH, supply --dosbox-x PATH or set DOSBOX_X")
    reference = Path(reference).resolve()
    if not reference.is_file() or not os.access(reference, os.X_OK):
        raise ValueError(f"expected a DOSBox-X executable at {reference}")
    return reference


def run_dosbox(runner, work, command, *, cycles=30000, timeout=15):
    # DOSBox-X reports its own status to the host. Capture the guest ERRORLEVEL
    # before any other DOS command; only 0 and 1 are valid for these cases.
    batch = f"""@echo off
{command} >GUEST.LOG
if errorlevel 2 goto failed
if errorlevel 1 goto error
echo 0>EXIT.TXT
goto done
:error
echo 1>EXIT.TXT
goto done
:failed
echo unexpected>EXIT.TXT
:done
exit
"""
    home = work.parent
    script, log, status = (work / name for name in ("RUN.BAT", "GUEST.LOG", "EXIT.TXT"))
    script.write_bytes(batch.replace("\n", "\r\n").encode("ascii"))
    env = dict(TZ="UTC", LC_ALL="C", HOME=str(home), TMPDIR=str(home),
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    args = [runner, "-defaultconf", "-defaultmapper", "-fastlaunch", "-silent",
            "-set", f"cpu cycles={cycles}", "-c", f"mount c {work.name}",
            "-c", "c:", "-c", "RUN.BAT"]
    start = perf_counter()
    proc = subprocess.run(args, cwd=home, env=env, stdin=subprocess.DEVNULL,
                          capture_output=True, timeout=timeout)
    ms = 1000 * (perf_counter() - start)
    if proc.returncode or not log.is_file() or not status.is_file():
        raise ValueError(f"DOSBox-X failed (host exit {proc.returncode}): {proc.stderr[-1500:]!r}")
    level = status.read_bytes().strip()
    if level not in (b"0", b"1"):
        raise ValueError(f"unexpected DOS ERRORLEVEL: {level!r}, log={log.read_bytes()!r}")
    return int(level), log.read_bytes(), ms, {script, log, status}
