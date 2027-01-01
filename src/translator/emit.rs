//! Emit ordinary C translation units. Connected MZ blocks can share a
//! function; even edges crossing object files can be direct sibling jumps.

use crate::{lower, reloc, Image, Insn, Op, Opcode, Plan};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

const HEADER: &str = "#include \"cpu.h\"
#if !__has_attribute(musttail)
#error Compiler must support enforced tail calls
#endif
void tpc_dispatch(unsigned);
";
const X87: &str = "#include \"fpu.h\"\n";

pub(crate) fn blocks(plan: &Plan, entry: usize) -> Vec<Vec<&Insn>> {
    let mut starts = plan.roots.clone();
    starts.insert(entry);
    let mut ordered = plan.code.values().peekable();
    while let Some(i) = ordered.next() {
        starts.extend(&i.targets);
        // A second decoding can start inside this instruction and rejoin its
        // successor. Both paths need a callable entry at that join.
        let next = i.at + i.bytes.len();
        if i.fallthrough && ordered.peek().is_some_and(|other| other.at < next) {
            starts.insert(next);
        }
    }

    let mut runs = Vec::new();
    let mut next = None;
    for i in plan.code.values() {
        if next != Some(i.at) || starts.contains(&i.at) {
            runs.push(Vec::new());
        }
        let run = runs.last_mut().unwrap();
        run.push(i);
        next = (i.fallthrough && !i.control && i.targets.is_empty() && run.len() < MAX_INSNS)
            .then_some(i.at + i.bytes.len());
    }
    runs
}

// Bound the amount of IR GCC has to keep alive per compilation. Count
// instructions as well as blocks: a long straight-line run costs more to
// optimize, but thousands of tiny functions also have considerable overhead.
const MAX_BLOCKS: usize = 512;
const MAX_INSNS: usize = 2048;

pub(crate) fn chunks<T>(mut blocks: &[Vec<T>]) -> impl Iterator<Item = &[Vec<T>]> {
    std::iter::from_fn(move || {
        if blocks.is_empty() {
            return None;
        }
        let mut count = 0;
        let mut insns = 0;
        for block in blocks.iter().take(MAX_BLOCKS) {
            if count > 0 && insns + block.len() > MAX_INSNS {
                break;
            }
            count += 1;
            insns += block.len();
        }
        let (chunk, rest) = blocks.split_at(count);
        blocks = rest;
        Some(chunk)
    })
}

pub(crate) fn jump(out: &mut String, starts: &BTreeSet<usize>, dest: usize) {
    if starts.contains(&dest) {
        // Declare just the symbols referenced here, including cross-file edges.
        writeln!(out, "    extern void b_{dest:x}(void);").unwrap();
        writeln!(out, "    __attribute__((musttail)) return b_{dest:x}();").unwrap();
    } else {
        writeln!(out, "    tpc_trap(\"missing block\", 0x{dest:x}u);").unwrap();
    }
}

// Group short paths and loops without crossing compilation units. A join
// can follow its predecessors into a region; keep shared callees separate.
// Every guest entry remains callable by address, including IRQ resumes.
type Owners = BTreeMap<usize, usize>;
type Region = Vec<usize>;
const REGION_BLOCKS: usize = 16;
const REGION_INSNS: usize = 96;

fn successors(block: &[&Insn]) -> Vec<usize> {
    let last = block.last().unwrap();
    let mut edges = Vec::new();
    if last.fallthrough && !last.opcode.is_call() && crate::discover::link_call(last).is_none() {
        edges.push(last.at + last.bytes.len());
    }
    edges.extend(&last.targets);
    edges
}

fn regions(runs: &[Vec<&Insn>]) -> (Owners, Vec<Vec<Region>>) {
    let mut incoming = BTreeMap::<usize, Vec<usize>>::new();
    for block in runs {
        for dest in successors(block) {
            incoming.entry(dest).or_default().push(block[0].at);
        }
    }
    let mut owners = Owners::new();
    let mut units = Vec::new();
    for chunk in chunks(runs) {
        let local: BTreeMap<_, _> = chunk
            .iter()
            .enumerate()
            .map(|(i, b)| (b[0].at, i))
            .collect();
        let mut unit = Vec::new();
        for (i, first) in chunk.iter().enumerate() {
            let head = first[0].at;
            if owners.contains_key(&head) {
                continue;
            }
            owners.insert(head, head);
            let mut group = vec![i];
            let mut count = first.len();
            let mut cursor = 0;
            while cursor < group.len() {
                let block = &chunk[group[cursor]];
                cursor += 1;
                let last = block.last().unwrap();
                if last.opcode.is_call() || crate::discover::link_call(last).is_some() {
                    continue;
                }
                // Give back edges first use of the remaining region budget.
                let mut edges = successors(block);
                edges.sort_by_key(|&dest| dest > last.at);
                for dest in edges {
                    let Some(&j) = local.get(&dest) else { continue };
                    if group.len() >= REGION_BLOCKS
                        || count + chunk[j].len() > REGION_INSNS
                        || owners.contains_key(&dest)
                    {
                        continue;
                    }
                    // A shared entry is worth keeping local if it closes
                    // a loop to any block already in this region.
                    if incoming[&dest]
                        .iter()
                        .any(|a| *a != dest && owners.get(a) != Some(&head))
                        && !successors(&chunk[j])
                            .iter()
                            .any(|at| owners.get(at) == Some(&head))
                    {
                        continue;
                    }
                    owners.insert(dest, head);
                    count += chunk[j].len();
                    group.push(j);
                }
            }
            unit.push(group);
        }
        units.push(unit);
    }
    (owners, units)
}

fn transfer(out: &mut String, owners: &Owners, source: usize, dest: usize) {
    match owners.get(&dest) {
        Some(&head) if head == owners[&source] => writeln!(out, "    goto L{dest:x};"),
        Some(head) => {
            writeln!(out, "    extern void b_{head:x}(unsigned);").unwrap();
            writeln!(
                out,
                "    __attribute__((musttail)) return b_{head:x}(0x{dest:x});"
            )
        }
        None => writeln!(out, "    tpc_trap(\"missing block\", 0x{dest:x}u);"),
    }
    .unwrap();
}

// These operations cannot fault or call a device that observes CS:IP.
// In particular even an ordinary memory read can trap on a VGA bank.
fn register_op(i: &Insn) -> bool {
    use Opcode::*;
    i.opcode == Lea
        || (matches!(
            i.opcode,
            Mov | Xchg
                | Nop
                | Cbw
                | Cwd
                | Add
                | Adc
                | Sub
                | Sbb
                | Inc
                | Dec
                | Neg
                | Not
                | Cmp
                | Test
                | And
                | Or
                | Xor
                | Shl
                | Shr
                | Sar
                | Sal
                | Ror
                | Rol
        ) && i.ops.iter().all(|op| matches!(op, Op::Reg(_) | Op::Imm(_))))
}

// Flags are live at every block exit (including IRQ delivery). Look only
// through non-faulting operations that neither consume nor change flags.
fn flags_overwritten(rest: &[&Insn], plan: &Plan) -> bool {
    use Opcode::*;
    for i in rest {
        if !register_op(i) || i.prefixes != Default::default() || plan.seams.contains_key(&i.at) {
            return false;
        }
        match i.opcode {
            Mov | Xchg | Nop | Cbw | Cwd | Not | Lea => continue,
            Add | Sub | Neg | Cmp | Test | And | Or | Xor => return true,
            _ => return false,
        }
    }
    false
}

fn emit_block(
    out: &mut String,
    image: &Image,
    plan: &Plan,
    owners: &Owners,
    block: &[&Insn],
    timed: bool,
) -> Result<(), String> {
    let source = block[0].at;
    writeln!(out, "L{source:x}: {{").unwrap();
    if timed && plan.irq {
        writeln!(
            out,
            "    if (timed_block({})) {{ __attribute__((musttail)) return tpc_dispatch(0); }}",
            block.len()
        )
        .unwrap();
    } else if plan.irq {
        out.push_str("    if (IF && !--irq_budget && service_irq()) { __attribute__((musttail)) return tpc_dispatch(0); }\n");
    } else if timed {
        writeln!(out, "    raster_step({});", block.len()).unwrap();
    }
    let last = block.last().unwrap();
    // Calls have a discovery fallthrough (the return address), but their
    // immediate successor is always the callee, even for CALL +0.
    let overlay = crate::discover::link_call(last).is_some();
    let call = last.opcode.is_call() || overlay;
    let guarded = plan.guarded.get(&last.at);
    let conditional = guarded.is_some() || (last.fallthrough && !call && !last.targets.is_empty());
    let interrupt = last.opcode.is_interrupt() && !overlay;
    let mut pending = 0;
    for (index, i) in block.iter().enumerate() {
        let code = match plan.seams.get(&i.at) {
            Some(body) => body.clone(),
            None if register_op(i)
                && i.prefixes == Default::default()
                && matches!(
                    i.opcode,
                    Opcode::Add
                        | Opcode::Sub
                        | Opcode::And
                        | Opcode::Or
                        | Opcode::Xor
                        | Opcode::Inc
                        | Opcode::Dec
                        | Opcode::Neg
                )
                && flags_overwritten(&block[index + 1..], plan) =>
            {
                crate::alu::result_only(&reloc::patch(image, i)?)
                    .ok_or_else(|| format!("invalid arithmetic at {:x}", i.at))?
            }
            None => match lower::lower_image(&reloc::patch(image, i)?, plan.x87) {
                Some(body) => body,
                None => {
                    if pending != 0 {
                        writeln!(out, "    ip += {pending};").unwrap();
                    }
                    writeln!(
                        out,
                        "    tpc_trap(\"unsupported instruction\", 0x{:x}u);\n}}",
                        i.at
                    )
                    .unwrap();
                    return Ok(());
                }
            },
        };
        pending += i.bytes.len();
        if i.at != last.at && !plan.seams.contains_key(&i.at) && register_op(i) {
            // Keep individual instruction lengths visible to the source audit.
            writeln!(out, "    /* +{} */", i.bytes.len()).unwrap();
        } else {
            writeln!(out, "    ip += {pending};").unwrap();
            pending = 0;
        }
        if conditional && i.at == last.at {
            out.push_str("    uint16_t fallthrough_ip = ip;\n");
        }
        if interrupt && i.at == last.at {
            out.push_str("    uint16_t resume_cs = sregs[CS], resume_ip = ip;\n");
        }
        writeln!(out, "    {{ {code} }}").unwrap();
    }
    // Native services restore the saved frame. A guest vector leaves it on
    // the stack and sets CS:IP to its handler; IRET will dispatch back here.
    if interrupt {
        out.push_str(
            "    if (sregs[CS] != resume_cs || ip != resume_ip) {
        __attribute__((musttail)) return tpc_dispatch(0);
    }
",
        );
    }
    let next = last.at + last.bytes.len();
    if let Some(taken) = guarded {
        let cmp = if *taken { "==" } else { "!=" };
        writeln!(
            out,
            "    if (ip {cmp} fallthrough_ip) tpc_trap(\"unexpected loader branch\", 0x{:x});",
            last.at
        )
        .unwrap();
    } else if conditional {
        out.push_str("    if (ip == fallthrough_ip) {\n");
        transfer(out, owners, source, next);
        out.push_str("    }\n");
    }
    match last.targets.as_slice() {
        _ if mapped_edge(plan, last) => {
            writeln!(out, "    tpc_check_edge(0x{:x}u);", last.at).unwrap();
            out.push_str("    __attribute__((musttail)) return tpc_dispatch(0);\n");
        }
        [dest] => transfer(out, owners, source, *dest),
        [] if last.fallthrough && !call => transfer(out, owners, source, next),
        [] if call || last.opcode.is_jump() || last.opcode.is_return() => {
            out.push_str("    __attribute__((musttail)) return tpc_dispatch(0);\n")
        }
        [] => writeln!(
            out,
            "    tpc_trap(\"unexpected continuation\", 0x{:x}u);",
            last.at
        )
        .unwrap(),
        targets => {
            // A near displacement can wrap IP for one CS alias but not for
            // another. Lowering already did the 16-bit arithmetic exactly once.
            out.push_str("    unsigned target = (sregs[CS] - TPC_LOAD) * 16u + ip;\n");
            for dest in targets {
                writeln!(out, "    if (target == 0x{dest:x}u) {{").unwrap();
                transfer(out, owners, source, *dest);
                out.push_str("    }\n");
            }
            out.push_str("    tpc_trap(\"unknown direct destination\", target);\n");
        }
    }
    out.push_str("}\n");
    Ok(())
}

// A target address in a shared slot is insufficient: the manager must have
// selected a section in this site's verified set. Also check computed calls
// and jumps, including the conservative sets of address-taken functions.
fn mapped_edge(plan: &Plan, i: &Insn) -> bool {
    plan.overlays
        .first()
        .is_some_and(|s| plan.indirect.contains_key(&i.at) || i.targets.iter().any(|&t| t >= s.key))
}

fn overlay_edges(out: &mut String, plan: &Plan) {
    let mut groups = BTreeMap::<BTreeSet<usize>, Vec<usize>>::new();
    for i in plan.code.values().filter(|i| mapped_edge(plan, i)) {
        let extra = plan.indirect.get(&i.at).into_iter().flatten();
        let targets = i.targets.iter().chain(extra).copied().collect();
        groups.entry(targets).or_default().push(i.at);
    }
    out.push_str(
        "\nvoid tpc_check_edge(unsigned from)
{
    unsigned at = overlay_pc((sregs[CS] - TPC_LOAD) * 16u + ip);
    switch (from) {
",
    );
    for (targets, sites) in groups {
        for at in sites {
            writeln!(out, "    case 0x{at:x}u:").unwrap();
        }
        out.push_str("        switch (at) {\n");
        for t in targets {
            writeln!(out, "        case 0x{t:x}u:").unwrap();
        }
        out.push_str("            return;\n        }\n        break;\n");
    }
    out.push_str("    }\n    tpc_trap(\"unexpected overlay destination from\", from);\n}\n");
}

// Interrupt handlers pass control to a saved vector with PUSHF and a far
// call, a far jump or RETF. That vector can be a synthetic BIOS address.
fn chains_vectors(plan: &Plan) -> bool {
    plan.irq
        || plan.code.values().any(|i| {
            i.opcode == Opcode::Lcall
                && matches!(i.ops.as_slice(), [Op::Mem { .. }])
                && plan
                    .code
                    .get(&i.at.wrapping_sub(1))
                    .is_some_and(|p| p.opcode == Opcode::Pushf)
        })
}

fn dispatch(starts: &Owners, entry: usize, plan: &Plan, vga: bool, link: Option<&str>) -> String {
    let mut out = HEADER.to_owned();
    if let Some(source) = link {
        out.push_str(source);
    }
    if plan.x87 {
        out.push_str(X87);
    }
    if !plan.mouse.is_empty() {
        out.push_str("#include \"mouse_handlers.h\"\n");
    }
    if vga {
        // Tell the runtime that planes are reachable.
        out.push_str(
            "#include \"vga.h\"

__attribute__((constructor)) static void hook_vga(void) { vga_hooked_image = 1; }

",
        );
    }
    for (at, head) in starts {
        if at == head {
            writeln!(out, "extern void b_{at:x}(unsigned);").unwrap();
        }
    }
    let destination = if link.is_some() {
        "link_destination()"
    } else if let Some(first) = plan.overlays.first() {
        if !plan.sound_modules.is_empty() {
            out.push_str("#define STADO_FLAT_DRIVERS 1\n");
            crate::drivers::source(&mut out, &plan.sound_modules);
        }
        // Guest CS:IP always uses the original link addresses. The section
        // descriptor is updated by the translated manager before its LJMP.
        out.push_str("\nstatic unsigned overlay_pc(unsigned at)\n{\n");
        writeln!(out, "    if (at < 0x{:x}u) return at;", first.key).unwrap();
        for s in &plan.overlays {
            writeln!(
                out,
                "    if (at - 0x{:x}u < 0x{:x}u && (mem[TPC_LOAD * 16u + 0x{:x}u] & 2))\n        return at - 0x{:x}u + 0x{:x}u;",
                s.slot, s.len, s.flags, s.slot, s.key
            )
            .unwrap();
        }
        if !plan.sound_modules.is_empty() {
            out.push_str("    return driver_destination(sregs[CS] * 16u + ip);\n}\n");
        } else {
            out.push_str("    return ~0u;\n}\n");
        }
        "overlay_pc((sregs[CS] - TPC_LOAD) * 16u + ip)"
    } else {
        "(sregs[CS] - TPC_LOAD) * 16u + ip"
    };
    // Pay for a second dependent load only if it cuts table space by at
    // least two thirds: 2 bytes per address plus 8 per nonempty slot.
    // Slot zero is reserved for unknown destinations.
    let compact = starts.len() <= u16::MAX as usize
        && starts
            .keys()
            .next_back()
            .is_some_and(|at| at + 1 >= 12 * (starts.len() + 1));
    let (table, subscript) = if compact {
        out.push_str("\nstatic const uint16_t slots[] = {\n");
        for (n, at) in starts.keys().enumerate() {
            writeln!(out, "    [0x{at:x}] = {},", n + 1).unwrap();
        }
        out.push_str("};\nstatic void (*const blocks[])(unsigned) = {\n    0,\n");
        for at in starts.values() {
            writeln!(out, "    b_{at:x},").unwrap();
        }
        ("slots", "slots[at]")
    } else {
        out.push_str("\nstatic void (*const blocks[])(unsigned) = {\n");
        for (at, head) in starts {
            writeln!(out, "    [0x{at:x}] = b_{head:x},").unwrap();
        }
        ("blocks", "at")
    };
    writeln!(
        out,
        "}};\n\nvoid tpc_dispatch(unsigned unused)\n{{\n    unsigned at = {destination};"
    )
    .unwrap();
    // VGA images also accept far calls to the native VBE window function.
    let vesa = if vga { " && !vesa_call()" } else { "" };
    let invalid = format!("at >= sizeof {table} / sizeof {table}[0] || !{table}[at]");
    if chains_vectors(plan) || vga {
        writeln!(
            out,
            "    while ({invalid}) {{
        if (!dos_vector(){vesa})
            tpc_trap(\"unknown indirect destination\", at);
        at = {destination};
    }}"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "    if ({invalid})\n        tpc_trap(\"unknown indirect destination\", at);"
        )
        .unwrap();
    }
    writeln!(
        out,
        "    __attribute__((musttail)) return blocks[{subscript}](at);"
    )
    .unwrap();
    out.push_str(
        "}

void tpc_run(void)
{
",
    );
    if plan.irq {
        out.push_str("    irq_image = 1;\n");
    }
    if plan.x87 {
        out.push_str("    fpu_init();\n");
    }
    if !plan.overlays.is_empty() {
        out.push_str("    extern void tpc_overlay_init(void);\n    tpc_overlay_init();\n");
    }
    if !plan.mouse.is_empty() {
        out.push_str("    mouse_handlers = handlers;\n");
    }
    if link.is_some() {
        out.push_str("    link_depth = link_active = link_loaded = 0;\n");
    }
    writeln!(out, "    return b_{:x}(0x{entry:x});", starts[&entry]).unwrap();
    out.push_str("}\n");
    out
}

pub fn emit(image: &Image, plan: &Plan, out: &Path) -> Result<(), String> {
    emit_named(image, plan, out, "")
}

pub(crate) fn emit_named(
    image: &Image,
    plan: &Plan,
    out: &Path,
    prefix: &str,
) -> Result<(), String> {
    let entry = usize::from(image.cs) * 16 + usize::from(image.ip);
    if !plan.code.contains_key(&entry) {
        return Err(format!("missing entry block at {entry:x}"));
    }
    let runs = blocks(plan, entry);
    let (starts, units) = regions(&runs);
    let write = |path: &Path, text: String| {
        std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    if !plan.sound_modules.is_empty() {
        write(
            &out.join("flat_drivers.h"),
            "#define STADO_FLAT_DRIVERS 1\n".into(),
        )?;
    }
    if !plan.mouse.is_empty() {
        let mut table = String::from(
            "#include \"devices.h\"\nstatic const struct mouse_handler handlers[] = {\n",
        );
        for (cs, ip) in &plan.mouse {
            writeln!(table, "    {{ TPC_LOAD + 0x{cs:x}, 0x{ip:x} }},").unwrap();
        }
        table.push_str("    { 0, 0 }\n};\n");
        write(&out.join("mouse_handlers.h"), table)?;
    }
    // CRTs that construct a color text pointer in memory can update
    // attributes separately from characters. Keep byte stores cheap in
    // translations with no such video segment initialization.
    let mut header = String::new();
    if !prefix.is_empty() {
        // Namespace only symbols defined by this translation. All images
        // share the runtime, including guest RAM and CPU registers.
        let mut names = String::new();
        for sym in [
            "run",
            "dispatch",
            "dir",
            "image",
            "image_size",
            "cs",
            "ip",
            "ss",
            "sp",
        ] {
            writeln!(names, "#define tpc_{sym} {prefix}tpc_{sym}").unwrap();
        }
        if !plan.overlays.is_empty() {
            for sym in ["overlay_init", "check_edge"] {
                writeln!(names, "#define tpc_{sym} {prefix}tpc_{sym}").unwrap();
            }
        }
        if plan.link.is_some() {
            writeln!(names, "#define tpc_link_call {prefix}tpc_link_call").unwrap();
        }
        for at in starts.keys() {
            writeln!(names, "#define b_{at:x} {prefix}b_{at:x}").unwrap();
        }
        write(&out.join("symbols.h"), names)?;
    }
    if plan.code.values().any(|i| {
        i.opcode == Opcode::Mov
            && matches!(i.ops.as_slice(), [Op::Mem { .. }, Op::Imm(seg)] if *seg as u16==0xb800)
    }) {
        header.push_str("#define STADO_VIDEO_BYTES 1\n");
    }
    // CPU probes toggle flags above bit 11. Other programs see a 286 there.
    if plan
        .code
        .values()
        .any(|i| matches!(i.opcode, Opcode::Pushfd | Opcode::Popfd))
    {
        header.push_str("#define STADO_EFLAGS 1\n");
    }
    let vga = crate::vga::hooks_memory(&plan.code);
    if vga {
        header.push_str("#define STADO_VGA 1\n");
    }
    header.push_str(HEADER);
    if let Some(link) = &plan.link {
        header.push_str("void tpc_link_call(uint8_t number, uint16_t offset);\n");
        if !link.drivers.is_empty() {
            header.push_str("#include \"driver.h\"\n");
        }
    }
    if !plan.overlays.is_empty() {
        header.push_str("void tpc_check_edge(unsigned from);\n");
    }
    if plan.x87 {
        header.push_str(X87);
    }
    // Only programs polling VGA status with interrupts masked need a
    // reproducible instruction clock. Count resident and overlay code alike.
    let timed = plan.code.values().any(|i| i.opcode == Opcode::Cli)
        && plan.code.values().any(|i| i.bytes == [0xba, 0xda, 3])
        && plan.code.values().any(|i| i.opcode == Opcode::In);
    if timed {
        write(
            &out.join("raster_clock.h"),
            "#define STADO_RASTER_CLOCK 1\n".into(),
        )?;
    }
    for (n, (chunk, unit)) in chunks(&runs).zip(units).enumerate() {
        let mut text = header.clone();
        for group in unit {
            let head = chunk[group[0]][0].at;
            writeln!(text, "\nvoid b_{head:x}(unsigned at_entry)\n{{").unwrap();
            if group.len() > 1 {
                // Most transfers from outside the region enter at its head.
                writeln!(
                    text,
                    "    switch (__builtin_expect(at_entry, 0x{head:x})) {{"
                )
                .unwrap();
                for &j in &group[1..] {
                    let at = chunk[j][0].at;
                    writeln!(text, "    case 0x{at:x}: goto L{at:x};").unwrap();
                }
                text.push_str("    }\n");
            }
            for j in group {
                emit_block(&mut text, image, plan, &starts, &chunk[j], timed)?;
            }
            text.push_str("}\n");
        }
        write(&out.join(format!("blocks_{n:04}.c")), text)?;
    }
    let link = plan
        .link
        .as_ref()
        .map(|link| crate::overlays::source(image, link))
        .transpose()?;
    let mut table = dispatch(&starts, entry, plan, vga, link.as_deref());
    if !plan.overlays.is_empty() {
        overlay_edges(&mut table, plan);
    }
    write(&out.join("blocks_dispatch.c"), table)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(bytes: &[u8]) -> (Image, Plan) {
        let image = Image {
            code: bytes.into(),
            cs: 0,
            ip: 0,
            relocs: Default::default(),
        };
        let code = crate::decode::discover(&image);
        (
            image,
            Plan {
                code,
                ..Plan::default()
            },
        )
    }

    fn render(image: &Image, plan: &Plan) -> String {
        let runs = blocks(plan, 0);
        let starts = runs.iter().map(|b| (b[0].at, b[0].at)).collect();
        let mut text = String::new();
        for block in runs {
            emit_block(&mut text, image, plan, &starts, &block, false).unwrap();
        }
        text
    }

    #[test]
    fn short_loop_with_many_entries_stays_in_one_region() {
        // Nine externally reachable NOPs; LOOP 0; RET.
        let mut bytes = vec![0x90; 9];
        bytes.extend([0xe2, 0xf5, 0xc3]);
        let (image, mut plan) = fixture(&bytes);
        plan.roots.extend(1..10);
        let runs = blocks(&plan, 0);
        let (owners, units) = regions(&runs);
        assert_eq!(units[0].len(), 1);
        assert_eq!(owners[&9], 0);
        let mut c = String::new();
        emit_block(&mut c, &image, &plan, &owners, &runs[9], false).unwrap();
        assert!(c.contains("goto L0;"));
    }

    #[test]
    fn diamond_and_loop_keep_independent_dispatch_entries() {
        // JZ 5; INC AX; JMP 6; DEC AX; LOOP 0; RET
        let (image, plan) = fixture(&[0x74, 3, 0x40, 0xeb, 1, 0x48, 0xe2, 0xf8, 0xc3]);
        let runs = blocks(&plan, 0);
        let (owners, units) = regions(&runs);
        assert_eq!(
            owners,
            Owners::from([(0, 0), (2, 0), (5, 0), (6, 0), (8, 0)])
        );
        assert_eq!(units[0].len(), 1);
        let mut c = String::new();
        for block in &runs {
            emit_block(&mut c, &image, &plan, &owners, block, false).unwrap();
        }
        assert_eq!(c.matches("goto L6;").count(), 2);
        assert!(c.contains("goto L0;"));
        let table = dispatch(&owners, 5, &plan, false, None);
        assert!(table.contains("[0x5] = b_0,"));
        assert!(table.contains("return b_0(0x5);"));
    }

    #[test]
    fn timed_blocks_poll_only_when_the_image_uses_irqs() {
        let (image, mut plan) = fixture(&[0x90, 0xc3]);
        for irq in [false, true] {
            plan.irq = irq;
            let mut c = String::new();
            emit_block(
                &mut c,
                &image,
                &plan,
                &Owners::from([(0, 0)]),
                &blocks(&plan, 0)[0],
                true,
            )
            .unwrap();
            assert_eq!(c.contains("timed_block(2)"), irq);
            assert_eq!(c.contains("raster_step(2)"), !irq);
            assert!(!c.contains("irq_budget"));
        }
    }

    #[test]
    fn flags_survive_carry_reads_partial_writes_memory_and_seams() {
        // ADD AX,BX; MOV DX,AX; CMP AX,CX; RET
        let (image, mut plan) = fixture(&[1, 0xd8, 0x89, 0xc2, 0x39, 0xc8, 0xc3]);
        let c = render(&image, &plan);
        assert!(c.contains("wregs[AX] + wregs[BX]"));
        assert!(c.contains("CMP_16()"));
        plan.seams.insert(2, "observe(CF);".into());
        assert!(render(&image, &plan).contains("ADD_16()"));
        for tail in [&[0x11, 0xc8][..], &[0x40], &[0x39, 0x04], &[]] {
            let (image, plan) = fixture(&[&[1, 0xd8][..], tail, &[0xc3]].concat());
            assert!(render(&image, &plan).contains("ADD_16()"));
        }
    }

    #[test]
    fn register_runs_flush_before_memory_seams_and_block_exits() {
        // MOV AX,1; INC AX; MOV BX,[SI]; NOP; NOP; RET
        let (image, mut plan) = fixture(&[0xb8, 1, 0, 0x40, 0x8b, 0x1c, 0x90, 0x90, 0xc3]);
        plan.seams.insert(7, "observe(ip);".into());
        let c = render(&image, &plan);
        assert!(c.contains("ip += 6;"));
        assert!(c.contains("ip += 2;\n    { observe(ip); }"));
        assert!(c.contains("ip += 1;\n    { { ip = PopWord();"));
        assert_eq!(c.matches("ip +=").count(), 3);
    }

    #[test]
    fn direct_call_and_both_loop_edges_bypass_dispatch() {
        // CALL 4; RET; LOOP 4; RET
        let (image, plan) = fixture(&[0xe8, 1, 0, 0xc3, 0xe2, 0xfe, 0xc3]);
        let c = render(&image, &plan);
        let (call, rest) = c.split_once("L3: {").unwrap();
        assert!(call.contains("PushWord(ip)"));
        assert!(call.contains("__attribute__((musttail)) return b_4(0x4);"));
        assert!(!call.contains("fallthrough_ip"));
        let (_, branch) = rest.split_once("L4: {").unwrap();
        assert!(branch.contains("ip += 2;\n    uint16_t fallthrough_ip = ip;"));
        assert_eq!(branch.matches("--wregs[CX]").count(), 1);
        let (_, edges) = branch.split_once("if (ip == fallthrough_ip)").unwrap();
        assert!(edges.contains("return b_6(0x6);"));
        assert!(edges.contains("goto L4;"));
        assert_eq!(c.matches("return tpc_dispatch(0);").count(), 2);
        assert!(!c.contains("memcmp"));
    }

    #[test]
    fn sparse_dispatch_reserves_zero_and_checks_before_indexing() {
        let plan = Plan::default();
        let table = dispatch(
            &Owners::from([(0, 0), (0x8000, 0x8000)]),
            0,
            &plan,
            false,
            None,
        );
        assert!(table.contains("[0x0] = 1,\n    [0x8000] = 2,"));
        assert!(table.contains("    0,\n    b_0,\n    b_8000,"));
        assert!(table.contains("at >= sizeof slots / sizeof slots[0] || !slots[at]"));
        assert!(table.contains("return blocks[slots[at]](at);"));
    }

    #[test]
    fn indirect_call_dispatches_and_root_splits_run() {
        // CALL AX; NOP; NOP; RET
        let (image, mut plan) = fixture(&[0xff, 0xd0, 0x90, 0x90, 0xc3]);
        plan.roots.insert(3);
        let c = render(&image, &plan);
        assert_eq!(c.matches("return tpc_dispatch(0);").count(), 2);
        assert!(c.contains("return b_3(0x3);"));
        assert!(!c.contains("L4:"));
        let starts = Owners::from([(0, 0), (2, 2), (3, 3)]);
        let table = dispatch(&starts, 0, &plan, false, None);
        assert!(table.contains("[0x3] = b_3,"));
        assert!(table.contains("|| !blocks[at]"));
        assert!(table.contains("return b_0(0x0);"));
        assert!(!table.contains("dos_vector") && !table.contains("vga"));
        // PUSHF; CALL FAR [bx] can reach a default interrupt vector.
        assert!(!chains_vectors(&plan));
        let (_, mut plan) = fixture(&[0x9c, 0xff, 0x1f, 0xcf]);
        assert!(chains_vectors(&plan));
        let table = dispatch(&Owners::from([(0, 0)]), 0, &plan, false, None);
        assert!(table.contains("if (!dos_vector())"));
        assert!(!table.contains("vesa_call") && !table.contains("irq_image"));
        plan.irq = true;
        let table = dispatch(&starts, 0, &plan, true, None);
        assert!(table.contains("irq_image = 1;"));
        assert!(table.contains("vga_hooked_image = 1;"));
        assert!(table.contains("if (!dos_vector() && !vesa_call())"));
    }

    #[test]
    fn mapped_edges_check_loaded_bits_and_static_targets() {
        let (image, mut plan) = fixture(&[0xe8, 1, 0, 0xc3, 0xc3]);
        for (key, flags) in [(4, 20), (20, 38)] {
            plan.overlays.push(crate::Overlay {
                key,
                flags,
                slot: 32,
                len: 16,
            });
        }
        let c = render(&image, &plan);
        assert!(c.contains("tpc_check_edge(0x0u);"));
        assert!(!c.contains("return b_4(0x4);"));
        let mut table = dispatch(
            &Owners::from([(0, 0), (3, 3), (4, 4), (20, 20)]),
            0,
            &plan,
            false,
            None,
        );
        for (key, flags) in [(4, 20), (20, 38)] {
            assert!(table.contains(&format!("mem[TPC_LOAD * 16u + 0x{flags:x}u] & 2")));
            assert!(table.contains(&format!("return at - 0x20u + 0x{key:x}u;")));
        }
        overlay_edges(&mut table, &plan);
        assert!(table.contains("case 0x4u:"));
        assert!(!table.contains("case 0x14u:"));
        assert!(table.contains("tpc_overlay_init();"));
    }

    #[test]
    fn guarded_condition_checks_the_excluded_path() {
        for taken in [true, false] {
            let (image, mut plan) = fixture(&[0x75, 1, 0xc3, 0xc3]);
            let i = plan.code.get_mut(&0).unwrap();
            i.fallthrough = !taken;
            if !taken {
                i.targets.clear();
            }
            plan.guarded.insert(0, taken);
            let c = render(&image, &plan);
            let cmp = if taken { "==" } else { "!=" };
            assert!(c.contains(&format!("if (ip {cmp} fallthrough_ip) tpc_trap(")));
            assert!(c.contains(if taken {
                "return b_3(0x3);"
            } else {
                "return b_2(0x2);"
            }));
        }
    }

    #[test]
    fn seam_replaces_unsupported_instruction_after_advancing_ip() {
        let (image, mut plan) = fixture(&[0x90, 0xc3]);
        plan.code.get_mut(&0).unwrap().opcode = crate::Opcode::Invalid;
        let c = render(&image, &plan);
        assert!(c.contains("tpc_trap(\"unsupported instruction\", 0x0u)"));
        assert!(!c.contains("PopWord"));
        plan.seams.insert(0, "dos_interrupt(33);".into());
        let c = render(&image, &plan);
        assert!(c.contains("ip += 1;\n    { dos_interrupt(33); }"));
        assert!(c.contains("PopWord"));
    }

    #[test]
    fn far_call_uses_loaded_segment_and_image_relative_symbol() {
        let (mut image, plan) = fixture(&[0x9a, 6, 0, 0, 0, 0xc3, 0xcb]);
        image.relocs.insert(3);
        let c = render(&image, &plan);
        let lowered = lower::lower(&reloc::patch(&image, &plan.code[&0]).unwrap()).unwrap();
        assert!(c.contains(&lowered));
        assert!(c.contains("return b_6(0x6);"));
    }

    #[test]
    fn wrapped_aliases_use_two_direct_edges() {
        // As in discover's alias probe: 0:0010 and 1:0000 share JMP -5.
        let mut code = vec![0x9a, 0, 0, 1, 0, 0xeb, 9];
        code.resize(16, 0xc3);
        code.extend([0xeb, 0xfb]);
        code.resize(65552, 0xc3);
        let (image, _) = fixture(&code);
        let plan = crate::discover::discover(&image).unwrap();
        let c = render(&image, &plan);
        let (_, branch) = c.split_once("L10: {").unwrap();
        let branch = branch.split_once("\n}").unwrap().0;
        assert!(branch.contains("(sregs[CS] - TPC_LOAD) * 16u + ip"));
        for at in ["d", "1000d"] {
            assert!(branch.contains(&format!("if (target == 0x{at}u)")));
            assert!(branch.contains(&format!("return b_{at}(0x{at});")));
        }
        assert!(!branch.contains("tpc_dispatch"));
        assert!(branch.contains("unknown direct destination"));
    }

    #[test]
    fn guest_interrupt_hook_dispatches_and_iret_can_resume() {
        // INT 28h; RET; IRET (the handler is an independent vector root).
        let (image, mut plan) = fixture(&[0xcd, 0x28, 0xc3, 0xcf]);
        let mut handler = image.clone();
        handler.ip = 3;
        plan.code.extend(crate::decode::discover(&handler));
        plan.roots.insert(3);
        plan.seams.insert(0, "dos_interrupt(0x28);".into());
        let c = render(&image, &plan);
        let mut rest = c.as_str();
        for part in [
            "ip += 2;",
            "resume_cs = sregs[CS], resume_ip = ip;",
            "dos_interrupt(0x28);",
            "if (sregs[CS] != resume_cs || ip != resume_ip)",
            "return tpc_dispatch(0);",
            "return b_2(0x2);",
            "L2: {",
            "L3: {",
            "ip = PopWord(); sregs[CS] = PopWord(); do_popf();",
            "return tpc_dispatch(0);",
        ] {
            rest = rest.split_once(part).expect(part).1;
        }
    }

    #[test]
    fn translation_units_preserve_whole_blocks() {
        let mut blocks = vec![vec![0]; MAX_BLOCKS + 1];
        blocks.push(vec![1; MAX_INSNS - 1]);
        blocks.push(vec![2; MAX_INSNS + 1]);
        blocks.push(vec![3]);
        let sizes: Vec<_> = chunks(&blocks).map(<[_]>::len).collect();
        assert_eq!(sizes, [MAX_BLOCKS, 2, 1, 1]);
        assert!(chunks::<u8>(&[]).next().is_none());
    }
}
