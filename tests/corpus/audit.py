#!/usr/bin/env python3
"""Audit local Linux runner artifacts without executing the runner.

This regression check targets accidental hybrid builds. It assumes trusted
build tools and ordinary unstripped ELF output. Identifiers, dynamic imports
and segment permissions cannot rule out renamed/inlined code, direct system
calls, concealed inputs or a dishonest build. Static closure is relative to
the discovered graph; indirect targets still need runtime checks.

The audit repeats build.sh's C compile and link. Set CC and STADO_OPT
to match any overrides used for the build (default level: -O3). This
requires trusted local source, including the generated directory.
"""

import argparse
from collections import Counter
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile


TOOL = Path(__file__).resolve().parents[2]
SCRATCH = TOOL / "build/tmp/static-audit"
CC = os.getenv("CC") or shutil.which("clang") or "gcc"


def require(ok, message):
    if not ok:
        raise ValueError(message)


# Include local symbols: the old runner's do_instruction is static, and
# next_instruction can disappear entirely with optimization.
FORBIDDEN = re.compile(
    r"\b(?:do_instruction|next_instruction|disa|decode_\w+|FETCH_[BW]|"
    r"(?:get|set)modrm(?!regb\b)\w+|(?:fetch|decode|dispatch)_?opcode|"
    r"(?:cpu|x86)_(?:step|decode|interpret|execute)|"
    r"tpc_fallback|tpc_aot\w*|cs_(?:open|disasm\w*|option|close)|"
    r"capstone\w*|uc_emu_start|(?:jit|dynarec|interpreter)_?\w*|"
    r"(?:read|load|replay)_trace|"
    r"_*(?:fork|vfork|fexecve|exec[lv]p?e?|execveat|posix_spawnp?|"
    r"popen|system|dlopen|dlmopen|dlsym|syscall|mprotect|pkey_mprotect|"
    r"mmap(?:64)?|memfd_create))\b", re.I
)
MARKERS = re.compile(
    rb"TPC_AOT|TPC_\w*TRACE|tpc-aot|dosbox|dosemu|emu2|qemu-system|"
    rb"[\w.-]+\.trace\b|lib(?:capstone|unicorn|LLVM|gccjit)", re.I
)


def inspect_elf(path):
    """Return defined functions for comparison with the generator output."""
    text = subprocess.run(
        ["readelf", "-W", "-l", "-d", "-s", str(path.resolve())],
        capture_output=True, text=True, errors="replace", timeout=60,
        env=dict(os.environ, LC_ALL="C"), check=True,
    ).stdout
    require("'.symtab'" in text, f"{path}: need unstripped ELF")
    libs = set(re.findall(r"\(NEEDED\).*?\[(.*?)\]", text))
    require("libc.so.6" in libs and libs <= {"libc.so.6", "libm.so.6"},
            f"{path}: unexpected shared library set {sorted(libs)}")
    require(not re.search(r"\((?:RPATH|RUNPATH|TEXTREL|AUDIT|DEPAUDIT)\)", text),
            f"{path}: unexpected dynamic loader options")
    functions = set()
    for line in text.splitlines():
        cols = line.split()
        if not cols:
            continue
        if cols[0] in ("GNU_STACK", "LOAD"):
            flags = "".join(cols[6:-1])
            require("E" not in flags or ("W" not in flags and cols[0] == "LOAD"),
                    f"{path}: unsafe executable segment: {line}")
        if len(cols) < 8 or not cols[0].endswith(":") or cols[3] == "FILE":
            continue
        symbol = cols[7].split("@")[0]
        require(not FORBIDDEN.search(symbol), f"{path}: forbidden symbol {symbol}")
        if cols[3] == "FUNC" and cols[6] != "UND":
            functions.add(symbol)
    require("main" in functions, f"{path}: no main function")
    marker = MARKERS.search(path.read_bytes())
    require(not marker, f"{path}: suspicious literal {marker and marker[0]!r}")
    return functions


def transfer_changes(output, blocks):
    """Find source calls or jumps that do not survive verbatim in the ELF."""
    text = subprocess.run(
        ["objdump", "-d", "--no-show-raw-insn", str(output)],
        capture_output=True, text=True, timeout=60, check=True,
        env=dict(os.environ, LC_ALL="C"),
    ).stdout
    labels = re.split(r"^[0-9a-f]+ <([^>]+)>:\n", text, flags=re.M)
    functions = dict(zip(labels[1::2], labels[2::2]))
    changes = {}
    for at, source in sorted(blocks.items()):
        name = f"b_{at:x}"
        require(name in functions, f"missing disassembly of {name}")
        asm = functions[name]
        expected = Counter(re.findall(r"\b(dos_interrupt|bios_refresh_ticks)\(", source))
        calls = Counter(re.findall(r"\bcallq?\s+\w+ <(dos_interrupt|bios_refresh_ticks)>", asm))
        targets = set(re.findall(r"return (b_[0-9a-f]+|tpc_dispatch)\(", source))
        jumps = set(re.findall(r"\bjmpq?\s+\w+ <(b_[0-9a-f]+|tpc_dispatch)>", asm))
        if calls != expected or jumps != targets:
            changes[name] = (f"calls {dict(expected)} -> {dict(calls)}, "
                             f"jumps {sorted(targets)} -> {sorted(jumps)}")
    return changes


def rebuild(directory, runtime, opt, expected=None):
    """Reproduce the Linux mini link independently, including archive order."""
    require(re.fullmatch(r"-O[0123gsz]", opt), "invalid STADO_OPT")
    platform = runtime / "platform/linux"
    sources = sorted((runtime / "common").glob("*.c")) + sorted(platform.glob("*.c"))
    if platform.exists():
        sources.append(runtime / "backend/console/linux.c")
    sources += sorted(directory.glob("*.c"))
    require(len({p.stem for p in sources}) == len(sources), "duplicate object name")
    with tempfile.TemporaryDirectory(dir=SCRATCH) as tmp:
        env = dict(os.environ, TMPDIR=tmp)
        subprocess.run(
            [CC, "-std=gnu11", "-Werror=attributes", opt, "-iquote", runtime,
             "-iquote", platform, "-c", *sources], cwd=tmp, env=env, check=True, timeout=480,
        )
        objects = [Path(tmp) / (p.stem + ".o") for p in sources]
        if platform.exists():
            backend = Path(tmp) / "linux.o"
            generated = [Path(tmp) / (p.stem + ".o") for p in sorted(directory.glob("*.c"))]
            common = sorted(set(objects) - set(generated) - {backend})
            objects = [*generated, *common, backend]
        subprocess.run([CC, "-o", "runner", *objects], cwd=tmp, env=env,
                       check=True, timeout=30)
        binary = (Path(tmp) / "runner").read_bytes()
        if expected is None or binary == expected:
            return binary, "generated first"
        return None, None


def linked_transfers(output, blocks, directory, runtime, opt="-O3"):
    """Require independent evidence even if every branch label still agrees.

    An inlined successor can merge register updates and fold several branches.
    Reachability of a new destination alone would also accept a skipped block.
    Instead use the compiler as the reference for the entire optimized ELF.
    """
    changes = transfer_changes(output, blocks)
    example = ""
    if changes:
        first = next(iter(changes))
        example = f"; {len(changes)} changed blocks, e.g. {first}: {changes[first]}"
        require(opt != "-O0", f"unexpected unoptimized transfer changes{example}")
    reference, order = rebuild(directory, runtime, opt, output.read_bytes())
    require(reference is not None,
            f"ELF differs from fresh {CC} {opt} link{example}. Check for stale output "
            "or set CC and STADO_OPT to the original build settings.")
    return f"byte-identical {CC} {opt} relink ({order}){example}"


def rejected(check, expected):
    try:
        check()
    except ValueError as error:
        if expected in str(error):
            return
        raise
    raise ValueError(f"negative control passed: expected {expected}")


def optimized_controls():
    """Force an inline edge, then remove its effect without changing jumps."""
    source = """
volatile unsigned reg;
__attribute__((noinline)) void b_3(void) { reg++; }
extern inline __attribute__((always_inline)) void b_2(void) {
    reg += 2;
    __attribute__((musttail)) return b_3();
}
void b_1(void) {
    reg += 1;
    __attribute__((musttail)) return b_2();
}
int main(void) { b_1(); return 0; }
"""
    with tempfile.TemporaryDirectory(dir=SCRATCH) as tmp:
        directory = Path(tmp)
        runtime = directory / "runtime"
        runtime.mkdir()
        unit = directory / "blocks.c"
        unit.write_text(source)
        output = directory / "control"
        output.write_bytes(rebuild(directory, runtime, "-O3")[0])
        blocks = {1: "return b_2();", 2: "return b_3();", 3: ""}
        require("b_1" in transfer_changes(output, blocks), "inline control did not inline")
        linked_transfers(output, blocks, directory, runtime)
        for stale in (source.replace("reg += 2;", ""),
                      source.replace("return b_2();", "return b_3();")):
            unit.write_text(stale)
            output.write_bytes(rebuild(directory, runtime, "-O3")[0])
            unit.write_text(source)
            rejected(lambda: linked_transfers(output, blocks, directory, runtime),
                     "ELF differs")


def elf_controls():
    """Keep each rejection independent and check the reason for it."""
    SCRATCH.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=SCRATCH) as tmp:
        binary = Path(tmp) / "control"

        def compile_c(source, *flags):
            subprocess.run(
                [CC, "-x", "c", "-", "-o", str(binary), *flags],
                input=source, text=True, check=True, timeout=30, cwd=tmp,
                env=dict(os.environ, TMPDIR=tmp),
            )

        clean = "int main(void) { return 0; }\n"
        compile_c(clean)
        inspect_elf(binary)
        compile_c(clean, "-s")
        rejected(lambda: inspect_elf(binary), "unstripped")
        compile_c(clean, "-Wl,-z,execstack")
        rejected(lambda: inspect_elf(binary), "unsafe executable segment")
        for name in ("do_instruction", "decode_r8b", "tpc_fallback", "jit_compile"):
            compile_c(f"void {name}(void) {{}}\n" + clean)
            rejected(lambda: inspect_elf(binary), f"forbidden symbol {name}")
        for source, reason in (
            ("#include <stdlib.h>\nint main(void){return system(\"true\");}", "system"),
            ("#include <sys/mman.h>\nint main(void){return mprotect(0,0,PROT_EXEC);}",
             "mprotect"),
            ('const char *input = "exec.trace";\n' + clean, "suspicious literal"),
            ('const char *cmd = "dosbox";\n' + clean, "suspicious literal"),
        ):
            compile_c(source)
            rejected(lambda: inspect_elf(binary), reason)


def load_image(data):
    """Recreate the relocated module independently of the Rust generator."""
    require(len(data) >= 28 and data[:2] == b"MZ", "expected MZ executable")
    _, last, pages, count, paragraphs, _, _, _, _, _, ip, cs, table = (
        struct.unpack_from("<13H", data)
    )
    start = paragraphs * 16
    end = (pages - 1) * 512 + (last or 512)
    require(last < 512 and 28 <= start < end <= len(data), "invalid image range")
    image = bytearray(data[start:end])
    require(table + count * 4 <= start, "invalid relocation table")
    for i in range(count):
        off, seg = struct.unpack_from("<HH", data, table + i * 4)
        loc = seg * 16 + off
        require(loc + 2 <= len(image), "invalid relocation")
        word, = struct.unpack_from("<H", image, loc)
        struct.pack_into("<H", image, loc, (word + 0x1010) & 0xffff)
    return cs * 16 + ip, bytes(image)


def manifest(text, size):
    lines = text.splitlines()
    require(lines and lines[0] == "at\tmnemonic\tkind\ttargets", "bad manifest header")
    rows = {}
    for line in lines[1:]:
        at, mnemonic, kind, targets = line.split("\t")
        at = int(at, 16)
        require(0 <= at < size and at not in rows, f"invalid or duplicate site {at:x}")
        require(mnemonic and kind in ("native", "seam", "trap"), f"bad row {line}")
        edges = [int(x, 16) for x in targets.split(",")] if targets else []
        rows[at] = mnemonic, kind, edges
    require(rows, "empty manifest")
    return rows


def source_check(path, text):
    # Keep quoted strings for helper paths and trace filenames. Ignore comments
    # explaining why a particular fallback is forbidden.
    code = re.sub(r"/\*.*?\*/|//[^\n]*", " ", text, flags=re.S)
    marker = MARKERS.search(code.encode())
    require(not marker, f"{path}: suspicious literal {marker and marker[0]!r}")
    code = re.sub(r'"(?:\\.|[^"\\])*"', '""', code)
    bad = FORBIDDEN.search(code)
    require(not bad, f"{path}: forbidden identifier {bad and bad[0]}")
    require(not re.search(
        r"\b(?:opcode|PROT_EXEC|__builtin___clear_cache)\b|"
        r"\b(?:mem\s*\[|GetMem\w*\s*\()[^;\n]*\bip\b", code),
        f"{path}: possible runtime instruction fetch or code generation")


def generated_blocks(directory):
    blocks, owners, regions = {}, {}, {}
    for path in directory.glob("blocks*.c"):
        text = path.read_text()
        for definition in re.finditer(
                r"^void b_([0-9a-f]+)\(unsigned at_entry\)\n\{\n(.*?)^\}\n\}", text, re.M | re.S):
            head = int(definition[1], 16)
            body = definition[2] + "}\n"
            regions[head] = body
            labels = list(re.finditer(r"^L([0-9a-f]+): \{(.*?)^\}\n", body, re.M | re.S))
            require(labels and int(labels[0][1], 16) == head, f"wrong region entry {head:x}")
            switch = ""
            if len(labels) > 1:
                switch = f"    switch (__builtin_expect(at_entry, 0x{head:x})) {{\n" + "".join(
                    f"    case 0x{m[1]}: goto L{m[1]};\n" for m in labels[1:]) + "    }\n"
            require(body == switch + "".join(m[0] for m in labels), f"incorrect region switch {head:x}")
            for label in labels:
                at = int(label[1], 16)
                require(at not in blocks, f"duplicate block {at:x}")
                blocks[at] = label[2]
                owners[at] = head
    return blocks, owners, regions


def borland_walker(image):
    """Find the startup table walker that Borland C++ 2 patches: the operand
    of MOV AH and the condition of a jump. Return it with the two stores."""
    match = re.search(rb"\x2e\xc6\x06(..)\x72\x2e\xc6\x06(..)\0", image[:0x200], re.S)
    if not match:
        return None
    jump, start = (int.from_bytes(match[i], "little") for i in (1, 2))
    walker = start - 1
    body = bytes.fromhex("b4ff 8bd7 8bde 3bdf 7414 803fff 740a 386701 7705 8a6701 8bd3 83c306 ebe8")
    if jump != walker + 18 or image[walker:walker+len(body)] != body:
        return None
    return walker, match.start(), jump


def walker_seam(image, site, code):
    """Check a store into the walker, or an instruction that reads one."""
    found = borland_walker(image)
    if not found:
        return False
    walker, patch, jump = found
    expected = {
        patch: f"{{ {{ SetMemB(CS, (uint16_t)(0x{jump:04x}), (uint8_t)((114))); }} }}",
        patch + 6: f"{{ {{ SetMemB(CS, (uint16_t)(0x{walker+1:04x}), (uint8_t)((0))); }} }}",
        walker: f"{{ SetModRMRegB(32, GetMemB(CS, 0x{walker+1:x})); }}",
        walker + 15: "{ uint8_t a = GetMemB(DS, (uint16_t)(1 + wregs[BX])), b = wregs[AX] >> 8; "
                     f"int below = GetMemB(CS, 0x{jump:x}) == 0x72; "
                     "uint8_t dest = below ? b : a, src = below ? a : b; CMP_8(); }",
    }.get(site)
    if expected is None:
        return False
    require(" ".join(code.split()).startswith(expected), f"incorrect startup patch at {site:x}")
    return True


def check_seam(image, site, raw, mnemonic, kind, code, starts):
    irq = mnemonic in ("int", "int3")
    if kind != "seam":
        require(not irq and "dos_interrupt(" not in code and "dos_overlay(" not in code and "entries=" not in code
                and "bios_refresh_ticks(" not in code,
                f"unreported seam at {site:x}")
        return
    if mnemonic in ("call", "lcall"):
        action = code.strip().splitlines()[0]
        if raw == bytes.fromhex("ff 56 04"):
            require(action == "{ dos_overlay(cpu_address(GetMemW(SS, wregs[SP]+2), GetMemW(SS, wregs[SP])), "
                    "cpu_address(GetMemW(SS, wregs[SP]+6), GetMemW(SS, wregs[SP]+4))); }",
                    "invalid exec seam")
        elif raw == bytes.fromhex("ff 5e fc"):
            require(re.fullmatch(r"\{ dos_interrupt\(\d{1,3}\); \}", action),
                    "invalid stack interrupt seam")
        else:
            require(raw == bytes.fromhex("ff 1f") and
                    "if (!seg && off == 8) { bios_refresh_ticks(); do_popf(); }" in action
                    and "PushWord(sregs[CS]); PushWord(ip); sregs[CS] = seg; ip = off;" in action,
                    "invalid timer chain seam")
        return
    if walker_seam(image, site, code):
        return
    evidence = re.search(r"entries=\{([^}]*)\} resume=([0-9a-f]+)", code)
    require(evidence and int(evidence[2], 16) == site + len(raw),
            f"missing or incorrect seam resume at {site:x}")
    for wrapper in filter(None, evidence[1].split(",")):
        require(int(wrapper, 16) in starts, f"unknown seam wrapper at {site:x}")
    action = " ".join(re.sub(r"/\*.*?\*/", "", code, flags=re.S).split())
    if irq:
        body = raw.lstrip(b"\x26\x2e\x36\x3e")
        expected = 3 if body == b"\xcc" and mnemonic == "int3" else (
            body[-1] if len(body) == 2 and body[0] == 0xcd else None)
        require(expected is not None and f"{{ dos_interrupt(0x{expected:02x}); }}" in action
                and re.search(r"AH=\{[a-f0-9, ]*\}", code),
                f"incorrect interrupt seam at {site:x}")
    elif mnemonic == "cmp" and raw in (b"\x26\x3a\x1d", b"\x26\x3b\x1d"):
        bits, dest, load = (8, "GetModRMRegB(24)", "GetMemB") if raw[1] == 0x3a else (
            16, "wregs[BX]", "GetMemW")
        require(action.startswith("{ if (sregs[ES] == 0x40) bios_refresh_ticks(); { "
                                  f"uint{bits}_t dest = {dest}; uint{bits}_t src = "
                                  f"(uint{bits}_t)({load}(ES, (uint16_t)(0x0000 + wregs[DI]))); "
                                  f"CMP_{bits}(); }} }}"),
                f"incorrect Crt clock poll at {site:x}")
    else:
        require(mnemonic == "mov" and raw.lstrip(b"\x3e") in (b"\xa1\x6c\0", b"\x8b\x06\x6c\0")
                and action.startswith("{ bios_refresh_ticks(); wregs[AX] = GetMemW(DS, 0x6c); }"),
                f"missing BIOS tick refresh before read at {site:x}")


def interrupt_exit(image, at, end, code):
    """Match terminal encodings in discover.rs, independent of the C."""
    opcode = image[at:end].lstrip(b"\x26\x2e\x36\x3e")
    terminal = opcode == b"\xcd\x20" or (
        opcode == b"\xcd\x21" and image[:at].endswith((b"\xb4\x4c", b"\xb4\x4c\x8a\x46\x02", b"\xb4\x4c\x8a\x46\x04")))
    action = " ".join(re.sub(r"/\*.*?\*/", "", code, flags=re.S).split())
    save = "uint16_t resume_cs = sregs[CS], resume_ip = ip;"
    guard = ("if (sregs[CS] != resume_cs || ip != resume_ip) { "
             "__attribute__((musttail)) return tpc_dispatch(0); }")
    require(action.startswith(save) and guard in action and
            len(save) < action.find("dos_interrupt(") < action.index(guard),
            f"missing interrupt guard at {at:x}")
    return terminal


def borland_exit(image, site, rows, ends):
    # A failed Borland C++ 2 start pushes status 3 and calls the exit path.
    if (image[site:site+1] == b"\xe8" and len(rows[site][2]) == 1 and borland_walker(image)
            and image[:site].endswith((b"\xb8\x03\0\x50", b"\xb8\x03\0\x50\x0e"))):
        entry, = rows[site][2]
        return (image[entry:entry+5] == b"\x2e\x8e\x1e" + image[6:8] and
                re.search(rb"\x8b\xec\xb4\x4c\x8a\x46[\x02\x04]\xcd\x21",
                          image[entry:min(site, entry+64)]) is not None)
    if image[site-1:site+1] != b"\x0e\xe8" or len(rows[site][2]) != 1:
        return False
    entry, = rows[site][2]
    if image[entry:entry+14] != bytes.fromhex("55 8bec b80100 50 33c0 50 ff7606 e8"):
        return False
    cleanup = entry + 16 + struct.unpack_from("<h", image, entry+14)[0]
    call = image.find(bytes.fromhex("ff7604 90 0e e8"), cleanup, entry)
    if call < 0:
        return False
    stub = call + 8 + struct.unpack_from("<h", image, call+6)[0]
    return image[stub:stub+9] == bytes.fromhex("8bec b44c 8a4604 cd21")


def empty_crt_call(image, site, raw):
    if image[:1] != b"\xba" or image[3:6] != b"\x2e\x89\x16":
        return False
    ds = (struct.unpack_from("<H", image, 1)[0] - 0x1010)*16
    walker = borland_walker(image)
    if walker and raw == bytes.fromhex("26ff5f02") and site == walker[0] + 52:
        tables = [match for match in re.finditer(rb"\xbe(..)\xbf(..)\xe8(..)", image[:site], re.S)
                  if match.end()+int.from_bytes(match[3], "little", signed=True) == walker[0]]
        spans = [[int.from_bytes(match[i], "little") for i in (1, 2)] for match in tables]
        # Entries are a type byte (zero for near), a priority and a pointer.
        return bool(spans) and all(a <= b and (b-a) % 6 == 0 and
                                   not any(image[ds+a:ds+b:6]) for a, b in spans)
    if walker and raw[:2] == b"\xff\x26":
        # The vector of an unlinked floating-point stub lies in a startup table.
        slot = int.from_bytes(raw[2:4], "little")
        return any(int.from_bytes(match[1], "little") <= slot < int.from_bytes(match[2], "little")
                   for match in re.finditer(rb"\xbe(..)\xbf(..)\xe8", image[:0x200], re.S))
    if walker and raw[:2] == b"\xff\x97" and image[site-8:site-6] == b"\xeb\x0a":
        count = image[site-4:site-2]
        offset = ds + int.from_bytes(count, "little")
        return (image[offset:offset+2] == b"\0\0" and
                image[site-6:site] == b"\x8b\x1e"+count+b"\xd1\xe3" and
                image[site+4:site+15] == b"\xa1"+count+b"\xff\x0e"+count+b"\x0b\xc0\x75\xeb")
    if raw == bytes.fromhex("26ff5f02"):
        if not image[:site].endswith(bytes.fromhex("26803f00 26c607ff 06 7407")):
            return False
        for match in re.finditer(rb"\xbe(..)\xbf(..)\xe8(..)", image[:site], re.S):
            if match.end()+int.from_bytes(match[3], "little", signed=True) == site-72:
                a, b = (int.from_bytes(match[i], "little") for i in (1, 2))
                return a < b and (b-a)%6 == 0 and not any(image[ds+a:ds+b:6])
    if raw[:2] == b"\xff\x9f" and site >= 12:
        count = image[site-10:site-8]
        offset = ds + int.from_bytes(count, "little")
        return (image[offset:offset+2] == b"\0\0" and
                image[site-12:site] == b"\xff\x0e"+count+b"\x8b\x1e"+count+b"\xd1\xe3"*2 and
                image[site+4:site+11] == b"\x83\x3e"+count+b"\0\x75\xe9")
    return False


def pascal_exit(image, site, rows, ends):
    """Check a missing far-call continuation against the relocated RTL."""
    raw = image[site:ends[site]]
    if len(raw) != 5 or raw[0] != 0x9a:
        return False
    ip, cs = struct.unpack_from("<HH", raw, 1)
    base = (cs - 0x1010) * 16
    entry = base + ip
    if (rows[site][2] != [entry] or image[entry:entry+5] != bytes.fromhex("33c9 33db ba")
            or image[entry+7:entry+11] != bytes.fromhex("8eda fb a3")):
        return False
    pending, visited = [entry], set()
    exits = False
    while pending:
        at = pending.pop()
        if at in visited:
            continue
        if at not in ends:
            return False
        visited.add(at)
        name, _, targets = rows[at]
        if image[at:at+4] == bytes.fromhex("b44c cd21"):
            exits = True
        elif image[at] == 0xb8 and image[at+3:at+8] == bytes.fromhex("0e 50 06 53 cb"):
            pending.append(base + struct.unpack_from("<H", image, at + 1)[0])
        elif name in ("ret", "retf", "iret", "hlt", "ljmp"):
            return False
        else:
            if name.startswith(("j", "loop")):
                pending.extend(targets)
            if name != "jmp":
                pending.append(ends[at])
    return exits


def instruction_steps(body):
    """Recover individual lengths and verify every deferred IP advance."""
    marker = r"^    (?:ip \+= (\d+);|/\* \+(\d+) \*/)"
    marks = list(re.finditer(marker, body, re.M))
    pending = 0
    for index, mark in enumerate(marks):
        end = marks[index + 1].start() if index + 1 < len(marks) else len(body)
        code = body[mark.end():end]
        if mark[2]:
            length = int(mark[2])
            pending += length
            require(not re.search(r"\bip\b", code), "IP used before advance")
        else:
            length = int(mark[1]) - pending
            pending = 0
        yield length, code
    require(not pending, "missing IP advance")


def closure(rows, blocks, dispatch, entry, functions, image, owners):
    starts = set(blocks)
    require(entry in starts, f"missing entry {entry:x}")
    require({"tpc_run", "tpc_dispatch", "tpc_trap"} <= functions, "missing runtime symbols")
    linked = {int(f[2:], 16) for f in functions if re.fullmatch("b_[0-9a-f]+", f)}
    require(set(owners.values()) == linked, "linked region set differs from generated definitions")
    if "static const uint16_t slots[]" in dispatch:
        ordered = sorted(starts)
        slots = "".join(f"    [0x{at:x}] = {i},\n" for i, at in enumerate(ordered, 1))
        pointers = "".join(f"    b_{owners[at]:x},\n" for at in ordered)
        require(len(starts) <= 65535 and
                ("static const uint16_t slots[] = {\n" + slots +
                 "};\nstatic void (*const blocks[])(unsigned) = {\n    0,\n" + pointers + "};") in dispatch
                and "at >= sizeof slots / sizeof slots[0] || !slots[at]" in dispatch
                and "return blocks[slots[at]](at);" in dispatch, "incorrect compact dispatch table")
    else:
        pairs = re.findall(r"\[0x([0-9a-f]+)\]\s*=\s*b_([0-9a-f]+)", dispatch)
        require(len(pairs) == len(starts) and
                {(int(a, 16), int(b, 16)) for a, b in pairs} == set(owners.items())
                and "return blocks[at](at);" in dispatch,
                "dispatch table differs from generated definitions")
    require(re.search(rf"void tpc_run\(void\)\s*\{{[^}}]*return b_{owners[entry]:x}\(0x{entry:x}\);", dispatch),
            "wrong initial transfer")
    require(dispatch.count("tpc_trap(") == 1 and
            'tpc_trap("unknown indirect destination", at);' in dispatch,
            "unexpected dispatch trap")
    ends = {}
    missing_returns = []
    dynamic = 0
    for at, body in blocks.items():
        steps = list(instruction_steps(body))
        require(steps, f"empty block {at:x}")
        site = at
        for index, (length, code) in enumerate(steps):
            require(site in rows and site not in ends, f"unlisted or repeated site {site:x}")
            mnemonic, kind, targets = rows[site]
            require(kind != "trap", f"unsupported instruction {site:x}")
            end = site + length
            ends[site] = end
            require(1 <= length <= 15 and end <= len(image),
                    f"invalid instruction size {site:x}")
            raw = image[site:end]
            check_seam(image, site, raw, mnemonic, kind, code, starts)
            for dest in targets:
                require(dest in starts, f"unresolved target {site:x} -> {dest:x}")
            call = mnemonic in ("call", "lcall")
            jump = mnemonic in ("jmp", "ljmp")
            returns = mnemonic in ("ret", "retf", "iret")
            interrupt = mnemonic in ("int", "int3", "into")
            conditional = not jump and mnemonic.startswith(("j", "loop"))
            if call and end not in starts:
                missing_returns.append(site)
            if call or jump or conditional:
                require(targets or (call and kind == "seam") or empty_crt_call(image, site, raw),
                        f"missing target evidence at {site:x}")
            if index + 1 != len(steps):
                require(not (call or jump or conditional or returns or interrupt),
                        f"transfer inside block at {site:x}")
            last = site
            site = end
        # The manifest combines immediate targets with inferred indirect
        # candidates. Only FF group calls/jumps and returns use the table.
        indirect = raw.lstrip(b"\x26\x2e\x36\x3e").startswith(b"\xff")
        trap = None
        if returns or ((call or jump) and indirect):
            expected = ["tpc_dispatch"]
            dynamic += 1
        else:
            # PUSH can carry synthetic return candidates without branching.
            expected = [f"b_{dest:x}" for dest in targets] if call or jump or conditional else []
            if interrupt and interrupt_exit(image, last, site, code):
                trap = f'tpc_trap("unexpected continuation", 0x{last:x}u);'
            elif not (call or jump):
                expected.insert(0, f"b_{site:x}")
                require(site in starts, f"missing continuation {site:x}")
            if interrupt:
                expected.insert(0, "tpc_dispatch")
                dynamic += 1
            if len(targets) > 1 and (call or jump or conditional):
                trap = 'tpc_trap("unknown direct destination", target);'
        require(body.count("tpc_trap(") == int(trap is not None)
                and (trap is None or body.rstrip().endswith(trap)),
                f"unexpected or missing trap in b_{at:x}")
        if body.lstrip().startswith((
                "if (IF && !--irq_budget && service_irq()) { "
                "__attribute__((musttail)) return tpc_dispatch(0); }",
                f"if (timed_block({len(steps)})) {{ "
                "__attribute__((musttail)) return tpc_dispatch(0); }")):
            expected.insert(0, "tpc_dispatch")
        edges = re.findall(r"goto L[0-9a-f]+;|return (?:b_[0-9a-f]+|tpc_dispatch)\([^)]*\);", body)
        transfers = []
        for name in expected:
            if name == "tpc_dispatch":
                transfers.append("return tpc_dispatch(0);")
            else:
                dest = int(name[2:], 16)
                transfers.append(f"goto L{dest:x};" if owners[dest] == owners[at] else
                                 f"return b_{owners[dest]:x}(0x{dest:x});")
        require(edges == transfers and body.count("musttail") == body.count("return "),
                f"incorrect tail transfer at {at:x}: {edges} vs {transfers}")
    require(ends.keys() == rows.keys(), f"{len(rows.keys() - ends.keys())} manifest sites lack code")
    for site in missing_returns:
        require(pascal_exit(image, site, rows, ends) or borland_exit(image, site, rows, ends),
                f"missing return root {ends[site]:x}")
    return dynamic


def dispatch_controls(directory, owners, entry):
    """Run the actual generated dispatcher and loader trap with stub blocks.

    Check a known address, an in-range empty slot and an out-of-range slot.
    No guest code or DOS services are needed for these calls.
    """
    starts = set(owners)
    source = """
#define main loader_main
#include "common/loader.c"
#undef main
#include "blocks_dispatch.c"
void dos_init(int argc, char **argv) {}
void video_write(unsigned cell, uint16_t value) { exit(77); }
void unexpected(unsigned at) { exit(77); }
int main(int argc, char **argv) {
    sregs[CS] = strtoul(argv[1], NULL, 16);
    ip = strtoul(argv[2], NULL, 16);
    wregs[AX] = 0x1234;
    tpc_dispatch(0);
    return 78;
}
"""
    source += f"void b_{owners[entry]:x}(unsigned at) {{ exit(at == {entry} ? 0 : 77); }}\n"
    source += "".join(
        f'void b_{site:x}(unsigned) __attribute__((alias("unexpected")));\n'
        for site in set(owners.values()) if site != owners[entry]
    )
    SCRATCH.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=SCRATCH) as tmp:
        binary = Path(tmp) / "dispatch"
        subprocess.run(
            [CC, "-std=gnu11", "-iquote", str(TOOL / "src/runtime"),
             "-iquote", str(directory), "-x", "c", "-", str(directory / "image.c"),
             "-o", str(binary)], input=source, text=True, timeout=90, cwd=tmp,
            check=True, env=dict(os.environ, TMPDIR=tmp),
        )
        hole = next((i for i in range(max(starts)) if i not in starts), None)
        for at in (entry, hole, max(starts) + 1):
            if at is None:
                continue
            cs, ip = 0x1010 + (at >> 4), at & 15
            result = subprocess.run([binary, f"{cs:x}", f"{ip:x}"], timeout=5,
                                    cwd=tmp, capture_output=True, text=True)
            if at == entry:
                require(result.returncode == 0, "dispatch rejected entry")
            else:
                require(result.returncode == 125 and all(part in result.stderr for part in (
                    "unknown indirect destination", f"{cs:04x}:{ip:04x}", f"site 0x{at:x})",
                    "AX=1234", "FLAGS=")), f"bad diagnostic for {at:x}: {result.stderr!r}")


def graph_controls():
    grouped = "    /* +3 */\n    { wregs[AX] = 1; }\n    ip += 5;"
    require([n for n, _ in instruction_steps(grouped)] == [3, 2], "grouped IP lengths")
    rejected(lambda: list(instruction_steps(grouped.replace("1;", "ip;"))), "IP used")
    rejected(lambda: list(instruction_steps(grouped.split("ip +=")[0])), "missing IP")
    image = bytes.fromhex("cd21 ffd0 c3 ebfd")
    rows = manifest("at\tmnemonic\tkind\ttargets\n0\tint\tseam\t\n2\tcall\tnative\t5\n"
                    "4\tret\tnative\t\n5\tjmp\tnative\t4\n", len(image))
    blocks = {
        0: "    ip += 2;\n    uint16_t resume_cs = sregs[CS], resume_ip = ip;\n"
           "    { dos_interrupt(0x21); /* AH={} entries={0} resume=2 */ }\n"
           "    if (sregs[CS] != resume_cs || ip != resume_ip) {\n"
           "        __attribute__((musttail)) return tpc_dispatch(0);\n    }\n"
           "    __attribute__((musttail)) return b_2(0x2);",
        2: "    ip += 2;\n    __attribute__((musttail)) return tpc_dispatch(0);",
        4: "    ip += 1;\n    __attribute__((musttail)) return tpc_dispatch(0);",
        5: "    ip += 2;\n    __attribute__((musttail)) return b_4(0x4);",
    }
    dispatch = ('tpc_trap("unknown indirect destination", at);\n'
                'return blocks[at](at);\nvoid tpc_run(void) {return b_0(0x0);}\n') + "".join(
        f"[0x{i:x}] = b_{i:x},\n" for i in blocks)
    functions = {"tpc_run", "tpc_dispatch", "tpc_trap"} | {f"b_{i:x}" for i in blocks}

    owners = {i: i for i in blocks}

    def check(code=blocks, table=dispatch, sites=rows):
        return closure(sites, code, table, 0, functions, image, owners)

    require(check() == 3, "wrong dynamic transfer count")
    local = {**blocks, 5: "    ip += 2;\n    goto L4;"}
    grouped = {**owners, 4: 5}
    shared = dispatch.replace("[0x4] = b_4", "[0x4] = b_5")
    closure(rows, local, shared, 0, functions - {"b_4"}, image, grouped)
    rejected(lambda: closure(rows, local, dispatch, 0, functions - {"b_4"}, image, grouped),
             "dispatch table")
    rejected(lambda: check({**blocks, 5: blocks[5].replace("0x4", "0x5")}), "tail transfer")
    terminal = blocks[0].replace("0x21", "0x20").replace(
        "__attribute__((musttail)) return b_2(0x2);", 'tpc_trap("unexpected continuation", 0x0u);')
    closure(rows, {**blocks, 0: terminal}, dispatch, 0, functions, b"\xcd\x20" + image[2:], owners)
    rejected(lambda: check({**blocks, 0: terminal.replace("0x20", "0x21")}), "trap")
    rejected(lambda: check(sites={**rows, 0: ("int", "native", [])}), "unreported seam")
    rejected(lambda: check(table=dispatch.replace("[0x5]", "[0x6]")), "dispatch table")
    rejected(lambda: check(sites={**rows, 2: ("call", "native", [])}), "target evidence")
    rejected(lambda: check(sites={**rows, 5: ("jmp", "native", [3])}), "unresolved target")
    for i, good, bad, reason in (
            (0, "0x21", "0x20", "interrupt seam"), (0, "resume=2", "resume=3", "seam resume"),
            (0, "sregs[CS] != resume_cs || ", "", "interrupt guard"),
            (0, "dos_interrupt(0x21);", "", "interrupt seam"),
            (4, "ip += 1;", 'ip += 1; tpc_trap("fallback", 0);', "trap"),
            (4, "tpc_dispatch", "b_0", "tail transfer")):
        rejected(lambda: check({**blocks, i: blocks[i].replace(good, bad)}), reason)
    refresh = "bios_refresh_ticks();"
    read = "wregs[AX] = GetMemW(DS, 0x6c);"

    def ticks(action):
        check_seam(b"", 0, b"\xa1\x6c\0", "mov", "seam",
                   "{ " + action + " /* entries={0} resume=3 */ }", {0})

    ticks(f"{refresh} {read}")
    rejected(lambda: ticks(read), "tick refresh")
    rejected(lambda: ticks(f"{read} {refresh}"), "tick refresh")
    for bad in ("switch(opcode) {}", "x = GetMemB(CS, ip++);", "x = mem[pc + ip];"):
        rejected(lambda: source_check("control", bad), "instruction fetch")


def audit(exe, output, directory):
    functions = inspect_elf(output)
    entry, image = load_image(exe.read_bytes())
    require(image in output.read_bytes(), "relocated input image missing from output")
    source = (directory / "image.c").read_text().split("tpc_image[] = {")[-1]
    emitted = bytes(int(x, 16) for x in re.findall(r"0x([0-9a-f]{2}),", source))
    require(emitted == image, "generated image differs from relocated input")
    for folder in (TOOL / "src/runtime", directory):
        for path in folder.rglob("*.[ch]"):
            source_check(path, path.read_text())
    scripts = (TOOL / "tools/build.sh", TOOL / "tools/toolchain.sh")
    build = re.sub(r"(?m)^\s*#.*", "", "\n".join(p.read_text() for p in scripts))
    require(not re.search(r"emu2|dosbox|dosemu|tpc-aot|capstone|trace|\.jit", build, re.I),
            "unexpected emulator, decoder or trace reference in build.sh")
    for path in (TOOL / "src").rglob("*.rs"):
        generator = path.read_text().split("#[cfg(test)]", 1)[0]
        generator = re.sub(r"//[^\n]*", "", generator)
        require(not re.search(r"trace|include_bytes!|Command::new|File::open|"
                              r"fs::read(?!\(&exe\))", generator, re.I),
                f"{path}: review extra generator input or external command")
    rows = manifest((directory / "manifest.tsv").read_text(), len(image))
    blocks, owners, regions = generated_blocks(directory)
    dispatch = (directory / "blocks_dispatch.c").read_text()
    dynamic = closure(rows, blocks, dispatch, entry, functions, image, owners)
    print(linked_transfers(output, regions, directory, TOOL / "src/runtime",
                           os.getenv("STADO_OPT", "-O3")))
    counts = Counter(kind for _, kind, _ in rows.values())
    require(counts["seam"], "no service seams")
    dispatch_controls(directory, owners, entry)
    print(f"{output}: {len(blocks)} blocks, {counts['native']} native, "
          f"{counts['seam']} seams, {dynamic} dynamic transfers, "
          "dispatch controls passed")
    print("Closure covers reported sites only. ELF and source checks detect known "
          "hybrid signatures; they cannot prove absence of arbitrary interpreter code.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true", help="run only the audit controls")
    parser.add_argument("paths", type=Path, nargs="*", metavar="PATH")
    args = parser.parse_args()
    if len(args.paths) != (0 if args.self_test else 3):
        parser.error("expected TPC.EXE OUTPUT OUTDIR or --self-test")
    try:
        elf_controls()
        optimized_controls()
        graph_controls()
        if args.self_test:
            print("ELF, source and graph controls passed")
        else:
            audit(*(path.resolve() for path in args.paths))
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"audit: {error}\n")


if __name__ == "__main__":
    main()
