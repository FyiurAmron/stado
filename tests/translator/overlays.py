#!/usr/bin/env python3
"""Build and run synthetic LINK overlays and a DOS EXEC driver on Linux."""
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[2]


def mz(code, fixes, number=0):
    size = 64 + len(code)
    header = struct.pack("<14H", 0x5a4d, size % 512, (size + 511) // 512,
                         len(fixes), 4, 0x500, 0xffff, 0x300, 0x1000, 0, 0, 0, 28, number)
    for pos in fixes:
        header += struct.pack("<HH", pos, 0x100 if number else 0)
    return header.ljust(64, b"\0") + code


def recursive(depth):
    # Each call increments module-local data. Recursing into the active
    # overlay must preserve it. Check the last return record and restored SP.
    code = b"\xb9" + struct.pack("<H", depth)
    code += bytes.fromhex("cd3f010000 3d8000 750c 81fc0010 7506 b000 b44c cd21 b001 b44c cd21")
    code = code[:9] + struct.pack("<H", depth) + code[11:]
    body = bytes.fromhex("2eff061200 49 7405 cd3f010000 2ea11200 cb 0000 0000")
    return mz(code, []).ljust(512, b"\0") + mz(body, [0x14], 1)


def program():
    # Both modules enter at 0100:0000. The inner call overwrites the outer
    # module's relocated data. RETF 2 must remove the argument in each case.
    inner = bytes.fromhex("b8ffff ca0200").ljust(16, b"\0") + b"\xff\xff"
    outer = bytes.fromhex("50 cd3f020000 2ea11000 ca0200").ljust(16, b"\0") + b"\x24\x02"
    code = bytearray()
    fixes = []

    def emit(s):
        code.extend(bytes.fromhex(s))

    def check(branch, error):
        emit(f"{branch}06 b0{error:02x} b44c cd21")

    def call(slot=0x142):
        fixes.append(len(code) + 3)
        code.extend(b"\x9a" + struct.pack("<HH", slot, 0))

    emit("50 cd3f010000 3d3412")
    check("74", 1)  # restored and relocated outer word
    emit("81fc0010")
    check("74", 2)  # SP
    emit("bb0005 b44a cd21")  # shrink PSP
    check("73", 3)
    emit("bb1000 b448 cd21")  # allocate 256 bytes
    check("73", 4)
    emit("0e1f 0e07 a36001")  # DS=ES=CS; store load segment
    emit("ba7001 bb6001 c70662019078 b8034b cd21")
    check("73", 5)
    # Test the relocation factor separately from the load address.
    emit("8e066001 26813e28009078")
    check("74", 9)
    emit("0e07 a16001 a36201 b8034b cd21")  # reload with factor = segment
    check("73", 10)
    emit("8e1e6001")  # DS = loaded driver
    # Install the relocated exports into seven-byte slots at CS:0140.
    emit("a12e00 b207 be3200 f6e2 8d3e4001 01c7")
    fixes.append(len(code) + 1)
    emit("b80000 8ec0 a12800 8b0e3000 81c70300 a5 ab e2f8")
    # A corrupted slot could point at a real block inside the same module.
    # Marker 3 substitutes the opcode-patching path for the export.
    emit("803e000003 7507 26c7064a015200")
    call(0x147)  # near-call slot patches the wrapper's far JMP operand
    emit("2e3b066001")
    check("74", 6)  # MOV AX,relocated driver segment
    # Exercise a supported opcode patch. The driver XORs ES:[DI] with AL.
    emit("bf8001 b030")
    call()
    emit("26803d65")
    check("74", 7)
    # If requested, try a stale slot after releasing or shrinking its allocation.
    emit("1e07 b449 803e000002 7505 b44a bb0100 cd21")
    check("73", 8)
    emit("803e000000")  # driver marker
    emit("7405")
    call()
    # Check that a file that would fit at this address before release or
    # shrink is rejected now (DOS insufficient memory).
    emit("0e1f 0e07 ba7001 bb6001 b8034b cd21")
    check("72", 11)
    emit("3d0800")
    check("74", 12)
    emit("b000 b44c cd21")
    assert len(code) < 0x130
    code = code.ljust(0x130, b"\0") + bytes.fromhex("2e8f063801 2eff2e0000")
    code = code.ljust(0x140, b"\0") + bytes.fromhex("0000ea00000000 e8e6ff00000000")
    code = code.ljust(0x170, b"\0") + b"MODULE.CVL\0"
    code = code.ljust(0x180, b"\0") + b"\x55"
    return (mz(code, fixes).ljust(512, b"\0") + mz(outer, [16], 1).ljust(512, b"\0")
            + mz(inner, [16], 2))


def calibration():
    # Count how many short vs. long delay loops fit between retraces.
    # The driver needs 256 * slow / (fast - slow) to fit in one word.
    def measure(delay):
        return bytes.fromhex("31db ec 2408 74fb ec 2408 75fb"  # BX=0, wait for falling edge
                             f" b9{delay:02x}00 e2fe 43 ec 2408 74f5")  # LOOP, INC BX, poll

    return (bytes.fromhex("bada03 fa")  # DX=3DAh, CLI; text mode also has 70 Hz retrace
            + measure(1) + bytes.fromhex("89de")  # SI = fast
            + measure(17) + bytes.fromhex(
                "fb 81fb0001 720c"  # even the slow loop must fit at least 256 times
                " 29de 7208 b80001 f7e3 f7f6 cb"  # reject reversed counts; MUL BX, DIV SI
                " b00d b44c cd21"))


def retrace():
    # First measure a masked 256-iteration LOOP before any VGA reads.
    # The elapsed count must be nonzero and below one millisecond.
    latch = bytes.fromhex("30c0 e643 e440 88c4 e440 86c4")
    delay = (bytes.fromhex("fa") + latch + bytes.fromhex("89c6 b90001 e2fe")
             + latch + bytes.fromhex("29c6 4e 81fefe03 7606 b00f b44c cd21 fb"))
    # Latch PIT channel 0 at consecutive rising edges. At 70 Hz mode 3
    # counts down by about 34,000 per frame, even on a coarse host clock.
    sample = bytes.fromhex("ec 2408 75fb ec 2408 74fb 30c0 e643 e440 88c4 e440 86c4")
    return (delay + bytes.fromhex("bada03 fa") + sample + bytes.fromhex("89c6") + sample
            + bytes.fromhex("fb 29c6 81ee007d 81fee00f 7606 b00e b44c cd21 b000 b44c cd21"))


def driver(marker=0, patch=0x30, initial=0x88, finish=b"\xcb", fixes=()):
    body = bytearray(0x40)
    body[0] = marker
    struct.pack_into("<7H", body, 0x28, 0, 0, 0, 0, 2, 0x40, 0x40)
    body += bytes.fromhex("2e803e010000 750a 2ec606010001 b80000 cb")
    body += bytes([0xb0, patch]) + bytes.fromhex("2ea25900") + bytes([0x26, initial, 0x05]) + finish
    return mz(body, [0x28, 0x2a, 0x4f, *fixes])


def main():
    scratch = ROOT / "build/tmp"
    scratch.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=scratch) as tmp:
        work = Path(tmp)
        exe, module, runner = work / "MAIN.EXE", work / "MODULE.CVL", work / "runner"
        exe.write_bytes(program())
        build = [ROOT / "tools/build.sh", "--driver", module, exe, runner]

        def run(status, message=b"", **env):
            result = subprocess.run([runner], cwd=work, capture_output=True, timeout=5,
                                    env={**os.environ, **env})
            if (result.returncode != status or message not in result.stderr
                    or (not message and result.stderr)):
                raise ValueError(f"exit {result.returncode} (expected {status}): {result.stderr!r}")

        def reject(message, extra=()):
            result = subprocess.run([*build[:3], *extra, exe, runner], capture_output=True, timeout=30)
            if result.returncode != 1 or message not in result.stderr or runner.exists():
                raise ValueError(f"expected {message!r}, got {result.stderr!r}")

        for offset, value, message in (
                (28, 0x2a, b"unsupported MZ driver directory"),  # duplicate fixup
                (36, 0xffff, b"outside load module"),
                (64 + 0x30, 0, b"invalid driver export range"),
                (64 + 0x2e, 255, b"invalid driver export range"),
                (64 + 0x32, 1, b"driver export outside code"),
                (64 + 0x34, 0xffff, b"driver export outside code"),
                (64 + 0x56, 0x5a, b"dynamic code")):  # patch ModRM, not opcode
            bad = bytearray(driver())
            struct.pack_into("<H", bad, offset, value)
            module.write_bytes(bad)
            reject(message)
        module.write_bytes(driver())
        setup = bytes.fromhex("a12e00 b207 be3200 f6e2")
        invalid = program().replace(setup, bytes.fromhex("be3200 8b062e00 6bc006"))
        exe.write_bytes(invalid.replace(bytes.fromhex("abe2f8 80"), bytes.fromhex("abe2f8 cb")))
        reject(b"missing driver installer")
        # A loop back to the copy instead of the slot adjustment is unsafe.
        # Stop just after the loop so the walker never enters unbound slots.
        exe.write_bytes(program().replace(bytes.fromhex("abe2f8 80"), bytes.fromhex("abe2fc cb")))
        reject(b"missing driver installer")
        exe.write_bytes(program())
        reject(b"duplicate driver file", ("--driver", module))
        reject(b"cannot combine --driver and --join", ("--join", exe))
        exe.write_bytes(mz(bytes.fromhex("b400 b44c cd21"), []))
        reject(b"--driver requires a LINK overlay executable")
        exe.write_bytes(program().replace(bytes.fromhex("2e8f063801"), bytes.fromhex("2e8f063701")))
        reject(b"unexpected driver operand patch")
        for variant in ("be3200 8b062e00 6bc007", "b207 be3200 a12e00 f6e2"):
            exe.write_bytes(program().replace(setup, bytes.fromhex(variant)))
            subprocess.run(build, check=True)
            run(0)
        exe.write_bytes(program())
        alternate = work / "ALT.CVL"
        alternate.write_bytes(driver(initial=0x20))
        subprocess.run([*build[:3], "--driver", alternate, exe, runner], check=True)
        run(0)
        module.write_bytes(alternate.read_bytes())
        run(0)
        for bad in (driver()[:-1], driver() + b"\0", driver(1)):
            module.write_bytes(bad)
            run(5)
        for marker in (1, 2, 3):
            module.write_bytes(driver(marker))
            subprocess.run(build, check=True)
            run(125, b"unknown indirect destination in driver slot")
        module.write_bytes(driver(patch=0x90))
        subprocess.run(build, check=True)
        run(125, b"unknown driver pixel operation")
        for initial in (0x30, 0x20, 0x08):
            module.write_bytes(driver(initial=initial))
            subprocess.run(build, check=True)
            run(0)
        # A relocated self-call must push the live segment and return twice.
        module.write_bytes(driver(finish=bytes.fromhex("9a61000000 cb cb"), fixes=(0x5e,)))
        subprocess.run(build, check=True)
        run(0)
        # A fixed host time step makes a wall-clock-only port implementation
        # assign the same cost to both loops, regardless of host load.
        clock = work / "clock.so"
        subprocess.run([os.environ.get("CC", "cc"), "-shared", "-fPIC",
                        Path(__file__).with_name("clock.c"), "-o", clock],
                       env=dict(os.environ, TMPDIR=tmp), check=True)
        module.write_bytes(driver(finish=calibration()))
        subprocess.run(build, check=True)
        run(0, LD_PRELOAD=str(clock))
        run(0, LD_PRELOAD=str(clock), COARSE_CLOCK="1")
        # The same timing loop in a resident executable needs no driver.
        exe.write_bytes(mz(bytes.fromhex("0e e80500 b8004c cd21") + calibration(), []))
        subprocess.run([build[0], exe, runner], check=True)
        run(0, LD_PRELOAD=str(clock), COARSE_CLOCK="1")
        exe.write_bytes(mz(retrace(), []))
        subprocess.run([build[0], exe, runner], check=True)
        run(0, LD_PRELOAD=str(clock))
        run(0, LD_PRELOAD=str(clock), COARSE_CLOCK="1")
        for depth in (1, 128, 129, 512):
            exe.write_bytes(recursive(depth))
            subprocess.run([ROOT / "tools/build.sh", exe, runner], check=True)
            run(0)
    print("LINK recursion, EXEC relocation and driver slot checks passed")


if __name__ == "__main__":
    main()
