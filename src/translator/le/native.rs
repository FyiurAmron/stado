//! Verify the reachable flat graph before writing any C. Restrict computed
//! transfers to proven destinations, and near returns to CALL continuations.
use super::{discover, indirect, literals, lower, Image, EXECUTE, WRITE};
use crate::{emit, Insn, Op, Opcode, Reg};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::path::Path;

const HEADER: &str = "#include \"le.h\"\n";

fn proves_exit(walk: &discover::Walk, at: usize) -> bool {
    let plan = &walk.plan;
    if plan.roots.contains(&at) || plan.code.values().any(|i| i.targets.contains(&at)) {
        return false;
    }
    let mut incoming = plan
        .code
        .range(at.saturating_sub(15)..at)
        .map(|(_, i)| i)
        .filter(|i| i.fallthrough && i.at + i.bytes.len() == at);
    let Some(prev) = incoming.next() else {
        return false;
    };
    if incoming.next().is_some() || prev.opcode != Opcode::Mov {
        return false;
    }
    match prev.ops.as_slice() {
        [Op::Reg(Reg::AH), Op::Imm(0x4c)] => true,
        [Op::Reg(Reg::AX | Reg::EAX), Op::Imm(n)] => n & 0xff00 == 0x4c00,
        _ => false,
    }
}

fn transfer(
    i: &Insn,
    destinations: &BTreeSet<usize>,
    walk: &discover::Walk,
) -> Result<String, String> {
    let plan = &walk.plan;
    if destinations.is_empty() || i.prefixes.lock || i.prefixes.repeat != crate::Repeat::None {
        return Err(format!("invalid LE indirect edge at {:#x}", i.at));
    }
    let target = crate::i386::read(&i.ops[0]).ok_or("unsupported indirect LE operand")?;
    let mut body = String::new();
    if let (Op::Mem32 { disp, .. }, Some(size)) = (&i.ops[0], walk.table_sizes.get(&i.at)) {
        let address = crate::operand::address(&i.ops[0]).ok_or("invalid LE table address")?;
        writeln!(
            body,
            "uint32_t slot = {address} - {disp}u;\n    if ((slot & 3) || slot >= {size}u) \
            tpc_trap(\"LE table offset outside verified range\", slot);"
        )
        .unwrap();
    }
    writeln!(body, "    uint32_t target = {target};").unwrap();
    if i.opcode == Opcode::Call {
        writeln!(body, "    pm_push({}u, 4);", i.at + i.bytes.len()).unwrap();
    }
    if destinations == &walk.callbacks && destinations.len() > 1 {
        body.push_str("    pm_eip = target; __attribute__((musttail)) return pm_callback();");
        return Ok(body);
    }
    body.push_str("    switch (target) {\n");
    for &dest in destinations {
        if !plan.roots.contains(&dest) || !plan.code.contains_key(&dest) {
            return Err(format!("open LE indirect edge at {:#x}", i.at));
        }
        writeln!(body, "    case {dest}u: {{").unwrap();
        emit::jump(&mut body, &plan.roots, dest);
        body.push_str("    }\n");
    }
    body.push_str("    default: tpc_trap(\"unknown LE indirect destination\", target);\n    }");
    Ok(body)
}

fn verify(
    image: &Image,
    walk: &discover::Walk,
    summary: &str,
) -> Result<BTreeMap<usize, String>, String> {
    let plan = &walk.plan;
    let mut bodies = BTreeMap::new();
    let mut unsupported = BTreeMap::new();
    let mut errors = Vec::new();
    if image
        .objects
        .iter()
        .any(|o| o.flags & (WRITE | EXECUTE) == (WRITE | EXECUTE))
    {
        errors.push("unsupported writable executable object".into());
    }
    if !plan.code.contains_key(&(image.entry.linear as usize)) {
        errors.push("missing LE entry".into());
    }
    if image.stack.offset < 32 {
        errors.push("insufficient space for DOS/4GW startup frame".into());
    }
    let has_call = plan.code.values().any(|i| i.opcode == Opcode::Call);
    if plan.roots.iter().any(|at| !plan.code.contains_key(at))
        || walk.handlers.iter().any(|at| !plan.roots.contains(at))
    {
        return Err("unmapped LE root".into());
    }
    for i in plan.code.values() {
        let next = i.at + i.bytes.len();
        let edge = i.opcode.is_call() || i.opcode.is_jump() || i.opcode.conditional();
        if i.targets.iter().any(|at| !plan.code.contains_key(at))
            || (i.fallthrough && !plan.code.contains_key(&next))
            || (i.opcode.is_call() && !plan.roots.contains(&next))
            || (i.opcode == Opcode::Ret && !has_call)
        {
            return Err(format!("open LE control flow at {:#x}", i.at));
        }
        if i.targets.is_empty() && (i.opcode.is_call() || i.opcode.is_jump()) {
            if let Some(body) = walk.chains.get(&i.at) {
                bodies.insert(i.at, body.clone());
            } else if let Some(destinations) = plan.indirect.get(&i.at) {
                if !destinations.is_subset(&plan.roots) {
                    return Err(format!("open LE callback at {:#x}", i.at));
                }
                bodies.insert(i.at, transfer(i, destinations, walk)?);
            } else {
                errors.push(format!("unresolved indirect {} at {:#x}", i.opcode, i.at));
            }
            continue;
        }
        if i.targets.len() != usize::from(edge) {
            return Err(format!("invalid LE direct edge at {:#x}", i.at));
        }
        if !i.fallthrough
            && i.opcode == Opcode::Int
            && (i.ops != [Op::Imm(0x21)] || !proves_exit(walk, i.at))
        {
            errors.push(format!("unproven DOS termination at {:#x}", i.at));
        }
        if let Some(base) = walk.thunks.get(&i.at) {
            bodies.insert(
                i.at,
                format!("pm_int_table({base:#x}u); pm_eip = pm_pop(4);"),
            );
        } else if i.opcode == Opcode::Iret && i.bytes == [0xcf] && !walk.handlers.is_empty() {
            bodies.insert(
                i.at,
                "pm_block resume = pm_iret(); __attribute__((musttail)) return resume();".into(),
            );
        } else if let Some(body) = plan.seams.get(&i.at).cloned().or_else(|| lower::lower(i)) {
            bodies.insert(i.at, body);
        } else {
            let entry = unsupported.entry(i.opcode.to_string()).or_insert((0, i.at));
            entry.0 += 1;
        }
    }
    if !errors.is_empty() || !unsupported.is_empty() {
        let mut reason =
            format!("static verification failed (32-bit protected-mode LE):\n{summary}");
        let more_jumps = errors
            .iter()
            .skip(6)
            .filter(|e| e.starts_with("unresolved indirect jmp"));
        for error in errors.iter().take(6).chain(more_jumps.take(6)) {
            write!(reason, "\n{error}").unwrap();
        }
        for (opcode, (count, site)) in unsupported {
            write!(
                reason,
                "\nunsupported {opcode} ({count} sites, first at {site:#x})"
            )
            .unwrap();
        }
        return Err(reason);
    }
    Ok(bodies)
}

fn block(
    out: &mut String,
    insns: &[&Insn],
    starts: &BTreeSet<usize>,
    bodies: &BTreeMap<usize, String>,
    irq: bool,
) {
    writeln!(out, "\nvoid b_{:x}(void)\n{{", insns[0].at).unwrap();
    if irq {
        writeln!(out, "    if (IF && !--irq_budget) {{\n        pm_block handler = pm_poll({0}u, b_{0:x});\n        if (handler) {{ __attribute__((musttail)) return handler(); }}\n    }}", insns[0].at).unwrap();
    }
    for i in insns {
        writeln!(out, "    pm_eip = {:#x}u; {{ {} }}", i.at, bodies[&i.at]).unwrap();
    }
    let last = insns.last().unwrap();
    let next = last.at + last.bytes.len();
    if last.opcode.conditional() {
        writeln!(out, "    if ({}) {{", lower::condition(last).unwrap()).unwrap();
        emit::jump(out, starts, last.targets[0]);
        out.push_str("    }\n");
        emit::jump(out, starts, next);
    } else if let [dest] = last.targets[..] {
        emit::jump(out, starts, dest);
    } else if last.opcode == Opcode::Lcall {
        emit::jump(out, starts, next);
    } else if last.opcode.is_call() || last.opcode.is_jump() || last.opcode == Opcode::Iret {
        // The per-site switch emitted by transfer() has no fallthrough.
    } else if last.fallthrough {
        emit::jump(out, starts, next);
    } else if last.opcode == Opcode::Ret {
        out.push_str("    __attribute__((musttail)) return pm_return();\n");
    } else {
        out.push_str("    tpc_trap(\"DOS termination returned\", pm_eip);\n");
    }
    out.push_str("}\n");
}

impl Image<'_> {
    fn image_source(&self, dir: &Path, name: &str) -> String {
        let mut source = HEADER.to_owned();
        crate::append_dir(&mut source, dir);
        writeln!(source, "const char pm_name[16] = \"D:\\\\{name}\";").unwrap();
        for (n, obj) in self.objects.iter().enumerate() {
            writeln!(source, "static const uint8_t initial_{n}[] = {{").unwrap();
            let mut offset = 0;
            for page in &self.pages[obj.pages.clone()] {
                let len = page.bytes.len().min(obj.size as usize - offset);
                if page.file_len == 0 && matches!(page.bytes, std::borrow::Cow::Borrowed(_)) {
                    offset += len;
                    continue;
                }
                for row in page.bytes[..len].chunks(16) {
                    if row.iter().any(|&b| b != 0) {
                        write!(source, "    [{offset}] = ").unwrap();
                        for b in row {
                            write!(source, "0x{b:02x},").unwrap();
                        }
                        source.push('\n');
                    }
                    offset += row.len();
                }
            }
            source.push_str("};\n");
        }
        source.push_str("struct pm_object pm_objects[] = {\n");
        for (n, obj) in self.objects.iter().enumerate() {
            writeln!(
                source,
                "    {{{:#x}u, {:#x}u, {:#x}u, initial_{n}, sizeof initial_{n}, NULL}},",
                obj.base, obj.size, obj.flags
            )
            .unwrap();
        }
        source.push_str("};\nconst size_t pm_count = sizeof pm_objects / sizeof pm_objects[0];\n");
        source
    }

    pub(crate) fn generate(mut self, exe: &Path, out: &Path) -> Result<(), String> {
        let mut summary = self.summary(&discover::walk(&self)?);
        self.reserve_low_memory()?;
        let mut walk = discover::walk(&self)?;
        indirect::expand(&self, &mut walk)?;
        let literals = literals::analyze(&self, &mut walk.plan, &walk.thunks)?;
        let unresolved = |sites: &[u32]| {
            sites
                .iter()
                .filter(|&&pc| {
                    !walk.plan.indirect.contains_key(&(pc as usize))
                        && !walk.chains.contains_key(&(pc as usize))
                })
                .count()
        };
        write!(summary, "\nexpanded graph: {} instructions, {} resolved transfers, {} unresolved calls, {} unresolved jumps",
            walk.plan.code.len(), walk.plan.indirect.len() + walk.chains.len(), unresolved(&walk.calls), unresolved(&walk.jumps)).unwrap();
        write!(summary, "\nmutable ADD operands: {literals}").unwrap();
        write!(
            summary,
            "\ninterrupt handlers: {}, interrupt table thunks: {}",
            walk.handlers.len(),
            walk.thunks.len()
        )
        .unwrap();
        let bodies = verify(&self, &walk, &summary)?;
        let dir = exe.parent().ok_or("missing LE executable directory")?;
        let name = crate::linked::dos_name(exe)?;
        let entry = self.entry.linear as usize;
        let runs = emit::blocks(&walk.plan, entry);
        let starts = runs.iter().map(|b| b[0].at).collect::<BTreeSet<_>>();
        for run in &runs {
            let last = run.last().unwrap();
            if last.targets.iter().any(|at| !starts.contains(at))
                || (last.fallthrough && !starts.contains(&(last.at + last.bytes.len())))
            {
                return Err(format!("missing LE successor block at {:#x}", last.at));
            }
        }
        let mut dispatch = HEADER.to_owned();
        let mut continuations = BTreeSet::new();
        let mut manifest = String::from("at\tmnemonic\tkind\ttargets\n");
        for i in walk.plan.code.values() {
            if i.opcode == Opcode::Call {
                continuations.insert(i.at + i.bytes.len());
            }
            let kind = if walk.plan.seams.contains_key(&i.at)
                || walk.chains.contains_key(&i.at)
                || walk.thunks.contains_key(&i.at)
            {
                "seam"
            } else {
                "native"
            };
            write!(
                manifest,
                "{:x}\t{}{}\t{kind}\t",
                i.at,
                i.prefixes.repeat.label(),
                i.opcode
            )
            .unwrap();
            let extra = walk.plan.indirect.get(&i.at).into_iter().flatten();
            for (n, target) in i.targets.iter().chain(extra).enumerate() {
                if n != 0 {
                    manifest.push(',');
                }
                write!(manifest, "{target:x}").unwrap();
            }
            manifest.push('\n');
        }
        for (name, sites) in [("return", &continuations), ("callback", &walk.callbacks)] {
            writeln!(
                dispatch,
                "\nvoid pm_{name}(void)\n{{\n    switch (pm_eip) {{"
            )
            .unwrap();
            for &at in sites.intersection(&walk.plan.roots) {
                writeln!(dispatch, "    case {at}u: {{").unwrap();
                emit::jump(&mut dispatch, &starts, at);
                dispatch.push_str("    }\n");
            }
            writeln!(
                dispatch,
                "    default: tpc_trap(\"unknown LE {name}\", pm_eip);\n    }}\n}}\n"
            )
            .unwrap();
        }
        dispatch.push_str("\npm_block pm_handler(uint32_t at)\n{\n    switch (at) {\n");
        for &at in &walk.handlers {
            writeln!(
                dispatch,
                "    case {at}u: {{ extern void b_{at:x}(void); return b_{at:x}; }}"
            )
            .unwrap();
        }
        dispatch
            .push_str("    default: tpc_trap(\"unknown LE interrupt handler\", at);\n    }\n}\n\n");
        // DOS/4GW enters with a reserved 32-byte frame below the declared top.
        writeln!(
            dispatch,
            "void tpc_run(void)\n{{\n    irq_image = {};\n    pm_start({:#x}u);",
            u8::from(!walk.handlers.is_empty()),
            self.stack.linear - 32
        )
        .unwrap();
        emit::jump(&mut dispatch, &starts, entry);
        dispatch.push_str("}\n");
        fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
        let write = |name: &str, text: String| {
            let path = out.join(name);
            fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
        };
        for (n, chunk) in emit::chunks(&runs).enumerate() {
            let mut text = HEADER.to_owned();
            for run in chunk {
                block(&mut text, run, &starts, &bodies, !walk.handlers.is_empty());
            }
            write(&format!("blocks_{n:04}.c"), text)?;
        }
        write("blocks_le.c", dispatch)?;
        write("image.c", self.image_source(dir, &name))?;
        write("manifest.tsv", manifest)?;
        eprintln!("{summary}");
        Ok(())
    }
}
