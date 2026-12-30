//! Microsoft LINK single-window overlays. Discover each module at local IPs,
//! then give it a disjoint range of block IDs. Guest addresses and relocated
//! segment immediates always refer to the real window.
use crate::discover::{self, link_call, Address};
use crate::mz::Executable;
use crate::{Image, Link, Op, Opcode, Plan};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

fn far(i: &crate::Insn) -> Option<Address> {
    match (i.opcode, i.ops.as_slice()) {
        (Opcode::Lcall | Opcode::Ljmp, [Op::Imm(cs), Op::Imm(ip)]) => {
            Some((*cs as u16, *ip as u16))
        }
        _ => None,
    }
}

fn enqueue(
    exe: &Executable,
    code: &crate::Code,
    relocs: &BTreeSet<usize>,
    roots: &mut BTreeMap<u8, BTreeSet<u16>>,
    pending: &mut BTreeSet<u8>,
) -> Result<(), String> {
    for (&at, i) in code {
        if let Some(dest @ (number, ip)) = link_call(i) {
            discover::check_link_call(exe, relocs, at, dest)?;
            if roots.entry(number).or_default().insert(ip) {
                pending.insert(number);
            }
        }
    }
    Ok(())
}

pub(crate) fn discover(exe: &Executable) -> Result<Plan, String> {
    let mut extra = BTreeSet::new();
    loop {
        let resident =
            discover::walk_with_roots(&exe.image, true, crate::indirect::resolve, &extra)?;
        let mut roots = BTreeMap::new();
        let mut pending = BTreeSet::new();
        enqueue(
            exe,
            &resident.code,
            &exe.image.relocs,
            &mut roots,
            &mut pending,
        )?;
        if pending.is_empty() {
            return Ok(resident);
        }
        let frames: BTreeSet<_> = exe.overlays.values().filter_map(|m| m.frame).collect();
        if frames.len() != 1 {
            return Err("LINK overlays require one shared relocation frame".into());
        }
        let frame = *frames.first().unwrap();
        let mut plans = BTreeMap::new();
        let count = extra.len();
        while let Some(number) = pending.pop_first() {
            let part = &exe.overlays[&number];
            if part.code.len() > 0x10000 {
                return Err(format!("LINK overlay {number} exceeds a single segment"));
            }
            let image = Image {
                code: part.code.to_vec(),
                cs: 0,
                ip: *roots[&number].first().unwrap(),
                relocs: part.relocs.clone(),
            };
            let context = |e| format!("LINK overlay {number}: {e}");
            let plan = discover::overlay(&image, frame, &roots[&number]).map_err(context)?;
            enqueue(exe, &plan.code, &part.relocs, &mut roots, &mut pending).map_err(context)?;
            for i in plan.code.values() {
                if let Some(target) = far(i) {
                    if !part.relocs.contains(&(i.at + i.bytes.len() - 2)) {
                        return Err(format!(
                            "LINK overlay {number}: unrelocated far transfer at {:#x}",
                            i.at
                        ));
                    }
                    if target.0 != frame {
                        extra.insert(target);
                    }
                }
            }
            plans.insert(number, plan);
        }
        if extra.len() == count {
            return combine(exe, frame, resident, plans);
        }
    }
}

fn combine(
    exe: &Executable,
    frame: u16,
    mut plan: Plan,
    plans: BTreeMap<u8, Plan>,
) -> Result<Plan, String> {
    let resident = exe.image.code.len();
    let window = usize::from(frame) * 16;
    let size = plans
        .keys()
        .map(|n| exe.overlays[n].code.len())
        .max()
        .unwrap()
        .next_multiple_of(16);
    if window + size > (0xa000 - usize::from(crate::LOAD)) * 16 {
        return Err("LINK overlay window exceeds conventional memory".into());
    }
    if plan
        .code
        .range(..window + size)
        .any(|(&at, i)| at + i.bytes.len() > window)
    {
        return Err("LINK overlay window overlaps resident instructions".into());
    }
    let mut modules = BTreeMap::new();
    let mut end = resident;
    for (number, part) in plans {
        let base = end.next_multiple_of(16);
        end = base + exe.overlays[&number].code.len();
        modules.insert(number, base..end);
        merge(&mut plan, part, base, Some(frame));
    }
    for i in plan.code.values_mut() {
        if let Some((number, ip)) = link_call(i) {
            i.targets.push(modules[&number].start + usize::from(ip));
        }
    }
    let drivers = crate::drivers::attach(exe, &mut plan, end)?;
    plan.link = Some(Link {
        frame,
        resident,
        modules,
        drivers,
    });
    Ok(plan)
}

pub(crate) fn merge(plan: &mut Plan, part: Plan, base: usize, frame: Option<u16>) {
    plan.irq |= part.irq;
    plan.x87 |= part.x87;
    plan.seams
        .extend(part.seams.into_iter().map(|(at, body)| (base + at, body)));
    plan.roots
        .extend(part.roots.into_iter().map(|at| base + at));
    for (at, targets) in part.indirect {
        plan.indirect
            .insert(base + at, targets.into_iter().map(|t| base + t).collect());
    }
    for (at, segments) in part.cs_at {
        plan.cs_at.insert(
            base + at,
            segments.into_iter().map(|s| base / 16 + s).collect(),
        );
    }
    for mut i in part.code.into_values() {
        i.at += base;
        if let Some(dest) = far(&i).filter(|&(cs, _)| frame.is_some_and(|f| f != cs)) {
            i.targets.push(discover::linear(dest));
        } else {
            for t in &mut i.targets {
                *t += base;
            }
        }
        plan.code.insert(i.at, i);
    }
}

/// Only verifier and emitter see these extra bytes. The DOS loader receives
/// the original resident image, and each module is copied on demand.
pub(crate) fn combined(exe: &Executable, link: &Link) -> Image {
    let mut image = exe.image.clone();
    for (number, span) in &link.modules {
        let part = &exe.overlays[number];
        image.code.resize(span.start, 0);
        image.code.extend_from_slice(part.code);
        image
            .relocs
            .extend(part.relocs.iter().map(|at| span.start + at));
    }
    for driver in &link.drivers {
        image.code.resize(driver.base, 0);
        image.code.extend_from_slice(&driver.file[driver.header..]);
        image
            .relocs
            .extend(driver.relocs.iter().map(|at| driver.base + at));
    }
    image
}

pub(crate) fn source(image: &Image, link: &Link) -> Result<String, String> {
    let mut out = String::new();
    let size = link
        .modules
        .values()
        .map(|m| m.len())
        .max()
        .unwrap()
        .next_multiple_of(16);
    writeln!(
        out,
        "enum {{ link_cs = TPC_LOAD + {}, link_window = {size}, link_resident = {} }};",
        link.frame, link.resident
    )
    .unwrap();
    out.push_str("static const struct { unsigned base, size; const uint8_t *bytes; } link_modules[256] = {\n");
    for (number, span) in &link.modules {
        let module = Image {
            code: image.code[span.clone()].to_vec(),
            cs: 0,
            ip: 0,
            relocs: image
                .relocs
                .range(span.clone())
                .map(|r| r - span.start)
                .collect(),
        };
        let loaded = crate::reloc::relocate(&module)?;
        writeln!(
            out,
            "    [{number}] = {{ {}, {}, (const uint8_t[]) {{",
            span.start,
            span.len()
        )
        .unwrap();
        for row in loaded.chunks(16) {
            for byte in row {
                write!(out, "0x{byte:02x},").unwrap();
            }
            out.push('\n');
        }
        out.push_str("    } },\n");
    }
    out.push_str("};\n");
    crate::drivers::source(&mut out, &link.drivers);
    out.push_str("#include \"mslink.h\"\n");
    Ok(out)
}
