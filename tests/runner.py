"""Launch a native runner or a Windows build with an isolated Wine prefix."""

import os
from pathlib import Path
import shutil
import subprocess


def command(runner, env, wine):
    if not wine:
        return [runner]
    root = Path(__file__).resolve().parents[1]
    prefix = root / "build/tmp/wine-platform"
    env.update({k: v for k, v in os.environ.items() if k not in env})
    env.update(WINEDEBUG="-all", WINEPREFIX=str(prefix), TZ="UTC", LC_ALL="C",
               TMPDIR=str(root / "build/tmp"))
    if not shutil.which("wine"):
        raise ValueError("--wine requires Wine")
    if not (prefix / "system.reg").exists():
        subprocess.run(["wineboot", "-u"], env=env, check=True, timeout=90,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return ["wine", runner]
