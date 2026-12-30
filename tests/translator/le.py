#!/usr/bin/env python3
"""Build and run an original flat 386 LE program, without any game files."""

import argparse
import csv
import os
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from harness import ROOT, SCRATCH

CODE = 0x3000
DATA = 0x45000
BIAS = 1 << 20
SIZE = 0x31000

PROGRAM = f"""
.intel_syntax noprefix
.code32
.data
filename:
.text
start:
    cmp esp, {BIAS + DATA + SIZE - 32}
    jne failure
    mov ebp, offset filename
    cmp ebp, {BIAS + DATA}
    jne failure
    mov al, byte ptr es:[0x81]
    mov [ebp + 72], al
    cmp al, 'r'
    je bad_return
    cmp al, 'w'
    je bad_write
    cmp al, 'c'
    je bad_call
    cmp al, 'i'
    je bad_handler
    cmp al, 's'
    je bad_selector
    cmp al, 'v'
    je bad_vector
    cmp al, 'm'
    je bad_frame
    cmp byte ptr es:[0x80], 3
    jne failure
    mov eax, ds
    verr ax
    jnz failure
    lsl ecx, eax
    jnz failure
    cmp ecx, -1
    jne failure
    mov [ebp + 32], ebp
    mov [ebp + 36], ax
    les edi, [ebp + 32]
    cmp edi, ebp
    jne failure
    cmp byte ptr es:[edi], 'I'
    jne failure

    lea edi, [ebp + 256]
    mov dword ptr [edi + 28], 0x123453c1
    mov eax, 0x0300
    mov ebx, 0x33
    xor ecx, ecx
    int 0x31
    jc failure
    cmp eax, 0x0300
    jne failure
    cmp ebx, 0x33
    jne failure
    cmp dword ptr [edi + 28], 0x123453c1
    jne failure
    # Compare a simulated reset with a direct driver call. The console
    # backend has no driver; interactive SDL3 reports a three-button mouse.
    xor eax, eax
    xor ebx, ebx
    int 0x33
    mov [edi + 64], ax
    mov [edi + 66], bx
    mov dword ptr [edi + 28], 0x43210000
    mov dword ptr [edi + 16], 0x12340000
    mov eax, 0x0300
    mov ebx, 0x33
    int 0x31
    jc failure
    cmp ebx, 0x33
    jne failure
    mov dx, [edi + 64]
    cmp [edi + 28], dx
    jne failure
    mov dx, [edi + 66]
    cmp [edi + 16], dx
    jne failure
    cmp word ptr [edi + 30], 0x4321
    jne failure
    cmp word ptr [edi + 18], 0x1234
    jne failure
    inc ecx
    int 0x31
    jnc failure
    cmp ax, 0x8021
    jne failure

    mov edx, ebp
    mov eax, 0x3d00
    int 0x21
    jc failure
    movzx ebx, ax
    lea edx, [ebp + 0x10000]
    mov ecx, 0x10003
    mov ah, 0x3f
    int 0x21
    jc failure
    cmp eax, ecx
    jne failure
    mov ah, 0x3e
    int 0x21
    jc failure

    mov esi, edx
    lea edi, [ebp + 128]
    mov ecx, 3
    cld
    rep movsd
    mov ecx, 3
    xor eax, eax
sum:
    add eax, [ebp + ecx*4 + 124]
    loop sum
    push eax
    call double
    cmp eax, 84
    jne failure
    and eax, 1
    cmp eax, 1
    ja failure
dispatch:
    jmp dword ptr cs:[eax*4 + table]
table:
    .long cases
    .long failure
cases:
    mov edx, 17
    mov ecx, offset field
    mov [ecx], edx
    add eax, 0x7bbaffee
field = .-4
    cmp eax, 17
    jne failure
    cmp dword ptr [ebp + 0x25000], 0
    jne failure

    mov ecx, offset increment
    push ecx
    call dword ptr [esp]
    pop ecx
    cmp eax, 18
    jne failure

    mov esi, 0x21
    call service
    test al, al
    jz failure
    lea edi, [ebp + 192]
    mov eax, 0x0500
    int 0x31
    jc failure
    cmp dword ptr [edi], 0x20010
    jb failure
    mov eax, 0x0100
    mov ebx, 8
    int 0x31
    jc failure
    movzx esi, ax
    shl esi, 4
    mov es, dx
    mov byte ptr es:[127], 63
    cmp byte ptr [esi+127], 63
    jne failure
    push ds
    pop es
    mov eax, 0x0101
    int 0x31
    jc failure

    mov eax, 0x0501
    mov ebx, 1
    mov ecx, 16
    int 0x31
    jc failure
    shl ebx, 16
    mov bx, cx
    mov dword ptr [ebx + 0x10000], 12345
    mov eax, 0x0503
    mov ebx, 2
    mov ecx, 16
    int 0x31
    jc failure
    shl ebx, 16
    mov bx, cx
    cmp dword ptr [ebx + 0x10000], 12345
    jne failure
    cmp dword ptr [ebx + 0x20000], 0
    jne failure
    mov eax, 0x0503
    mov ebx, -1
    mov ecx, -1
    int 0x31
    jnc failure
    mov eax, 0x0502
    int 0x31
    jc failure

    mov eax, 0x3508
    int 0x21
    mov [ebp + 48], ebx
    mov [ebp + 52], es
    push ds
    push cs
    pop ds
    mov edx, offset tick
    mov eax, 0x2508
    int 0x21
    pop ds
    sti
    cmp byte ptr [ebp + 72], 'k'
    jne waiting
    mov eax, 0x0700
    int 0x21
    cmp al, 'k'
    jne failure
waiting:
    cmp dword ptr [ebp + 64], 0
    je waiting
    push ds
    lds edx, [ebp + 48]
    mov eax, 0x2508
    int 0x21
    pop ds

    lea edx, [ebp + 0x20000]
    mov ecx, 3
    mov ebx, 1
    mov eax, 0x4000
    int 0x21
    jc failure
    mov eax, 0x4c07
    int 0x21
    jmp failure
bad_return:
    push 0x111
    ret
bad_write:
    mov edi, {BIAS + CODE}
    mov byte ptr [edi], 0
    jmp failure
bad_call:
    push 0x111
    call dword ptr [esp]
    jmp failure
bad_handler:
    push cs
    pop ds
    mov edx, {BIAS + CODE}
    mov eax, 0x2508
    int 0x21
    jmp failure
bad_selector:
    xor eax, eax
    mov ds, ax
    mov eax, [eax]
    jmp failure
bad_vector:
    mov esi, 256
    call service
    jmp failure
bad_frame:
    mov eax, 0x0300
    mov ebx, 0x33
    xor ecx, ecx
    mov edi, 207
    int 0x31
failure:
    mov eax, 0x4c01
    int 0x21
double:
    push ebp
    mov ebp, esp
    mov eax, [ebp + 8]
    add eax, eax
    leave
    ret 4
increment:
    push ecx
    inc eax
    pop ecx
    ret
tick:
    pushad
    push fs
    push ds
    push gs
    push es
    inc dword ptr [ebp + 64]
    cmp dword ptr [ebp + 64], 2
    jne chain
    mov word ptr [0x41e], 'k' # BIOS key buffer
    mov word ptr [0x41c], 0x20
chain:
    pushfd
    call fword ptr [ebp + 48]
    pop es
    pop gs
    pop ds
    pop fs
    popad
    cmp byte ptr [ebp + 72], 'z'
    jne resume
    mov dword ptr [esp], 0x111
resume:
    iretd
service:
    lea esi, [esi + esi*2]
    lea eax, [esi + vectors]
    push eax
    mov eax, 0x3000
    ret
vectors:
    .set vector, 0
    .rept 256
    .byte 0xcd, vector, 0xc3
    .set vector, vector + 1
    .endr
"""


def assemble(work, source):
    obj = work / "flat.o"
    out = work / "flat.bin"
    subprocess.run(["as", "--32", "-o", obj], input=source.encode(), check=True)
    subprocess.run(["objcopy", "-O", "binary", "-j", ".text", obj, out], check=True)
    code = out.read_bytes()
    # Preserve assembler relocation sites and addends as internal LE fixups.
    records = bytearray()
    lines = subprocess.check_output(["objdump", "-r", "-j", ".text", obj], text=True,
                                    env=dict(os.environ, LC_ALL="C")).splitlines()
    for line in lines:
        if "R_386_" not in line:
            continue
        location, kind, section = line.split()
        if kind != "R_386_32":
            raise ValueError(f"unexpected test relocation {line}")
        at = int(location, 16)
        target, = struct.unpack_from("<I", code, at)
        obj_id = {".text": 1, ".data": 2}[section]
        records.extend(struct.pack("<BBhBH", 7, 0, at, obj_id, target))
    return image(code, records)


def image(code, fixups):
    """Two objects, a short final page and a flat dword relocation."""
    bw, inner, le = 0x60, 0x100, 0x180
    objects, pages, index, records = 0xc4, 0xf4, 0xfc, 0x108
    data = b"INPUT.BIN\0"
    if len(code) > 4096 or le + records + len(fixups) > inner + 0x400:
        raise ValueError("synthetic image too large")
    result = bytearray(inner + 0x400)
    for pos in (0, inner):
        struct.pack_into("<9H", result, pos, 0x5a4d, bw, 1, 0, 4, 0, 0xffff, 0, 0)
        struct.pack_into("<H", result, pos + 24, 0x40)
        result[pos + 64] = 0xc3
    result[bw:bw + 2] = b"BW"
    struct.pack_into("<I", result, bw + 0x1c, inner)
    struct.pack_into("<I", result, inner + 0x3c, le - inner)
    result[le:le + 2] = b"LE"
    result[le + 8] = 2
    struct.pack_into("<8I", result, le + 0x14, 2, 1, 0, 2, SIZE, 4096,
                     len(data), 12 + len(fixups))
    struct.pack_into("<I", result, le + 0x38, index - objects)
    struct.pack_into("<3I", result, le + 0x40, objects, 2, pages)
    struct.pack_into("<3I", result, le + 0x68, index, records, records + len(fixups))
    struct.pack_into("<I", result, le + 0x80, 0x400)
    struct.pack_into("<6I", result, le + objects, len(code), CODE, 0x2005, 1, 1, 0)
    struct.pack_into("<6I", result, le + objects + 24, SIZE, DATA, 0x2003, 2, 1, 0)
    struct.pack_into(">2I", result, le + pages, 1 << 8, 2 << 8)
    struct.pack_into("<3I", result, le + index, 0, len(fixups), len(fixups))
    result[le + records:le + records + len(fixups)] = fixups
    return result + code.ljust(4096, b"\0") + data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--backend", choices=("mini", "sdl3"), default="mini")
    args = parser.parse_args()
    SCRATCH.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=SCRATCH) as tmp:
        work = Path(tmp)
        exe, runner = work / "FLAT.EXE", work / "runner"
        exe.write_bytes(assemble(work, PROGRAM))
        subprocess.run([ROOT / "tools/build.sh", "--backend", args.backend, exe, runner],
                       check=True, timeout=120)
        with (work / "runner.gen/manifest.tsv").open() as f:
            rows = list(csv.DictReader(f, delimiter="\t"))
        addresses = {int(row["at"], 16) for row in rows}
        seams = sorted(row["mnemonic"] for row in rows if row["kind"] == "seam")
        if (len(rows) != len(addresses) or min(addresses) != BIAS + CODE
                or seams != ["add", "lcall", "mov", "ret"]):
            raise SystemExit(f"unexpected LE manifest: {seams}")
        for row in rows:
            if row["mnemonic"] in ("jmp", "call") and not row["targets"]:
                raise SystemExit(f"missing destinations: {row}")
            if any(int(dest, 16) not in addresses for dest in row["targets"].split(",") if dest):
                raise SystemExit(f"open control flow: {row}")
        payload = struct.pack("<3I", 12, 14, 16).ljust(65536, b".") + b"OK\n"
        (work / "INPUT.BIN").write_bytes(payload)
        # The pipe stays open and empty. With "kkk", the timer handler types the key.
        idle, held = os.pipe()
        for arg, status, output in [("abc", 7, b"OK\n"), ("kkk", 7, b"OK\n"), ("x", 1, b"")]:
            proc = subprocess.run([runner, arg], cwd=work, stdin=idle, capture_output=True,
                                  timeout=10)
            if (proc.returncode, proc.stdout) != (status, output):
                raise SystemExit(f"{arg}: exit {proc.returncode}, {proc.stdout!r}, {proc.stderr!r}")
        os.close(idle)
        os.close(held)
        print(f"LE native {args.backend}: selectors, file I/O, DPMI, switch, callback and timer IRQ OK")
        for arg, reason in [
                ("r", b"unknown LE return"),
                ("w", b"LE object access denied"),
                ("c", b"unknown LE indirect destination"),
                ("i", b"unknown LE interrupt handler"),
                ("s", b"LE selector limit"),
                ("v", b"unknown LE interrupt stub"),
                ("m", b"LE selector limit"),
                ("zzz", b"unexpected LE interrupt return")]:
            proc = subprocess.run([runner, arg], cwd=work, capture_output=True, timeout=10)
            if proc.returncode != 125 or reason not in proc.stderr:
                raise SystemExit(f"unsafe LE execution: {arg}: exit {proc.returncode}, {proc.stderr!r}")
        print("LE runtime: refused invalid memory, callback, vector and return addresses")

        target = Path(os.environ.get("CARGO_TARGET_DIR") or "build/cargo")
        stado = ROOT / target / "debug/stado"
        out = work / "refused"
        for source, reason in [
                ("jmp *%eax", b"unresolved indirect jmp"),
                ("call *%eax; mov $0x4c00, %eax; int $0x21", b"unresolved indirect call"),
                ("lcall *(%eax); mov $0x4c00, %eax; int $0x21", b"unresolved indirect lcall"),
                ("iretl", b"unsupported iret"),
                ("int $0x21", b"unproven DOS termination"),
                ("mov $0x4c00, %eax; int $0x31", b"unproven DOS termination"),
                (PROGRAM.replace("and eax, 1", "je dispatch"), b"unresolved indirect jmp"),
                (PROGRAM.replace("offset field", "offset field - 1"), b"unsupported LE code write"),
                (PROGRAM.replace(".rept 256", ".rept 255"), b"invalid LE interrupt table"),
                (PROGRAM.replace("call dword ptr [esp]", "call ecx"), b"unresolved indirect call"),
                ("int $0xfe; mov $0x4c00, %eax; int $0x21", b"unsupported int")]:
            exe.write_bytes(assemble(work, source + "\n"))
            proc = subprocess.run([stado, exe, out], capture_output=True, timeout=10)
            if proc.returncode != 1 or reason not in proc.stderr or out.exists():
                raise SystemExit(f"expected rejection {reason!r}: {proc.stderr!r}")
        print("LE static verification: rejected open transfers, invalid code writes and interrupts")


if __name__ == "__main__":
    main()
